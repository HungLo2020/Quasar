# quasar-editor

The editor of the [Quasar](../../README.md) game engine: scenes, prefabs, tile
maps, materials, code and play mode in one window. Everything it does is also a
named action for the command line, scripts, remote control and AI agents. Games
never need it, and everything it saves is readable text.

To use it, install the program and create a project:

```sh
cargo install --locked --git https://github.com/HungLo2020/Quasar --features gui quasar-editor
quasar-editor new mygame
cd mygame
cargo editor
```

As a library, it makes checked and undoable changes to scene files:

```rust
use quasar_editor::{EditCommand, EditSession, OpenSchema};
use quasar_scene::{NoAssets, Scene};
use serde_json::json;

let mut session = EditSession::new(Scene::new("level"), OpenSchema, NoAssets).unwrap();
session.apply(EditCommand::AddNode { id: "lamp".into(), parent: None, name: String::new() }).unwrap();
session.apply(EditCommand::SetField { address: "lamp:Light.range".into(), value: json!(8) }).unwrap();
session.undo().unwrap();
assert_eq!(session.scene().get("lamp:Light.range"), None);
```

```toml
quasar-editor = { git = "https://github.com/HungLo2020/Quasar" }
```

| Feature | |
|---|---|
| `gui` | The window, screenshots and the project launcher |
| `tools` | Remote control and play mode, and the sprite sheet, particle and material tools. Part of `gui` |
| `sound` | Listen to sound files while editing |
| `tilemap`, `voxel`, `terrain`, `content`, `animation` | Tools for each kind of content. `domain-tools` turns on all five |

In the `quasar` crate these are `editor`, `editor-gui` and `editor-tools`.

Guides: [Editor](../../docs/editor.md), [Scripting the
editor](../../docs/editor-automation.md)
