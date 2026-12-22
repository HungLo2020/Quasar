use crate::{
    connection::Connection,
    types::{
        CodeAction, Completions, Diagnostic, Location, Position, Severity, Signature, Symbol,
        TextEdit, WorkspaceEdit, json_range, path_of, plain_text, uri,
    },
};
use quasar_document::{Document, Rope};
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, VecDeque},
    io::{self, Read, Write},
    ops::Range,
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
    time::{Duration, Instant},
};

/// How to start a [`Client`].
#[derive(Clone, Default)]
pub struct ClientOptions {
    /// The program that asks, as servers note in their logs.
    pub name: String,
    /// Settings the server may ask for, by section.
    pub settings: Value,
    pub initialization_options: Value,
    /// Called on another thread when there is something to
    /// [`poll`](Client::poll): wake the window there.
    pub wake: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl std::fmt::Debug for ClientOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClientOptions")
            .field("name", &self.name)
            .field("settings", &self.settings)
            .field("initialization_options", &self.initialization_options)
            .finish_non_exhaustive()
    }
}

/// Names a request, to know its answer by.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RequestId(i64);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LspError {
    /// The server ended, with its reason.
    Stopped(String),
    /// The server refused the request.
    Refused(String),
    /// No answer yet. It may still be loading the project.
    TimedOut,
    /// The file was not [opened](Client::open).
    NotOpen,
    /// The server is too far behind to take more.
    Busy,
}

impl std::fmt::Display for LspError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Stopped(why) => write!(f, "the language server stopped: {why}"),
            Self::Refused(why) => write!(f, "language server: {why}"),
            Self::TimedOut => f.write_str(
                "the language server did not answer in time (it may still be loading the project)",
            ),
            Self::NotOpen => f.write_str("the file is not open in the language server"),
            Self::Busy => f.write_str("the language server is busy"),
        }
    }
}

impl std::error::Error for LspError {}

/// What a request was answered with; each kind of request has its own.
#[derive(Clone, Debug, PartialEq)]
pub enum Answer {
    Completions(Completions),
    /// The text to show, empty when there is none.
    Hover(String),
    /// From `definition` and `references`.
    Locations(Vec<Location>),
    Signature(Option<Signature>),
    Symbols(Vec<Symbol>),
    /// From `format`: edits of that file.
    Edits(Vec<TextEdit>),
    /// From `rename`.
    WorkspaceEdit(WorkspaceEdit),
    Actions(Vec<CodeAction>),
    /// From [`Client::request`] and [`Client::run_command`].
    Value(Value),
}

/// News from the server.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// It takes requests now.
    Ready,
    /// The text of [`Client::status`] changed.
    Status,
    /// The [problems](Client::diagnostics) of a file changed.
    Diagnostics(PathBuf),
    Answer(RequestId, Result<Answer, LspError>),
    /// The server asks to make changes, usually after a command. Make them
    /// and say how it went with [`Client::edit_done`].
    ApplyEdit(RequestId, WorkspaceEdit),
    /// A message for the user.
    Message(Severity, String),
    /// It ended. Nothing more will come.
    Stopped(String),
}

#[derive(Clone, Copy, Debug)]
enum Kind {
    Initialize,
    Completions,
    Hover,
    Locations,
    Signature,
    Symbols,
    Edits,
    WorkspaceEdit,
    Actions,
    Value,
}

enum Incoming {
    Message(Value),
    End(String),
}

/// A file the server knows.
#[derive(Debug)]
struct Open {
    language_id: String,
    /// The text last seen, until the server takes files.
    waiting: Option<Rope>,
    /// The document's version at that text.
    seen: u64,
    /// The version told to the server.
    sent: i64,
    /// A change was refused: send the whole text next time.
    stale: bool,
    /// Where the path leads when followed through links.
    real: Option<PathBuf>,
}

/// A running language server.
///
/// Tell it about files with [`open`](Self::open), [`sync`](Self::sync),
/// [`saved`](Self::saved) and [`close`](Self::close); ask with
/// [`complete`](Self::complete) and the others. Nothing here waits for the
/// server: answers come from [`poll`](Self::poll). A script or an agent that
/// has nothing else to do can [`wait`](Self::wait) instead.
///
/// Dropping it ends the server.
#[derive(Debug)]
pub struct Client {
    connection: Connection,
    incoming: mpsc::Receiver<Incoming>,
    root: PathBuf,
    settings: Value,
    next: i64,
    pending: BTreeMap<RequestId, Kind>,
    /// Requests made before the server was ready.
    early: Vec<Value>,
    events: VecDeque<Event>,
    ready: bool,
    stopped: Option<String>,
    capabilities: Value,
    open: BTreeMap<PathBuf, Open>,
    diagnostics: BTreeMap<PathBuf, Vec<Diagnostic>>,
    /// Running jobs by token: title, message and percentage.
    progress: Vec<(Value, Progress)>,
    /// What rust-analyzer says about itself: done loading, and its trouble.
    loaded: Option<bool>,
    reports_loading: bool,
    trouble: String,
}

#[derive(Debug, Default)]
struct Progress {
    title: String,
    message: String,
    percent: Option<u64>,
}

impl Drop for Client {
    fn drop(&mut self) {
        if self.stopped.is_none() {
            self.next += 1;
            let id = self.next;
            self.connection
                .send(&json!({"jsonrpc": "2.0", "id": id, "method": "shutdown"}));
            self.connection
                .send(&json!({"jsonrpc": "2.0", "method": "exit"}));
        }
    }
}

impl Client {
    /// Starts `command` for the project in `root`.
    /// [`LanguageTools::server`](crate::LanguageTools::server) finds one.
    pub fn start(command: &[String], root: &Path, options: ClientOptions) -> io::Result<Self> {
        Self::new(root, options, |on_message, on_end| {
            Connection::spawn(command, root, on_message, on_end)
        })
        .map_err(|e| {
            let program = command.first().map_or("", String::as_str);
            io::Error::new(e.kind(), format!("{program}: {e}"))
        })
    }

    /// Talks to a server over two streams: a socket, or in tests a
    /// stand-in.
    pub fn connect(
        reader: impl Read + Send + 'static,
        writer: impl Write + Send + 'static,
        root: &Path,
        options: ClientOptions,
    ) -> io::Result<Self> {
        Self::new(root, options, |on_message, on_end| {
            Connection::over(reader, writer, on_message, on_end)
        })
    }

    #[allow(clippy::type_complexity)]
    fn new(
        root: &Path,
        options: ClientOptions,
        connect: impl FnOnce(
            Box<dyn FnMut(Value) -> bool + Send>,
            Box<dyn FnOnce(String) + Send>,
        ) -> io::Result<Connection>,
    ) -> io::Result<Self> {
        let (tx, incoming) = mpsc::channel();
        let (end, wake, wake_at_end) = (tx.clone(), options.wake.clone(), options.wake);
        let connection = connect(
            Box::new(move |message| {
                let heard = tx.send(Incoming::Message(message)).is_ok();
                if let Some(wake) = &wake {
                    wake();
                }
                heard
            }),
            Box::new(move |reason| {
                let _ = end.send(Incoming::End(reason));
                if let Some(wake) = &wake_at_end {
                    wake();
                }
            }),
        )?;
        let mut client = Self {
            connection,
            incoming,
            root: root.to_owned(),
            settings: options.settings,
            next: 0,
            pending: BTreeMap::new(),
            early: Vec::new(),
            events: VecDeque::new(),
            ready: false,
            stopped: None,
            capabilities: Value::Null,
            open: BTreeMap::new(),
            diagnostics: BTreeMap::new(),
            progress: Vec::new(),
            loaded: None,
            reports_loading: false,
            trouble: String::new(),
        };
        let id = client.expect(Kind::Initialize);
        let name = if options.name.is_empty() {
            "Quasar"
        } else {
            &options.name
        };
        client.connection.send(&json!({
            "jsonrpc": "2.0",
            "id": id.0,
            "method": "initialize",
            "params": {
                "processId": std::process::id(),
                "clientInfo": {"name": name},
                "rootUri": uri(root),
                "rootPath": root.to_string_lossy(),
                "workspaceFolders": [client.folder()],
                "initializationOptions": options.initialization_options,
                "capabilities": capabilities(),
            },
        }));
        Ok(client)
    }

    fn folder(&self) -> Value {
        let name = self.root.file_name().unwrap_or_default();
        json!({"uri": uri(&self.root), "name": name.to_string_lossy()})
    }

    /// The project's folder.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Whether the server takes requests. Those made before wait for it.
    pub fn is_ready(&self) -> bool {
        self.ready && self.stopped.is_none()
    }

    /// Whether the server has also read the project, as far as it says so.
    /// Before that, answers are often empty.
    pub fn has_loaded(&self) -> bool {
        self.is_ready() && (!self.reports_loading || self.loaded == Some(true))
    }

    /// Why the server ended, if it did.
    pub fn stopped(&self) -> Option<&str> {
        self.stopped.as_deref()
    }

    /// What the server is doing, for a status bar; empty when nothing.
    pub fn status(&self) -> String {
        if let Some(why) = &self.stopped {
            return format!("stopped: {why}");
        }
        if !self.ready {
            return "starting".into();
        }
        let Some((_, p)) = self.progress.last() else {
            return self.trouble.clone();
        };
        let mut out = format!("{} {}", p.title, p.message).trim().to_owned();
        if let Some(percent) = p.percent {
            out.push_str(&format!(" {percent}%"));
        }
        out
    }

    /// What the server said it can do, as it said it.
    pub fn capabilities(&self) -> &Value {
        &self.capabilities
    }

    /// Whether the server has a capability, such as `renameProvider`.
    pub fn supports(&self, capability: &str) -> bool {
        !matches!(
            self.capabilities[capability],
            Value::Null | Value::Bool(false)
        )
    }

    /// Characters that should ask for completions when typed.
    pub fn completion_triggers(&self) -> Vec<char> {
        self.triggers("completionProvider")
    }

    /// Characters that should ask for the signature when typed.
    pub fn signature_triggers(&self) -> Vec<char> {
        self.triggers("signatureHelpProvider")
    }

    fn triggers(&self, provider: &str) -> Vec<char> {
        self.capabilities[provider]["triggerCharacters"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|c| c.as_str()?.chars().next())
            .collect()
    }

    // ----- Files -----

    /// Tells the server about a file. Its text is the document's from now
    /// on, whatever is on disk.
    pub fn open(&mut self, path: &Path, language_id: &str, document: &Document) {
        if self.open.contains_key(path) {
            return self.sync(path, document);
        }
        self.open.insert(
            path.to_owned(),
            Open {
                language_id: language_id.to_owned(),
                waiting: Some(document.rope().clone()),
                seen: document.version(),
                sent: 0,
                stale: false,
                real: path.canonicalize().ok().filter(|real| real != path),
            },
        );
        if self.ready {
            self.send_opened(path);
        }
    }

    fn send_opened(&mut self, path: &Path) {
        let Some(file) = self.open.get_mut(path) else {
            return;
        };
        let Some(text) = &file.waiting else { return };
        let sent = self.connection.send(&json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didOpen",
            "params": {"textDocument": {
                "uri": uri(path),
                "languageId": file.language_id,
                "version": file.sent,
                "text": text.to_string(),
            }},
        }));
        if sent {
            file.waiting = None;
        }
    }

    pub fn is_open(&self, path: &Path) -> bool {
        self.open.contains_key(path)
    }

    /// Tells the server what changed in a file since the last time. Call it
    /// after edits; requests about the file do it by themselves. Problems
    /// shown move along with the text.
    pub fn sync(&mut self, path: &Path, document: &Document) {
        let Some(file) = self.open.get_mut(path) else {
            return;
        };
        let version = document.version();
        let moved = file.seen != version;
        if !moved && !file.stale && file.waiting.is_none() {
            return;
        }
        let changes = document.changes_since(file.seen);
        if let (Some(list), Some(changes)) = (self.diagnostics.get_mut(path), changes.clone())
            && moved
            && !list.is_empty()
        {
            for change in changes {
                for d in list.iter_mut() {
                    d.follow(change);
                }
            }
        }
        file.seen = version;
        if file.waiting.is_some() {
            // Not sent yet, so the server only ever sees the newest text.
            file.waiting = Some(document.rope().clone());
            if self.ready {
                self.send_opened(path);
            }
            return;
        }
        let kind = match &self.capabilities["textDocumentSync"] {
            Value::Object(sync) => sync.get("change").and_then(Value::as_u64),
            sync => sync.as_u64(),
        };
        if kind.unwrap_or(0) == 0 {
            return;
        }
        file.sent += 1;
        let whole = kind != Some(2) || file.stale || changes.is_none();
        let changes = match changes.filter(|_| !whole) {
            Some(changes) => changes
                .map(|c| {
                    let at = |(line, character)| Position { line, character };
                    json!({
                        "range": json_range(&(at(c.start)..at(c.end))),
                        "text": &*c.text,
                    })
                })
                .collect(),
            None => vec![json!({"text": document.text()})],
        };
        let message = json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didChange",
            "params": {
                "textDocument": {"uri": uri(path), "version": file.sent},
                "contentChanges": changes,
            },
        });
        // Only a server that always gets whole texts can skip one.
        file.stale = !if kind == Some(2) {
            self.connection.send(&message)
        } else {
            self.connection.send_replacing(&uri(path), &message)
        };
    }

    /// The file was written to disk.
    pub fn saved(&mut self, path: &Path, document: &Document) {
        self.sync(path, document);
        if self.ready && self.is_open(path) {
            self.notify(
                "textDocument/didSave",
                json!({"textDocument": {"uri": uri(path)}}),
            );
        }
    }

    /// The file is no longer edited; the server reads it from disk again.
    pub fn close(&mut self, path: &Path) {
        let Some(file) = self.open.remove(path) else {
            return;
        };
        if file.waiting.is_none() {
            // A change of the file that still waits must not be replaced
            // by one made after it is opened again.
            self.connection.forget_key(&uri(path));
            self.notify(
                "textDocument/didClose",
                json!({"textDocument": {"uri": uri(path)}}),
            );
        }
    }

    /// The problems the server found in a file.
    pub fn diagnostics(&self, path: &Path) -> &[Diagnostic] {
        self.diagnostics.get(path).map_or(&[], Vec::as_slice)
    }

    /// Every file with problems, and them.
    pub fn all_diagnostics(&self) -> impl Iterator<Item = (&Path, &[Diagnostic])> {
        self.diagnostics
            .iter()
            .map(|(path, list)| (path.as_path(), list.as_slice()))
    }

    // ----- Requests -----

    /// What can be typed at `offset`.
    pub fn complete(
        &mut self,
        path: &Path,
        document: &Document,
        offset: usize,
    ) -> Result<RequestId, LspError> {
        let method = "textDocument/completion";
        self.ask_at(path, document, offset, method, Kind::Completions, json!({}))
    }

    /// The type and documentation of what is at `offset`.
    pub fn hover(
        &mut self,
        path: &Path,
        document: &Document,
        offset: usize,
    ) -> Result<RequestId, LspError> {
        let method = "textDocument/hover";
        self.ask_at(path, document, offset, method, Kind::Hover, json!({}))
    }

    /// The call that `offset` is inside of.
    pub fn signature(
        &mut self,
        path: &Path,
        document: &Document,
        offset: usize,
    ) -> Result<RequestId, LspError> {
        let method = "textDocument/signatureHelp";
        self.ask_at(path, document, offset, method, Kind::Signature, json!({}))
    }

    /// Where the thing at `offset` is defined.
    pub fn definition(
        &mut self,
        path: &Path,
        document: &Document,
        offset: usize,
    ) -> Result<RequestId, LspError> {
        let method = "textDocument/definition";
        self.ask_at(path, document, offset, method, Kind::Locations, json!({}))
    }

    /// Every use of the thing at `offset`, its definition too.
    pub fn references(
        &mut self,
        path: &Path,
        document: &Document,
        offset: usize,
    ) -> Result<RequestId, LspError> {
        let more = json!({"context": {"includeDeclaration": true}});
        let method = "textDocument/references";
        self.ask_at(path, document, offset, method, Kind::Locations, more)
    }

    /// The changes that rename the thing at `offset` everywhere.
    pub fn rename(
        &mut self,
        path: &Path,
        document: &Document,
        offset: usize,
        name: &str,
    ) -> Result<RequestId, LspError> {
        let more = json!({"newName": name});
        let method = "textDocument/rename";
        self.ask_at(path, document, offset, method, Kind::WorkspaceEdit, more)
    }

    /// The edits that format a whole file.
    pub fn format(
        &mut self,
        path: &Path,
        document: &Document,
        indent: usize,
        tabs: bool,
    ) -> Result<RequestId, LspError> {
        let more = json!({"options": {"tabSize": indent, "insertSpaces": !tabs}});
        self.ask_about(path, document, "textDocument/formatting", Kind::Edits, more)
    }

    /// Everything named in a file, in order.
    pub fn symbols(&mut self, path: &Path, document: &Document) -> Result<RequestId, LspError> {
        let method = "textDocument/documentSymbol";
        self.ask_about(path, document, method, Kind::Symbols, json!({}))
    }

    /// Everything in the project whose name has something of `query`.
    pub fn workspace_symbols(&mut self, query: &str) -> Result<RequestId, LspError> {
        self.ask("workspace/symbol", json!({"query": query}), Kind::Symbols)
    }

    /// Fixes and refactorings for a stretch of text.
    pub fn code_actions(
        &mut self,
        path: &Path,
        document: &Document,
        range: Range<usize>,
    ) -> Result<RequestId, LspError> {
        self.sync(path, document);
        let range = Position::of(document, range.start)..Position::of(document, range.end);
        let near: Vec<Value> = self
            .diagnostics(path)
            .iter()
            .filter(|d| d.range.start <= range.end && range.start <= d.range.end)
            .map(Diagnostic::json)
            .collect();
        let more = json!({"range": json_range(&range), "context": {"diagnostics": near}});
        self.ask_about(
            path,
            document,
            "textDocument/codeAction",
            Kind::Actions,
            more,
        )
    }

    /// Runs the command of a [`CodeAction`]. Its changes come as
    /// [`Event::ApplyEdit`].
    pub fn run_command(&mut self, command: &Value) -> Result<RequestId, LspError> {
        let params = json!({"command": command["command"], "arguments": command["arguments"]});
        self.request("workspace/executeCommand", params)
    }

    /// Any other request, answered with [`Answer::Value`].
    pub fn request(&mut self, method: &str, params: Value) -> Result<RequestId, LspError> {
        self.ask(method, params, Kind::Value)
    }

    /// Any other message that has no answer.
    pub fn notify(&mut self, method: &str, params: Value) -> bool {
        self.connection
            .send(&json!({"jsonrpc": "2.0", "method": method, "params": params}))
    }

    /// The answer to a request is no longer wanted and will not come.
    pub fn cancel(&mut self, id: RequestId) {
        if self.pending.remove(&id).is_some() {
            let queued = self.early.len();
            self.early.retain(|m| m["id"] != id.0);
            if self.early.len() == queued {
                self.notify("$/cancelRequest", json!({"id": id.0}));
            }
        }
    }

    /// Whether the changes of an [`Event::ApplyEdit`] were made.
    pub fn edit_done(&mut self, id: RequestId, applied: bool) {
        self.connection
            .send(&json!({"jsonrpc": "2.0", "id": id.0, "result": {"applied": applied}}));
    }

    fn ask_at(
        &mut self,
        path: &Path,
        document: &Document,
        offset: usize,
        method: &str,
        kind: Kind,
        mut more: Value,
    ) -> Result<RequestId, LspError> {
        more["position"] = json!(Position::of(document, offset));
        self.ask_about(path, document, method, kind, more)
    }

    fn ask_about(
        &mut self,
        path: &Path,
        document: &Document,
        method: &str,
        kind: Kind,
        mut more: Value,
    ) -> Result<RequestId, LspError> {
        self.sync(path, document);
        let file = self.open.get(path).ok_or(LspError::NotOpen)?;
        if self.ready && (file.stale || file.waiting.is_some()) {
            return Err(LspError::Busy);
        }
        more["textDocument"] = json!({"uri": uri(path)});
        self.ask(method, more, kind)
    }

    fn ask(&mut self, method: &str, params: Value, kind: Kind) -> Result<RequestId, LspError> {
        if let Some(why) = &self.stopped {
            return Err(LspError::Stopped(why.clone()));
        }
        let id = self.expect(kind);
        let message = json!({"jsonrpc": "2.0", "id": id.0, "method": method, "params": params});
        if !self.ready {
            self.early.push(message);
        } else if !self.connection.send(&message) {
            self.pending.remove(&id);
            return Err(LspError::Busy);
        }
        Ok(id)
    }

    fn expect(&mut self, kind: Kind) -> RequestId {
        self.next += 1;
        let id = RequestId(self.next);
        self.pending.insert(id, kind);
        id
    }

    // ----- Answers -----

    /// What came from the server since the last time. Call it each frame, or
    /// when woken.
    pub fn poll(&mut self) -> Vec<Event> {
        while let Ok(incoming) = self.incoming.try_recv() {
            self.receive(incoming);
        }
        self.events.drain(..).collect()
    }

    /// Waits for the answer to one request. Other news is kept for
    /// [`poll`](Self::poll).
    pub fn wait(&mut self, id: RequestId, timeout: Duration) -> Result<Answer, LspError> {
        let mut answer = None;
        let answered = self.wait_for(timeout, |client| {
            let i = client
                .events
                .iter()
                .position(|e| matches!(e, Event::Answer(of, _) if *of == id))?;
            if let Some(Event::Answer(_, result)) = client.events.remove(i) {
                answer = Some(result);
            }
            Some(())
        });
        if answered.is_err() {
            self.cancel(id);
        }
        answered?;
        answer.unwrap_or(Err(LspError::TimedOut))
    }

    /// Waits until the server has started and read the project.
    pub fn wait_until_loaded(&mut self, timeout: Duration) -> Result<(), LspError> {
        self.wait_for(timeout, |client| client.has_loaded().then_some(()))
    }

    fn wait_for(
        &mut self,
        timeout: Duration,
        mut done: impl FnMut(&mut Self) -> Option<()>,
    ) -> Result<(), LspError> {
        let until = Instant::now() + timeout;
        loop {
            while let Ok(incoming) = self.incoming.try_recv() {
                self.receive(incoming);
            }
            if done(self).is_some() {
                return Ok(());
            }
            if let Some(why) = &self.stopped {
                return Err(LspError::Stopped(why.clone()));
            }
            let left = until.saturating_duration_since(Instant::now());
            match self.incoming.recv_timeout(left) {
                Ok(incoming) => self.receive(incoming),
                Err(_) => return Err(LspError::TimedOut),
            }
        }
    }

    fn receive(&mut self, incoming: Incoming) {
        match incoming {
            Incoming::End(why) => {
                self.stopped = Some(why.clone());
                for id in std::mem::take(&mut self.pending).into_keys() {
                    let error = LspError::Stopped(why.clone());
                    self.events.push_back(Event::Answer(id, Err(error)));
                }
                self.events.push_back(Event::Stopped(why));
            }
            Incoming::Message(message) => match message["method"].as_str() {
                Some(method) if message.get("id").is_some() => self.serve(method, &message),
                Some(method) => self.hear(method, &message["params"]),
                None => self.answered(&message),
            },
        }
    }

    /// The server asks something.
    fn serve(&mut self, method: &str, message: &Value) {
        let (id, params) = (&message["id"], &message["params"]);
        let result = match method {
            "workspace/configuration" => params["items"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|item| self.setting(item["section"].as_str().unwrap_or_default()))
                .collect(),
            "workspace/workspaceFolders" => json!([self.folder()]),
            "workspace/applyEdit" => {
                // Its id can be any value, and is ours to give back.
                let Some(number) = id.as_i64() else {
                    return self.reply(id, "result", json!({"applied": false}));
                };
                let edit = WorkspaceEdit::read(&params["edit"]);
                return self
                    .events
                    .push_back(Event::ApplyEdit(RequestId(number), edit));
            }
            "window/showMessageRequest"
            | "client/registerCapability"
            | "client/unregisterCapability"
            | "window/workDoneProgress/create"
            | "workspace/semanticTokens/refresh"
            | "workspace/inlayHint/refresh"
            | "workspace/codeLens/refresh"
            | "workspace/diagnostic/refresh" => Value::Null,
            _ => {
                let error = json!({"code": -32601, "message": "not supported"});
                return self.reply(id, "error", error);
            }
        };
        self.reply(id, "result", result);
    }

    fn reply(&mut self, id: &Value, what: &str, value: Value) {
        self.connection
            .send(&json!({"jsonrpc": "2.0", "id": id, what: value}));
    }

    /// `python.analysis` is looked for as `{"python": {"analysis": …}}`
    /// and as one name.
    fn setting(&self, section: &str) -> Value {
        if section.is_empty() {
            return self.settings.clone();
        }
        if let Some(value) = self.settings.get(section) {
            return value.clone();
        }
        section
            .split('.')
            .try_fold(&self.settings, |v, key| v.get(key))
            .cloned()
            .unwrap_or_default()
    }

    /// The server tells something.
    fn hear(&mut self, method: &str, params: &Value) {
        match method {
            "textDocument/publishDiagnostics" => {
                let Some(path) = params["uri"].as_str().and_then(path_of) else {
                    return;
                };
                let path = self.known(path);
                let list: Vec<Diagnostic> = params["diagnostics"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(Diagnostic::read)
                    .collect();
                let had = self.diagnostics.remove(&path);
                if had.is_none() && list.is_empty() {
                    return;
                }
                if !list.is_empty() {
                    self.diagnostics.insert(path.clone(), list);
                }
                let again = Event::Diagnostics(path);
                if !self.events.contains(&again) {
                    self.events.push_back(again);
                }
            }
            "$/progress" => {
                let value = &params["value"];
                let token = &params["token"];
                let i = self.progress.iter().position(|(t, _)| t == token);
                match (value["kind"].as_str(), i) {
                    (Some("end"), Some(i)) => {
                        self.progress.remove(i);
                    }
                    (Some("begin" | "report"), i) => {
                        let i = i.unwrap_or_else(|| {
                            self.progress.push((token.clone(), Progress::default()));
                            self.progress.len() - 1
                        });
                        let p = &mut self.progress[i].1;
                        if let Some(title) = value["title"].as_str() {
                            p.title = title.into();
                        }
                        if let Some(message) = value["message"].as_str() {
                            p.message = message.into();
                        }
                        p.percent = value["percentage"].as_u64().or(p.percent);
                    }
                    _ => return,
                }
                self.status_changed();
            }
            "experimental/serverStatus" => {
                self.reports_loading = true;
                self.loaded = params["quiescent"].as_bool();
                self.trouble = match (params["health"].as_str(), params["message"].as_str()) {
                    (Some("error" | "warning"), Some(message)) => {
                        message.lines().next().unwrap_or("").to_owned()
                    }
                    _ => String::new(),
                };
                self.status_changed();
            }
            "window/showMessage" => {
                let severity = match params["type"].as_u64() {
                    Some(1) => Severity::Error,
                    Some(2) => Severity::Warning,
                    _ => Severity::Info,
                };
                let text = plain_text(&params["message"]);
                self.events.push_back(Event::Message(severity, text));
            }
            _ => {}
        }
    }

    fn status_changed(&mut self) {
        if !self.events.contains(&Event::Status) {
            self.events.push_back(Event::Status);
        }
    }

    /// The name a file was opened by: servers follow links in paths.
    fn known(&self, path: PathBuf) -> PathBuf {
        if self.open.contains_key(&path) {
            return path;
        }
        self.open
            .iter()
            .find(|(_, file)| file.real.as_ref() == Some(&path))
            .map_or(path, |(name, _)| name.clone())
    }

    fn answered(&mut self, message: &Value) {
        let Some(id) = message["id"].as_i64().map(RequestId) else {
            return;
        };
        let Some(kind) = self.pending.remove(&id) else {
            return;
        };
        let error = &message["error"];
        let result = &message["result"];
        if !error.is_null() {
            let why = error["message"].as_str().unwrap_or("an error").to_owned();
            if matches!(kind, Kind::Initialize) {
                return self.receive(Incoming::End(why));
            }
            let error = LspError::Refused(why);
            return self.events.push_back(Event::Answer(id, Err(error)));
        }
        let locations = || {
            let mut list = Location::read_list(result);
            for l in &mut list {
                l.path = self.known(std::mem::take(&mut l.path));
            }
            list
        };
        let answer = match kind {
            Kind::Initialize => return self.initialized(result),
            Kind::Completions => Answer::Completions(Completions::read(result)),
            Kind::Hover => Answer::Hover(plain_text(&result["contents"])),
            Kind::Locations => Answer::Locations(locations()),
            Kind::Signature => Answer::Signature(Signature::read(result)),
            Kind::Symbols => Answer::Symbols(Symbol::read_list(result)),
            Kind::Edits => Answer::Edits(TextEdit::read_list(result)),
            Kind::WorkspaceEdit => Answer::WorkspaceEdit(WorkspaceEdit::read(result)),
            Kind::Actions => Answer::Actions(CodeAction::read_list(result)),
            Kind::Value => Answer::Value(result.clone()),
        };
        self.events.push_back(Event::Answer(id, Ok(answer)));
    }

    fn initialized(&mut self, result: &Value) {
        self.capabilities = result["capabilities"].clone();
        self.reports_loading = result["serverInfo"]["name"] == "rust-analyzer";
        self.notify("initialized", json!({}));
        if !self.settings.is_null() {
            let settings = json!({"settings": self.settings});
            self.notify("workspace/didChangeConfiguration", settings);
        }
        self.ready = true;
        for path in self.open.keys().cloned().collect::<Vec<_>>() {
            self.send_opened(&path);
        }
        for message in std::mem::take(&mut self.early) {
            self.connection.send(&message);
        }
        self.events.push_back(Event::Ready);
        self.status_changed();
    }
}

fn capabilities() -> Value {
    json!({
        "general": {"positionEncodings": ["utf-16"]},
        "window": {"workDoneProgress": true, "showMessage": {}},
        "workspace": {
            "applyEdit": true,
            "workspaceEdit": {
                "documentChanges": true,
                "resourceOperations": ["create", "rename", "delete"],
            },
            "configuration": true,
            "workspaceFolders": true,
            "symbol": {},
        },
        "textDocument": {
            "synchronization": {"didSave": true},
            "hover": {"contentFormat": ["plaintext", "markdown"]},
            "signatureHelp": {"signatureInformation": {
                "documentationFormat": ["plaintext", "markdown"],
                "parameterInformation": {"labelOffsetSupport": true},
                "activeParameterSupport": true,
            }},
            "completion": {"completionItem": {
                "snippetSupport": true,
                "documentationFormat": ["plaintext", "markdown"],
                "preselectSupport": true,
            }},
            "definition": {"linkSupport": true},
            "references": {},
            "rename": {},
            "formatting": {},
            "documentSymbol": {"hierarchicalDocumentSymbolSupport": true},
            "codeAction": {"codeActionLiteralSupport": {"codeActionKind": {"valueSet": [
                "", "quickfix", "refactor", "refactor.extract", "refactor.inline",
                "refactor.rewrite", "source", "source.organizeImports",
            ]}}},
            "publishDiagnostics": {"relatedInformation": false},
        },
        "experimental": {"serverStatusNotification": true},
    })
}
