# quasar-scene

Versioned scene documents.

A `Scene` is portable data: nodes with stable authoring IDs, a
hierarchy, components as typed values keyed by registered name, asset
references, nested scenes (prefabs) with overrides, and caller metadata.
It does not require an ECS, a window or a renderer; the optional `ecs`
feature instantiates scenes into a `quasar-ecs` world through
`quasar-reflect` and captures them back.

* **Format**: JSON with sorted keys and two-space indentation
  (`Scene::to_text`), so saves are deterministic and diff cleanly.
* **Forward compatibility**: unknown fields on the document and on nodes
  are kept and written back unchanged.
* **Versions**: `Scene::FORMAT` is the document format; games add their
  own schema version and `Migrations` that rewrite raw JSON before it is
  parsed.
* **Asset references** are `{"$asset": "path"}` values anywhere inside a
  component; `Scene::validate` checks them against an `AssetResolver`.
* **Prefabs**: a node with `instance` expands another scene under it.
  Overrides are keyed by `child/path` IDs relative to the instance and a
  `Component.field` path. `Scene::flatten` expands everything into
  `FlatNode`s whose IDs are `instance/child` paths, so IDs stay portable.
  `Scene::apply_overrides` writes an instance's changes into the prefab.

```rust
use quasar_scene::{Scene, NoAssets};
use serde_json::json;

let scene = Scene::builder("level")
    .node("player", |n| n.component("Transform", json!({"translation": [0, 1, 0]})))
    .node("camera", |n| n.parent("player").component("Camera", json!({"order": 1})))
    .build();
let text = scene.to_text();
let back = Scene::from_text(&text).unwrap();
assert_eq!(back, scene);
assert!(back.validate(&NoAssets).is_ok());
```

## Using it

```toml
[dependencies]
quasar-scene = { git = "https://github.com/HungLo2020/Quasar" }
```

Add `tag = "vX.Y.Z"` to pin a release. Through the `quasar` umbrella crate it is the `scene` feature (`quasar::scene`).

Guide: [Scenes](../../docs/scenes.md). All crates: [docs/crates.md](../../docs/crates.md).
