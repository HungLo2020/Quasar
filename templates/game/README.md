# mygame

A game made from Quasar's project template.

| Task | Command |
| --- | --- |
| Run the game | `cargo run` |
| Open the editor | `cargo editor` |
| Use the editor without a window | `cargo editor show`, `cargo editor apply --commands edits.commands --scene scenes/main.scene.json`, `cargo editor schema` |
| Build the shipped game | `cargo build --release` (the editor is never built) |

* `game/` is the game: `src/lib.rs` exports the game's plugin, `src/main.rs`
  runs it in a window. Components live in `src/components/` and systems in
  `src/systems/`, one per file; the editor's Code menu writes new ones. It
  never depends on the editor.
* `editor/` is this game's editor, compiled by Cargo like any other binary:
  nothing to install. It links the game library, so it knows the game's
  component types.
* `quasar.toml` names the main scene and the asset folder.
* The scene's `Camera`, `Mesh`, `Sprite`, `Light` and `Text` components are
  drawn by Quasar's standard renderer (`game/src/render.rs`), in the game
  and in the editor's viewport.
* Scenes are plain JSON files under `scenes/` that the game loads itself;
  the editor is never required.

To start a new game, run `quasar-editor new PATH` (or use the launcher that
`quasar-editor` opens outside a project); it copies this template and
renames it. By hand: copy this folder and rename `mygame` in the two
`Cargo.toml` files, `quasar.toml`, `.cargo/config.toml` and the sources.
