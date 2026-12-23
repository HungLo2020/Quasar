# Scenes (`quasar-scene`)

`quasar-scene` stores authored content: nodes with stable IDs, a hierarchy,
components, asset references and nested scenes (prefabs) with overrides. It
is plain data. The core needs no ECS, window or GPU, so build tools, CLIs and
agents can load, validate and edit scenes headlessly. The optional `ecs`
feature spawns a scene into a `quasar-ecs` world and captures it back.

## Document

```json
{
  "format": 1,
  "schema": 3,
  "name": "dock",
  "metadata": {"music": "night"},
  "nodes": [
    {"id": "player", "name": "Player",
     "components": {"Transform": {"translation": [0, 1, 0]},
                    "Model": {"mesh": {"$asset": "models/player.glb"}}}},
    {"id": "camera", "parent": "player", "components": {"Camera": {"order": 1}}},
    {"id": "crate1", "instance": {"scene": "prefabs/crate.scene.json",
                                  "overrides": {"box:Health.max": 50}}}
  ]
}
```

* `format` is the document format (`Scene::FORMAT`); newer formats are
  refused. `schema` is the game's own version, upgraded by `Migrations`, which
  rewrite the raw JSON one version at a time before parsing.
* Node `id`s are unique within a document and never contain `/` or `:`.
  `parent` names another node of the same document.
* Components are keyed by the name a game registered with `quasar-reflect`
  (for example `Health`), and hold that type's serde JSON.
  A component without fields is `null` or `{}`. A field that the type doesn't
  have is ignored; a game that loads the scene says so on standard error
  (`ecs::unknown_fields` lists them).
* `{"$asset": "path"}` anywhere in a component is an asset reference.
* `instance` expands another scene under the node. Override keys are
  `id:Component.field` for a node of that scene, or `inner/id:...` to reach
  into a scene it instances in turn. `Scene::apply_overrides` writes them into
  the scene that is instanced.
* Unknown fields, on the document or on nodes, are kept and written back, so
  older tools do not drop data from newer ones.
* `Scene::to_text` writes sorted keys with two-space indentation and a final
  newline: saving twice gives the same bytes, and diffs show real changes.

## Validation

`Scene::validate(&resolver)` reports every problem at once: duplicate or
malformed IDs, missing parents, parent cycles (each once), broken asset
references, prefabs that cannot be loaded, prefab cycles and overrides that
name nothing. `validate_with` also reports components the caller does not
know. When a game loads a scene, a field that a component doesn't have, such as
a misspelled one, is a warning on the terminal. Resolvers: `NoAssets`, `MemoryAssets` (tests and tools) and
[`AssetFiles`](asset-management.md), the game's own files.

## Flattening and portable IDs

`Scene::flatten` expands prefabs and applies overrides, outermost last, so an
enclosing scene wins. Each flattened node has a path such as
`crate1/box`: the instance node's ID, then the prefab's node ID. Paths are
relative to the root document, so they stay the same wherever the scene is
loaded and can address saves, network replication and remote-control edits.

## ECS binding (`ecs` feature)

```rust
use quasar_scene::{AssetFiles, Scene, ecs::{instantiate, capture}};

let spawned = instantiate(world, &scene, &AssetFiles::folder("assets"))?;
let player = spawned.entities["player"];
let saved = capture(world, "dock").to_text();
```

`instantiate` refuses a scene with an unregistered component before spawning
anything. Spawned entities get a `SceneId` with their path, a `Name`, and a
`ChildOf` link to their parent. `capture` writes every entity with a
`SceneId` and its registered components back into a flat scene (paths use
`~` in place of `/` as node IDs).

To go from one scene to the next while a game runs, use `Scenes`:
[Going from scene to scene](whole-games.md#going-from-scene-to-scene).

## Headless editing

```
cargo run -p quasar-scene --example scene -- validate dock.scene.json --root assets
cargo run -p quasar-scene --example scene -- flatten  dock.scene.json
cargo run -p quasar-scene --example scene -- get      dock.scene.json player:Transform.translation
cargo run -p quasar-scene --example scene -- set      dock.scene.json camera:Camera.fov 80
cargo run -p quasar-scene --example scene -- fmt      dock.scene.json
```

The same operations are `Scene::get`, `Scene::set`, `validate` and `flatten`
in code, which the editor (#105) uses too.

## Using or bypassing scenes

Scenes are for authored, hand-placed content. Bulk or generated world data
belongs to the world backends.

* **FPS map** (the shooter fixture, Black Ops): the brush geometry, BSP and
  portals live in the game's own map format. A scene holds what a
  designer places on top: spawn points, triggers, script origins and props,
  with prefabs for repeated setups (a guard post with its cover and weapons).
  Entity slots in the 1,024-slot pool are assigned at spawn time, not stored.
* **2D level** (Island Chase): the tile layers stay in
  `quasar-tilemap`'s data; the scene holds the level's objects (player start,
  crystals, enemies, doors) and references the tilemap as an asset
  (`{"$asset": "levels/1.tmx"}`).
* **Voxel world** (the voxel fixture): a scene has the
  [`VoxelWorld`](block-worlds.md) component, which names the block file, the
  terrain and the file with what was built. The blocks themselves are never
  scene nodes. A game with its own chunk storage is free to bypass this and
  use scenes for structures, UI and menu layouts only.
