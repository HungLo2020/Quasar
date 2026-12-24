# Scripting the editor

Everything the [editor](editor.md) does is a named action with JSON arguments.
This page shows how to perform those actions from the command line, a script or an
AI agent, and how to add your own.

You don't need any of this to change a project. Scenes, tile maps and settings are
text files that a script can write directly. The editor's actions add checks
against your game's Rust types, undo, and operations such as painting tiles or
renaming an asset together with everything that refers to it.

The commands here use `cargo editor`, which works in every
[project](editor.md#creating-a-project). They need no window except where noted.

## Actions

An action has a name and arguments:

```json
{"action": "node.add", "args": {"kind": "crate", "at": [2, 0, 0], "id": "crate1"}}
{"action": "transform.translate", "args": {"ids": ["crate1"], "delta": [0, 1, 0]}}
{"action": "scene.save"}
```

`cargo editor actions` prints all of them with a description and a JSON Schema for
the arguments. The most useful ones:

| Actions | |
|---|---|
| `node.kinds`, `node.add`, `node.create` | List and add the ready-made nodes of the Add menu, or add a node from components |
| `node.delete`, `node.duplicate`, `node.reparent`, `node.rename` | Change the tree |
| `edit` | One change to the scene, see [Edit commands](#edit-commands) |
| `transform.translate`, `transform.rotate`, `transform.scale`, `node.drop` | Move nodes |
| `prefab.save`, `prefab.open`, `prefab.apply`, `prefab.unpack` | Prefabs |
| `asset.instance`, `asset.references`, `asset.rename`, `asset.delete` | Add an asset to the scene, find its uses, rename it everywhere |
| `scene.open`, `scene.save`, `undo`, `redo` | |
| `play`, `play.input`, `pause`, `step`, `stop` | [Play the scene](#playing-the-game) |
| `code.component.new`, `code.system.new`, `code.field.add` | Write Rust code |
| `code.read`, `code.write`, `code.search`, `build.check`, `build.game` | Work on code and build it |
| `screenshot` | Save a picture of the editor's window |
| `tilemap.*`, `sprites.*`, `particles.*`, `material.*`, `voxel.*`, `terrain.*`, `content.*`, `timeline.*` | The tools for each kind of asset. Listed when the project has the [feature](editor.md#assets) |

Actions with an `ids` or `id` argument use the current selection if you leave it
out. Asset paths are relative to the asset folder.

In the editor's Console and command palette, and in keyboard shortcuts, you can
write the short form: `transform.translate ids=crate1 delta=[0,1,0]`. The Console
also shows the action behind every click and drag, which is the quickest way to
find the one you want.

## Running a script

`run` performs the actions of a file, one JSON object per line, and saves the scene
if it changed. Lines that start with `#` are comments.

```sh
cargo editor run build_level.actions                                 # changes the main scene
cargo editor run build_level.actions --scene scenes/cave.scene.json
cargo editor run build_level.actions --new cave --out scenes/cave.scene.json
```

It stops at the first action that fails and names its number. The scene file is only
written at the end, or by `scene.save`, which needs a `path` in a scene made with
`--new`. Changed tile maps and other assets need a `doc.save` in the script.

Actions don't overwrite work by accident. Saving over another existing file needs
`"replace": true`, and over a change by another program `"force": true`. `scene.open`
and `scene.new` need `"discard": true` while the scene has unsaved changes.

This script makes a tile map in a 2D project, opens it and paints a floor:

```json
{"action": "tilemap.new", "args": {"path": "maps/tower.tilemap.json", "image": "maps/tiles.png", "tile_width": 16, "tile_height": 16}}
{"action": "doc.open", "args": {"path": "maps/tower.tilemap.json"}}
{"action": "tilemap.fill", "args": {"from": [0, 10], "to": [30, 12], "gid": 1}}
{"action": "doc.save"}
```

## Edit commands

An edit command is one change to a scene. The `edit` action performs one, and
`apply` runs a file of them:

```json
{"op": "add_node", "id": "lamp"}
{"op": "set_component", "id": "lamp", "component": "Light", "value": {"kind": "point", "range": 8}}
{"op": "set_field", "address": "lamp:Light.range", "value": 14.5}
```

```sh
cargo editor apply --commands lamp.commands --scene scenes/main.scene.json
```

`--out` writes to another file, `--new NAME` starts from an empty scene, and
`--commands -` reads from standard input. If any command fails, nothing is written.

These commands place a prefab and change the color of the node `lid` in it. The prefab's
file has to exist:

```json
{"op": "add_node", "id": "crate1"}
{"op": "set_instance", "id": "crate1", "scene": "prefabs/crate.scene.json"}
{"op": "set_override", "id": "crate1", "key": "lid:Mesh.color", "value": [1, 0, 0, 1]}
```

The commands are `add_node`, `remove_node`, `reparent`, `order`, `set_id`, `rename`,
`set_component`, `remove_component`, `set_field`, `set_instance`, `set_override`,
`set_metadata` and `batch`.

Every command is checked before it applies: IDs are unique, parents and assets
exist, and values have the right type for your Rust components. **A misspelled field
name is not an error**; it is saved and the game ignores it. `cargo editor schema`
prints the correct names.

From Rust, `quasar-editor` has the same thing as a library:

```rust
use quasar_editor::{EditCommand, EditSession, OpenSchema};
use quasar::scene::{NoAssets, Scene};

let mut session = EditSession::new(Scene::new("level"), OpenSchema, NoAssets)?;
for command in EditCommand::parse_lines(r#"{"op": "add_node", "id": "lamp"}"#)? {
    session.apply(command)?;
}
session.undo()?;
std::fs::write("level.scene.json", session.scene().to_text())?;
```

## Other commands

| `cargo editor ...` | |
|---|---|
| `show [--scene FILE]` | Print the scene tree |
| `inspect --node ID [--scene FILE]` | Print the fields of a node |
| `actions` | Print all actions |
| `schema [--out FILE]` | Print the components of the game with their defaults, allowed values and required fields |
| `screenshot --out PNG [--select ID]` | Draw the editor's window to a file. Needs a GPU or a software driver, but no display |
| `build [--out DIR]` | [Build the finished game](editor.md#building-the-finished-game) |
| `gui [--scene FILE] [--remote ADDR]` | Open the window, which is also what no command does |
| `serve --remote ADDR` | Run without a window and take [remote control](#remote-control) |
| `mcp` | Serve [AI agents](#ai-agents) |

The generic `quasar-editor` program has the same commands but doesn't know your
game's components, so it accepts any component with any value. Use the project's own
`cargo editor` to have them checked. `--schema FILE` makes the generic program check
against the output of `cargo editor schema`.

## AI agents

`cargo editor mcp` is a [Model Context Protocol](https://modelcontextprotocol.io)
server on standard input and output. Add it to an MCP client like this:

```json
{
  "mcpServers": {
    "mygame-editor": {
      "command": "cargo",
      "args": ["editor", "mcp"],
      "cwd": "/path/to/mygame"
    }
  }
}
```

Every action is a tool, with `_` in place of `.` (`transform_translate`).
`editor_state` and `editor_scene` read the editor and the scene, and `editor_view`
returns a picture of the window. An action that fails returns its error as text, so
the agent can correct itself.

By default the agent gets an editor of its own on the main scene and has to save
with `scene_save`. To work in the window you have open, start both with the same
address:

```sh
cargo editor gui --remote 127.0.0.1:7878
cargo editor mcp --remote 127.0.0.1:7878
```

Agents that prefer files and a shell can edit the project directly and check the
result with `cargo run -- --ticks 1` and `--screenshot`.

## Remote control

An editor started with `gui --remote ADDR` or `serve --remote ADDR` accepts requests
over TCP, one JSON object per line, in the same protocol as a [running
game](tools.md):

```json
{"id": 1, "cmd": "query", "name": "editor.do", "args": {"action": "select", "args": {"ids": ["lamp"]}}}
```

The reply is `{"id": 1, "ok": true, "result": ...}` or `{"id": 1, "ok": false,
"error": "..."}`.

| Query | `args` | Returns |
|---|---|---|
| `editor.do` | An action, or an array of them | The result of each |
| `editor.actions` | | All actions |
| `editor.state` | | Selection, camera, play mode, unsaved changes |
| `editor.scene` | | The scene as text |
| `editor.hierarchy` | | The scene tree |
| `editor.inspect` | `{"id": "lamp"}` | A node's fields, with the running game's values under `live` |
| `editor.log` | `{"since": 12}` | The actions performed since |
| `editor.apply` | One or more edit commands | How many were applied |

**There is no authentication.** Anyone who can connect can change files, so listen
on `127.0.0.1` only.

## Playing the game

`play` starts the scene inside the editor, and `play.input` sends it key presses and
other input. The [input lines](tools.md) are the same as for a running game:

```json
{"action": "play"}
{"action": "play.input", "args": {"events": ["press KeyD"]}}
{"action": "pause"}
{"action": "step", "args": {"ticks": 60}}
{"action": "stop"}
```

Pause and step give exact ticks. In a headless editor nothing else advances the
game between the lines of a script; with `serve` and in the window it runs in real
time. `editor.inspect` reads the running game's values. If the game stops by
itself, `editor.state` has the reason in `play_error`.

For automated tests, driving the game from Rust is simpler. The 2D template has an
example in `game/tests/play.rs`.

## Adding your own tools

An `EditorPlugin` can add actions, panels, tools for the viewport, inspector rows
and new kinds of files. This one adds an action and a panel with a button for it:

```rust
use quasar::editor::plugin::{EditorPlugin, Panel, PanelItem};
use quasar::editor::{ActionInfo, ActionRequest, Editor};
use serde_json::json;

struct Lamps;

impl EditorPlugin for Lamps {
    fn name(&self) -> &str {
        "lamps"
    }

    fn build(&self, editor: &mut Editor) -> Result<(), String> {
        editor.register_action(
            ActionInfo::new(
                "lamps.row",
                "Adds a row of lamps.",
                json!({"type": "object", "properties": {"count": {"type": "integer"}}}),
                true, // changes the scene
            ),
            |editor, args| {
                for i in 0..args["count"].as_u64().unwrap_or(5) {
                    let at = json!({"kind": "lamp", "at": [i * 4, 0, 0]});
                    editor.perform(ActionRequest::new("node.add", at))?;
                }
                Ok(json!(null))
            },
        )?;
        editor.add_panel(Panel::new("Lamps", |editor| {
            let nodes = editor.scene().nodes.len();
            let row = ActionRequest::new("lamps.row", json!({"count": 5}));
            vec![
                PanelItem::text(format!("{nodes} nodes in the scene")),
                PanelItem::button("Add five lamps", row),
            ]
        }));
        Ok(())
    }
}
```

Add it in the project's `editor/src/main.rs`. This crate also needs `serde_json` as
a dependency.

<!-- sample: skip, needs a project's own crate -->
```rust
fn main() -> std::process::ExitCode {
    let mut context = match quasar::editor::game_context(mygame::MyGame) {
        Ok(context) => context,
        Err(error) => {
            eprintln!("{error}");
            return std::process::ExitCode::FAILURE;
        }
    };
    context.setup = Some(std::sync::Arc::new(|editor| {
        editor.add_plugin(Lamps).expect("the lamps plugin");
    }));
    context.main()
}
```

The button makes five undo steps here. To make one, perform a single `edit` with a
`batch` of commands.

Panels and tools only change things through actions. That is why scripts and agents
can use your tools too.

| To add | Use |
|---|---|
| A tool that works with the mouse in the viewport | `Editor::add_tool` with a `ViewportTool`. It turns one press, drag and release into one action, and can draw a preview. With `useful_when`, its button only shows in scenes that need it |
| Fields and buttons under a component in the inspector | `Editor::add_inspector` |
| A kind of file, with undo, autosave and reloading | `Editor::register_document` with a `DocumentKind` and a type that implements `Document` |

[Nightwatch's brush
tool](https://github.com/HungLo2020/Quasar/blob/main/examples/nightwatch/src/brush_tool.rs)
is a complete example with a file format, a tool and a panel.

If your game has a renderer of its own, the viewport uses it through the
`RenderSetup` resource. Read the camera from `CameraOverride::of(snapshot)` when it
returns one, and use the game's camera otherwise, so that the game follows the
editor's view. See [The renderer](render-graph.md).
