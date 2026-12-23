//! The code editor's language server: rust-analyzer for the project's Rust
//! files. It gives completion, problems as you type, hover, go to
//! definition, references and rename.
//!
//! The protocol is [`quasar_lsp`]; this decides what the editor does with
//! the answers. [`pump`], which the window calls every frame, handles those
//! to keys and the mouse. The `code.*` actions for agents wait for theirs (a
//! few seconds at most).
//!
//! The server is `QUASAR_LSP` (a command line) if set, else the installed
//! rust-analyzer. Without one the editor still works; the status line says
//! how to install it.
use super::view::{CodeEditor, Diagnostic};
use super::workspace::{
    CodeWorkspace, Completion, HoverInfo, MAX_CODE, Problem, SearchHit, SidePane, workspace,
};
use crate::{ActionInfo, Editor};
use quasar_document::{Document, Pos, ReplaceEdit, Selection, TextCommand, expand_snippet};
use quasar_lsp::{
    Answer, Client, ClientOptions, CompletionItem, Event, FileChange, LanguageTools, Location,
    LspError, Position, RequestId, WorkspaceEdit,
};
use quasar_syntax::Language;
use serde_json::{Value, json};
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Problems from the language server are marked with this.
const SOURCE: &str = "rust-analyzer";
/// More items than anyone looks through.
const MAX_ITEMS: usize = 400;

/// What a request of the window was for.
#[derive(Debug)]
enum Asked {
    Completion { path: PathBuf, start: usize },
    Hover { path: PathBuf, at: Pos },
    Definition,
    References,
}

/// The running language server and what the window has asked it.
#[derive(Debug)]
pub struct LanguageServer {
    pub client: Client,
    asked: BTreeMap<RequestId, Asked>,
}

impl LanguageServer {
    pub fn new(client: Client) -> Self {
        Self {
            client,
            asked: BTreeMap::new(),
        }
    }

    fn start(root: &Path) -> Result<Self, String> {
        let tools = LanguageTools::builtin();
        let rust = LanguageTools::find(&tools, Path::new("x.rs"), "Rust")
            .ok_or("Rust has no language server")?;
        let chosen: Vec<String> = std::env::var("QUASAR_LSP")
            .unwrap_or_default()
            .split_whitespace()
            .map(str::to_owned)
            .collect();
        let command = if chosen.is_empty() {
            rust.server().map_err(|e| {
                format!("{e} for completion, errors as you type and go to definition")
            })?
        } else {
            chosen
        };
        let options = ClientOptions {
            name: "quasar-editor".into(),
            settings: rust.settings.clone(),
            initialization_options: rust.initialization_options.clone(),
            wake: None,
        };
        Client::start(&command, root, options)
            .map(Self::new)
            .map_err(|e| e.to_string())
    }

    /// Tells the server about a file, when it is one of its own.
    pub fn open(&mut self, f: &CodeEditor) {
        if f.language() == Language::RUST && f.document().len() as u64 <= MAX_CODE {
            self.client.open(&f.path, "rust", f.document());
        }
    }

    fn ask(&mut self, id: Result<RequestId, LspError>, asked: Asked) {
        if let Ok(id) = id {
            self.asked.insert(id, asked);
        }
    }

    /// Asks for completions at the primary cursor.
    pub fn complete(&mut self, f: &CodeEditor) {
        // Only the newest is of use.
        let old: Vec<RequestId> = self
            .asked
            .iter()
            .filter(|(_, a)| matches!(a, Asked::Completion { .. }))
            .map(|(id, _)| *id)
            .collect();
        for id in old {
            self.asked.remove(&id);
            self.client.cancel(id);
        }
        let id = self
            .client
            .complete(&f.path, f.document(), f.primary().head);
        let asked = Asked::Completion {
            path: f.path.clone(),
            start: f.typed_word().0,
        };
        self.ask(id, asked);
    }

    /// Asks what is at `at`.
    pub fn hover(&mut self, f: &CodeEditor, at: Pos) {
        let id = self
            .client
            .hover(&f.path, f.document(), f.document().offset(at));
        let path = f.path.clone();
        self.ask(id, Asked::Hover { path, at });
    }

    /// Goes to the definition of what is at the cursor, when it is known.
    pub fn definition(&mut self, f: &CodeEditor) {
        let id = self
            .client
            .definition(&f.path, f.document(), f.primary().head);
        self.ask(id, Asked::Definition);
    }

    /// Lists every use of what is at the cursor, when they are known.
    pub fn references(&mut self, f: &CodeEditor) {
        let id = self
            .client
            .references(&f.path, f.document(), f.primary().head);
        self.ask(id, Asked::References);
    }
}

/// The text of a file: as edited when it is open, else from disk.
fn text_of<'a>(ws: &'a CodeWorkspace, path: &Path) -> Cow<'a, Document> {
    match ws.index_of(path) {
        Some(i) => Cow::Borrowed(ws.files[i].document()),
        None => Cow::Owned(Document::new(
            &std::fs::read_to_string(path).unwrap_or_default(),
        )),
    }
}

fn pos_in(document: &Document, p: Position) -> Pos {
    p.pos(&document.line(p.line))
}

/// Makes the changes the server asks for, in files that then stay open and
/// unsaved. Returns how many edits there were.
fn apply_workspace_edit(ws: &mut CodeWorkspace, edit: &WorkspaceEdit) -> Result<usize, String> {
    let mut n = 0;
    for change in &edit.changes {
        match change {
            FileChange::Edit { path, edits } => {
                let i = ws.open(&path.to_string_lossy())?;
                ws.files[i].writable()?;
                let d = ws.files[i].document();
                let edits: Vec<ReplaceEdit> = edits
                    .iter()
                    .map(|e| ReplaceEdit {
                        start: pos_in(d, e.range.start),
                        end: pos_in(d, e.range.end),
                        text: e.text.clone(),
                    })
                    .collect();
                n += edits.len();
                ws.edit(i, TextCommand::Replace { edits });
            }
            FileChange::Create { path, .. } => {
                ws.open(&path.to_string_lossy())?;
            }
            FileChange::Rename {
                from,
                to,
                overwrite,
            } => ws.rename_file(from, to, *overwrite)?,
            FileChange::Delete { path } => {
                return Err(format!(
                    "the change deletes {}; delete it yourself",
                    ws.relative(path)
                ));
            }
        }
    }
    Ok(n)
}

/// Takes the language server's problems with one file over.
fn show_problems(ws: &mut CodeWorkspace, path: &Path) {
    let Some(lsp) = &ws.lsp else { return };
    let text = text_of(ws, path);
    let problems: Vec<Problem> = lsp
        .client
        .diagnostics(path)
        .iter()
        .map(|d| Problem {
            path: path.to_path_buf(),
            diagnostic: Diagnostic {
                start: pos_in(&text, d.range.start),
                end: pos_in(&text, d.range.end),
                severity: d.severity,
                message: d.message.clone(),
                source: SOURCE.into(),
            },
        })
        .collect();
    drop(text);
    ws.problems
        .retain(|p| !(p.path == path && p.diagnostic.source == SOURCE));
    ws.set_problems(problems, "__none__");
}

fn show_references(ws: &mut CodeWorkspace, locations: &[Location]) {
    ws.search_hits = locations
        .iter()
        .map(|l| {
            let text = text_of(ws, &l.path);
            let at = pos_in(&text, l.range.start);
            SearchHit {
                path: ws.relative(&l.path),
                line: at.line,
                col: at.col,
                text: text.line(at.line).trim().to_owned(),
            }
        })
        .collect();
    ws.search = "references".into();
    ws.side = SidePane::Search;
    ws.touch();
}

fn goto_location(ws: &mut CodeWorkspace, l: &Location) -> Pos {
    let at = pos_in(&text_of(ws, &l.path), l.range.start);
    goto(ws, &l.path, at);
    at
}

/// Handles the answer to something the window asked.
fn answered(ws: &mut CodeWorkspace, asked: Asked, answer: Answer) {
    match (asked, answer) {
        (Asked::Completion { path, start }, Answer::Completions(list)) => {
            if ws.active_file().is_some_and(|f| f.path == path) && !list.items.is_empty() {
                ws.completion = Some(completion(list.items, start));
                // The answer can come after the word was left (a quote or
                // `;` typed since): then it opens nothing.
                if ws.completion_shown() == 0 {
                    ws.completion = None;
                }
            }
        }
        (Asked::Hover { path, at }, Answer::Hover(text)) => {
            if ws.active_file().is_some_and(|f| f.path == path) && !text.is_empty() {
                ws.hover = Some(HoverInfo { at, text });
            }
        }
        (Asked::Definition, Answer::Locations(l)) => {
            if let Some(l) = l.first() {
                goto_location(ws, l);
            }
        }
        (Asked::References, Answer::Locations(l)) => show_references(ws, &l),
        _ => {}
    }
}

fn completion(mut items: Vec<CompletionItem>, start: usize) -> Completion {
    items.truncate(MAX_ITEMS);
    Completion {
        items,
        selected: 0,
        start,
    }
}

/// Types a completion in place of the word at the cursor, with the edits it
/// needs elsewhere, such as an import. Its first blank is selected.
pub fn accept(ws: &mut CodeWorkspace, i: usize, item: &CompletionItem, start: usize) {
    let f = &ws.files[i];
    let d = f.document();
    let head = f.primary().head;
    let start = item
        .replace
        .as_ref()
        .map_or(start, |r| r.start.offset(d))
        .min(head);
    let line = d.line_of(start);
    let (text, blank) = if item.snippet {
        let expansion = expand_snippet(&item.insert, &d.indent_of(line), "    ");
        // Stop 0 is where the cursor goes last.
        let stops = &expansion.stops;
        let first = stops
            .iter()
            .find(|(n, _)| **n > 0)
            .or(stops.first_key_value());
        let blank = first.and_then(|(_, places)| places.first().cloned());
        (expansion.text, blank)
    } else {
        (item.insert.clone(), None)
    };
    let blank = blank.unwrap_or(text.len()..text.len());
    let mut edits = vec![ReplaceEdit {
        start: d.pos(start),
        end: d.pos(head),
        text,
    }];
    // The edits before the word move it.
    let mut at = start;
    for e in &item.more_edits {
        let e = e.for_document(d);
        if e.range.end <= start {
            at = at + e.text.len() - e.range.len();
        }
        edits.push(ReplaceEdit {
            start: d.pos(e.range.start),
            end: d.pos(e.range.end),
            text: e.text,
        });
    }
    ws.edit(i, TextCommand::Replace { edits });
    ws.files[i].select(vec![Selection {
        anchor: at + blank.start,
        head: at + blank.end,
    }]);
    ws.touch();
}

/// Opens `path` at `at`. Files outside the project, such as the standard
/// library, open too, only to be read.
pub fn goto(ws: &mut CodeWorkspace, path: &Path, at: Pos) {
    let i = match ws.index_of(path) {
        Some(i) => i,
        None => match CodeEditor::open(path) {
            Ok(mut f) => {
                f.read_only = ws.resolve(&path.to_string_lossy()).is_err();
                if let Some(lsp) = &mut ws.lsp {
                    lsp.open(&f);
                }
                ws.files.push(f);
                ws.files.len() - 1
            }
            Err(_) => return,
        },
    };
    ws.active = Some(i);
    ws.files[i].go_to(at);
    ws.touch();
}

/// Handles what the server sent. Returns whether anything the panel shows
/// changed.
pub fn pump(ws: &mut CodeWorkspace) -> bool {
    let Some(lsp) = &mut ws.lsp else { return false };
    let events = lsp.client.poll();
    let changed = !events.is_empty();
    for event in events {
        let Some(lsp) = &mut ws.lsp else { break };
        match event {
            Event::Diagnostics(path) => show_problems(ws, &path),
            Event::Answer(id, answer) => {
                if let (Some(asked), Ok(answer)) = (lsp.asked.remove(&id), answer) {
                    answered(ws, asked, answer);
                }
            }
            Event::ApplyEdit(id, edit) => {
                let applied = apply_workspace_edit(ws, &edit).is_ok();
                if let Some(lsp) = &mut ws.lsp {
                    lsp.client.edit_done(id, applied);
                }
            }
            Event::Stopped(_) => {
                ws.lsp = None;
                ws.lsp_status = "the language server stopped".into();
            }
            Event::Ready | Event::Status | Event::Message(..) => {}
        }
    }
    changed
}

/// Starts the language server if there is none yet and a Rust file is
/// open. Failing to find one is remembered (and shown), not retried.
pub fn ensure(ws: &mut CodeWorkspace) {
    let rust = |f: &CodeEditor| f.language() == Language::RUST;
    if ws.lsp.is_some() || !ws.lsp_status.is_empty() || !ws.files.iter().any(rust) {
        return;
    }
    match LanguageServer::start(&ws.root) {
        Ok(mut lsp) => {
            for f in &ws.files {
                lsp.open(f);
            }
            ws.lsp = Some(lsp);
        }
        Err(e) => ws.lsp_status = e,
    }
}

fn at_args() -> Value {
    json!({"type": "object", "properties": {
        "path": {"type": "string", "description": "File (the active one when left out)"},
        "line": {"type": "integer", "minimum": 1},
        "col": {"type": "integer", "minimum": 1},
        "wait": {"type": "boolean", "description": "Wait for the answer (default true for agents)"}
    }})
}

/// The file and position an action means; moves the cursor there.
fn prepare(ws: &mut CodeWorkspace, args: &Value) -> Result<usize, String> {
    let i = match args.get("path").and_then(Value::as_str) {
        Some(p) => ws.open(p)?,
        None => ws.active.ok_or("no file is open")?,
    };
    if let Some(line) = args.get("line").and_then(Value::as_u64) {
        let col = args.get("col").and_then(Value::as_u64).unwrap_or(1).max(1) as usize - 1;
        ws.files[i].go_to(Pos::new(line.max(1) as usize - 1, col));
    }
    Ok(i)
}

const TIMEOUT: Duration = Duration::from_secs(20);

fn explain(e: LspError) -> String {
    match e {
        LspError::Stopped(_) => "the language server stopped".into(),
        LspError::Refused(why) => format!("language server: {why}"),
        LspError::TimedOut => {
            "the language server did not answer in time (it may still be indexing)".into()
        }
        LspError::NotOpen => "not a Rust file".into(),
        e => e.to_string(),
    }
}

/// Asks the server about the file and place an action means, and waits for
/// the answer. Agents wait for the project to be loaded too: before that,
/// answers are empty.
fn ask(
    ws: &mut CodeWorkspace,
    i: usize,
    request: impl FnOnce(&mut Client, &CodeEditor) -> Result<RequestId, LspError>,
) -> Result<Answer, String> {
    ensure(ws);
    let lsp = ws.lsp.as_mut().ok_or_else(|| ws.lsp_status.clone())?;
    lsp.client.wait_until_loaded(TIMEOUT).map_err(|e| match e {
        LspError::TimedOut => "the language server is still starting".into(),
        e => explain(e),
    })?;
    let id = request(&mut lsp.client, &ws.files[i]).map_err(explain)?;
    lsp.client.wait(id, TIMEOUT).map_err(explain)
}

fn unexpected() -> String {
    "the language server answered something else".into()
}

pub(super) fn install(editor: &mut Editor) -> Result<(), String> {
    editor.register_action(
        ActionInfo::new(
            "code.complete",
            "Completions at the cursor (or line/col) from the language server",
            at_args(),
            false,
        ),
        |editor, args| {
            let ws = workspace(editor);
            let i = prepare(ws, args)?;
            if !args["wait"].as_bool().unwrap_or(true) {
                ensure(ws);
                let lsp = ws.lsp.as_mut().ok_or_else(|| ws.lsp_status.clone())?;
                lsp.complete(&ws.files[i]);
                return Ok(Value::Null);
            }
            let answer = ask(ws, i, |c, f| {
                c.complete(&f.path, f.document(), f.primary().head)
            })?;
            let Answer::Completions(found) = answer else {
                return Err(unexpected());
            };
            let (start, typed) = ws.files[i].typed_word();
            let c = completion(found.items, start);
            let list: Vec<Value> = c
                .filtered(&typed)
                .iter()
                .take(50)
                .map(|i| json!({"label": i.label, "detail": i.detail, "kind": i.kind}))
                .collect();
            ws.completion = Some(c);
            ws.touch();
            Ok(Value::Array(list))
        },
    )?;
    editor.register_action(
        ActionInfo::new(
            "code.hover",
            "Type and documentation of the symbol at the cursor (or line/col)",
            at_args(),
            false,
        ),
        |editor, args| {
            let ws = workspace(editor);
            let i = prepare(ws, args)?;
            let answer = ask(ws, i, |c, f| {
                c.hover(&f.path, f.document(), f.primary().head)
            })?;
            let Answer::Hover(text) = answer else {
                return Err(unexpected());
            };
            ws.hover = (!text.is_empty()).then(|| HoverInfo {
                at: ws.files[i].cursor(),
                text: text.clone(),
            });
            ws.touch();
            Ok(Value::String(text))
        },
    )?;
    editor.register_action(
        ActionInfo::new(
            "code.definition",
            "Goes to the definition of the symbol at the cursor (or line/col)",
            at_args(),
            false,
        ),
        |editor, args| {
            let ws = workspace(editor);
            let i = prepare(ws, args)?;
            if !args["wait"].as_bool().unwrap_or(true) {
                ensure(ws);
                let lsp = ws.lsp.as_mut().ok_or_else(|| ws.lsp_status.clone())?;
                lsp.definition(&ws.files[i]);
                return Ok(Value::Null);
            }
            let answer = ask(ws, i, |c, f| {
                c.definition(&f.path, f.document(), f.primary().head)
            })?;
            let Answer::Locations(found) = answer else {
                return Err(unexpected());
            };
            let l = found.first().ok_or("no definition found")?;
            let at = goto_location(ws, l);
            Ok(json!({"path": ws.relative(&l.path), "line": at.line + 1, "col": at.col + 1}))
        },
    )?;
    editor.register_action(
        ActionInfo::new(
            "code.references",
            "Every use of the symbol at the cursor (or line/col)",
            at_args(),
            false,
        ),
        |editor, args| {
            let ws = workspace(editor);
            let i = prepare(ws, args)?;
            let answer = ask(ws, i, |c, f| {
                c.references(&f.path, f.document(), f.primary().head)
            })?;
            let Answer::Locations(found) = answer else {
                return Err(unexpected());
            };
            show_references(ws, &found);
            Ok(super::workspace::hits_json(&ws.search_hits))
        },
    )?;
    editor.register_action(
        ActionInfo::new(
            "code.rename",
            "Renames the symbol at the cursor (or line/col) everywhere it is used; changed files stay open and unsaved",
            json!({"type": "object", "properties": {
                "path": {"type": "string"}, "line": {"type": "integer"}, "col": {"type": "integer"},
                "name": {"type": "string"}
            }, "required": ["name"]}), false),
        |editor, args| {
            let ws = workspace(editor);
            let i = prepare(ws, args)?;
            let name = args["name"].as_str().ok_or("name is required")?;
            let answer = ask(ws, i, |c, f| {
                c.rename(&f.path, f.document(), f.primary().head, name)
            })?;
            let Answer::WorkspaceEdit(edit) = answer else {
                return Err(unexpected());
            };
            if edit.is_empty() {
                return Err("nothing to rename here".into());
            }
            let n = apply_workspace_edit(ws, &edit)?;
            Ok(json!({"edits": n}))
        },
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use quasar_lsp::{frame, read_message};
    use std::io::{BufReader, Write};
    use std::time::Instant;

    /// A tiny in-process language server: answers completion, hover,
    /// definition and rename, and reports one problem when a file opens.
    fn fake_server(root: &Path) -> LanguageServer {
        let (client_read, mut out) = std::io::pipe().unwrap();
        let (server_read, client_write) = std::io::pipe().unwrap();
        std::thread::spawn(move || {
            let mut input = BufReader::new(server_read);
            while let Ok(Some(msg)) = read_message(&mut input) {
                let uri = &msg["params"]["textDocument"]["uri"];
                let range = |line: u32, from: u32, to: u32| {
                    json!({"start": {"line": line, "character": from},
                           "end": {"line": line, "character": to}})
                };
                let result = match msg["method"].as_str().unwrap_or("") {
                    "initialize" => json!({"capabilities": {}}),
                    "textDocument/didOpen" => {
                        let problem = json!({"jsonrpc": "2.0",
                            "method": "textDocument/publishDiagnostics",
                            "params": {"uri": uri, "diagnostics": [
                                {"range": range(0, 4, 8), "severity": 1, "message": "bad"}]}});
                        let _ = out.write_all(&frame(&problem));
                        continue;
                    }
                    "textDocument/completion" => json!({"items": [
                        {"label": "spin", "kind": 3, "detail": "fn spin()",
                         "insertText": "spin(${1:speed})$0", "insertTextFormat": 2,
                         "additionalTextEdits": [
                            {"range": range(0, 0, 0), "newText": "use x::spin;\n"}]},
                        {"label": "spawn", "kind": 3}
                    ]}),
                    "textDocument/hover" => {
                        json!({"contents": {"kind": "markdown", "value": "fn spin()"}})
                    }
                    "textDocument/definition" => json!([{"uri": uri, "range": range(1, 3, 7)}]),
                    "textDocument/rename" => json!({"documentChanges": [
                        {"textDocument": {"uri": uri, "version": null}, "edits": [
                            {"range": range(0, 3, 7), "newText": "turn"}]},
                        {"kind": "rename", "oldUri": uri,
                         "newUri": uri.as_str().unwrap().replace("lib.rs", "turn.rs")}
                    ]}),
                    "exit" => return,
                    _ if msg["id"].is_null() => continue,
                    _ => Value::Null,
                };
                let answer = json!({"jsonrpc": "2.0", "id": msg["id"], "result": result});
                let _ = out.write_all(&frame(&answer));
            }
        });
        let client =
            Client::connect(client_read, client_write, root, ClientOptions::default()).unwrap();
        LanguageServer::new(client)
    }

    #[track_caller]
    fn until(ws: &mut CodeWorkspace, done: impl Fn(&CodeWorkspace) -> bool) {
        let deadline = Instant::now() + TIMEOUT;
        while !done(ws) {
            assert!(Instant::now() < deadline);
            pump(ws);
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    #[test]
    fn talks_to_a_language_server() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("lib.rs");
        std::fs::write(&file, "fn spin() {}\nfn main() { sp }\n").unwrap();
        let mut ws = CodeWorkspace::new(dir.path());
        ws.lsp = Some(fake_server(dir.path()));
        let i = ws.open("lib.rs").unwrap();
        until(&mut ws, |ws| !ws.problems.is_empty());
        assert_eq!(ws.files[i].diagnostics.len(), 1);
        assert_eq!(ws.files[i].diagnostics[0].start, Pos::new(0, 4));
        // What the window asks comes with `pump`.
        ws.files[i].go_to(Pos::new(1, 14));
        ws.lsp.as_mut().unwrap().complete(&ws.files[i]);
        until(&mut ws, |ws| ws.completion_shown() == 2);
        let c = ws.completion.take().unwrap();
        let items = c.filtered("sp");
        let item = (*items.iter().find(|i| i.label == "spin").unwrap()).clone();
        accept(&mut ws, i, &item, c.start);
        assert_eq!(
            ws.files[i].text(),
            "use x::spin;\nfn spin() {}\nfn main() { spin(speed) }\n"
        );
        assert_eq!(ws.files[i].selected_text(), "speed");
        ws.files[i].run(TextCommand::Undo);
        assert_eq!(ws.files[i].text(), "fn spin() {}\nfn main() { sp }\n");
        ws.lsp.as_mut().unwrap().hover(&ws.files[i], Pos::new(0, 4));
        until(&mut ws, |ws| ws.hover.is_some());
        assert_eq!(ws.hover.as_ref().unwrap().text, "fn spin()");
        ws.lsp.as_mut().unwrap().definition(&ws.files[i]);
        until(&mut ws, |ws| ws.files[i].cursor() == Pos::new(1, 3));
        // An agent waits for its answer. This rename moves the file too.
        let answer = ask(&mut ws, i, |c, f| {
            c.rename(&f.path, f.document(), 3, "turn")
        });
        let Ok(Answer::WorkspaceEdit(edit)) = answer else {
            panic!("{answer:?}")
        };
        assert_eq!(apply_workspace_edit(&mut ws, &edit), Ok(1));
        assert!(!file.exists());
        assert_eq!(ws.files[i].path, dir.path().join("turn.rs"));
        assert!(ws.files[i].is_dirty());
        assert!(ws.files[i].text().starts_with("fn turn()"));
        assert!(ws.lsp.as_ref().unwrap().client.is_open(&ws.files[i].path));
    }
}
