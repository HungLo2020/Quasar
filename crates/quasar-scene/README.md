# quasar-scene

Reads, checks, edits and writes the scene files of [Quasar](../../README.md):
entities with their components as JSON, with prefabs and overrides. The core needs no ECS
or window, so build tools can use it.

```rust
use quasar_scene::{NoAssets, Scene};
use serde_json::json;

let scene = Scene::builder("arena")
    .node("floor", |node| node.component("Mesh", json!({ "shape": "cube" })))
    .node("lamp", |node| node.parent("floor").component("Light", json!({})))
    .build();
scene.validate(&NoAssets)?;
assert_eq!(Scene::from_text(&scene.to_text())?, scene);
```

```toml
quasar-scene = { git = "https://github.com/HungLo2020/Quasar" }
```

| Feature | Adds |
|---|---|
| `ecs` | Spawning a scene into a `quasar-ecs` world, and capturing one |
| `tools` | [Remote control](../../docs/tools.md) queries that inspect the scene of a running game |

There is a command-line tool too:
`cargo run -p quasar-scene --example scene -- validate FILE`.

Guide: [Scene files](../../docs/scenes.md)
