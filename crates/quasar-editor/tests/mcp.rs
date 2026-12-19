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
    Editor::new(Scene::new("level"), Arc::new(schema), ".").unwrap()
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
