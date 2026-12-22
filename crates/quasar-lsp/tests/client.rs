//! The client against a stand-in server in this process.
use quasar_document::{Document, Edit, EditKind, Selection, TextCommand, TextEditor};
use quasar_lsp::{
    Answer, Client, ClientOptions, Event, FileChange, LanguageTools, LspError, Severity, frame,
    read_message,
};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    io::{BufReader, PipeWriter, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

const LONG: Duration = Duration::from_secs(20);

/// What the server has understood, for tests to look at.
#[derive(Default)]
struct Seen {
    texts: BTreeMap<String, String>,
    /// Each file's version; it must only grow.
    versions: BTreeMap<String, i64>,
    methods: Vec<String>,
    answers: Vec<Value>,
}

type Shared = Arc<Mutex<Seen>>;

/// Puts one content change into a text, counting in UTF-16 as servers do.
fn change(text: &str, change: &Value) -> String {
    let new = change["text"].as_str().unwrap();
    if change["range"].is_null() {
        return new.into();
    }
    let units: Vec<u16> = text.encode_utf16().collect();
    let at = |p: &Value| {
        let (mut line, character) = (
            p["line"].as_u64().unwrap(),
            p["character"].as_u64().unwrap(),
        );
        let mut i = 0;
        while line > 0 {
            line -= u64::from(units[i] == u16::from(b'\n'));
            i += 1;
        }
        i + character as usize
    };
    let (start, end) = (at(&change["range"]["start"]), at(&change["range"]["end"]));
    let mut out = String::from_utf16(&units[..start]).unwrap();
    out.push_str(new);
    out.push_str(&String::from_utf16(&units[end..]).unwrap());
    out
}

struct Server {
    to: PipeWriter,
    seen: Shared,
}

impl Server {
    fn send(&mut self, message: Value) {
        let _ = self.to.write_all(&frame(&message));
    }

    fn handle(&mut self, message: &Value, sync: u64) -> bool {
        let params = &message["params"];
        let uri = params["textDocument"]["uri"]
            .as_str()
            .unwrap_or("")
            .to_owned();
        let version = params["textDocument"]["version"].as_i64();
        let Some(method) = message["method"].as_str() else {
            self.seen.lock().unwrap().answers.push(message.clone());
            return true;
        };
        self.seen.lock().unwrap().methods.push(method.into());
        let range = |line: u64, from: u64, to: u64| json!({"start": {"line": line, "character": from}, "end": {"line": line, "character": to}});
        let result = match method {
            "initialize" => json!({"capabilities": {
                "textDocumentSync": {"change": sync},
                "renameProvider": true,
                "hoverProvider": false,
                "completionProvider": {"triggerCharacters": [".", ":"]},
            }}),
            "textDocument/didOpen" => {
                let mut seen = self.seen.lock().unwrap();
                let text = params["textDocument"]["text"].as_str().unwrap();
                assert!(seen.texts.insert(uri.clone(), text.into()).is_none());
                seen.versions.insert(uri.clone(), version.unwrap());
                drop(seen);
                self.send(json!({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics",
                    "params": {"uri": uri, "diagnostics": [
                        {"range": range(0, 3, 7), "severity": 2, "message": "never used", "source": "test", "code": 7}]}}));
                return true;
            }
            "textDocument/didChange" => {
                let mut seen = self.seen.lock().unwrap();
                let old = seen.versions.insert(uri.clone(), version.unwrap()).unwrap();
                assert!(old < version.unwrap());
                let mut text = seen.texts[&uri].clone();
                for c in params["contentChanges"].as_array().unwrap() {
                    text = change(&text, c);
                }
                seen.texts.insert(uri, text);
                return true;
            }
            "textDocument/didClose" => {
                self.seen.lock().unwrap().texts.remove(&uri).unwrap();
                return true;
            }
            "textDocument/completion" => json!({"isIncomplete": true, "items": [
                {"label": "spin", "kind": 3, "detail": "fn spin()", "insertText": "spin(${1:x})$0",
                 "insertTextFormat": 2, "sortText": "b"},
                {"label": "spawn", "sortText": "a", "textEdit": {"range": range(0, 0, 2), "newText": "spawn"}}
            ]}),
            "textDocument/hover" => {
                json!({"contents": {"kind": "markdown", "value": "```rust\nfn spin()\n```"}})
            }
            "textDocument/definition" => {
                json!([{"targetUri": uri, "targetRange": range(0, 0, 9), "targetSelectionRange": range(0, 3, 7)}])
            }
            "textDocument/rename" => json!({"changes": {uri: [
                {"range": range(0, 3, 7), "newText": params["newName"]},
                {"range": range(1, 0, 4), "newText": params["newName"]}]}}),
            "textDocument/formatting" => json!([{"range": range(0, 0, 0), "newText": "  "}]),
            "textDocument/documentSymbol" => {
                json!([{"name": "m", "kind": 2, "selectionRange": range(0, 0, 1),
                "children": [{"name": "spin", "kind": 12, "detail": "fn()", "selectionRange": range(1, 2, 3)}]}])
            }
            "textDocument/codeAction" => {
                // It is told the problems at that place.
                assert_eq!(params["context"]["diagnostics"][0]["code"], "7");
                json!([{"title": "Remove it", "kind": "quickfix", "isPreferred": true,
                        "command": {"command": "remove", "arguments": [1]}},
                       {"title": "No", "disabled": {"reason": "x"}}])
            }
            "workspace/executeCommand" => {
                assert_eq!(params["command"], "remove");
                self.send(json!({"jsonrpc": "2.0", "id": 77, "method": "workspace/applyEdit",
                    "params": {"edit": {"changes": {"file:///x.rs": [{"range": range(0, 0, 1), "newText": ""}]}}}}));
                Value::Null
            }
            "test/ask" => {
                for (id, method, params) in [
                    (
                        100,
                        "workspace/configuration",
                        json!({"items": [{"section": "a.b"}, {"section": "no"}]}),
                    ),
                    (101, "who/knows", Value::Null),
                    (102, "workspace/workspaceFolders", Value::Null),
                ] {
                    self.send(
                        json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}),
                    );
                }
                Value::Null
            }
            "test/progress" => {
                for value in [
                    json!({"kind": "begin", "title": "Indexing", "percentage": 0}),
                    json!({"kind": "report", "message": "core", "percentage": 40}),
                ] {
                    self.send(json!({"jsonrpc": "2.0", "method": "$/progress", "params": {"token": 1, "value": value}}));
                }
                Value::Null
            }
            "test/silent" => return true,
            "test/refuse" => {
                self.send(json!({"jsonrpc": "2.0", "id": message["id"], "error": {"code": 1, "message": "no"}}));
                return true;
            }
            "shutdown" => Value::Null,
            "exit" | "test/die" => return false,
            _ => return true,
        };
        self.send(json!({"jsonrpc": "2.0", "id": message["id"], "result": result}));
        true
    }
}

/// `sync` is 1 for a server that wants whole texts and 2 for changes.
fn connect(sync: u64, options: ClientOptions) -> (Client, Shared) {
    let (from_server, to_client) = std::io::pipe().unwrap();
    let (from_client, to_server) = std::io::pipe().unwrap();
    let seen = Shared::default();
    let mut server = Server {
        to: to_client,
        seen: seen.clone(),
    };
    std::thread::spawn(move || {
        let mut from = BufReader::new(from_client);
        while let Ok(Some(message)) = read_message(&mut from) {
            if !server.handle(&message, sync) {
                break;
            }
        }
    });
    let client = Client::connect(from_server, to_server, Path::new("/project"), options).unwrap();
    (client, seen)
}

fn until(client: &mut Client, mut done: impl FnMut(&Event) -> bool) {
    let end = Instant::now() + LONG;
    while !client.poll().iter().any(&mut done) {
        assert!(Instant::now() < end, "it did not come");
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// The server has seen everything sent before this.
fn settle(client: &mut Client) {
    let id = client.request("test/progress", Value::Null).unwrap();
    client.wait(id, LONG).unwrap();
}

#[test]
fn asking_about_a_file() {
    let (mut c, seen) = connect(2, ClientOptions::default());
    let path = Path::new("/project/a b.rs");
    let d = Document::new("fn spin() {}\nspin();\n");
    // All of this may be said before the server has even started.
    c.open(path, "rust", &d);
    let completions = c.complete(path, &d, 2).unwrap();
    assert_eq!(c.status(), "starting");
    let Ok(Answer::Completions(list)) = c.wait(completions, LONG) else {
        panic!()
    };
    assert!(list.incomplete);
    let labels: Vec<_> = list.items.iter().map(|i| i.label.as_str()).collect();
    assert_eq!(labels, ["spawn", "spin"], "in the server's order");
    let replace = list.items[0].replace.clone().unwrap();
    assert_eq!(replace.start.offset(&d)..replace.end.offset(&d), 0..2);
    assert_eq!(list.items[1].plain_text(), "spin(x)");
    assert_eq!(list.items[1].kind, "function");
    assert!(c.is_ready() && c.has_loaded());
    assert!(c.supports("renameProvider") && !c.supports("hoverProvider"));
    assert_eq!(c.completion_triggers(), ['.', ':']);

    let id = c.hover(path, &d, 4).unwrap();
    assert_eq!(c.wait(id, LONG), Ok(Answer::Hover("fn spin()".into())));
    let id = c.definition(path, &d, 14).unwrap();
    let Ok(Answer::Locations(found)) = c.wait(id, LONG) else {
        panic!()
    };
    assert_eq!(found[0].path, path);
    assert_eq!(found[0].range.start.pos("fn spin() {}").col, 3);
    let id = c.symbols(path, &d).unwrap();
    let Ok(Answer::Symbols(symbols)) = c.wait(id, LONG) else {
        panic!()
    };
    let names: Vec<_> = symbols.iter().map(|s| (s.name.as_str(), s.depth)).collect();
    assert_eq!(names, [("m", 0), ("spin", 1)]);

    // A rename is one step in the document.
    let id = c.rename(path, &d, 4, "turn").unwrap();
    let Ok(Answer::WorkspaceEdit(edit)) = c.wait(id, LONG) else {
        panic!()
    };
    let [FileChange::Edit { path: file, edits }] = &edit.changes[..] else {
        panic!("{edit:?}")
    };
    assert_eq!(file, path);
    let mut d = d;
    let edits: Vec<Edit> = edits.iter().map(|e| e.for_document(&d)).collect();
    d.apply(&edits, &[], EditKind::Other).unwrap();
    assert_eq!(d.text(), "fn turn() {}\nturn();\n");
    d.undo();
    assert_eq!(d.text(), "fn spin() {}\nspin();\n");

    // The problems came meanwhile and were kept for `poll`.
    until(&mut c, |e| *e == Event::Diagnostics(path.into()));
    let problem = &c.diagnostics(path)[0];
    assert_eq!(
        (problem.severity, problem.code.as_str()),
        (Severity::Warning, "7")
    );
    assert_eq!(c.all_diagnostics().count(), 1);

    let id = c.code_actions(path, &d, 4..4).unwrap();
    let Ok(Answer::Actions(actions)) = c.wait(id, LONG) else {
        panic!()
    };
    assert_eq!(actions.len(), 1, "those that cannot be used are left out");
    let id = c.run_command(actions[0].command.as_ref().unwrap()).unwrap();
    c.wait(id, LONG).unwrap();
    let mut asked = None;
    until(&mut c, |e| {
        if let Event::ApplyEdit(id, edit) = e {
            assert_eq!(edit.edit_count(), 1);
            asked = Some(*id);
        }
        asked.is_some()
    });
    c.edit_done(asked.unwrap(), true);
    settle(&mut c);
    let answers = seen.lock().unwrap().answers.clone();
    assert_eq!(
        answers,
        [json!({"jsonrpc": "2.0", "id": 77, "result": {"applied": true}})]
    );

    c.close(path);
    assert_eq!(c.hover(path, &d, 0), Err(LspError::NotOpen));
}

/// Whatever is edited, the server ends up with the same text.
#[test]
fn the_server_follows_every_edit() {
    for sync in [1, 2] {
        let (mut c, seen) = connect(sync, ClientOptions::default());
        let path = PathBuf::from("/project/a.rs");
        let mut e = TextEditor::new(Document::new("let 猫 = \"👍\";\n\tfn b() {}\nend"));
        c.open(&path, "rust", e.document());
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut next = |n: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % n as u64) as usize
        };
        for round in 0..600 {
            let carets = (0..1 + next(3))
                .map(|_| {
                    let at = |n| e.document().floor(n);
                    let len = e.document().len() + 1;
                    let (a, b) = (at(next(len)), at(next(len)));
                    if next(4) == 0 && a.abs_diff(b) < 20 {
                        Selection { anchor: a, head: b }
                    } else {
                        Selection::caret(a)
                    }
                })
                .collect();
            e.set_selections(carets);
            e.run(match next(7) {
                0 => TextCommand::Undo,
                1 => TextCommand::Backspace,
                2 => TextCommand::Newline,
                3 => TextCommand::DeleteLines,
                4 => TextCommand::Insert {
                    text: "👍\nx".into(),
                },
                _ => TextCommand::Type { text: "é(".into() },
            });
            if next(3) > 0 {
                c.sync(&path, e.document());
            }
            if round % 100 == 50 {
                // Closing and opening again keeps to the newest text.
                c.close(&path);
                c.open(&path, "rust", e.document());
            }
            if round % 50 == 49 {
                c.sync(&path, e.document());
                settle(&mut c);
                let text = seen.lock().unwrap().texts.values().next().cloned();
                assert_eq!(
                    text,
                    Some(e.document().text()),
                    "round {round}, sync {sync}"
                );
            }
        }
    }
}

#[test]
fn problems_move_with_the_text_until_there_are_new_ones() {
    let (mut c, _) = connect(2, ClientOptions::default());
    let path = Path::new("/project/a.rs");
    let mut d = Document::new("fn spin() {}");
    c.open(path, "rust", &d);
    until(&mut c, |e| matches!(e, Event::Diagnostics(_)));
    let mut edit = |c: &mut Client, edit: Edit| {
        d.apply(&[edit], &[], EditKind::Other).unwrap();
        c.sync(path, &d);
        let r = c.diagnostics(path)[0].range.clone();
        d.slice(r.start.offset(&d)..r.end.offset(&d)).into_owned()
    };
    assert_eq!(edit(&mut c, Edit::insert(0, "// 猫\n")), "spin");
    assert_eq!(edit(&mut c, Edit::insert(7, "pub ")), "spin");
    assert_eq!(edit(&mut c, Edit::insert(16, "n")), "spnin");
    let line = c.diagnostics(path)[0].range.start.line;
    assert_eq!(line, 1);
}

#[test]
fn what_the_server_asks_is_answered() {
    let options = ClientOptions {
        settings: json!({"a": {"b": 3}}),
        ..Default::default()
    };
    let (mut c, seen) = connect(1, options);
    let id = c.request("test/ask", Value::Null).unwrap();
    c.wait(id, LONG).unwrap();
    settle(&mut c);
    let answers = seen.lock().unwrap().answers.clone();
    assert_eq!(answers[0]["result"], json!([3, null]));
    assert_eq!(answers[1]["error"]["code"], -32601);
    assert_eq!(answers[2]["result"][0]["name"], "project");
    assert_eq!(c.status(), "Indexing core 40%");
}

#[test]
fn trouble_is_reported_and_nothing_hangs() {
    let woken = Arc::new(AtomicUsize::new(0));
    let count = woken.clone();
    let options = ClientOptions {
        wake: Some(Arc::new(move || {
            count.fetch_add(1, Ordering::SeqCst);
        })),
        ..Default::default()
    };
    let (mut c, seen) = connect(1, options);
    c.wait_until_loaded(LONG).unwrap();
    // It is woken just after the message can be read.
    let start = std::time::Instant::now();
    while woken.load(Ordering::SeqCst) == 0 {
        assert!(start.elapsed() < LONG, "never woken");
        std::thread::yield_now();
    }
    let id = c.request("test/refuse", Value::Null).unwrap();
    assert_eq!(c.wait(id, LONG), Err(LspError::Refused("no".into())));
    let id = c.request("test/silent", Value::Null).unwrap();
    assert_eq!(
        c.wait(id, Duration::from_millis(20)),
        Err(LspError::TimedOut)
    );
    settle(&mut c);
    let methods = seen.lock().unwrap().methods.clone();
    assert!(methods.contains(&"$/cancelRequest".into()), "{methods:?}");
    // The server ends with a question open.
    let open = c.request("test/silent", Value::Null).unwrap();
    let id = c.request("test/die", Value::Null).unwrap();
    assert!(matches!(c.wait(id, LONG), Err(LspError::Stopped(_))));
    let events = c.poll();
    assert!(
        events
            .iter()
            .any(|e| matches!(e, Event::Answer(id, Err(LspError::Stopped(_))) if *id == open))
    );
    assert!(matches!(events.last(), Some(Event::Stopped(_))));
    assert!(c.request("x", Value::Null).is_err() && c.stopped().is_some());

    let nothing = Client::start(
        &["no-such-server".into()],
        Path::new("/"),
        Default::default(),
    );
    assert!(
        nothing
            .unwrap_err()
            .to_string()
            .starts_with("no-such-server: ")
    );
}

#[test]
fn tools_for_languages() {
    let mut all = LanguageTools::builtin();
    let find = |all: &[LanguageTools], path: &str, language: &str| {
        LanguageTools::find(all, Path::new(path), language).cloned()
    };
    assert_eq!(find(&all, "/x/a.rs", "").unwrap().id(), "rust");
    assert_eq!(find(&all, "/x/script", "Python").unwrap().id(), "python");
    assert_eq!(find(&all, "/x/a.txt", "Plain text"), None);
    // A program's own entries come first.
    let own: LanguageTools = serde_json::from_value(json!({
        "name": "Fake", "extensions": ["fk"], "servers": [["nope"], ["sh", "-c", "x"]],
        "formatter": ["sh", "${file}"], "roots": ["marker"]
    }))
    .unwrap();
    all.insert(0, own);
    let fake = find(&all, "/x/a.FK", "").unwrap();
    assert_eq!(fake.id(), "fake");
    let command = fake.server().unwrap();
    assert!(Path::new(&command[0]).is_absolute() && command[1..] == ["-c", "x"]);
    assert_eq!(
        fake.formatter_for(Path::new("/a b")).unwrap(),
        ["sh", "/a b"]
    );
    let dir = tempfile::tempdir().unwrap();
    let inner = dir.path().join("p/src");
    std::fs::create_dir_all(&inner).unwrap();
    std::fs::write(dir.path().join("p/marker"), "").unwrap();
    let file = inner.join("a.fk");
    assert_eq!(
        fake.root_for(&file, Path::new("/elsewhere")),
        dir.path().join("p")
    );
    assert_eq!(fake.root_for(&file, dir.path()), dir.path());
    let none = LanguageTools {
        name: "None".into(),
        ..Default::default()
    };
    assert!(none.server().unwrap_err().contains("None"));
}
