# mygame

A game made from Quasar's project template.

| Task | Command |
| --- | --- |
| Run the game | `cargo run` |
| Open the editor | `cargo editor` |
| Use the editor without a window | `cargo editor show`, `cargo editor apply --commands edits.commands --scene scenes/main.scene.json`, `cargo editor schema` |
| Build the finished game | `cargo editor build`, or `cargo build --release` and copy `target/release/mygame`, `assets/` and `scenes/` into one folder. That folder runs anywhere; the editor is not in it |
| Check a scene, see it | `cargo run -- --ticks 1`, `cargo run -- --screenshot shot.png` |
| Play from a script or an AI agent | `cargo run -- --remote 127.0.0.1:7777` (add `--headless` for no window) |
| List every option | `cargo run -- --help` |

* `game/` is the game: `src/lib.rs` exports the game's plugin, `src/main.rs`
  runs it in a window. Components live in `src/components/` and systems in
  `src/systems/`, one per file; the editor's Code menu writes new ones. It
  never depends on the editor.
* `editor/` is this game's editor, compiled by Cargo like any other binary:
  nothing to install. It links the game library, so it knows the game's
  component types.
* `quasar.toml` names the main scene and the asset folder.
* The scene is made of components: drawn ones (`Mesh`, `Light`,
  `Animation`...), physics (`Body`, `Collider`, `Character`...), `Sound` and the
  on-screen UI (`UiPanel`, `UiButton`...). The guide is
  <https://hunglo2020.github.io/Quasar/components/>. `src/lib.rs` adds their
  plugins; take out what the game does not use for a faster build.
* The editor is never required. Scenes are plain JSON files under `scenes/`
  that the game loads itself, `quasar.toml` is plain settings, and the rest
  is Rust: change any of it by hand, with a script or with an AI agent.
  Everything the editor does is also a command (`cargo editor actions`).

To start a new game, run `quasar-editor new PATH` (or use the launcher that
`quasar-editor` opens outside a project); it copies this template and
renames it. By hand: copy this folder and rename `mygame` in the two
`Cargo.toml` files, `quasar.toml`, `.cargo/config.toml` and the sources.
