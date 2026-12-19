# mygame

A game made from Quasar's project template.

| Task | Command |
| --- | --- |
| Run the game | `cargo run` |
| Open the editor | `cargo editor` |
| Use the editor without a window | `cargo editor show`, `cargo editor apply --commands edits.commands --scene scenes/main.scene.json`, `cargo editor schema` |
| Build the shipped game | `cargo build --release` (the editor is never built) |

* `game/` is the game: `src/lib.rs` exports the game's plugin, `src/main.rs`
  runs it. It never depends on the editor.
* `editor/` is this game's editor, compiled by Cargo like any other binary:
  nothing to install. It links the game library, so it knows the game's
  component types.
* `quasar.toml` names the main scene and the asset folder.
* Scenes are plain JSON files under `scenes/` that the game loads itself;
  the editor is never required.

To start a new game, copy this folder and rename `mygame` in the two
`Cargo.toml` files, `quasar.toml`, `.cargo/config.toml` and the sources.
