# Scene files

A scene file describes a part of the game: its entities, their hierarchy and
their components. It is JSON, usually written by the [editor](editor.md) and
easy to edit by hand or from a script. To open scenes while the game runs, see
[Scenes, levels and saves](whole-games.md).

## Format

```json
{
  "format": 1,
  "name": "dock",
  "nodes": [
    {
      "id": "player",
      "name": "Player",
      "components": {
        "Transform": { "translation": [0, 1, 0] },
        "Mesh": { "shape": { "model": "models/player.glb" } }
      }
    },
    {
      "id": "camera",
      "parent": "player",
      "components": {
        "Transform": { "translation": [0, 2, 6] },
        "Camera": { "projection": { "kind": "perspective", "fov_y": 60 } }
      }
    },
    {
      "id": "crate-1",
      "components": { "Transform": { "translation": [3, 0, 0] } },
      "instance": {
        "scene": "prefabs/crate.scene.json",
        "overrides": { "box:Mesh.color": [0.8, 0.2, 0.2, 1] }
      }
    }
  ]
}
```

- `format` is the version of the file format. Quasar refuses files with a newer
  one.
- `id` identifies a node within the file. It must be unique and can't contain
  `/` or `:`. `parent` is the `id` of another node, and `name` is an optional
  name that other nodes can refer to. It becomes the entity's `Name` component.
- `components` uses the names that the types are registered under. For your own
  components, that is the name of the type once you have [registered
  it](components.md#your-own-components). Fields you leave out get their default
  value. A component without any fields, such as `Persistent`, `Keep` or
  `KeepsAwake`, is written `"Persistent": null` or `{}`. A field that the component
  doesn't have is ignored, and the game prints a warning about it.
- `schema` and `metadata` are optional and belong to your game: a version number
  for [migrations](#changing-your-components), and any JSON you like.

Unknown fields are kept when the file is saved. Saving always produces the same
key order and indentation, so version control shows only what changed.

## Prefabs

Any scene can be placed inside another one with `instance`. The nodes of the
prefab become children of the node that has the `instance`.

`overrides` changes values in this copy only. A key has the form
`node:Component.field`. To reach into a prefab inside the prefab, put the path
in front: `inner/node:Component.field`. The component must already exist in the
prefab. Fields and objects on the way that aren't there yet are made, but a list
doesn't grow: `box:Transform.translation.7` is a mistake, and the scene doesn't load.
If both levels override the same value, or the outer one a value around it, the outer
scene wins.

### Placing a prefab from code

`spawn_prefab` places a scene file in the running game, for example an arrow
that is shot or a creature that wakes up:

<!-- sample: #[derive(Component)] struct Bow; #[derive(Component)] struct Flying; -->
```rust
fn shoot(mut commands: Commands, bow: Single<&GlobalTransform, With<Bow>>) {
    let at = Transform::from_translation(bow.translation());
    commands.spawn_prefab("prefabs/arrow.scene.json", at).insert(Flying);
}
```

You get the prefab's top node as the entity, with its own transform applied after
yours, so you can add components, make it a child or despawn it. A prefab with
several top nodes gets one entity above them. The file is read once. The entity
belongs to no scene and stays until you despawn it.

### Paths of nodes

The nodes of a prefab are addressed by their path, such as `crate-1/box`. The
path is the same wherever the scene is loaded, so it can be used in code, for
example with `SceneReady::node("crate-1/box")`.

## Validation

`Scene::validate` reports every problem in a scene at once: duplicate IDs,
missing parents, cycles, prefabs that can't be loaded and overrides without a
target, or with one that can't be written. It also checks that files exist where a component of yours stores a
reference as `{ "$asset": "path" }`. The built-in components store plain paths,
which are not checked.

From a checkout of Quasar, the same is available on the command line:

```sh
cargo run -p quasar-scene --example scene -- validate dock.scene.json --root assets
cargo run -p quasar-scene --example scene -- flatten dock.scene.json --root assets
cargo run -p quasar-scene --example scene -- get dock.scene.json player:Transform.translation
cargo run -p quasar-scene --example scene -- set dock.scene.json camera:Camera.projection.fov_y 80
cargo run -p quasar-scene --example scene -- fmt dock.scene.json
```

`flatten` lists all nodes and their components, including those of prefabs. These commands don't know
your game's components. To check those too, run the game for one tick, which
loads its scene and fails if a component can't be read: `cargo run -- --ticks 1`
in a project made from a template.

## Changing your components

A new field with a `#[serde(default)]` needs no change to existing files. If you
rename something or change its meaning, increase `schema` and add a migration
that edits the JSON before it is read:

```rust
use quasar::scene::Migrations;

let migrations = Migrations::new().step(0, |scene| {
    // Speed became Walker in schema 1.
    for node in scene["nodes"].as_array_mut().into_iter().flatten() {
        if let Some(speed) = node["components"].as_object_mut().and_then(|c| c.remove("Speed")) {
            node["components"]["Walker"] = serde_json::json!({ "speed": speed });
        }
    }
});
app.add_plugins(ScenesPlugin::new("scenes").with_migrations(migrations));
```

## Scenes in code

The format is implemented in the `quasar-scene` crate, which works without an
ECS, window or GPU. Build tools can use it to read, check and write scenes:

```rust
use quasar::scene::{AssetFiles, Scene};
use serde_json::json;

let mut scene = Scene::builder("arena")
    .node("floor", |node| node.component("Mesh", json!({ "shape": "cube" })))
    .node("lamp", |node| node.parent("floor").component("Light", json!({})))
    .build();
scene.set("floor:Mesh.color", json!([0.2, 0.2, 0.2, 1]));
if let Err(problems) = scene.validate(&AssetFiles::folder("assets")) {
    eprintln!("{problems}");
}
std::fs::write("arena.scene.json", scene.to_text())?;
```

With the `ecs` feature, `ecs::instantiate` spawns a scene into a world and
`ecs::capture` writes a world back to a scene:

```rust
use quasar::scene::{AssetFiles, Scene, ecs};

let world = app.world_mut();
let scene = Scene::from_text(&std::fs::read_to_string("scenes/dock.scene.json")?)?;
let spawned = ecs::instantiate(world, &scene, &AssetFiles::folder("assets"))?;
let player = spawned.entities["player"];
let copy = ecs::capture(world, "dock").to_text();
```

Every spawned entity has a `SceneId` with its path. If the scene contains a
component that isn't registered, `instantiate` returns an error and spawns
nothing. In a captured scene, prefabs are flattened and the `/` in their node
paths becomes `~`.

Scene files are meant for content that someone places by hand. Terrain, tile
maps and blocks have files of their own, and a scene only refers to them, for
example through [`VoxelWorld`](block-worlds.md) or [`TileMap`](tile-worlds.md).
