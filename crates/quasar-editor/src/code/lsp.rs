//! A Language Server Protocol client for the code editor (rust-analyzer
//! for Rust files): completion, diagnostics, hover, go to definition,
//! find references and rename.
//!
//! The server runs as a child process speaking JSON-RPC on its standard
//! input and output; a reader thread hands its messages to
//! [`pump`], which the window calls every frame. Requests from the window
//! are answered asynchronously; the `code.*` actions for agents wait for
//! their answer (a few seconds at most).
//!
//! The server is `QUASAR_LSP` (a command line) if set, else
//! `rust-analyzer` from `PATH` or rustup. Without one the editor still
//! works; the status line says how to install it.
use super::buffer::Pos;
use super::view::{CodeCommand, CodeEditor, Diagnostic, ReplaceEdit, Severity};
use super::workspace::{
    CodeWorkspace, Completion, CompletionItem, HoverInfo, Problem, SearchHit, SidePane, workspace,
};
use crate::{ActionInfo, Editor};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// What a request was for, to route its answer.
#[derive(Clone, Debug)]
enum Pending {
    Initialize,
    Completion {
        path: PathBuf,
        start: usize,
    },
    Hover {
        path: PathBuf,
        at: Pos,
    },
    Definition,
    References,
    Rename,
    /// Answered by [`LspClient::request_blocking`].
    Blocking,
}

/// Columns the server counts in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Encoding {
    Utf32,
    Utf16,
    Utf8,
}

/// A running language server.
pub struct LspClient {
    child: Option<std::process::Child>,
    writer: Box<dyn Write + Send>,
    rx: mpsc::Receiver<Value>,
    next_id: i64,
    pending: BTreeMap<i64, Pending>,
    /// Messages waiting for `initialized`.
    queue: Vec<Value>,
    ready: bool,
    encoding: Encoding,
    /// Text to send for each changed file, and when it last changed.
    changes: BTreeMap<PathBuf, (i64, String)>,
    changed_at: Option<Instant>,
    /// Files open on the server, with their versions.
    open: BTreeMap<PathBuf, i64>,
    /// Progress shown in the status line.
    pub progress: String,
    /// Answers to blocking requests, by id.
    answers: BTreeMap<i64, Value>,
    /// Whether the server reports when it has finished loading the
    /// project (rust-analyzer's `experimental/serverStatus`).
    reports_status: bool,
    /// The last such report: true once loading and indexing are done.
    quiescent: Option<bool>,
}

impl std::fmt::Debug for LspClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LspClient")
            .field("ready", &self.ready)
            .field("open", &self.open.len())
            .finish_non_exhaustive()
    }
}

impl Drop for LspClient {
    fn drop(&mut self) {
        let _ = self.send(json!({"jsonrpc": "2.0", "id": -1, "method": "shutdown"}));
        let _ = self.send(json!({"jsonrpc": "2.0", "method": "exit"}));
        if let Some(mut child) = self.child.take() {
            // Give it a moment to exit, then make sure.
            for _ in 0..20 {
                if child.try_wait().ok().flatten().is_some() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// Reads framed JSON-RPC messages from `reader` and sends them on `tx`.
fn read_loop(reader: impl Read, tx: mpsc::Sender<Value>) {
    let mut reader = BufReader::new(reader);
    loop {
        let mut len = None;
        loop {
            let mut line = String::new();
            match reader.read_line(&mut line) {
                Ok(0) | Err(_) => return,
                Ok(_) => {}
            }
            let line = line.trim_end();
            if line.is_empty() {
                break;
            }
            if let Some(v) = line.strip_prefix("Content-Length:") {
                len = v.trim().parse::<usize>().ok();
            }
        }
        let Some(len) = len else { continue };
        let mut body = vec![0; len];
        if reader.read_exact(&mut body).is_err() {
            return;
        }
        if let Ok(v) = serde_json::from_slice(&body)
            && tx.send(v).is_err()
        {
            return;
        }
    }
}

/// Writes one framed message.
pub fn write_message(w: &mut dyn Write, v: &Value) -> std::io::Result<()> {
    let body = serde_json::to_vec(v)?;
    write!(w, "Content-Length: {}\r\n\r\n", body.len())?;
    w.write_all(&body)?;
    w.flush()
}

/// `file://` URI of an absolute path.
pub fn uri(path: &Path) -> String {
    let s = path.to_string_lossy().replace('\\', "/");
    let mut out = String::from("file://");
    if !s.starts_with('/') {
        out.push('/');
    }
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"/-_.~:".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The path of a `file://` URI.
pub fn path_of(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let bytes = rest.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(b) = u8::from_str_radix(std::str::from_utf8(&bytes[i + 1..i + 3]).ok()?, 16)
        {
            out.push(b);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    let s = String::from_utf8(out).ok()?;
    // `file:///C:/x` on Windows.
    let s = if s.len() > 3 && s.as_bytes()[2] == b':' && s.starts_with('/') {
        s[1..].to_owned()
    } else {
        s
    };
    Some(PathBuf::from(s))
}

/// Finds the language server command for Rust.
pub fn find_server() -> Result<Vec<String>, String> {
    if let Ok(cmd) = std::env::var("QUASAR_LSP") {
        let parts: Vec<String> = cmd.split_whitespace().map(str::to_owned).collect();
        if !parts.is_empty() {
            return Ok(parts);
        }
    }
    let works = |cmd: &str| {
        std::process::Command::new(cmd)
            .arg("--version")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    };
    if works("rust-analyzer") {
        return Ok(vec!["rust-analyzer".into()]);
    }
    if let Ok(out) = std::process::Command::new("rustup")
        .args(["which", "rust-analyzer"])
        .output()
        && out.status.success()
    {
        let path = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        if works(&path) {
            return Ok(vec![path]);
        }
    }
    Err("no rust-analyzer: install it with `rustup component add rust-analyzer` for completion, errors as you type and go to definition".into())
}

impl LspClient {
    /// Starts `command` in `root` and sends `initialize`.
    pub fn spawn(command: &[String], root: &Path) -> Result<Self, String> {
        let (program, args) = command
            .split_first()
            .ok_or("empty language server command")?;
        let mut child = std::process::Command::new(program)
            .args(args)
            .current_dir(root)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map_err(|e| format!("{program}: {e}"))?;
        let stdin = child.stdin.take().expect("piped");
        let stdout = child.stdout.take().expect("piped");
        let mut client = Self::connect(Box::new(stdin), stdout, root);
        client.child = Some(child);
        Ok(client)
    }

    /// A client over any transport (tests use an in-process server).
    pub fn connect(
        writer: Box<dyn Write + Send>,
        reader: impl Read + Send + 'static,
        root: &Path,
    ) -> Self {
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("lsp-reader".into())
            .spawn(move || read_loop(reader, tx))
            .expect("spawn a thread");
        let mut c = Self {
            child: None,
            writer,
            rx,
            next_id: 1,
            pending: BTreeMap::new(),
            queue: Vec::new(),
            ready: false,
            encoding: Encoding::Utf16,
            changes: BTreeMap::new(),
            changed_at: None,
            open: BTreeMap::new(),
            progress: "starting".into(),
            answers: BTreeMap::new(),
            reports_status: false,
            quiescent: None,
        };
        let params = json!({
            "processId": std::process::id(),
            "rootUri": uri(root),
            "workspaceFolders": [{"uri": uri(root), "name": root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()}],
            "capabilities": {
                "general": {"positionEncodings": ["utf-32", "utf-16"]},
                "window": {"workDoneProgress": true},
                "textDocument": {
                    "synchronization": {"didSave": true, "dynamicRegistration": false},
                    "completion": {"completionItem": {"snippetSupport": false, "documentationFormat": ["plaintext"]}},
                    "hover": {"contentFormat": ["plaintext", "markdown"]},
                    "publishDiagnostics": {"relatedInformation": false},
                    "definition": {"linkSupport": true},
                    "references": {},
                    "rename": {"prepareSupport": false},
                },
                "workspace": {"workspaceEdit": {"documentChanges": true}, "configuration": true},
                "experimental": {"serverStatusNotification": true},
            },
            "initializationOptions": {},
        });
        let id = c.alloc(Pending::Initialize);
        let _ =
            c.send(json!({"jsonrpc": "2.0", "id": id, "method": "initialize", "params": params}));
        c
    }

    fn alloc(&mut self, p: Pending) -> i64 {
        let id = self.next_id;
        self.next_id += 1;
        self.pending.insert(id, p);
        id
    }

    fn send(&mut self, v: Value) -> std::io::Result<()> {
        write_message(&mut *self.writer, &v)
    }

    /// Sends now, or after `initialized` for document messages.
    fn send_or_queue(&mut self, v: Value) {
        if self.ready {
            let _ = self.send(v);
        } else {
            self.queue.push(v);
        }
    }

    fn notify(&mut self, method: &str, params: Value) {
        self.send_or_queue(json!({"jsonrpc": "2.0", "method": method, "params": params}));
    }

    fn request(&mut self, method: &str, params: Value, p: Pending) -> i64 {
        let id = self.alloc(p);
        self.send_or_queue(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        id
    }

    pub fn is_ready(&self) -> bool {
        self.ready
    }

    fn language_id(file: &CodeEditor) -> &'static str {
        match file.language() {
            super::Language::Rust => "rust",
            super::Language::Toml => "toml",
            _ => "plaintext",
        }
    }

    pub fn did_open(&mut self, file: &CodeEditor) {
        if file.language() != super::Language::Rust {
            return;
        }
        let version = file.buffer.version() as i64;
        self.open.insert(file.path.clone(), version);
        self.notify(
            "textDocument/didOpen",
            json!({"textDocument": {"uri": uri(&file.path), "languageId": Self::language_id(file), "version": version, "text": file.buffer.text()}}),
        );
    }

    /// Records a change; it is sent shortly (see [`LspClient::flush`]).
    pub fn did_change(&mut self, file: &CodeEditor) {
        if !self.open.contains_key(&file.path) {
            return;
        }
        self.changes.insert(
            file.path.clone(),
            (file.buffer.version() as i64, file.buffer.text()),
        );
        self.changed_at = Some(Instant::now());
    }

    /// Sends recorded changes (all of them when `now`, else once typing
    /// paused for 100 ms).
    pub fn flush(&mut self, now: bool) {
        if self.changes.is_empty() || !self.ready {
            return;
        }
        if !now
            && self
                .changed_at
                .is_some_and(|t| t.elapsed() < Duration::from_millis(100))
        {
            return;
        }
        for (path, (version, text)) in std::mem::take(&mut self.changes) {
            // Versions must increase; buffer versions do.
            let v = self.open.entry(path.clone()).or_insert(version);
            *v = (*v + 1).max(version);
            let version = *v;
            self.notify(
                "textDocument/didChange",
                json!({"textDocument": {"uri": uri(&path), "version": version}, "contentChanges": [{"text": text}]}),
            );
        }
    }

    pub fn did_save(&mut self, file: &CodeEditor) {
        if self.open.contains_key(&file.path) {
            self.flush(true);
            self.notify(
                "textDocument/didSave",
                json!({"textDocument": {"uri": uri(&file.path)}}),
            );
        }
    }

    pub fn did_close(&mut self, path: &Path) {
        if self.open.remove(path).is_some() {
            self.changes.remove(path);
            self.notify(
                "textDocument/didClose",
                json!({"textDocument": {"uri": uri(path)}}),
            );
        }
    }

    fn position(&self, file: &CodeEditor, p: Pos) -> Value {
        let line = file.buffer.line(p.line);
        let character = match self.encoding {
            Encoding::Utf32 => p.col,
            Encoding::Utf16 => line.chars().take(p.col).map(char::len_utf16).sum(),
            Encoding::Utf8 => line.chars().take(p.col).map(char::len_utf8).sum(),
        };
        json!({"line": p.line, "character": character})
    }

    /// A server position as a (line, char column) in `lines`.
    fn pos_from(&self, v: &Value, line_text: impl Fn(usize) -> Option<String>) -> Pos {
        let line = v["line"].as_u64().unwrap_or(0) as usize;
        let ch = v["character"].as_u64().unwrap_or(0) as usize;
        let col = match self.encoding {
            Encoding::Utf32 => ch,
            enc => match line_text(line) {
                Some(text) => {
                    let mut units = 0;
                    let mut col = 0;
                    for c in text.chars() {
                        if units >= ch {
                            break;
                        }
                        units += if enc == Encoding::Utf16 {
                            c.len_utf16()
                        } else {
                            c.len_utf8()
                        };
                        col += 1;
                    }
                    col
                }
                None => ch,
            },
        };
        Pos::new(line, col)
    }

    fn doc_pos(&self, file: &CodeEditor, p: Pos) -> Value {
        json!({"textDocument": {"uri": uri(&file.path)}, "position": self.position(file, p)})
    }

    /// Asks for completions at the primary cursor.
    pub fn complete(&mut self, file: &CodeEditor) -> Option<i64> {
        if !self.open.contains_key(&file.path) {
            return None;
        }
        self.flush(true);
        let head = file.primary().head;
        let start = file.word_at(head).start;
        let params = self.doc_pos(file, file.cursor());
        Some(self.request(
            "textDocument/completion",
            params,
            Pending::Completion {
                path: file.path.clone(),
                start,
            },
        ))
    }

    pub fn hover(&mut self, file: &CodeEditor, at: Pos) -> Option<i64> {
        if !self.open.contains_key(&file.path) {
            return None;
        }
        self.flush(true);
        let params = self.doc_pos(file, at);
        Some(self.request(
            "textDocument/hover",
            params,
            Pending::Hover {
                path: file.path.clone(),
                at,
            },
        ))
    }

    pub fn definition(&mut self, file: &CodeEditor) -> Option<i64> {
        if !self.open.contains_key(&file.path) {
            return None;
        }
        self.flush(true);
        let params = self.doc_pos(file, file.cursor());
        Some(self.request("textDocument/definition", params, Pending::Definition))
    }

    pub fn references(&mut self, file: &CodeEditor) -> Option<i64> {
        if !self.open.contains_key(&file.path) {
            return None;
        }
        self.flush(true);
        let mut params = self.doc_pos(file, file.cursor());
        params["context"] = json!({"includeDeclaration": true});
        Some(self.request("textDocument/references", params, Pending::References))
    }

    pub fn rename(&mut self, file: &CodeEditor, new_name: &str) -> Option<i64> {
        if !self.open.contains_key(&file.path) {
            return None;
        }
        self.flush(true);
        let mut params = self.doc_pos(file, file.cursor());
        params["newName"] = json!(new_name);
        Some(self.request("textDocument/rename", params, Pending::Rename))
    }

    /// Turns the pending entry for `id` into a blocking one.
    fn make_blocking(&mut self, id: i64) {
        self.pending.insert(id, Pending::Blocking);
    }
}

/// Converts hover contents to plain text.
fn hover_text(v: &Value) -> String {
    let piece = |p: &Value| -> String {
        match p {
            Value::String(s) => s.clone(),
            Value::Object(o) => o
                .get("value")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned(),
            _ => String::new(),
        }
    };
    let text = match &v["contents"] {
        Value::Array(a) => a.iter().map(piece).collect::<Vec<_>>().join("\n\n"),
        other => piece(other),
    };
    // Plain text: drop Markdown code fences (keep their contents), rules
    // become blank lines, and links keep only their text.
    let mut out: Vec<String> = Vec::new();
    for l in text.lines().filter(|l| !l.trim_start().starts_with("```")) {
        let l = if l.trim() == "---" {
            String::new()
        } else {
            unlink(l)
        };
        // At most one blank line in a row.
        if l.trim().is_empty() && out.last().is_some_and(|p| p.trim().is_empty()) {
            continue;
        }
        out.push(l);
    }
    out.join("\n").trim().to_owned()
}

/// `[text](url)` becomes `text`; other brackets stay.
fn unlink(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(open) = rest.find('[') {
        let Some(close) = rest[open..].find("](").map(|c| open + c) else {
            break;
        };
        let Some(end) = rest[close..].find(')').map(|e| close + e) else {
            break;
        };
        out.push_str(&rest[..open]);
        out.push_str(&rest[open + 1..close]);
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    out
}

/// Removes snippet syntax (`$0`, `${1:x}` becomes `x`).
pub fn strip_snippet(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some(n) = chars.next() {
                out.push(n);
            }
        } else if c == '$' {
            if chars.peek() == Some(&'{') {
                chars.next();
                while chars.peek().is_some_and(char::is_ascii_digit) {
                    chars.next();
                }
                if chars.peek() == Some(&':') {
                    chars.next();
                }
                let mut depth = 1;
                for n in chars.by_ref() {
                    match n {
                        '{' => depth += 1,
                        '}' => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        _ => {}
                    }
                    if depth > 0 {
                        out.push(n);
                    }
                }
            } else {
                while chars.peek().is_some_and(char::is_ascii_digit) {
                    chars.next();
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn completion_items(v: &Value) -> Vec<CompletionItem> {
    let list = match v {
        Value::Array(a) => a.clone(),
        Value::Object(o) => o
            .get("items")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default(),
        _ => Vec::new(),
    };
    const KINDS: [&str; 26] = [
        "",
        "text",
        "method",
        "function",
        "constructor",
        "field",
        "variable",
        "class",
        "interface",
        "module",
        "property",
        "unit",
        "value",
        "enum",
        "keyword",
        "snippet",
        "color",
        "file",
        "reference",
        "folder",
        "enum member",
        "constant",
        "struct",
        "event",
        "operator",
        "type parameter",
    ];
    let mut items: Vec<(String, CompletionItem)> = list
        .iter()
        .map(|i| {
            let label = i["label"].as_str().unwrap_or("").to_owned();
            let insert = i["textEdit"]["newText"]
                .as_str()
                .or_else(|| i["insertText"].as_str())
                .map(strip_snippet)
                .unwrap_or_default();
            let sort = i["sortText"].as_str().unwrap_or(&label).to_owned();
            (
                sort,
                CompletionItem {
                    detail: i["detail"].as_str().unwrap_or("").to_owned(),
                    kind: KINDS
                        .get(i["kind"].as_u64().unwrap_or(0) as usize)
                        .copied()
                        .unwrap_or("")
                        .to_owned(),
                    insert,
                    label,
                },
            )
        })
        .collect();
    items.sort_by(|a, b| a.0.cmp(&b.0));
    items.into_iter().map(|(_, i)| i).take(400).collect()
}

/// Locations from a definition or references answer.
fn locations(v: &Value) -> Vec<(PathBuf, Value)> {
    let one = |l: &Value| -> Option<(PathBuf, Value)> {
        let uri = l["uri"].as_str().or_else(|| l["targetUri"].as_str())?;
        let range = if l.get("targetSelectionRange").is_some() {
            l["targetSelectionRange"].clone()
        } else {
            l["range"].clone()
        };
        Some((path_of(uri)?, range))
    };
    match v {
        Value::Array(a) => a.iter().filter_map(one).collect(),
        Value::Object(_) => one(v).into_iter().collect(),
        _ => Vec::new(),
    }
}

/// The text of `line` in `path`: the open buffer, else the file.
fn line_of(ws: &CodeWorkspace, path: &Path, line: usize) -> Option<String> {
    match ws.index_of(path) {
        Some(i) => Some(ws.files[i].buffer.line(line).to_owned()),
        None => std::fs::read_to_string(path)
            .ok()?
            .lines()
            .nth(line)
            .map(str::to_owned),
    }
}

/// Applies a rename's workspace edit to open (or newly opened) files.
fn apply_workspace_edit(ws: &mut CodeWorkspace, edit: &Value) -> Result<usize, String> {
    let mut per_file: BTreeMap<PathBuf, Vec<Value>> = BTreeMap::new();
    if let Some(changes) = edit["changes"].as_object() {
        for (u, edits) in changes {
            if let (Some(p), Some(e)) = (path_of(u), edits.as_array()) {
                per_file.entry(p).or_default().extend(e.iter().cloned());
            }
        }
    }
    if let Some(doc_changes) = edit["documentChanges"].as_array() {
        for d in doc_changes {
            if let (Some(u), Some(e)) = (d["textDocument"]["uri"].as_str(), d["edits"].as_array())
                && let Some(p) = path_of(u)
            {
                per_file.entry(p).or_default().extend(e.iter().cloned());
            }
        }
    }
    let mut n = 0;
    for (path, edits) in per_file {
        let rel = ws.relative(&path);
        let i = ws.open(&rel)?;
        let lsp = ws.lsp.as_ref().ok_or("no language server")?;
        let replaces: Vec<ReplaceEdit> = edits
            .iter()
            .map(|e| ReplaceEdit {
                start: lsp.pos_from(&e["range"]["start"], |l| {
                    Some(ws.files[i].buffer.line(l).to_owned())
                }),
                end: lsp.pos_from(&e["range"]["end"], |l| {
                    Some(ws.files[i].buffer.line(l).to_owned())
                }),
                text: e["newText"].as_str().unwrap_or("").to_owned(),
            })
            .collect();
        n += replaces.len();
        ws.edit(i, CodeCommand::Replace { edits: replaces });
    }
    Ok(n)
}

/// Handles one message from the server.
fn handle(ws: &mut CodeWorkspace, msg: Value) {
    let Some(lsp) = ws.lsp.as_mut() else { return };
    // A request from the server: answer it.
    if msg.get("method").is_some() && msg.get("id").is_some() {
        let id = msg["id"].clone();
        let result = match msg["method"].as_str().unwrap_or("") {
            "workspace/configuration" => {
                let n = msg["params"]["items"].as_array().map_or(0, Vec::len);
                Value::Array(vec![Value::Null; n])
            }
            _ => Value::Null,
        };
        let _ = lsp.send(json!({"jsonrpc": "2.0", "id": id, "result": result}));
        return;
    }
    if let Some(method) = msg["method"].as_str() {
        match method {
            "textDocument/publishDiagnostics" => {
                let Some(path) = msg["params"]["uri"].as_str().and_then(path_of) else {
                    return;
                };
                let lsp = ws.lsp.as_ref().expect("checked");
                let problems: Vec<Problem> = msg["params"]["diagnostics"]
                    .as_array()
                    .map(|a| {
                        a.iter()
                            .map(|d| Problem {
                                path: path.clone(),
                                diagnostic: Diagnostic {
                                    start: lsp
                                        .pos_from(&d["range"]["start"], |l| line_of(ws, &path, l)),
                                    end: lsp
                                        .pos_from(&d["range"]["end"], |l| line_of(ws, &path, l)),
                                    severity: match d["severity"].as_u64().unwrap_or(1) {
                                        1 => Severity::Error,
                                        2 => Severity::Warning,
                                        3 => Severity::Info,
                                        _ => Severity::Hint,
                                    },
                                    message: d["message"].as_str().unwrap_or("").to_owned(),
                                    source: "rust-analyzer".into(),
                                },
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                // Replace this file's language-server problems only.
                ws.problems
                    .retain(|p| !(p.path == path && p.diagnostic.source == "rust-analyzer"));
                ws.set_problems(problems, "__none__");
            }
            "experimental/serverStatus" => {
                let p = &msg["params"];
                lsp.quiescent = p["quiescent"].as_bool();
                if p["health"] == "error"
                    && let Some(m) = p["message"].as_str()
                {
                    lsp.progress = m.lines().next().unwrap_or("").to_owned();
                }
            }
            "$/progress" => {
                let v = &msg["params"]["value"];
                lsp.progress = match v["kind"].as_str() {
                    Some("end") => String::new(),
                    _ => {
                        let title = v["title"].as_str().unwrap_or("");
                        let message = v["message"].as_str().unwrap_or("");
                        match v["percentage"].as_u64() {
                            Some(p) => format!("{title} {message} {p}%"),
                            None => format!("{title} {message}"),
                        }
                        .trim()
                        .to_owned()
                    }
                };
            }
            _ => {}
        }
        return;
    }
    // A response.
    let Some(id) = msg["id"].as_i64() else { return };
    let Some(pending) = lsp.pending.remove(&id) else {
        return;
    };
    let result = msg.get("result").cloned().unwrap_or(Value::Null);
    match pending {
        Pending::Initialize => {
            lsp.encoding = match result["capabilities"]["positionEncoding"].as_str() {
                Some("utf-32") => Encoding::Utf32,
                Some("utf-8") => Encoding::Utf8,
                _ => Encoding::Utf16,
            };
            let _ = lsp.send(json!({"jsonrpc": "2.0", "method": "initialized", "params": {}}));
            lsp.reports_status = result["serverInfo"]["name"] == "rust-analyzer";
            lsp.ready = true;
            lsp.progress.clear();
            for m in std::mem::take(&mut lsp.queue) {
                let _ = lsp.send(m);
            }
        }
        Pending::Blocking => {
            lsp.answers.insert(id, msg);
        }
        Pending::Completion { path, start } => {
            let items = completion_items(&result);
            if let Some(i) = ws.index_of(&path)
                && ws.active == Some(i)
                && !items.is_empty()
            {
                ws.completion = Some(Completion {
                    items,
                    selected: 0,
                    start,
                });
                // The answer can come after the word was left (a quote or
                // `;` typed since): then it opens nothing.
                if ws.completion_shown() == 0 {
                    ws.completion = None;
                }
            }
        }
        Pending::Hover { path, at } => {
            let text = hover_text(&result);
            if ws.active_file().is_some_and(|f| f.path == path) && !text.is_empty() {
                ws.hover = Some(HoverInfo { at, text });
            }
        }
        Pending::Definition => {
            if let Some((path, range)) = locations(&result).into_iter().next() {
                let lsp = ws.lsp.as_ref().expect("checked");
                let at = lsp.pos_from(&range["start"], |l| line_of(ws, &path, l));
                goto(ws, &path, at);
            }
        }
        Pending::References => {
            let hits: Vec<SearchHit> = locations(&result)
                .into_iter()
                .map(|(path, range)| {
                    let lsp = ws.lsp.as_ref().expect("checked");
                    let at = lsp.pos_from(&range["start"], |l| line_of(ws, &path, l));
                    SearchHit {
                        path: ws.relative(&path),
                        line: at.line,
                        col: at.col,
                        text: line_of(ws, &path, at.line)
                            .unwrap_or_default()
                            .trim()
                            .to_owned(),
                    }
                })
                .collect();
            ws.search = "references".into();
            ws.search_hits = hits;
            ws.side = SidePane::Search;
        }
        Pending::Rename => {
            let _ = apply_workspace_edit(ws, &result);
        }
    }
}

/// Opens `path` at `at` (inside the project; files elsewhere, such as the
/// standard library, open too).
pub fn goto(ws: &mut CodeWorkspace, path: &Path, at: Pos) {
    let i = match ws.index_of(path) {
        Some(i) => {
            ws.active = Some(i);
            i
        }
        None => match CodeEditor::open(path) {
            Ok(mut f) => {
                if let Some(lsp) = &mut ws.lsp {
                    lsp.did_open(&f);
                    f.lsp_version = f.buffer.version();
                }
                ws.files.push(f);
                ws.active = Some(ws.files.len() - 1);
                ws.files.len() - 1
            }
            Err(_) => return,
        },
    };
    ws.files[i].run(CodeCommand::Click {
        line: at.line,
        col: at.col,
        clicks: 1,
        extend: false,
        add: false,
    });
    ws.files[i].center();
    ws.touch();
}

/// Handles waiting server messages and sends typed changes. Returns
/// whether anything the panel shows changed.
pub fn pump(ws: &mut CodeWorkspace) -> bool {
    let mut changed = false;
    loop {
        let Some(lsp) = ws.lsp.as_mut() else {
            return changed;
        };
        let msg = match lsp.rx.try_recv() {
            Ok(m) => m,
            Err(mpsc::TryRecvError::Empty) => break,
            Err(mpsc::TryRecvError::Disconnected) => {
                ws.lsp = None;
                ws.lsp_status = "the language server stopped".into();
                return true;
            }
        };
        handle(ws, msg);
        changed = true;
    }
    if let Some(lsp) = ws.lsp.as_mut() {
        lsp.flush(false);
    }
    changed
}

/// Waits for the answer to request `id`, handling other messages.
pub fn wait(ws: &mut CodeWorkspace, id: i64, timeout: Duration) -> Result<Value, String> {
    if let Some(lsp) = ws.lsp.as_mut() {
        lsp.make_blocking(id);
    }
    let deadline = Instant::now() + timeout;
    loop {
        let lsp = ws.lsp.as_mut().ok_or("the language server stopped")?;
        if let Some(answer) = lsp.answers.remove(&id) {
            if let Some(err) = answer.get("error") {
                return Err(format!(
                    "language server: {}",
                    err["message"].as_str().unwrap_or("error")
                ));
            }
            return Ok(answer.get("result").cloned().unwrap_or(Value::Null));
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            lsp.pending.remove(&id);
            return Err(
                "the language server did not answer in time (it may still be indexing)".into(),
            );
        }
        match lsp.rx.recv_timeout(left.min(Duration::from_millis(50))) {
            Ok(msg) => handle(ws, msg),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                ws.lsp = None;
                return Err("the language server stopped".into());
            }
        }
    }
}

/// Starts the language server if there is none yet and a Rust file is
/// open. Failing to find one is remembered (and shown), not retried.
pub fn ensure(ws: &mut CodeWorkspace) {
    if ws.lsp.is_some() || !ws.lsp_status.is_empty() {
        return;
    }
    if !ws
        .files
        .iter()
        .any(|f| f.language() == super::Language::Rust)
    {
        return;
    }
    match find_server().and_then(|cmd| LspClient::spawn(&cmd, &ws.root)) {
        Ok(mut client) => {
            for f in &mut ws.files {
                client.did_open(f);
                f.lsp_version = f.buffer.version();
            }
            ws.lsp = Some(client);
        }
        Err(e) => ws.lsp_status = e,
    }
}

/// Waits until the server is initialized and, for rust-analyzer, has
/// loaded the project (agents' requests).
fn wait_ready(ws: &mut CodeWorkspace, timeout: Duration) -> Result<(), String> {
    ensure(ws);
    let deadline = Instant::now() + timeout;
    loop {
        let lsp = ws.lsp.as_mut().ok_or_else(|| ws.lsp_status.clone())?;
        // Answers before the project has loaded are empty, so agents wait
        // for that too when the server says when it is done.
        if lsp.ready && (!lsp.reports_status || lsp.quiescent == Some(true)) {
            return Ok(());
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err("the language server is still starting".into());
        }
        match lsp.rx.recv_timeout(left.min(Duration::from_millis(50))) {
            Ok(msg) => handle(ws, msg),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                ws.lsp = None;
                ws.lsp_status = "the language server stopped".into();
                return Err(ws.lsp_status.clone());
            }
        }
    }
}

fn info(name: &str, description: &str, args: Value) -> ActionInfo {
    ActionInfo {
        name: name.into(),
        description: description.into(),
        args,
        edits_scene: false,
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
        ws.files[i].run(CodeCommand::Click {
            line: line.max(1) as usize - 1,
            col,
            clicks: 1,
            extend: false,
            add: false,
        });
    }
    Ok(i)
}

const TIMEOUT: Duration = Duration::from_secs(20);

pub(super) fn install(editor: &mut Editor) -> Result<(), String> {
    editor.register_action(
        info(
            "code.complete",
            "Completions at the cursor (or line/col) from the language server",
            at_args(),
        ),
        |editor, args| {
            let ws = workspace(editor);
            let i = prepare(ws, args)?;
            let blocking = args["wait"].as_bool().unwrap_or(true);
            if blocking {
                wait_ready(ws, TIMEOUT)?;
            } else {
                ensure(ws);
            }
            let file = ws.files[i].clone();
            let id = ws
                .lsp
                .as_mut()
                .ok_or_else(|| ws.lsp_status.clone())?
                .complete(&file)
                .ok_or("not a Rust file")?;
            if !blocking {
                return Ok(Value::Null);
            }
            let result = wait(ws, id, TIMEOUT)?;
            let items = completion_items(&result);
            let start = file.word_at(file.primary().head).start;
            let typed = file.buffer.slice(start..file.primary().head);
            let c = Completion {
                items,
                selected: 0,
                start,
            };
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
        info(
            "code.hover",
            "Type and documentation of the symbol at the cursor (or line/col)",
            at_args(),
        ),
        |editor, args| {
            let ws = workspace(editor);
            let i = prepare(ws, args)?;
            wait_ready(ws, TIMEOUT)?;
            let file = ws.files[i].clone();
            let at = file.cursor();
            let id = ws
                .lsp
                .as_mut()
                .ok_or("no language server")?
                .hover(&file, at)
                .ok_or("not a Rust file")?;
            let text = hover_text(&wait(ws, id, TIMEOUT)?);
            ws.hover = (!text.is_empty()).then(|| HoverInfo {
                at,
                text: text.clone(),
            });
            ws.touch();
            Ok(Value::String(text))
        },
    )?;
    editor.register_action(
        info(
            "code.definition",
            "Goes to the definition of the symbol at the cursor (or line/col)",
            at_args(),
        ),
        |editor, args| {
            let ws = workspace(editor);
            let i = prepare(ws, args)?;
            let blocking = args["wait"].as_bool().unwrap_or(true);
            if blocking {
                wait_ready(ws, TIMEOUT)?;
            } else {
                ensure(ws);
            }
            let file = ws.files[i].clone();
            let id = ws
                .lsp
                .as_mut()
                .ok_or_else(|| ws.lsp_status.clone())?
                .definition(&file)
                .ok_or("not a Rust file")?;
            if !blocking {
                return Ok(Value::Null);
            }
            let result = wait(ws, id, TIMEOUT)?;
            let Some((path, range)) = locations(&result).into_iter().next() else {
                return Err("no definition found".into());
            };
            let at = ws
                .lsp
                .as_ref()
                .ok_or("no language server")?
                .pos_from(&range["start"], |l| line_of(ws, &path, l));
            goto(ws, &path, at);
            Ok(json!({"path": ws.relative(&path), "line": at.line + 1, "col": at.col + 1}))
        },
    )?;
    editor.register_action(
        info(
            "code.references",
            "Every use of the symbol at the cursor (or line/col)",
            at_args(),
        ),
        |editor, args| {
            let ws = workspace(editor);
            let i = prepare(ws, args)?;
            wait_ready(ws, TIMEOUT)?;
            let file = ws.files[i].clone();
            let id = ws
                .lsp
                .as_mut()
                .ok_or("no language server")?
                .references(&file)
                .ok_or("not a Rust file")?;
            let result = wait(ws, id, TIMEOUT)?;
            let msg = json!({"jsonrpc": "2.0", "id": id, "result": result});
            // Reuse the window's handling to fill the side list.
            if let Some(lsp) = ws.lsp.as_mut() {
                lsp.pending.insert(id, Pending::References);
            }
            handle(ws, msg);
            Ok(super::workspace::hits_json(&ws.search_hits))
        },
    )?;
    editor.register_action(
        info(
            "code.rename",
            "Renames the symbol at the cursor (or line/col) everywhere it is used; changed files stay open and unsaved",
            json!({"type": "object", "properties": {
                "path": {"type": "string"}, "line": {"type": "integer"}, "col": {"type": "integer"},
                "name": {"type": "string"}
            }, "required": ["name"]}),
        ),
        |editor, args| {
            let ws = workspace(editor);
            let i = prepare(ws, args)?;
            wait_ready(ws, TIMEOUT)?;
            let file = ws.files[i].clone();
            let name = args["name"].as_str().ok_or("name is required")?;
            let id = ws.lsp.as_mut().ok_or("no language server")?.rename(&file, name).ok_or("not a Rust file")?;
            let result = wait(ws, id, TIMEOUT)?;
            if result.is_null() {
                return Err("nothing to rename here".into());
            }
            let n = apply_workspace_edit(ws, &result)?;
            Ok(json!({"edits": n}))
        },
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uris_round_trip() {
        let p = Path::new("/home/me/my game/src/lib.rs");
        let u = uri(p);
        assert_eq!(u, "file:///home/me/my%20game/src/lib.rs");
        assert_eq!(path_of(&u).unwrap(), p);
        assert_eq!(
            path_of("file:///C:/x/y.rs").unwrap(),
            PathBuf::from("C:/x/y.rs")
        );
    }

    #[test]
    fn snippets_become_text() {
        assert_eq!(strip_snippet("spawn(${1:bundle})$0"), "spawn(bundle)");
        assert_eq!(strip_snippet("vec![$0]"), "vec![]");
        assert_eq!(strip_snippet("a\\$b"), "a$b");
    }

    #[test]
    fn hover_markdown_to_text() {
        let v = json!({"contents": {"kind": "markdown", "value": "```rust\npub struct Spin\n```\n\nTurns an entity."}});
        assert_eq!(hover_text(&v), "pub struct Spin\n\nTurns an entity.");
        let v = json!({"contents": {"kind": "markdown", "value": "```rust\nm::T\n```\n\n---\n\nAdds a [`G`](https://docs.rs/g) and [x]."}});
        assert_eq!(hover_text(&v), "m::T\n\nAdds a `G` and [x].");
    }

    /// A tiny in-process language server: answers initialize, completion,
    /// hover and definition, and publishes one diagnostic on didOpen.
    fn fake_server(root: &Path) -> LspClient {
        let (client_read, mut server_write) = std::io::pipe().unwrap();
        let (server_read, client_write) = std::io::pipe().unwrap();
        std::thread::spawn(move || {
            let (tx, rx) = mpsc::channel();
            std::thread::spawn(move || read_loop(server_read, tx));
            for msg in rx {
                let id = msg["id"].clone();
                let reply = |w: &mut std::io::PipeWriter, result: Value| {
                    let _ =
                        write_message(w, &json!({"jsonrpc": "2.0", "id": id, "result": result}));
                };
                match msg["method"].as_str().unwrap_or("") {
                    "initialize" => reply(
                        &mut server_write,
                        json!({"capabilities": {"positionEncoding": "utf-32"}}),
                    ),
                    "textDocument/didOpen" => {
                        let uri = msg["params"]["textDocument"]["uri"].clone();
                        let _ = write_message(
                            &mut server_write,
                            &json!({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": {
                                "uri": uri, "diagnostics": [{"range": {"start": {"line": 0, "character": 4}, "end": {"line": 0, "character": 8}}, "severity": 1, "message": "bad"}]
                            }}),
                        );
                    }
                    "textDocument/completion" => reply(
                        &mut server_write,
                        json!({"items": [
                            {"label": "spin", "kind": 3, "detail": "fn spin()", "insertText": "spin($0)"},
                            {"label": "spawn", "kind": 3}
                        ]}),
                    ),
                    "textDocument/hover" => reply(
                        &mut server_write,
                        json!({"contents": {"kind": "markdown", "value": "fn spin()"}}),
                    ),
                    "textDocument/definition" => {
                        let uri = msg["params"]["textDocument"]["uri"].clone();
                        reply(
                            &mut server_write,
                            json!([{"uri": uri, "range": {"start": {"line": 1, "character": 3}, "end": {"line": 1, "character": 7}}}]),
                        )
                    }
                    "shutdown" => reply(&mut server_write, Value::Null),
                    "exit" => return,
                    _ => {}
                }
            }
        });
        LspClient::connect(Box::new(client_write), client_read, root)
    }

    #[test]
    fn talks_to_a_language_server() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("lib.rs"),
            "fn spin() {}\nfn main() { sp }\n",
        )
        .unwrap();
        let mut ws = CodeWorkspace::new(dir.path());
        ws.lsp = Some(fake_server(dir.path()));
        let i = ws.open("lib.rs").unwrap();
        wait_ready(&mut ws, TIMEOUT).unwrap();
        // The queued didOpen went out after initialize; its diagnostic arrives.
        let deadline = Instant::now() + TIMEOUT;
        while ws.problems.is_empty() && Instant::now() < deadline {
            pump(&mut ws);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(ws.files[i].diagnostics.len(), 1);
        assert_eq!(ws.files[i].diagnostics[0].start, Pos::new(0, 4));
        ws.files[i].run(CodeCommand::Click {
            line: 1,
            col: 14,
            clicks: 1,
            extend: false,
            add: false,
        });
        let file = ws.files[i].clone();
        let id = ws.lsp.as_mut().unwrap().complete(&file).unwrap();
        let result = wait(&mut ws, id, TIMEOUT).unwrap();
        let items = completion_items(&result);
        assert_eq!(
            items.iter().find(|i| i.label == "spin").unwrap().insert,
            "spin()"
        );
        let id = ws.lsp.as_mut().unwrap().definition(&file).unwrap();
        let result = wait(&mut ws, id, TIMEOUT).unwrap();
        let (p, range) = locations(&result).remove(0);
        let at = ws.lsp.as_ref().unwrap().pos_from(&range["start"], |_| None);
        goto(&mut ws, &p, at);
        assert_eq!(ws.files[i].cursor(), Pos::new(1, 3));
    }
}
