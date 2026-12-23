//! The MCP server: an agent lists the editor's actions as tools, calls
//! them, and reads the editor back, in process and over remote control.
use quasar_editor::mcp::{Local, Server};
use quasar_editor::{DataSchema, Editor};
use quasar_scene::Scene;
use serde_json::{Value, json};
use std::sync::Arc;

fn editor() -> Editor {
    let mut schema = DataSchema::default();
    schema.components.insert(
        "Transform".into(),
        json!({"translation": [0.0, 0.0, 0.0], "rotation": [0.0, 0.0, 0.0, 1.0], "scale": [1.0, 1.0, 1.0]}),
    );
    let mut e = Editor::new(Scene::new("level"), Arc::new(schema), ".").unwrap();
    // Unsaved work of the tests stays out of the crate's folder.
    e.set_recovery_dir(None);
    e
}

/// Runs a session of JSON-RPC lines and returns the replies by id.
fn session<B: quasar_editor::mcp::Backend>(
    server: &mut Server<B>,
    messages: &[Value],
) -> Vec<Value> {
    let input: String = messages.iter().map(|m| format!("{m}\n")).collect();
    let mut out = Vec::new();
    server.serve(input.as_bytes(), &mut out).unwrap();
    String::from_utf8(out)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

fn call(id: u64, name: &str, arguments: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {"name": name, "arguments": arguments}})
}

fn text(reply: &Value) -> &str {
    reply["result"]["content"][0]["text"].as_str().unwrap()
}

fn agent_session<B: quasar_editor::mcp::Backend>(server: &mut Server<B>) {
    let replies = session(
        server,
        &[
            json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "test", "version": "1"}}}),
            json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
            json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"}),
            call(
                3,
                "node_create",
                json!({"id": "crate", "components": {"Transform": {"translation": [0.0, 0.0, 0.0], "rotation": [0.0, 0.0, 0.0, 1.0], "scale": [1.0, 1.0, 1.0]}}}),
            ),
            call(
                4,
                "transform_translate",
                json!({"ids": ["crate"], "delta": [2.0, 0.0, 0.0]}),
            ),
            call(5, "editor_scene", json!({})),
            call(6, "node_delete", json!({"ids": ["missing"]})),
            call(7, "undo", json!({})),
            call(8, "editor_state", json!({})),
            json!({"jsonrpc": "2.0", "id": 9, "method": "nope"}),
        ],
    );
    // The notification gets no reply.
    assert_eq!(replies.len(), 9, "{replies:#?}");
    assert_eq!(replies[0]["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(replies[0]["result"]["serverInfo"]["name"], "quasar-editor");
    let tools = replies[1]["result"]["tools"].as_array().unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    for expected in [
        "node_create",
        "transform_translate",
        "undo",
        "editor_state",
        "editor_view",
    ] {
        assert!(
            names.contains(&expected),
            "{expected} missing from {names:?}"
        );
    }
    for t in tools {
        assert_eq!(t["inputSchema"]["type"], "object", "{t}");
        let name = t["name"].as_str().unwrap();
        assert!(
            name.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        );
    }
    assert_eq!(replies[2]["result"]["isError"], false, "{}", replies[2]);
    assert_eq!(replies[3]["result"]["isError"], false, "{}", replies[3]);
    assert!(
        text(&replies[4]).contains("[\n            2.0"),
        "{}",
        text(&replies[4])
    );
    // A refused action is a readable tool error, not a protocol error.
    assert_eq!(replies[5]["result"]["isError"], true);
    assert!(
        text(&replies[5]).contains("missing"),
        "{}",
        text(&replies[5])
    );
    let state: Value = serde_json::from_str(text(&replies[7])).unwrap();
    assert_eq!(state["can_redo"], true, "{state}");
    assert_eq!(replies[8]["error"]["code"], -32601);
}

#[test]
fn an_agent_edits_through_mcp_tools() {
    let mut server = Server::new(Local(editor()));
    agent_session(&mut server);
}

#[test]
fn tools_say_whether_they_can_destroy_something() {
    let actions = serde_json::to_value(editor().actions()).unwrap();
    let tools = quasar_editor::mcp::tools(&actions);
    let hints = |name: &str| {
        let tool = tools.iter().find(|t| t["name"] == name).expect(name);
        let on = |hint: &str| tool["annotations"][hint] == true;
        (on("readOnlyHint"), on("destructiveHint"))
    };
    for name in ["doc_list", "asset_references", "node_kinds", "stats"] {
        assert_eq!(hints(name), (true, false), "{name}");
    }
    for name in ["node_create", "node_delete", "transform_translate"] {
        assert_eq!(hints(name), (false, false), "{name}");
    }
    for name in ["asset_delete", "asset_rename", "scene_open", "scene_save"] {
        assert_eq!(hints(name), (false, true), "{name}");
    }
}

/// A play host that notes how long it ran.
#[derive(Clone, Default)]
struct Clock(Arc<std::sync::Mutex<f64>>);

impl quasar_editor::PlayHost for Clock {
    fn start(&mut self, _: &Scene) -> Result<(), String> {
        Ok(())
    }
    fn set_paused(&mut self, _: bool) -> Result<(), String> {
        Ok(())
    }
    fn step(&mut self, _: u64) -> Result<(), String> {
        Ok(())
    }
    fn advance(&mut self, seconds: f64) -> Result<(), String> {
        *self.0.lock().unwrap() += seconds;
        Ok(())
    }
    fn tick(&self) -> u64 {
        0
    }
    fn capture(&mut self) -> Result<Scene, String> {
        Ok(Scene::new("live"))
    }
    fn stop(&mut self) {}
    fn inspect(&mut self, _: &str) -> Option<std::collections::BTreeMap<String, Value>> {
        None
    }
}

/// Input that sends `play` and ends once the game has run for a moment.
struct UntilPlayed {
    first: std::io::Cursor<String>,
    clock: Clock,
}

impl std::io::Read for UntilPlayed {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        let n = std::io::Read::read(&mut self.first, out)?;
        let started = std::time::Instant::now();
        while n == 0 && *self.clock.0.lock().unwrap() < 0.02 {
            if started.elapsed().as_secs() > 10 {
                return Err(std::io::Error::other("the game stood still"));
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        Ok(n)
    }
}

#[test]
fn a_game_goes_on_between_two_calls() {
    let clock = Clock::default();
    let mut editor = editor();
    editor.set_play_host(Some(Box::new(clock.clone())));
    let input = UntilPlayed {
        first: std::io::Cursor::new(format!("{}\n", call(1, "play", json!({})))),
        clock,
    };
    let mut server = Server::new(Local(editor));
    let input = std::io::BufReader::new(input);
    server.serve(input, std::io::sink()).unwrap();
}

#[cfg(feature = "tools")]
#[test]
fn mcp_attaches_to_an_editor_serving_remote_control() {
    use quasar_editor::mcp::Remote;
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let addr = format!("127.0.0.1:{port}");
    let served = {
        let addr = addr.clone();
        std::thread::spawn(move || quasar_editor::serve::serve(editor(), Some(addr), false))
    };
    let mut remote = None;
    for _ in 0..200 {
        if let Ok(r) = Remote::connect(&addr) {
            remote = Some(r);
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
    let mut server = Server::new(remote.expect("the editor listens"));
    agent_session(&mut server);
    // Close the editor.
    let mut stream = std::net::TcpStream::connect(&addr).unwrap();
    use std::io::Write;
    writeln!(stream, "{}", json!({"id": 1, "cmd": "quit"})).unwrap();
    assert_eq!(served.join().unwrap(), 0);
}
