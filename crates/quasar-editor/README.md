# quasar-editor

Quasar's optional editor.

Every scene change is an `EditCommand`: validated against a
`Schema` (the game's registered components) and the asset tree, and
undoable through an `EditSession`. Three front ends send the same
commands:

* the **editor shell** (`EditorShell`): hierarchy, inspector, asset
  browser, toolbar and a viewport cell, built on `quasar-ui` and drawn by
  the host (headless in tests);
* the **command line** (`quasar-editor apply`): a command list, one JSON
  command per line, applied to a scene file;
* **remote control** (feature `tools`, `remote::EditorExt`): the
  `editor.*` queries and console commands for agents and scripts.

Feature `gui` adds the windowed editor: the dockable
`workbench::Workbench` (scene tree, viewport with gizmos, inspector,
assets, console, history) where every gesture is one `EditorAction`,
plus offscreen screenshots. Panels for sprite sheets, materials and particle effects
come with `tools`, for tile maps with `tilemap`, and `sound` lets you listen to
sound files ([all of them](../../docs/editor.md#plugins-and-domain-tools)).

The editor is never required: everything it saves is readable text (Rust,
JSON, TOML), and a project made in it builds, runs and is edited without it.

A level built in the shell and the same command list replayed on the
command line produce byte-identical scene files.

```rust
use quasar_editor::{EditCommand, EditSession, OpenSchema};
use quasar_scene::{NoAssets, Scene};
use serde_json::json;

let mut session = EditSession::new(Scene::new("level"), OpenSchema, NoAssets).unwrap();
session.apply(EditCommand::AddNode { id: "lamp".into(), parent: None, name: String::new() }).unwrap();
session.apply(EditCommand::SetField { address: "lamp:Light.range".into(), value: json!(8) }).unwrap();
assert_eq!(session.scene().get("lamp:Light.range"), Some(&json!(8)));
session.undo().unwrap();
assert_eq!(session.scene().get("lamp:Light.range"), None);
```

## Using it

```toml
[dependencies]
quasar-editor = { git = "https://github.com/HungLo2020/Quasar" }
```

Add `tag = "vX.Y.Z"` to pin a release. Through the `quasar` umbrella crate it is the `editor` feature (`quasar::editor`).

Guide: [Editor](../../docs/editor.md). All crates: [docs/crates.md](../../docs/crates.md).
