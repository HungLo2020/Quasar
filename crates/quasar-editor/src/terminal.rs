//! The Terminal panel's shells (Linux, macOS and Windows), several at once
//! as tabs. Each is a [`quasar_terminal::Terminal`].
//!
//! Agents use the same terminals through `terminal.*` actions:
//! `terminal.new`, `terminal.send` (text, optionally waiting for the output
//! to settle), `terminal.read` (the screen and scrollback as text),
//! `terminal.close` and `terminal.list`.
use crate::keys::KeyPress;
use crate::{ActionInfo, Editor};
use quasar_terminal::{Key, Terminal, TerminalOptions};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// `k` as a terminal takes it.
pub fn key(k: &KeyPress) -> Key<'_> {
    Key {
        name: &k.key,
        text: k.text.as_deref(),
        ctrl: k.ctrl,
        shift: k.shift,
        alt: k.alt,
    }
}

/// The editor's terminals (an [`Editor`] extension).
#[derive(Debug, Default)]
pub struct Terminals {
    pub list: Vec<Terminal>,
    pub active: usize,
    /// Bumped when tabs open or close.
    pub revision: u64,
}

impl Terminals {
    pub fn active(&self) -> Option<&Terminal> {
        self.list.get(self.active)
    }

    pub fn active_mut(&mut self) -> Option<&mut Terminal> {
        self.list.get_mut(self.active)
    }

    /// Polls every terminal; returns whether any changed.
    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        for t in &mut self.list {
            changed |= t.poll();
        }
        changed
    }

    /// Opens a terminal in `cwd` running `command`, or the user's shell
    /// when it is empty.
    pub fn open(&mut self, cwd: &Path, command: Vec<String>) -> Result<usize, String> {
        let (cols, lines) = self.active().map_or((100, 30), Terminal::size);
        let t = Terminal::start(TerminalOptions {
            cwd: cwd.to_path_buf(),
            command,
            cols,
            lines,
            ..TerminalOptions::default()
        })
        .map_err(|e| e.to_string())?;
        self.list.push(t);
        self.active = self.list.len() - 1;
        self.revision += 1;
        Ok(self.active)
    }

    pub fn close(&mut self, i: usize) -> Result<(), String> {
        if i >= self.list.len() {
            return Err(format!("no terminal {i}"));
        }
        self.list.remove(i);
        self.active = self.active.min(self.list.len().saturating_sub(1));
        self.revision += 1;
        Ok(())
    }
}

/// The terminals of `editor`.
pub fn terminals(editor: &mut Editor) -> &mut Terminals {
    if editor.extension::<Terminals>().is_none() {
        editor.set_extension(Terminals::default());
    }
    editor.extension_mut::<Terminals>().expect("just set")
}

fn root_of(editor: &Editor) -> PathBuf {
    editor
        .project_root()
        .map(Path::to_path_buf)
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."))
}

fn info(name: &str, description: &str, args: Value) -> ActionInfo {
    ActionInfo {
        name: name.into(),
        description: description.into(),
        args,
        edits_scene: false,
        trial: false,
    }
}

/// The terminal an action means: `args.id` or the active one (opened when
/// there is none).
fn target(editor: &mut Editor, args: &Value) -> Result<usize, String> {
    let root = root_of(editor);
    let terms = terminals(editor);
    match args.get("id").and_then(Value::as_u64) {
        Some(i) if (i as usize) < terms.list.len() => Ok(i as usize),
        Some(i) => Err(format!("no terminal {i}")),
        None if terms.list.is_empty() => terms.open(&root, Vec::new()),
        None => Ok(terms.active),
    }
}

/// Registers the `terminal.*` actions.
pub fn install(editor: &mut Editor) -> Result<(), String> {
    editor.register_action(
        info(
            "terminal.new",
            "Opens a terminal running the user's shell (or command) in the project folder (or cwd)",
            json!({"type": "object", "properties": {
                "cwd": {"type": "string"},
                "command": {"type": "array", "items": {"type": "string"}, "description": "Program and arguments instead of the shell"}
            }}),
        ),
        |editor, args| {
            let root = root_of(editor);
            let cwd = args.get("cwd").and_then(Value::as_str).map_or(root.clone(), |c| root.join(c));
            let words = args.get("command").and_then(Value::as_array);
            let command = words
                .into_iter()
                .flatten()
                .filter_map(|w| w.as_str().map(str::to_owned))
                .collect();
            let i = terminals(editor).open(&cwd, command)?;
            Ok(json!({"id": i}))
        },
    )?;
    editor.register_action(
        info(
            "terminal.send",
            "Types text into a terminal (enter=true presses Enter after it) and waits for the output to settle (wait_ms, default 500, at most timeout_ms); returns the last lines",
            json!({"type": "object", "properties": {
                "id": {"type": "integer"},
                "text": {"type": "string"},
                "enter": {"type": "boolean"},
                "wait_ms": {"type": "integer"},
                "timeout_ms": {"type": "integer"},
                "lines": {"type": "integer"}
            }, "required": ["text"]}),
        ),
        |editor, args| {
            let i = target(editor, args)?;
            let t = &mut terminals(editor).list[i];
            let mut text = args["text"].as_str().unwrap_or_default().to_owned();
            if args["enter"].as_bool().unwrap_or(false) {
                text.push('\r');
            }
            t.write(text).map_err(|e| e.to_string())?;
            let quiet = Duration::from_millis(args["wait_ms"].as_u64().unwrap_or(500));
            let timeout = Duration::from_millis(args["timeout_ms"].as_u64().unwrap_or(60_000));
            t.settle(quiet, timeout);
            Ok(json!({"id": i, "text": t.text(args["lines"].as_u64().unwrap_or(40) as usize), "exited": t.exit_code()}))
        },
    )?;
    editor.register_action(
        info(
            "terminal.read",
            "The last lines of a terminal's scrollback and screen as text",
            json!({"type": "object", "properties": {"id": {"type": "integer"}, "lines": {"type": "integer"}}}),
        ),
        |editor, args| {
            let i = target(editor, args)?;
            let t = &mut terminals(editor).list[i];
            Ok(json!({"id": i, "title": t.title(), "text": t.text(args["lines"].as_u64().unwrap_or(200) as usize), "exited": t.exit_code()}))
        },
    )?;
    editor.register_action(
        info(
            "terminal.close",
            "Closes a terminal (ends its program)",
            json!({"type": "object", "properties": {"id": {"type": "integer"}}}),
        ),
        |editor, args| {
            let terms = terminals(editor);
            let i = args
                .get("id")
                .and_then(Value::as_u64)
                .map_or(terms.active, |i| i as usize);
            terms.close(i)?;
            Ok(Value::Null)
        },
    )?;
    editor.register_action(
        info("terminal.list", "The open terminals", json!({"type": "object"})),
        |editor, _| {
            let terms = terminals(editor);
            Ok(Value::Array(
                terms
                    .list
                    .iter()
                    .enumerate()
                    .map(|(i, t)| json!({"id": i, "title": t.title(), "cwd": t.cwd(), "exited": t.exit_code(), "active": i == terms.active}))
                    .collect(),
            ))
        },
    )?;
    editor.register_action(
        info("terminal.select", "Shows a terminal's tab", json!({"type": "object", "properties": {"id": {"type": "integer"}}, "required": ["id"]})),
        |editor, args| {
            let terms = terminals(editor);
            let i = args["id"].as_u64().unwrap_or(0) as usize;
            if i >= terms.list.len() {
                return Err(format!("no terminal {i}"));
            }
            terms.active = i;
            terms.revision += 1;
            Ok(Value::Null)
        },
    )?;
    Ok(())
}
