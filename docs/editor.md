# Editor

`quasar-editor` is Quasar's optional editor. It edits scene documents
(`quasar-scene`) and nothing else needs it: games that never open an
editor never link it.

## Projects: the editor is a binary your game builds

A game made from `templates/game` (copy of `examples/editor-hello`) is a
two-package Cargo workspace:

```text
mygame/
  Cargo.toml          workspace, default-members = ["game"]
  .cargo/config.toml  alias: cargo editor = run -p mygame-editor --
  quasar.toml         name, main_scene, assets
  game/               library (the game's Plugin) + game binary; never names the editor
  editor/             fn main() { quasar::editor::run(mygame::HelloGame) }
  scenes/  assets/
```

`cargo editor` builds and opens the editor; nothing is installed. The
editor builds the game's plugin into an app that never runs and reads the
types it registered with `quasar-reflect`, so scene values are checked
against the game's real Rust types. `cargo build --release` builds only the
game, which never compiles `quasar-editor`. The editor binary has every
subcommand of the generic `quasar-editor` below, takes its defaults from
`quasar.toml` (found in the working directory or above, or
`QUASAR_PROJECT`), and adds `schema` (the game's components and defaults as
a data schema) and `project`. Build times are in
[measurements/editor-build.md](measurements/editor-build.md): the editor
relinks in about 1.4 s after a game change.

## One command list, three front ends

Every change is an `EditCommand`, one JSON object:

```json
{"op":"add_node","id":"lamp","parent":"arena"}
{"op":"set_component","id":"lamp","component":"Light","value":{"color":[1.0,1.0,1.0],"range":8.0,"cookie":""}}
{"op":"set_field","address":"lamp:Light.range","value":14.5}
{"op":"set_field","address":"lamp:Light.cookie","value":{"$asset":"textures/lamp_cookie.png"}}
{"op":"set_instance","id":"crate","scene":"props/crate.scene.json"}
```

Commands: `add_node`, `remove_node` (with its subtree), `reparent`,
`rename`, `set_component`, `remove_component`, `set_field`
(`node:Component.field.path`), `set_instance` (prefab), `set_override`
(prefab override `child:Component.field`), `set_metadata`.

An `EditSession` applies them with undo and redo. A refused command
changes nothing. After every accepted command the scene is valid: IDs
unique and without `/` or `:`, parents present and acyclic, components
known to the schema and deserializable, asset references and prefabs
resolvable.

* **Editor shell** (`EditorShell`, on `quasar-ui`): toolbar (undo, redo,
  save, delete, add node), hierarchy, inspector (name, parent, one text
  field per component field, add component), asset browser ("use asset"
  writes a reference into the last focused field, or instances a scene
  asset on the selected node) and a viewport cell the host draws into.
  Each click or Enter becomes a command on the session; `issued()` is the
  list. It owns no window, so tests drive it with `UiInput`.
* **Command line**:

  ```text
  quasar-editor apply --commands level.commands --new level --out level.scene.json \
      --schema schema.json --assets assets
  quasar-editor show --scene level.scene.json
  quasar-editor inspect --scene level.scene.json --node lamp
  ```

  A command list is one JSON command per line (`#` comments allowed).
* **Remote control** (feature `tools`): `app.add_editor(EditorDocument {..})`
  registers `editor.apply` (one command or an array), `editor.undo`,
  `editor.redo`, `editor.scene`, `editor.history`, `editor.hierarchy`,
  `editor.inspect`, `editor.save`, and console commands `node.add`,
  `node.remove`, `node.set`, `edit.undo`, `edit.redo`, `edit.save`.

The phase 6 gate (`tests/gate.rs`) builds a fixture level by clicking and
typing in the headless shell, checks the shell issued exactly
`tests/fixture/level.commands`, and checks that `quasar-editor apply` on
that file writes a byte-identical scene file. `tests/remote.rs` does the
same through remote control.

## Schemas

* `TypeRegistry` (from `quasar-reflect`): the game's registered
  components; values must deserialize as the Rust type, exactly as they
  will when the scene is instantiated. Registered defaults feed "add
  component".
* `DataSchema`: `{"components": {"Name": default}}`, values checked to
  have the default's shape. Tools without the game's Rust types (the
  command line) use it.
* `OpenSchema`: anything goes.

## Windowed editor

With feature `gui`, `quasar-editor gui --scene level.scene.json --schema
schema.json --assets assets` opens a window: the shell drawn with
`quasar-render-2d` and a top-down schematic of every node with a
`Transform.translation` (click a marker to select its node). Save writes
the scene file. `quasar-editor screenshot --scene ... --out editor.png
[--select ID]` renders the same view offscreen. Games embedding the shell
draw their own scene into `ShellOutput::viewport` instead.
