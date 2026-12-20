# Editor Hello

The project template (`templates/game`) as a workspace member: a small game
on the `quasar` umbrella crate and its own editor binary. CI uses it to test
the editor end to end.

| Task | Command (from the repository root) |
| --- | --- |
| Run the game | `cargo run -p editor-hello` |
| Run it headless for 20 ticks | `cargo run -p editor-hello -- --ticks 20` |
| Open the editor | `cargo run -p editor-hello-editor` |
| Measure editor relinking | `python3 tools/editor_relink.py` |

* `game/` (`editor-hello`) is the game: `src/lib.rs` exports its plugin,
  `src/main.rs` loads `scenes/main.scene.json` and shows it in a window,
  `src/components/` and `src/systems/` hold one component or system per file.
  It never depends on the editor.
* `editor/` (`editor-hello-editor`) is the game's editor:
  `quasar::editor::run` with the game's plugin, so the editor knows the
  game's component types.
* `quasar.toml` names the main scene, the asset folder and how the editor
  plays the game as a separate process.
* `budgets.json` holds the editor's time and memory budgets
  (`python3 tools/check_budgets.py --only editor-hello-editor`).

Guide: [Editor](../../docs/editor.md). All examples: [docs/examples.md](../../docs/examples.md).
