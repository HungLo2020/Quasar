//! The editor as an MCP server (`<editor> mcp`), so AI agents that speak
//! the Model Context Protocol drive it with no glue code.
//!
//! The server speaks MCP's stdio transport (one JSON-RPC message per line
//! on stdin and stdout). Every editor action, plugin actions included,
//! is a tool with the action's own description and JSON Schema; the tool
//! name is the action name with `.` written as `_` (`transform.translate`
//! is `transform_translate`), since some clients only accept letters,
//! digits, `_` and `-`. Three more tools read the editor:
//!
//! | tool | result |
//! | --- | --- |
//! | `editor_state` | the editor state as JSON (selection, camera, play, ...) |
//! | `editor_scene` | the scene document text |
//! | `editor_view` | a PNG of the workbench (`width`, `height` optional) |
//!
//! The editor is either in this process (`<editor> mcp [--scene FILE]`,
//! headless) or an editor that is already open and serving remote
//! control (`<editor> mcp --remote 127.0.0.1:7878`, for example the
//! window started with `gui --remote 127.0.0.1:7878`), so an agent and a
//! person can work in the same editor. Either way each tool call is one
//! `editor.do` request, the same as every other front end.
use crate::{ActionRequest, Editor};
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;

/// Where tool calls go: the remote-control queries the server uses
/// (`editor.do`, `editor.actions`, `editor.state`, `editor.scene`,
/// `editor.screenshot`).
pub trait Backend {
    fn query(&mut self, name: &str, args: Value) -> Result<Value, String>;
}

/// An editor in this process.
pub struct Local(pub Editor);

impl Backend for Local {
    fn query(&mut self, name: &str, args: Value) -> Result<Value, String> {
        let editor = &mut self.0;
        match name {
            "editor.do" => editor.perform(ActionRequest::from_value(args)?),
            "editor.actions" => serde_json::to_value(editor.actions()).map_err(|e| e.to_string()),
            "editor.state" => Ok(editor.state_json()),
            "editor.scene" => Ok(Value::String(editor.scene().to_text())),
            "editor.screenshot" => editor.perform(ActionRequest::new("screenshot", args)),
            other => Err(format!("unknown query {other}")),
        }
    }
}

/// An editor serving remote control on a TCP address.
pub struct Remote {
    reader: BufReader<TcpStream>,
    writer: TcpStream,
    next: u64,
}

impl Remote {
    pub fn connect(addr: &str) -> Result<Self, String> {
        let writer = TcpStream::connect(addr).map_err(|e| format!("{addr}: {e}"))?;
        let reader = BufReader::new(writer.try_clone().map_err(|e| e.to_string())?);
        Ok(Self {
            reader,
            writer,
            next: 0,
        })
    }
}

impl Backend for Remote {
    fn query(&mut self, name: &str, args: Value) -> Result<Value, String> {
        self.next += 1;
        let id = self.next;
        let line = json!({"id": id, "cmd": "query", "name": name, "args": args});
        writeln!(self.writer, "{line}").map_err(|e| format!("remote: {e}"))?;
        loop {
            let mut reply = String::new();
            if self
                .reader
                .read_line(&mut reply)
                .map_err(|e| e.to_string())?
                == 0
            {
                return Err("the editor closed the connection".into());
            }
            let reply: Value = serde_json::from_str(&reply).map_err(|e| e.to_string())?;
            if reply.get("id").and_then(Value::as_u64) != Some(id) {
                continue;
            }
            return if reply.get("ok") == Some(&Value::Bool(true)) {
                Ok(reply.get("result").cloned().unwrap_or(Value::Null))
            } else {
                Err(reply
                    .get("error")
                    .and_then(Value::as_str)
                    .unwrap_or("refused")
                    .to_owned())
            };
        }
    }
}

/// MCP protocol versions this server answers to (the newest is offered
/// when the client asks for another).
const VERSIONS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

/// The MCP tool name of an action.
pub fn tool_name(action: &str) -> String {
    action.replace('.', "_")
}

/// The MCP tools for `actions` (the `editor.actions` result) plus the
/// read tools.
pub fn tools(actions: &Value) -> Vec<Value> {
    let mut out: Vec<Value> = actions
        .as_array()
        .into_iter()
        .flatten()
        .map(|a| {
            let name = a["name"].as_str().unwrap_or_default();
            let mut schema = a["args"].clone();
            if !schema.is_object() {
                schema = json!({"type": "object"});
            }
            json!({
                "name": tool_name(name),
                "title": name,
                "description": a["description"],
                "inputSchema": schema,
                "annotations": {"readOnlyHint": false, "destructiveHint": a["edits_scene"]},
            })
        })
        .collect();
    out.push(json!({
        "name": "editor_state",
        "description": "The editor state: scene path, selection, camera, gizmo, play mode, layout, documents, tools, theme.",
        "inputSchema": {"type": "object", "properties": {}},
        "annotations": {"readOnlyHint": true},
    }));
    out.push(json!({
        "name": "editor_scene",
        "description": "The scene document being edited, as text.",
        "inputSchema": {"type": "object", "properties": {}},
        "annotations": {"readOnlyHint": true},
    }));
    out.push(json!({
        "name": "editor_view",
        "description": "A picture of the editor window (panels and viewport) as a PNG.",
        "inputSchema": {"type": "object", "properties": {
            "width": {"type": "integer", "minimum": 64, "maximum": 4096},
            "height": {"type": "integer", "minimum": 64, "maximum": 4096},
        }},
        "annotations": {"readOnlyHint": true},
    }));
    out
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ALPHABET[(n >> (18 - 6 * i)) as usize & 63] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// The server: answers MCP requests from `backend`.
pub struct Server<B> {
    backend: B,
    /// MCP tool name to action name, from the last tool list.
    names: std::collections::BTreeMap<String, String>,
    shots: u64,
}

impl<B: Backend> Server<B> {
    pub fn new(backend: B) -> Self {
        Self {
            backend,
            names: Default::default(),
            shots: 0,
        }
    }

    fn list(&mut self) -> Result<Vec<Value>, String> {
        let actions = self.backend.query("editor.actions", Value::Null)?;
        self.names = actions
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|a| a["name"].as_str())
            .map(|n| (tool_name(n), n.to_owned()))
            .collect();
        Ok(tools(&actions))
    }

    fn call(&mut self, name: &str, args: Value) -> Result<Value, String> {
        let text = |v: Value| {
            let text = match v {
                Value::String(s) => s,
                Value::Null => "done".into(),
                other => serde_json::to_string_pretty(&other).unwrap_or_default(),
            };
            json!({"content": [{"type": "text", "text": text}], "isError": false})
        };
        match name {
            "editor_state" => self.backend.query("editor.state", Value::Null).map(text),
            "editor_scene" => self.backend.query("editor.scene", Value::Null).map(text),
            "editor_view" => {
                self.shots += 1;
                let path = std::env::temp_dir().join(format!(
                    "quasar-editor-mcp-{}-{}.png",
                    std::process::id(),
                    self.shots
                ));
                let mut shot = json!({"path": path.display().to_string()});
                for key in ["width", "height"] {
                    if let Some(v) = args.get(key) {
                        shot[key] = v.clone();
                    }
                }
                self.backend.query("editor.screenshot", shot)?;
                let png = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()));
                let _ = std::fs::remove_file(&path);
                Ok(
                    json!({"content": [{"type": "image", "data": base64(&png?), "mimeType": "image/png"}], "isError": false}),
                )
            }
            _ => {
                if !self.names.contains_key(name) {
                    self.list()?;
                }
                let action = self
                    .names
                    .get(name)
                    .cloned()
                    .ok_or_else(|| format!("unknown tool {name}"))?;
                let args = if args.is_null() { json!({}) } else { args };
                self.backend
                    .query("editor.do", json!({"action": action, "args": args}))
                    .map(text)
            }
        }
    }

    /// The reply to one JSON-RPC message (`None` for notifications).
    pub fn handle(&mut self, message: &Value) -> Option<Value> {
        let id = message.get("id").cloned()?;
        let params = message.get("params").cloned().unwrap_or(Value::Null);
        let result = match message["method"].as_str().unwrap_or_default() {
            "initialize" => {
                let asked = params["protocolVersion"].as_str().unwrap_or_default();
                let version = VERSIONS
                    .iter()
                    .find(|v| **v == asked)
                    .unwrap_or(&VERSIONS[0]);
                Ok(json!({
                    "protocolVersion": version,
                    "capabilities": {"tools": {"listChanged": false}},
                    "serverInfo": {"name": "quasar-editor", "version": env!("CARGO_PKG_VERSION")},
                    "instructions": "Each tool is one Quasar editor action (undoable with the undo tool). Read editor_state and editor_scene to see the editor; editor_view shows it.",
                }))
            }
            "ping" => Ok(json!({})),
            "tools/list" => self.list().map(|tools| json!({"tools": tools})),
            "tools/call" => {
                let name = params["name"].as_str().unwrap_or_default().to_owned();
                let args = params.get("arguments").cloned().unwrap_or(Value::Null);
                // A refused action is a tool result the model can read,
                // not a protocol error.
                Ok(self.call(&name, args).unwrap_or_else(
                    |e| json!({"content": [{"type": "text", "text": e}], "isError": true}),
                ))
            }
            other => {
                return Some(
                    json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": format!("unknown method {other}")}}),
                );
            }
        };
        Some(match result {
            Ok(r) => json!({"jsonrpc": "2.0", "id": id, "result": r}),
            Err(e) => json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32603, "message": e}}),
        })
    }

    /// Serves until `input` ends.
    pub fn serve(&mut self, input: impl BufRead, mut output: impl Write) -> std::io::Result<()> {
        for line in input.lines() {
            let line = line?;
            if line.trim().is_empty() {
                continue;
            }
            let reply = match serde_json::from_str::<Value>(&line) {
                Ok(message) => self.handle(&message),
                Err(e) => Some(
                    json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": e.to_string()}}),
                ),
            };
            if let Some(reply) = reply {
                writeln!(output, "{reply}")?;
                output.flush()?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn base64_matches_the_standard_alphabet() {
        assert_eq!(super::base64(b""), "");
        assert_eq!(super::base64(b"f"), "Zg==");
        assert_eq!(super::base64(b"fo"), "Zm8=");
        assert_eq!(super::base64(b"foo"), "Zm9v");
        assert_eq!(super::base64(b"foobar"), "Zm9vYmFy");
    }
}
