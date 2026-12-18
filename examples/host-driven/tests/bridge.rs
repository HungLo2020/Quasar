//! The host-driven game exposes its legacy storage to tools while its own
//! loop drives the runtime.

use host_driven::*;
use quasar_tools::RemoteControl;
use serde_json::{Value, json};

fn ask(app: &mut quasar_runtime::App, name: &str, args: Value) -> Result<Value, String> {
    let line = json!({"cmd": "query", "name": name, "args": args}).to_string();
    let reply: Value =
        serde_json::from_str(&RemoteControl::handle_now(app.world_mut(), &line)).unwrap();
    if reply["ok"] == json!(true) {
        Ok(reply["result"].clone())
    } else {
        Err(reply["error"].as_str().unwrap_or("").to_owned())
    }
}

#[test]
fn the_host_loop_drives_one_runtime_frame_per_iteration() {
    let mut app = build_app(None);
    run(&mut app, 30);
    let world = app.world();
    assert_eq!(world.resource::<LegacyTime>().0, 30);
    assert_eq!(world.resource::<quasar_runtime::Clock>().tick(), 30);
    assert_eq!(world.resource::<ChunkTable>().chunks.len(), 25);
}

#[test]
fn tools_read_and_edit_legacy_storage() {
    let mut app = build_app(None);
    run(&mut app, 22);
    let stores = ask(&mut app, "legacy.stores", json!({})).unwrap();
    assert_eq!(stores[0]["name"], "chunks");
    assert_eq!(stores[0]["records"], 25);
    assert_eq!(stores[1]["records"], 3);
    assert_eq!(stores[1]["name"], "gentities");

    // Keys come in slot order.
    let keys = ask(&mut app, "legacy.keys", json!({"store": "gentities"})).unwrap();
    assert_eq!(keys["keys"], json!([0, 1, 2]));
    let page = ask(
        &mut app,
        "legacy.keys",
        json!({"store": "chunks", "offset": 3, "limit": 2}),
    )
    .unwrap();
    assert_eq!(page["total"], 25);
    assert_eq!(page["keys"].as_array().unwrap().len(), 2);

    let player = ask(
        &mut app,
        "legacy.get",
        json!({"store": "gentities", "key": 0}),
    )
    .unwrap();
    assert_eq!(player["classname"], "player");
    assert!((player["origin"][0].as_f64().unwrap() - 17.6).abs() < 1e-3);

    // Edit a field through the inspector path; the game sees it.
    let edited = ask(
        &mut app,
        "legacy.set",
        json!({"store": "gentities", "key": 1, "path": "health", "value": 5}),
    )
    .unwrap();
    assert_eq!(edited["health"], 5);
    assert_eq!(
        app.world().resource::<Gentities>().slots[1]
            .as_ref()
            .unwrap()
            .health,
        5
    );
    // The next legacy frame frees slot 1; G_Spawn reuses it at frame 30.
    run(&mut app, 1);
    assert!(app.world().resource::<Gentities>().slots[1].is_none());
    run(&mut app, 7);
    assert_eq!(
        app.world().resource::<Gentities>().slots[1]
            .as_ref()
            .unwrap()
            .spawned_at,
        30
    );

    // Errors are reported, not panics.
    assert!(
        ask(
            &mut app,
            "legacy.set",
            json!({"store": "chunks", "key": [0, 0], "path": "seed", "value": 1})
        )
        .unwrap_err()
        .contains("read-only")
    );
    assert!(
        ask(&mut app, "legacy.get", json!({"store": "nope", "key": 0}))
            .unwrap_err()
            .contains("no legacy store")
    );
    assert!(
        ask(
            &mut app,
            "legacy.set",
            json!({"store": "gentities", "key": 0, "path": "origin.9", "value": 1})
        )
        .unwrap_err()
        .contains("out of range")
    );
}

#[test]
fn engine_streaming_matches_the_legacy_chunk_table() {
    let mut app = build_app(None);
    for _ in 0..8 {
        run(&mut app, 10);
        let audit = ask(
            &mut app,
            "legacy.audit",
            json!({"store": "chunks", "level": "overworld"}),
        )
        .unwrap();
        assert_eq!(audit["matches"], true, "{audit}");
    }
    let cells = ask(&mut app, "legacy.cells", json!({"store": "chunks"})).unwrap();
    assert_eq!(cells.as_array().unwrap().len(), 25);
    // A change only the legacy side makes shows up in the audit.
    app.world_mut().resource_mut::<ChunkTable>().chunks.insert(
        (999, 999),
        ChunkRecord {
            loaded_at: 0,
            seed: 0,
        },
    );
    let audit = ask(&mut app, "legacy.audit", json!({"store": "chunks"})).unwrap();
    assert_eq!(audit["extra"], json!([[999, 0, 999]]));
}
