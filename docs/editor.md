# Editor

`quasar-editor` is Quasar's optional editor. It edits scene documents
(`quasar-scene`) and nothing else needs it: games that never open an
editor never link it.

New here? [Your first 2D game](first-2d-game.md) goes through it step by step.

## Working without the editor

The editor is never required. A project made entirely in it is an ordinary
Cargo project of Rust source and text files, and everything below works in
a checkout where the editor was never built:

| Task | Without the editor |
|---|---|
| Run the game | `cargo run` (from anywhere in the project) |
| Change a scene | edit `scenes/*.scene.json` in any text editor; the format is in [scenes](scenes.md) |
| Add a component or system | add a file under `game/src/components/` or `game/src/systems/` and list it in the folder's `mod.rs` |
| Check a scene | `cargo run -- --ticks 1` loads it and names the first mistake |
| See a scene | `cargo run -- --screenshot shot.png` |
| Play it from a script or agent | `cargo run -- --remote 127.0.0.1:7777`, then [remote control](tools.md#remote-control) |
| List the game's options | `cargo run -- --help` |
| Build the finished game | `cargo build --release`, then copy the program with `scenes/` and `assets/` beside it |

Nothing the editor saves is binary or private to it:

| File | Format |
|---|---|
| Scenes and prefabs (`.scene.json`) | JSON, one field per line, in a stable order |
| Tile maps (`.tmj`, `.tilemap.json`), what was built in block worlds (`.world.json`), voxel structures (`.structure.json`), animation clips (`.clip.json`) | JSON |
| Project settings (`quasar.toml`) | TOML |
| Code | Rust source |
| Recovery copies and where you left off (`.quasar/`) | the same JSON; safe to delete, ignored by git |
| Your own preferences (`editor.toml` in your configuration folder) | TOML |

It works the other way too: the window has no powers of its own. Whatever a
menu, button or drag does to a project is a named action that a script, the
command line, remote control or an AI agent can perform (next sections; a
test checks every menu item).

## Projects: the editor is a binary your game builds

A game made from `templates/game` (copy of `examples/editor-hello`) is a
two-package Cargo workspace:

```text
mygame/
  Cargo.toml          workspace, default-members = ["game"]
  .cargo/config.toml  alias: cargo editor = run -p mygame-editor --
  quasar.toml         name, main_scene, assets
  game/               library (the game's Plugin) + game binary; never names the editor
    src/components/   one component per file; mod.rs lists them (kept by the editor)
    src/systems/      one system per file; mod.rs lists them (kept by the editor)
  editor/             fn main() { quasar::editor::run(mygame::HelloGame) }
  scenes/  assets/
```

A 2D project has the files of `templates/game2d` in `game`, `scenes` and
`assets` instead: a small platform game with a player that walks, jumps and
climbs, tile maps, coins, a door from one scene to another, buttons that open
a scene (`open:cave`) or end the game (`quit`), and tests that play it (`cargo test`). Everything else is the same.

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

### Starting a project: the launcher and `new`

Install the generic editor once with

```sh
cargo install --locked --git https://github.com/HungLo2020/Quasar --features gui quasar-editor
```

(or run it from a Quasar checkout). It needs Rust 1.95 or newer (bevy_ecs
0.20 requires it); run `rustup update` first if `rustc --version` is older.
Keep `--locked`: without it `cargo install` ignores Quasar's `Cargo.lock`
and builds against whatever dependency versions are newest that day. Started outside a project,
`quasar-editor` opens the **launcher**: your projects (double-click one to
open it), a New project form and Open folder. The form asks for a 3D or a 2D
game, a name, which can be any title ("Space Game" becomes the package
`space-game`; the title stays the window title and README heading), the
folder (default `~/games/<package>`) and where Quasar comes from (this
release, a branch or a folder with its code); a line under it shows what
will be made where. A new project is a git repository with a first commit.
Opening a project builds its editor with Cargo and shows how far it is. When
something is wrong (no Rust, a mistake in the game's code, an editor that
stops at once) the launcher says so and shows the messages. Inside a project,
File > Projects... opens the launcher again. The same from a terminal:

```sh
quasar-editor new ~/games/space-game --name "Space Game"   # the template, renamed; git repo + first commit
quasar-editor new ~/games/cave-game --kind 2d               # a 2D platform game to start from
quasar-editor open ~/games/space-game                       # build the project's editor and open it
quasar-editor projects                                      # the launcher's list
```

`new` takes `--name` (any title; the package name is made from it, and
without it from the folder name), `--kind 3d` or `--kind 2d` (what the
project starts as; 3D when left out), `--quasar-tag TAG`, `--quasar-branch
BRANCH` or `--quasar-path DIR`, and `--no-git`. The template is built into
the editor, so it needs no network beyond Cargo's own. Inside the project,
`cargo editor` opens the editor directly.

Two settings in `quasar.toml` tell the editor how to add pictures to a scene:

```toml
pixels_per_unit = 16   # 16 pixels are one unit in the world
pixel_art = true       # keep pixels sharp instead of blending between them
```

A picture of 16 by 24 pixels is then 1 by 1.5 units, and tiles of 16 pixels
are one unit wide, so all art fits together. A new scene of such a project
opens in the 2D view. Without `pixels_per_unit` every picture is one unit tall.
A sprite that was a plain rectangle takes the size of the first picture it is
given. A new sprite gets a `layer` in front of the scene's tile maps.

**The first project takes a few minutes, the next ones much less.** The
first build compiles Quasar and everything under it. The project's
`.cargo/config.toml` keeps what Cargo compiled in one folder for all your
projects (`~/.cargo/quasar/build`, Cargo's `build-dir`), so the next project
of the same kind with the same Quasar only compiles its own code. The finished programs are
in each project's `target/` as usual. `cargo clean` in one project empties
the shared folder for all; it is safe to delete at any time. Take the
`[build]` part out to keep a project on its own.

The project's `Cargo.toml` optimizes Quasar lightly in dev builds, and what
costs the most while playing (physics, vector math, pictures) fully. `cargo
run --release` has everything at full speed.

### The first scene

`main_scene` in `quasar.toml` is the scene that the game starts with, and the
one that the editor opens first. File > Start the game with this scene (the
action `project.main_scene {scene?}`) makes it the open one. The game builds
the line in with `quasar::runtime::main_scene`, so nothing else has to change.

### Finished builds

`cargo editor build [--out DIR]` (File > Build finished game, or the action
`build.game {out?, wait?}`) runs `cargo build --release` and puts the
program in `dist/` with the asset folder and the folder of scenes beside
it. That folder runs from anywhere and holds no trace of the editor. The
status line shows how far the build is, whoever started it, and File > Open
the finished game's folder shows the result. By
hand it is the same two steps:

```sh
cargo build --release
mkdir -p dist && cp -r target/release/mygame assets scenes dist/
```

The game finds its files with `quasar::runtime::game_dir`: beside the
program first (or in `../Resources`, for a macOS app), then in the project
it was built from, then in the working directory.

## Writing the game's code

The editor edits the game's Rust code too, so a project never needs another
program.

- **Code panel** (tabbed with the viewport): tabs, a file tree with quick
  open (Ctrl+P), project search (Ctrl+Shift+F) and a Problems list
  (`✗ file:line  message`, this project's files only); opening a file
  brings the Code tab forward; syntax
  colours for Rust, TOML, JSON, WGSL and Markdown; multiple cursors
  (Ctrl+D, Alt+click), find and replace, go to line (Ctrl+G), folding (the
  marks beside the line numbers, Ctrl+Shift+[ and ]), word wrap (Alt+Z), bracket
  matching, auto-indent and pairs, comment toggling (Ctrl+/), line moves and
  grouped undo. Text in any script, input methods and screen readers work, and
  files open up to 256 MB. A file that another program changes is read again; if it has
  unsaved edits, saving stops and asks whether to keep yours or take the
  file's (`code.save force=true`, `code.reload`).
- **rust-analyzer**, when it is installed (`rustup component add
  rust-analyzer`): completion (Ctrl+Space), hover (as plain text; hovering an
  error or warning shows its message), go to definition (F12),
  references, rename (F2) and errors as you type. `cargo check` (Code >
  Check) adds its problems and shows what cargo is doing (Code > Stop
  building ends it), and rustfmt formats a file (Code > Format file;
  `format_on_save = true` in `quasar.toml` formats every save).
- **Terminal panel**: the user's shell in a real pseudo-terminal, with
  colours, scrollback, selection, bracketed paste and several terminals
  (Code > New terminal). Programs that use the mouse get it; hold Shift to
  select text there.

These parts are crates of their own, so another program can have them without
the editor: see [Text editors and terminals](text-editors.md).

The **Code menu** writes the game's code for you. Each item opens a form
(name, fields like `hp: f32 = 100`, query, schedule, target component):

| Menu item | Action | What it writes |
|---|---|---|
| New component... | `code.component.new name=Health` | `game/src/components/health.rs`: the struct (with `fields`, each `{name, type, default, doc}`), its `Default` and a `register(app)` function |
| New system... | `code.system.new name=regenerate` | `game/src/systems/regenerate.rs`: a system over a `query` of components (`[{component, write}]`) in a `schedule` (default `FixedTick`) |
| Add field... | `code.field.add component=Health name=regen type=f32 default=0.5` | the field in the struct and its default |

Each folder's `mod.rs` is a list the editor rewrites from the folder's
files, and `lib.rs` gets `pub mod components;` and
`components::register(app);` in the plugin's `build` the first time, so a
project made before this layout works too. Everything else in those files
is yours. The edits go through the code editor, so open tabs, undo and
rust-analyzer see them.

**Play runs the code you just wrote.** The editor is built from the
game's code, so new code needs a new build. When the code changed since the
last one, Play saves the open code files, builds in the background while the
window keeps working (the status line says how far it is), reopens the editor
where you were and starts the game. If the build fails, nothing closes: the
errors are in Problems. If the build turns out the same, the game starts at
once. From a script it is `editor.reload play=true`; the plain `play` action
runs the code the editor has.

Code > Rebuild and reopen editor (Ctrl+Shift+R, action `editor.reload`) does
the same without starting the game, so that the inspector knows a new
component. The component and system actions do this on their own (`reload:
false` skips it). The reopened window has the same scene (unsaved edits
included), selection, camera, panel layout and open code files. Terminals and
undo history don't survive it.

Agents use the same actions (`code.open`, `code.edit`, `code.write`,
`code.read`, `code.find`, `code.search`, `code.complete`, `code.hover`,
`code.definition`, `code.references`, `code.rename`, `code.problems`,
`build.check`, `build.stop`, `code.reload`, `code.format`, `terminal.new`/`send`/`read`/`close`) over
the command line, remote control or MCP.

## One command list, three front ends

Every change is an `EditCommand`, one JSON object:

```json
{"op":"add_node","id":"lamp","parent":"arena"}
{"op":"set_component","id":"lamp","component":"Light","value":{"color":[1.0,1.0,1.0],"range":8.0,"cookie":""}}
{"op":"set_field","address":"lamp:Light.range","value":14.5}
{"op":"set_field","address":"lamp:Light.cookie","value":{"$asset":"textures/lamp_cookie.png"}}
{"op":"set_instance","id":"crate","scene":"props/crate.scene.json"}
```

Commands: `add_node`, `remove_node` (with its subtree), `reparent`, `order`, `set_id`,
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

`tests/shell.rs` builds a fixture level by clicking and
typing in the headless shell, checks the shell issued exactly
`tests/fixture/level.commands`, and checks that `quasar-editor apply` on
that file writes a byte-identical scene file. `tests/remote.rs` does the
same through remote control.

## Schemas

* `TypeRegistry` (from `quasar-reflect`): the game's registered
  components; values must deserialize as the Rust type, exactly as they
  will when the scene is instantiated. Registered defaults feed "add
  component".
* `DataSchema`: `{"components": {"Name": default}, "choices":
  {"Light.kind": ["directional", "point", "spot"]}}`, values checked to
  have the default's shape and fields with choices to hold one of them.
  `order` lists each component's fields as the code declares them.
  `cargo editor schema` writes it for a game. Tools without the game's Rust types (the
  command line) use it.
* `OpenSchema`: anything goes.

## Windowed editor

With feature `gui` (a project's `cargo editor`, or `quasar-editor gui
--scene level.scene.json`) the window is the **workbench**
(`quasar_editor::workbench`): a menu bar (File, Edit, View, Code, Play, Window, Help), a
toolbar (Move / Rotate / Scale, World / Local, Snap, 2D / 3D, Play / Pause
/ Step / Stop) and dockable panels:

| Panel | What it does |
|---|---|
| Scene | the nodes as a tree with a filter, and **Add** for new things (see [The scene tree](#the-scene-tree) below) |
| Viewport | the scene as the game draws it, with a grid, gizmos and icons for what can't be seen (see [The viewport](#the-viewport) below) |
| Inspector | the selected node's components with a field for each value (see [The inspector](#the-inspector)) |
| Assets | the asset folder as tiles that show what pictures, models, prefabs, materials, sprite sheets and tile maps look like: double-click a folder to enter it, or a model, picture or scene to add it to the scene; drag a tile into the viewport, onto a tree row or onto an inspector field; Rename and Find uses (see Assets below) |
| Console | the action log (follows new lines; long arguments shortened; panel moves and tab switches left out), and a line that runs typed actions (`camera.zoom factor=0.5` or JSON) |
| History | the undo stack with Undo / Redo |
| Profiler | window frame times, how many frames drew, and the latest actions with their times |
| Memory | heap in use and at peak, allocation count, scene size, undo depth |

Shortcuts: Ctrl+Z, Ctrl+Shift+Z (or Ctrl+Y), Ctrl+O (open a scene), Ctrl+S, Ctrl+A,
Ctrl+C / X / V / D (copy, cut, paste, duplicate), Delete, F2 (rename), Shift+A (add), Esc, W / E / R (gizmo mode), F (focus), End (drop to the floor),
Num 1 / 3 / 7 (views from the front, right and top), F5 to F8 (play controls),
Ctrl+Shift+P or F1 (command palette). Your own bindings come first (see
below).

Help > Keyboard shortcuts lists them all, your own included.

**Nothing is lost by closing.** Closing the window, a code tab or a
document with unsaved work asks first: save, don't save or cancel. File >
Save everything (`editor.save`) saves the scene, code files and documents
together, and `editor.unsaved` lists what is not saved. A star in the window's
title shows it too.

**The editor opens where you left off**: the scene, selection, camera,
panels, open files, and the window's place and size. That is in
`.quasar/session.json` in the project. `--scene` opens a certain scene
instead, and `reopen = false` in your preferences always starts with the
main scene. If a scene file is broken, the window opens all the same, with
an empty scene, and says what is wrong; the file is not touched.

### The scene tree

- **Add** (or Shift+A) lists things that work as they are: shapes, a camera,
  lights, a sky, a floor and walls to stand on, a crate that falls, a
  character, a trigger area, particles, sounds. For 2D there are sprites, a
  tile map, a camera and more, and for the screen labels, buttons, bars and
  menus; in the 2D view they come first. Type to search, choose with
  the arrow keys and Enter. The new thing stands on what is in the middle of
  the view. **Add inside** (Ctrl+Shift+A, or right-click) puts it into the
  selected node. What is for the screen goes into the selected panel by
  itself, and a 2D follow camera into what is selected.
- **Select** with a click; Shift takes all rows up to there, Ctrl adds and
  removes one. A double-click looks at the node. The arrow folds.
- **Drag** rows to rearrange them: onto a row goes into it, between two rows
  goes there. Nodes stay where they are in the world.
- **F2** changes a node's ID in place. Fields that still have the old one are
  named in the status line; code that looks for it has to be changed by hand.
- **Copy, cut and paste** work between scenes and projects: the clipboard holds
  the nodes as the same JSON as in a scene file. Copies of `coin1` are called
  `coin2`, `coin3` and so on.
- Hidden and locked nodes have an icon at the end of their row; click it to
  show or unlock them.

A character is a node that collides and walks, with a plain **body** in it. To
give it a model, delete the body and drop the model on the character's row.

The Add list is only a start. What it adds is a node with ordinary components
and stays as it is, and you can change or remove any of them.

| Action | What it does |
|---|---|
| `node.kinds` | the ready-made things, with their components |
| `node.add {kind, at?, parent?, id?}` | adds one, standing on `at` in the world |
| `node.reparent {ids?, parent, before?, keep_local?}` | moves nodes in the tree |
| `node.rename {id, to}` | gives a node another ID; `mentions` in the answer are fields with the old one |
| `node.copy {ids?}`, `node.paste {nodes?, parent?}` | copies nodes, as JSON |
| `node.duplicate {ids?}` | puts copies right after the originals |

### The inspector

The fields are in the order the code declares them, with the defaults filled in
for what the scene file leaves out.

- **Numbers**: type one and press Enter, or drag the name of the field, or the
  x, y or z before it, sideways. Shift makes it slow. The scene follows while
  you drag, and one undo takes the whole drag back. Rotations are in degrees.
- **Colours**: click the swatch for a picker with a code (`#ffcc00`) and a
  strength. A strength above 1 makes things that give off light glow. The
  numbers beside it are the linear ones in the scene file.
- **Files**: the folder button lists the files that fit the field, with a
  search. You can also drop a file from the Assets panel on the field.
- **Reset**: the arrow at the end of a changed field puts the default back.
- **Scale**: with the link button on, changing one number changes the others as
  much. It starts on for models and prefabs, and off for the rest.
- **Several nodes**: a change goes to all selected nodes that have the
  component. Moving one up moves all up and leaves them where they are
  sideways.
- **Components**: **Add component** lists those the node doesn't have, your
  game's first. Click the name of one to fold it away. Right-click it to copy
  it, paste it onto another node as JSON text, reset or remove it.

All of it is the `edit` action, so scripts and agents do the same:
`edit {"op": "set_field", "address": "lamp:Light.intensity", "value": 3}`.

### Prefabs

A prefab is a scene that other scenes use as one node: make a crate once, put
it down a hundred times, and change all of them in one place.

- **Make one**: right-click a node and choose **Save as prefab**, or drag its
  row onto the Assets panel, into the folder that it shows. The node and
  everything in it go to `prefabs/ID.scene.json`, and an instance takes their
  place. A plain group
  saves just what is in it.
- **Use it** by dragging the file from Assets into the view, or by copying the
  node.
- **Change one**: the inspector lists the nodes inside a prefab. Click one for
  its fields. What you change there is for this instance only and gets an arrow
  that takes it back.
- **Change all**: **Apply** writes the changes of this instance into the
  prefab. **Open** opens the prefab itself; **Back to ...** above the tree saves
  it and returns to your scene.
- **Unpack** makes ordinary nodes of it again.

Undo brings the scene back, not the prefab's file.

| Action | What it does |
|---|---|
| `prefab.save {id?, path?, replace?}` | makes a prefab of a node and what is in it; a `path` that ends in `/` is a folder; `replace` writes over a file |
| `prefab.open {id?, path?}`, `prefab.close` | opens a prefab, and goes back to the scene before |
| `prefab.apply {id?}` | writes the changes of one instance into the prefab |
| `prefab.unpack {ids?}` | makes ordinary nodes of prefabs |
| `edit {"op": "set_override", "id": "crate1", "key": "lid:Mesh.color", "value": [1, 0, 0, 1]}` | changes one instance (`null` takes it back) |

### The viewport

- **Select**: click a thing where you see it, or the icon of a light, a camera,
  a sound or another thing without a shape. Shift or Ctrl adds and removes.
  Drag from an empty spot to select everything whose middle is in the
  rectangle. Clicks go through locked nodes, and to what is behind the gizmo.
- **See what is selected**: a box around it, how far a light or a sound
  reaches, where a spot light points and what a camera sees.
- **Look around in 3D**: hold the right button and move the mouse; W, A, S and
  D fly meanwhile, E and Q go up and down, Shift is faster and the wheel sets
  the speed. The middle button (or Alt and the left one) goes around, with
  Shift it slides, and the wheel zooms. In 2D both buttons slide.
- **Get somewhere**: F frames the selection, whatever its size. View has views
  from the front, back, left, right, top and bottom.
- **Move, turn and size** with the gizmo; numbers beside the pointer say how
  far. Snap in the toolbar rounds to steps, and holding Ctrl turns that around.
- **Put things down**: End drops the selection onto what is below it. A model,
  prefab or picture dragged from Assets stands on what is under the pointer. A
  [material](realistic-lighting.md#materials-in-files) becomes what that is made of.
- **Aim a camera or a light**: fly to where it should be, then Edit > Move to
  the view's camera. View > Look through selection does the opposite.

| Action | What it does |
|---|---|
| `camera.look {yaw, pitch}` | turns the viewport camera on the spot, in radians |
| `camera.fly {right?, up?, forward?}` | moves it along where it looks |
| `camera.side {side}` | looks from the `front`, `back`, `left`, `right`, `top` or `bottom` |
| `camera.focus {ids?}` | frames nodes |
| `camera.to_node {id?}`, `node.to_camera {ids?}` | the view goes to a node, or nodes go to the view |
| `node.drop {ids?}` | puts nodes down on the mesh, model or prefab below, or on the ground at height 0 |

### The 2D view

A scene whose camera is a 2D one (orthographic, looking along -Z) opens in the
2D view, and the **2D** and **3D** buttons change it at any time. In it, sprites, texts and
tile maps are what you see:

- **Click** a picture to select it. What is in front comes first; click again
  for what is under it. A tile map is only where it has tiles, and a camera is
  the edge of its frame. Shift or Ctrl adds to the selection.
- **Drag** to move it, or everything that is selected. Shift keeps to one
  direction. With **Snap** on (or Ctrl held), an edge or the middle comes to
  rest on the grid, so things of any size fit against each other.
- **Handles** at the edges and corners of a sprite change its `size`; the
  opposite edge stays. Shift keeps its proportions, Alt its middle.
- **Drag from an empty place** draws a box that selects what it touches.
- The frame of each camera shows what a 16:9 window shows of the scene. A
  selected light or sound shows how far it reaches.

For scripts: moving is `transform.translate`, and sizing is one `edit` of
`Sprite.size` and `Transform.translation`.

### Arranging panels

Every panel sits in a dock (`quasar_ui::dock::DockArea`, the same one games
can use):

- **Resize**: drag the gap between two panels; it lights up under the
  pointer.
- **Move**: drag a panel's tab. Drop it on another tab bar (between tabs) to
  join that stack, on a side of a panel to split it, on the middle of a panel
  to add it as a tab, or on an outer edge of the window to give it a whole
  column or row. A blue preview shows where it lands; Escape cancels.
- **Close and reopen**: press a tab's × or middle-click it; the Window menu
  lists every panel with a check mark and reopens a closed one where it was.
  The Viewport always stays.
- **Many tabs**: when a stack's tabs don't fit, its tab bar scrolls with the
  wheel or the ‹ › buttons at its right end; a tab you show or move there
  scrolls into view.
- **Tear off**: drag a tab out of the window and let go, or choose Window >
  Float panel in a window, to give that panel an OS window of its own (put it
  on a second monitor). Drag more tabs into it, or drag one out of it to give
  it another window. To dock it back, drag its tab onto the main window (it
  lands where a drop there would: beside a panel, into a stack or on an edge),
  close the window (its panels return where they were), or choose Window >
  Dock floating panels. Floating windows are part of the saved layout and
  reopen where they were. The Viewport stays in the main window.
- **Maximize**: double-click a tab, or Window > Maximize panel (Ctrl+M), to
  give its stack the whole window; again to restore. Window > Reset layout
  brings back the default arrangement.

The pointer changes shape with what it is over: resize arrows on the gaps
between panels, a move cursor while a tab is dragged, an I-beam over text
fields, the code editor and the terminal, a crosshair for viewport tools, an
open hand over a gizmo handle and a closed hand while dragging in the
viewport or moving an asset.

The layout is saved with the editor session. Agents arrange panels with
`panel.move {"panel": "Terminal", "side": "right"}` (a window edge),
`panel.move {"panel": "History", "target": "Inspector", "side": "bottom"}`,
`panel.close` and `panel.open`, tear one off with `panel.float {"panel":
"Terminal", "rect": [1700, 40, 720, 420]}` (`rect` is optional: x, y, width,
height on the screen) and dock it back with `panel.dock {"panel": "Terminal"}`,
or replace the whole layout with `layout.set` (floating windows are its
`floating` list).

### Command palette, shortcuts and themes

The **command palette** (Ctrl+Shift+P, F1, or View > Command palette)
lists every action the editor has, plugin actions included, filtered as
you type. Choosing an action with no required arguments runs it; one with
required arguments opens a form with a field per argument (required ones
first), and errors show in the form. The console still takes `key=value`
arguments (`camera.zoom factor=0.5`, or JSON) for any action.

**Shortcuts** are actions too: `shortcut.set {"chord": "ctrl+shift+k",
"action": "select.all"}` binds a chord to an action line (with arguments
if you like) and `"action": null` removes it. Unknown actions and
malformed chords are refused. A project can set them in `quasar.toml`:

```toml
theme = "midnight"

[shortcuts]
"ctrl+shift+k" = "select.all"
"ctrl+alt+z" = "camera.zoom factor=0.5"
```

**Themes**: `dark` (default), `light` and `midnight`, from View or
`theme.set {"name": "light"}`.

**Preferences** (Edit > Preferences) are yours, for every project: the
theme, how large the interface is, formatting code when you save it, and
whether the editor reopens where you were. They are in `quasar/editor.toml` in
your configuration folder (`~/.config` on Linux, `%APPDATA%` on Windows, or
`QUASAR_CONFIG_DIR`):

```toml
theme = "light"          # dark, light or midnight
ui_scale = 1.25          # 1 is normal size; without it, what your screen asks for
format_on_save = true
reopen = false

[shortcuts]
"ctrl+shift+b" = "build.check"
```

Your preferences win over the project's `quasar.toml`. The actions are
`preferences.get` and `preferences.set {"theme": "light", "ui_scale": 1.25}`
(null goes back to the default); comments in the file stay. On a high-DPI
screen the whole interface is as large as on any other, and text, icons and
the viewport are drawn at the screen's full sharpness.

The window **draws only when something changed**: input, a performed
action (from the window, the console or an agent), new files in the
shown asset folder, a drag, or a running game. An idle editor uses no GPU
and checks for work at 60 Hz (about 0.2 ms of CPU each time with a
10,000-node scene). `stats` returns the frame and action times and heap
use the Profiler and Memory panels show; the `quasar-editor` binary
counts its allocations (feature `memory-stats`, part of `gui`), and a
project's editor binary can do the same with
`stats::counting_probe`.

Every gesture is **one** editor action, the same one an agent would send:
a click is `select`, a whole gizmo drag is one `transform.translate`,
`transform.rotate` or `transform.scale` (the drag itself only previews), a
whole camera drag is one `camera.orbit`, `camera.pan` or `camera.set`, a splitter drag,
tab click, tab move or tab close is one `layout.set`, and an inspector edit is an `edit` with
`set_field`. `Workbench::update` returns what it performed, and the
`workbench` test replays those requests as a script and gets the same
scene and editor state. Agents can set the layout, camera, gizmo and
selection the window shows with the same actions.

`gui --remote ADDR` serves remote control while the window is open, so an
agent and a person can work on the same editor. `screenshot --out
editor.png [--select ID]` and the `screenshot` action render the workbench
offscreen; the `golden` test keeps reference images of it.

### The game's on-screen UI

The viewport shows the scene's `UiPanel`, `UiButton` and other
[UI components](components.md#on-screen-ui) as large as they are in a window of
the viewport's shape. Click a part to select it. Drag it to move it; a selected
panel moves from anywhere on it. Its eight handles size it, and Snap rounds to
ten points. A part inside a column, row or grid is placed by its panel, so there
only the handles do something. Each drag is one `edit` of `UiPlace`, undone in
one step. View > Game UI (`view.ui {"shown": false}`) gets it out of the way.

A scene with several [levels](whole-games.md#several-places-at-once) shows one
at a time: the one that the selected node is in. View > Level: ... picks one
(`view.level {"level": "cellar"}`, nothing for the main level).

### The game's renderer in the viewport

A new project needs no rendering code: the scene's `Camera`, `Mesh`,
`Sprite`, `TileMap`, `Light`, `Text`, `Animation`, `Particles`, `Look` and
`Ui...` components (from `quasar-components`, see [Game components](components.md)) are drawn by Quasar's standard renderer, which the template adds with
`StandardRenderPlugin` (see [render-graph.md](render-graph.md#standard-renderer)),
in the game's window and in the editor's viewport alike. Particles and sprite sheets play while
you edit, and a painted and saved tile map shows within a second.

The viewport draws the scene with **the game's own renderer**, on the
editor's GPU device, and puts the grid (faded), markers, gizmos and tool
drawing on top. A game opts in by inserting a
`quasar_render_graph::runtime::RenderSetup` (a function that builds its
`Composer`) from its plugin, next to its `Extract` systems; the template
game does this in `game/src/render.rs`. Then, each frame the viewport
changes:

1. the editor makes a world with the game's plugin (never started or
   ticked) and instantiates the edited scene into it, again only after an
   edit, a hide or play-mode change;
2. it writes every entity's `GlobalTransform` from the editor's view of the
   scene, so a gizmo drag shows live before it is committed;
3. it runs the game's `Extract` schedule, adds the editor camera to the
   snapshot as a `quasar_render_graph::CameraOverride` (view and projection
   matching the overlay to the pixel), and composes it into an offscreen
   target sized to the viewport
   (`quasar_ui::viewport_target::ViewportTarget`, feature `viewport-gpu`);
4. the workbench draws that target as an image in the viewport panel.

Features that draw a camera view should use `CameraOverride::of(snapshot)`
when it is there and the game's camera otherwise. If the game's world
cannot take the scene (a component its types refuse), the viewport says
why in red and shows the overlay alone. The same composer draws the game's
own frames: `cargo run -p mygame -- --screenshot shot.png`.

`ViewportTarget` is an ordinary `quasar-ui` control: any game can use it
for minimaps, security cameras or character previews. Several share one device; each
follows its cell's size and DPI scale.

Games can also draw 2D content over the scene with a
`gui::ViewportPainter` (set as `cli::Context::painter`); it is called after
the grid and before markers and gizmos. Custom renderers that are not a
composer implement `scene_view::ViewportRenderer` (set as
`cli::Context::renderer`). Text uses DejaVu Sans, embedded in the editor.

### AI agents (MCP)

`cargo editor mcp` (or `quasar-editor mcp`) is a Model Context Protocol
server on stdin and stdout, so any agent that speaks MCP drives the
editor without glue code. Every action, plugin actions included, is a
tool with its own description and JSON Schema (`transform.translate` is
the tool `transform_translate`); `editor_state`, `editor_scene` and
`editor_view` (a PNG of the workbench) read it back. A refused action
comes back as a tool error the model can read.

By default the server runs its own headless editor on the project's main
scene (`--scene FILE` for another). With `--remote ADDR` it attaches to an
editor that is already open with `gui --remote ADDR` (or `serve`), so a
person and an agent work in the same window. Either way each call is one
`editor.do`, like every other front end. In its own editor a playing game goes
on between two calls. Unsaved changes get a [recovery
copy](#autosave-recovery-and-outside-changes) every 20 seconds and when the
client goes away, but only the save actions write the files. To add it to an MCP client:

```json
{"mcpServers": {"mygame-editor": {"command": "cargo", "args": ["editor", "mcp"], "cwd": "/path/to/mygame"}}}
```

The older `EditorShell` (one fixed layout with a schematic view) remains
for games that embed an editor in their own window; it draws into
`ShellOutput::viewport` and `gui::screenshot` renders it.

## Assets

Asset paths are relative to the project's asset root and always use `/`.
Three actions work on them, from the window, the console, a script or an
agent alike:

| Action | What it does |
|---|---|
| `asset.instance {path, id?, parent?, at?}` | adds a node for the asset `path` (as a child of `parent`) at world point `at` and selects it; one undoable edit. A model (`.glb`, `.gltf`) becomes a `Mesh`, with an `Animation` when it has clips, and the answer says how big it is (`size`); a picture (`.png`) a `Sprite` one unit tall in its own proportions (or as `pixels_per_unit` in `quasar.toml` says), a sprite sheet (`.sprites.json`) a `Sprite` with an `Animation`, a tile map (`.tmj`, `.tilemap.json`) a `TileMap`, an effect (`.particles.json`) `Particles`, a sound a `Sound`, a material (`.material.json`) a ball made of it, a scene a prefab instance |
| `asset.references {path}` | every component field, instance and override in the open scene and in the project's other scene files that names `path` (or a file inside the folder `path`), as an asset reference or as plain text (`Mesh.texture`), and the sprite sheets, materials and particle effects that name it |
| `asset.clips {path}` | the clips in a model or [sprite sheet](components.md#sprite-sheets), and how long each is |
| `asset.sheet {path, width, height, margin?, spacing?}` | makes a sprite sheet of a picture: writes a `.sprites.json` beside it, with the size of a frame and one clip of all frames |
| `asset.rename {from, to}` | renames a file or folder on disk and rewrites every reference to it: other scene files, sprite sheets, materials and particle effects are rewritten on disk, and the open scene changes as one undoable edit. What is open from there stays open under its new name. It refuses a missing source, an existing target and a folder moved into itself |
| `asset.delete {path}` | moves a file out of the asset folder to `.quasar/trash` and says how many places still use it |

The game's own renderer draws the tiles of models, prefabs, materials, sprite
sheets and tile maps, one after the other, while the editor goes on. A scene
with a camera, or with more than 200 nodes, is a level and keeps a plain tile,
and so does what the game can't draw.

Right-click a tile for what can be done with it: edit, add to the scene, cut a picture
into frames, listen to a sound, rename, find uses, delete. The menu also makes new tile maps
and particle effects in the open folder. A double-click opens what the editor can edit.

Dropping a tile is one of these actions: in the viewport it is
`asset.instance` at the point under the cursor, standing on what is there, on a
tree row it is `asset.instance` with that node as `parent`, and on an
inspector field it is an `edit` that sets the path in whatever form the field
takes: text (`Mesh.texture`), `{"$asset": path}`, or the option that holds a
file (`Mesh.shape` becomes `{"model": path}`). The panel
watches the asset folder (`quasar_assets::AssetWatcher`) and refreshes
when files change on disk. The `assets` test renames a
texture and a folder that are used by two scenes and checks that both
scenes still resolve, then undoes the in-editor part.

## Plugins and domain tools

Games and Quasar crates extend the editor with an `EditorPlugin`
(`quasar_editor::plugin`), added with `Editor::add_plugin` (in a project's
editor, from `cli::Context::setup`). A plugin can add:

- **actions** (`Editor::register_action`, each with a JSON Schema), so
  agents, scripts and the window use it the same way;
- **documents** (`Editor::register_document`): files other than the scene,
  changed only through `Document::apply`, one JSON operation at a time.
  Each operation returns its inverse, so `undo` and `redo` step through
  scene edits and document edits in the order they happened. `doc.open`,
  `doc.edit`, `doc.save`, `doc.close` and `doc.list` work on any kind;
  `Ctrl+S` saves the scene and every changed document (see *Autosave,
  recovery and outside changes* below). A kind can name the panel that
  opens with it (`with_panel`). With `live()` the scene shows its unsaved
  changes, for every file that is read through the game's asset files: it
  writes them to `quasar_assets::drafts`;
- **panels**: dock tabs (beside the Console) built from the editor's
  state, whose buttons and fields perform actions. `PanelItem` has texts,
  buttons, fields for numbers, words and colors, pictures (also moving
  ones), rows, columns and grids, and a button that asks for the rest of an
  action's arguments first. An action with `ActionInfo::with_trial` already
  shows in the scene while a field for it is dragged;
- **viewport tools**: toolbar buttons (`tool.select`) that turn one pointer
  gesture (press, drag, release, with Shift and Ctrl) into one action, and
  draw their document in the viewport; settings such as the brush tile go
  through `tool.set`;
- **inspector rows** under a component.

The domain tools are plugins of this kind, behind features of
`quasar-editor` (all five: `domain-tools`; umbrella: `quasar/editor-tools`).
A project's editor gets the ones it enables automatically.

| Feature | Files | Actions | Tool |
|---|---|---|---|
| `tools` | `.sprites.json`, `.particles.json`, `.material.json` | `sprites.*`, `particles.*`, `material.*` (see below) | the Sprites, Particles and Material panels |
| `sound` | sound files | `sound.play`, `sound.stop` | Listen |
| `tilemap` | `.tmj` (Tiled), `.tilemap.json` | `tilemap.*` (see below) | the Tiles panel and brush |
| `voxel` | a scene's [block worlds](block-worlds.md#in-the-editor) (`.world.json`) and `.structure.json` (`quasar_voxel_world::structure`) | `voxel.open`, `voxel.create`, `voxel.place`, `voxel.remove`, `voxel.fill`, `voxel.sculpt`, `voxel.restore`, `voxel.copy`, `voxel.stamp`, `voxel.inspect` | Voxel: click places against a face, Shift+click removes, drag fills a box, Ctrl+drag clears one. Sculpt: drag stamps a sphere or cube brush along the pointer (mode add, remove, paint or smooth; Shift removes, Ctrl smooths). Copy: drag over an area. Stamp: click to put it down |
| `terrain` | the ground and plants of a scene's [landscapes](outdoor-worlds.md#in-the-editor) (`.terrain.json`, `.plants.json`) | `terrain.open`, `terrain.sculpt`, `terrain.plant`, `terrain.inspect` | Sculpt: drag raises, lowers, flattens, smooths, roughens, paints, cuts or fills; Shift does the opposite, Ctrl smooths. Plant: drag sows, Shift clears |
| `content` | the packs of the game ([content in files](content.md)) | `content.list`, `content.get`, `content.place` | a Content panel with all lists; Place puts a kind into the scene, Open file opens its file |
| `animation` | `.clip.json` (`quasar-animation` clips) | `timeline.key`, `timeline.key.delete`, `timeline.key.move`, `timeline.duration`, `timeline.seek`, `timeline.sample` | a Timeline panel with a playhead and per-track keys |

The voxel tools work on the block world of the scene, or on a structure file
while one is the active document. `path` or `node` in an action names another.
Lines in the viewport show where a click will land.

`voxel.sculpt {center | centers, radius?, mode?, shape?, block?}` shapes
terrain-like structures in one undoable stroke: `add` fills empty cells in
the brush, `remove` clears them, `paint` changes the block of solid ones and
`smooth` rounds the surface (lone blocks go, pits fill with the most common
neighbouring block). Every stamp reads the structure as it was before the
stroke. Radius (0.5 to 32, default 2), shape (`sphere` or `cube`) and mode
(default `add`) are also `voxel.sculpt` tool settings, which the Voxels
panel sets. Voxel Blocks' showcase arch is a worked example: the strokes in
`examples/voxel-blocks/tests/editor/arch.actions` make
`assets/structures/arch.structure.json`, which `--showcase` stamps into the
world.

The voxel tool draws a structure's blocks as solid, lit cubes (each block
outlined) on the GPU, depth-tested against the game's renderer when the
project has one. It draws every block with an open face; the set is kept
up to date by each edit, and edits apply in place, so a structure of
150,000 blocks (a full-height 48 x 384 x 48 region of a tall world,
see [measurements/voxel-stress.md](measurements/voxel-stress.md)) edits in
well under a millisecond. A plugin tool does the same with
`ViewPaint::Solid` (a world-space box): the boxes are instanced, 4,096 to a
GPU pass, with as many passes as needed. The rest of `ViewPaint` is drawn
flat on top.

Every edit is validated by the content's own crate (`Map::set_tiles`,
`Clip::new`), so a refused edit leaves the file valid.
Two tests make content only by actions from a script:
`examples/voxel-blocks/tests/editor.rs` builds
`assets/structures/hut.structure.json` from `tests/editor/hut.actions` and
stamps it into the game's world (`Voxels::stamp`), and
`examples/nightwatch/tests/editor.rs` builds `assets/maps/outpost.json`
from `tests/editor/outpost.actions` and traces it like the compound.
`QUASAR_BLESS=1` rewrites the committed files after a script changes.

### Sprite sheets

Right-click a picture in Assets and choose **Cut into frames…**, or use the button
under a `Sprite` in the inspector. That writes a `.sprites.json` beside the picture
and opens it in the **Sprites** panel. Later, double-click the sheet to open it again.

- **Clips** are the animations. Choose one to see it move, and give it a name and
  how many frames a second it plays.
- **Frames of** a clip, in order. Click one to select it, and move or remove it.
  **Tells the game** is the name of an [event](components.md#sprite-sheets), such as `step`.
- **All frames** shows the whole picture. Set the size of a frame there, and click a
  frame to add it to the clip.
- **Show on** puts the sheet and the clip on the selected node.

| Action | What it does |
|---|---|
| `sprites.frames {width?, height?, margin?, spacing?, columns?, count?}` | how the picture is cut |
| `sprites.clip.add {name?, frames?, fps?}`, `.clip.set`, `.clip.remove` | the clips |
| `sprites.frame.add {clip?, frame, at?}`, `.frame.remove`, `.frame.move`, `.frame.set {at, event?, seconds?}` | the frames of a clip |
| `sprites.select {clip?, at?}`, `sprites.use {node?, clip?}` | selects, and shows it on a node |

### Materials

A material file (`.material.json`) is what many things are made of: change it, and all
of them change. Right-click in Assets and choose **New material…**, and pick an example to
start from: plastic, wood, stone, steel, gold and others. Or make an object look right in
the inspector and press **Save as a file…** under its `Material`: its color, glow and
picture move to the file too.

Drag a material from Assets onto an object to make the object of it. Double-click it, or
press **Edit material** in the inspector, to change it in the **Material** panel
([what each field does](realistic-lighting.md#materials)). The scene follows while you
drag a number or pick a color. An object that uses a file shows only that file in the
inspector, because the other fields don't count then.

| Action | What it does |
|---|---|
| `material.new {path, like?, node?}` | writes a new material from an example, or from what a node looks like, which then uses the file |
| `material.set {path?, color?, metal?, roughness?, ...}` | changes any fields of a material |

### Animations of models

A model with clips gets an `Animation` when it is added. Choose the clip in the inspector,
and press **Preview** there to see it move in the viewport. Change the clip, its speed or
looping meanwhile, and press **Stop preview** when you have seen enough. The scene and the
game don't change by it. For scripts: `animation.preview {node?, play?}`.

### Particle effects

Right-click in Assets and choose **New particle effect…**, and pick an example to start
from: fire, smoke, sparks, an explosion, dust, magic, rain or snow. Made while the 2D
view is open, it is one for 2D. **Add to scene** in the **Particles** panel puts it in the
middle of the view, where it plays while you change it.

An effect has parts, such as the smoke and the flames of a fire. The panel shows the
fields of one: when particles appear, their way and their look
([what each does](components.md#particles)). A `Particles` that has its effect in the scene
itself gets a button that moves it into a file.

| Action | What it does |
|---|---|
| `particles.new {path, like?, node?, flat?}` | writes a new effect from an example, or from what a node has |
| `particles.set {part?, rate?, life?, size?, ...}` | changes any fields of a part |
| `particles.color.add`, `.color.set {at, color}`, `.color.remove {at}` | the colors one after another |
| `particles.part.add {like?}`, `.part.remove`, `.part.move {to}`, `particles.select {part}` | the parts |

### Sounds

Double-click a sound in Assets to hear it, or press **Listen** under a `Sound` in the
inspector, which plays it as loud and as high as it is set there. Drag one into the
scene to add it. For scripts: `sound.play {path, volume?, pitch?}` and `sound.stop`.

### Tile maps

Choose **Add > Tile map** and then **New tile map…** in the inspector, or right-click in
Assets. Give it a picture of tiles and their size, and paint: the map grows as far as you
do. A map with a `width` and a `height` keeps its size. Double-click a map in Assets to
paint it later, or press **Edit tiles** under a `TileMap`.

The brush paints where the node has the map, moved and sized as it is, and the scene
shows every stroke at once. Selecting a node without a tile map puts the brush down. The
**Tiles** panel has:

- **the brush**: Brush (a drag paints, Shift erases, Ctrl+drag fills a rectangle), Erase,
  Rectangle, Fill (the connected area), Pick (takes the tile under the pointer) and Select.
  Flip X, Flip Y and Rotate turn the tile;
- **selection**: Copy makes the selected tiles a stamp that Brush places whole; Delete
  clears them;
- **layers**, the front one first. The brush starts on the one with the
  most tiles. Choose the one to paint on, hide, rename, move, add and remove them, and set
  how see-through they are, how far they are shifted and how much they follow the camera
  (parallax). **All of it is solid** makes a whole layer stop things;
- **tiles**: click one to paint with it. With **Solid**, **Platform** or **Ladder** chosen
  above them, a click says instead which tiles stop what moves, are stood on but jumped
  through, or can be climbed. A new map of the same picture takes that over. **+ Tiles from a
  picture…** adds more; all tiles of a map have the same size;
- **shown while painting**: what is solid, and objects with their names (triggers in
  orange).

In a map with [tiles that pick their own edges](tile-worlds.md#edges-that-fit), painting,
filling and erasing make them fit.

| Action | What it does |
|---|---|
| `tilemap.new {path, image?, tile_width?, tile_height?, width?, height?, margin?, spacing?, node?}` | writes a new map, and shows it on `node` |
| `tilemap.edit {node?}` | opens the map a node shows and takes up the brush |
| `tilemap.tileset.add {image, margin?, spacing?}`, `.tileset.remove {tileset}` | the pictures the tiles are from |
| `tilemap.paint {cells, gid?}`, `.erase`, `.fill`, `.flood`, `.pick` | tiles; the first ones take a `terrain` instead of a tile |
| `tilemap.select`, `.copy`, `.delete` | the selection |
| `tilemap.layer`, `.layer.add`, `.layer.remove`, `.layer.move` | layers, with their opacity, offset, parallax and tint |
| `tilemap.object.add`, `.object.set`, `.object.remove` | objects; places and sizes are in pixels, as in the file |
| `tilemap.property {target, name, value}` | a property of the map, a layer (`layer:<id>`), a tileset (`tileset:<index>`), a tile (`tile:<gid>`) or an object (`object:<layer>:<id>`); null removes it |
| `tilemap.info` | what is at a cell, or what a tile is |

Every edit can be undone and is checked by `quasar-tilemap` before it is kept. The
document's raw `set` operation (JSON Pointer edits of the map) is there for anything else.
Saved `.tilemap.json` files have a line for each row of tiles.

A map that no node shows is drawn while you paint it, at the origin with tiles one unit wide. In
the 3D view only outlines of its tiles are drawn. Isometric and hexagonal maps are not
supported.

### Autosave, recovery and outside changes

While the scene or a plugin document has unsaved changes, the window writes a
recovery copy every 20 seconds (`scene.autosave` and `doc.autosave` do it at
once) to `.quasar/recovery` in the project folder (without a project,
`.quasar-recovery` in the asset folder); the files themselves are only
written by a save. `serve` and `mcp` do the same. Saving deletes the copy, and so do closing a document,
opening another scene and closing the window normally.

If the editor stops with unsaved changes (a crash, a killed process, a power
cut), the copy is still there next time:

- **The scene** opens as it was saved and a dialog offers the copy, saying
  how old it is and how many nodes it holds: **Restore** (`scene.recover`)
  loads it as unsaved changes, **Discard** (`scene.recover {discard: true}`)
  deletes it. Agents see the offer under `recovery` in `editor.state`.
- **A document** of any kind reopens as it was saved, with the same dialog
  (`doc.recover {path}`, `doc.recover {path, discard: true}`).

While a copy waits for the answer, autosave and saving leave it alone. If the
file was saved after the copy was made, restoring it is a conflict like the
one below.

About once a second the window checks the files of the open scene and
documents (`doc.check` does it at once). A file changed by another program
reloads when there are no unsaved changes. Under unsaved changes it is a
conflict: the status bar says so, saving refuses to overwrite the other
program's change, and a dialog asks which version to keep: **Take the
file's** (`doc.reload`, or `scene.open {path, discard: true}`) or **Keep
mine** (`doc.save` or `scene.save` with `force: true`).

No action drops or replaces work without being told to: `scene.open` and
`scene.new` refuse while the scene has unsaved changes unless `discard` is
true, and `scene.save` and `scene.new` with the `path` of another file that
exists refuse unless `replace` is true.

A scene that names missing files still opens. `scene.open` and `editor.state` list what is wrong
under `problems`, and edits are refused only for a problem they add.

### Screen readers

The editor window speaks to the platform's screen reader (Orca, Narrator,
VoiceOver) through AccessKit: every panel, button, field, list and dialog is
announced with its name, value and state, and the reader can focus, press
and set them. Only what changed is sent after the first tree, and nothing is
built while no reader is listening.

## Play mode

`play`, `pause`, `step {ticks}` and `stop {keep}` run the game on a copy of
the scene; the document is never touched by a game system (the edit world
is the document, the play world is dropped on `stop`). In a project's
editor (`quasar_editor::run(MyGame)`, where the plugin is `Clone`) the play
world is a fresh `quasar-runtime` app with the game's plugin, built from the
edited scene and run in the editor's frames; `pause` freezes its clock and
`step` runs exact ticks. While playing, the Inspector shows the
play world's values (`Editor::live_scene`, `editor.inspect` adds `live`),
and scene edits are refused. `stop {"keep": true}` writes the play world's
changed values back as one undoable edit.

While it plays, the viewport is the game: its own camera, HUD and window
size (`play.view {view: "game"}`; `"scene"` shows the play world through
the editor's camera instead, as do the Game view / Scene view buttons).
The game has the keyboard and mouse, marked by a blue outline, until you
click outside it (`play.focus {focused}`); F1 and F5 to F8 stay with the
editor. A game that captures the cursor gets it, and raw mouse motion.
A game with [states](whole-games.md#states) has a menu of them in the toolbar,
such as `State: Playing + Paused`: choose one to go there, or lay one on top
(`play.state {"set": "Menu"}`, `{"push": "Paused"}`, `{"leave": "Paused"}`).
The scene view shows the level of the selected node.
A game that panics or quits ends play with the reason on the status line,
in `editor.state` (`play_error`) and in the log; the editor and the scene
are not touched.

Agents and scripts play with `play.input {events}`, the same input lines as
[remote control](tools.md#playing-the-game) and test scripts:

```text
play
play.input events=["press KeyD"]
play.input events=["tap Space", "motion 40 0"]
play.input events="release KeyD"
stop
```

`play {"process": true}` runs the game as its own process instead, so a
crash or hitch in the game never takes the editor down and it runs exactly
as it ships, in its own window (without one when the editor has none:
it sets `QUASAR_HEADLESS`). The command comes from `quasar.toml`:

```toml
play_command = ["cargo", "run", "-p", "mygame", "--", "--scene", "{scene}", "--remote", "{addr}"]
```

The editor writes the scene to a temporary file, fills in `{scene}` and
`{addr}`, starts the command in the project folder (the window stays usable
while it compiles; the status line and `play_starting` in `editor.state` say
so) and drives the game over
remote control (`freeze`, `unfreeze`, `step`, `tick`, `input`, and the
`scene.capture` / `scene.inspect` queries that
`quasar_scene::remote::SceneRemotePlugin` adds). The template's
`game/src/main.rs` shows the `--remote` mode a game needs, which also offers
the `reflect.*` queries for every registered component. The `play` test
of `editor-hello-editor` plays, steps and stops both ways and checks
the document is byte-identical afterwards.

### Reloading game code

With separate-process play, the editor restarts the game when its code
changes: list the folders to watch in `quasar.toml` (the template watches
`game/src`):

```toml
play_watch = ["game/src"]
```

The editor checks at most twice a second while playing; when a watched
file is newer it stops the game and runs `play_command` again on the same
scene, so `cargo run` rebuilds it first. This is a process restart, not a
live code swap. Swapping a dynamic library inside the running editor was
left out on purpose: Rust has no stable ABI between builds, so any type
whose layout changed would corrupt memory, and the restart already takes
only as long as the incremental build plus a scene load.

Without a separate process, Play rebuilds and reopens the editor itself when
the code changed: see
[Writing the game's code](#writing-the-games-code).

## Performance

Every performance target in the design is a budget in
`examples/editor-hello/budgets.json`, checked by
`python3 tools/check_budgets.py --only editor-hello-editor` (part of
`tools/full_checks.py`). `cargo editor bench` measures the editor itself,
headless, on generated scenes, and `tools/editor_relink.py` measures a
rebuild after a game change:

| Target | Metric | Budget | Measured (cloud container, 4 cores) |
|---|---|---|---|
| Relink after a one-line game change | `relink_s` | 10 s | 1.7 s |
| The shipped game never builds the editor | `game_editor_crates` | 0 | 0 |
| Open to first frame (10,000 nodes) | `first_frame_ms` | 1,500 ms | 100 to 190 ms |
| One action, and its undo (10,000 nodes) | `action_p99_ms`, `undo_p99_ms` | 1 ms | 0.35 ms, 0.04 ms |
| One field, as a drag in the inspector sets it (10,000 nodes) | `field_p99_ms` | 1 ms | 0.08 ms |
| Idle: no drawing, near-zero CPU | `idle_redraws`, `idle_frame_ms` | 0, 1 ms | 0, 0.15 ms |
| Viewport overlays (1,000 shown nodes) | `overlay_ms` | 1 ms | 0.2 ms |
| Scene tree, 100,000 nodes, 60 fps scrolling | `tree_frame_p99_ms` | 16.7 ms | 1.2 ms |
| Select, move, copy or delete everything (10,000 nodes) | `everything_ms` | 1,000 ms | 280 ms |
| Enter play (10,000 nodes) | `play_enter_ms` | 200 ms | 80 to 95 ms |

The bench drives the same `Workbench` the window shows, so it measures the
CPU side of a frame; the GPU then draws only the frames the redraw check
lets through (`idle_redraws` counts those). The idle and overlay numbers
are timed on the CPU, not on a GPU.
