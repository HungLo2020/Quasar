# Editor

Quasar's editor is a window for building scenes, painting levels, writing the
game's code and playing the result. It works on the same files that the game
loads.

![The editor with a 2D level open: the scene tree and assets on the left, the level in the middle, the inspector on the right and the tile brush below](assets/first-2d-game-editor.png)

**You never need the editor.** Everything it saves is readable text, and
everything it does can also be done by code, a script or an AI agent. See
[Working without the editor](#working-without-the-editor) and [Scripting the
editor](editor-automation.md).

To learn it by making something, follow [Your first 2D game](first-2d-game.md).

## Installing

Install the [project tool](getting-started.md#install-the-project-tool),
using the [platform and toolchain requirements](getting-started.md#platforms-and-toolchains).
The editor without asset cooking declares Rust 1.95 as its minimum; the
`cook` feature raises that requirement to Rust 1.98.

```sh
cargo install --locked --git https://github.com/HungLo2020/Quasar --features gui quasar-editor
```

This installs `quasar-editor`, which creates and opens projects. Keep
`--locked`, so that you build with the dependency versions in Quasar's
lockfile. Select a release tag when reproducing a particular engine version.

## Creating a project

Run `quasar-editor` outside a project to open the launcher. It lists your
projects and has a form for a new one: 3D or 2D, a name, a folder (by default
`~/games/<name>`) and the Quasar version to use. **Create and open** makes a Git
repository with a first commit, builds the project's editor and opens it.

In a terminal:

```sh
quasar-editor new ~/games/space-game --name "Space Game"
quasar-editor new ~/games/cave-game --kind 2d
quasar-editor open ~/games/space-game
```

A 3D project starts as a small scene to replace. A 2D project starts as a
platform game with tile maps, coins, a door to a second scene and tests.

| Option of `new` | |
|---|---|
| `--name NAME` | Title of the game. The package name is made from it |
| `--kind 3d` or `--kind 2d` | What the project starts as. Default `3d` |
| `--quasar-tag`, `--quasar-branch`, `--quasar-path` | A release, a branch or a local checkout of Quasar. The default is the release of `quasar-editor` |
| `--no-git` | Don't make a Git repository |

A project is a Cargo workspace with two packages:

```text
quasar.toml        project settings
scenes/            scene files
assets/            models, pictures, sounds, tile maps
game/              the game: a library and a program
editor/            this game's editor, one line of code
```

The editor is a program of your project because it has to know your game's Rust
types. That is how your own components appear in the inspector with their real
fields. The game never depends on the editor, so a release build doesn't contain
it.

**In a project, `cargo editor` opens the editor.** File > Projects... goes back
to the launcher.

The first build compiles all of Quasar and takes several minutes. Projects share
what they compile in `~/.cargo/quasar/build`, so the next project starts much
faster. You can delete that folder at any time. To give a project its own, remove
the `[build]` section from its `.cargo/config.toml`.

### Project settings

`quasar.toml` is in the project's folder:

| Setting | |
|---|---|
| `name` | The game's name |
| `main_scene` | The scene that the game starts with. File > Start the game with this scene changes it |
| `assets` | The asset folder |
| `pixels_per_unit` | Size of pictures that you add: with 16, a picture of 16 by 24 pixels is 1 by 1.5 units. Without it, every picture is one unit tall. New scenes open in the 2D view when it is set |
| `pixel_art` | `true` keeps the pixels of added sprites sharp |
| `format_on_save` | `true` runs rustfmt when you save a Rust file |
| `theme` | `dark`, `light` or `midnight` |
| `[shortcuts]` | [Keyboard shortcuts](#shortcuts-and-preferences) |
| `play_command`, `play_watch` | [Playing in a separate process](#in-a-separate-process) |

## The window

| Panel | |
|---|---|
| Scene | The nodes of the scene, as a tree |
| Viewport | The scene as the game draws it, or the running game |
| Inspector | The components of the selected node |
| Assets | The asset folder |
| Code | A code editor for the project's files |
| Terminal | Your shell |
| Console | Every action performed so far, and a line to type [actions](editor-automation.md#actions) into |
| History | The undo steps |
| Profiler, Memory | What the editor itself uses |

Tools such as Tiles, Sprites, Particles and Material have panels of their own,
beside the Console. Tools for the viewport are in the toolbar when the scene has
something for them, such as a landscape or a tile map.

**Ctrl+Shift+P** or **F1** opens the command palette, which finds every action by
name. Help > Keyboard shortcuts lists all keys. On macOS, use Cmd for Ctrl. The
window works with screen readers (Orca, Narrator, VoiceOver).

### Arranging panels

Drag a panel's tab to move it: onto another tab bar to join it, to the side of a
panel to split it, or to an edge of the window. A preview shows where it will
land, and Escape cancels. Drop a tab outside the window, or use Window > Float
panel in a window, to put it on another monitor. Closing that window docks its
panels again.

Close a panel with the × on its tab and reopen it from the Window menu. Ctrl+M or
a double-click on a tab maximizes it. Window > Reset layout restores the default.
The viewport always stays in the main window.

## Scenes

A scene is a tree of nodes, each with an ID and components. Ctrl+S saves the open
scene along with the tile maps, materials and other assets you changed. File >
Save everything also saves code files.

[Scene files](scenes.md) describes the format and
[Game components](components.md) what you can put on a node.

### The scene tree

**Add** (Shift+A) opens a searchable list of ready-made nodes: shapes, lights, a
sky, a landscape, a sea, a floor, a crate that falls, a character, a trigger, sprites, a tile map,
UI, particles, sounds and more. The new node stands on whatever is in the middle
of the view. Add inside selection (Ctrl+Shift+A) makes it a child of the selected
node. These are ordinary nodes, and you can change or remove any of their
components.

- Click a row to select it, Shift+click for a range, Ctrl+click to add or remove
  one. Double-click to look at the node.
- Drag rows to reorder them or to change their parent. Nodes keep their position
  in the world.
- F2 renames the selected node. Other components that contain the old ID are
  listed in the status line. Update those, and any code that uses the ID,
  yourself.
- Copy, cut, paste and duplicate (Ctrl+C, X, V, D) include child nodes. The
  clipboard holds plain JSON, so you can paste into another scene or project, or
  into a text file.
- The icons at the end of a row show and hide the node, or lock it so that clicks
  in the viewport pass through it. This isn't saved in the scene.

### The inspector

The inspector shows every field of every component on the selected node. Fields
that the scene file leaves out show their defaults.

- Click a number, type another and press Enter, or drag its label sideways to change it. Hold
  Shift for small steps. Rotations are in degrees here (the file has a
  quaternion).
- Click a color for the picker. **Strength** above 1 makes glowing materials
  brighter.
- For a field that holds a file, use the folder button or drop a file from Assets.
- A list of things with fields, such as the parts of a `Ragdoll`, shows how many
  there are. Change that number to add or remove at the end; a new one is like the
  last.
- The arrow at the end of a changed field resets it to the default.
- The link button beside the scale keeps its proportions.
- With several nodes selected, a field in which they differ shows "—". A change
  applies to all that have the component, and dragging a label adds the same amount
  to each.
  Moving one of them on Y moves all on Y and leaves X and Z alone.

**Add component** lists what the node doesn't have yet, your game's components
first. Right-click a component's name to copy, paste, reset or remove it.

### Prefabs

A prefab is a scene file that other scenes use as a single node. Build a crate
once, place a hundred of them, and change them all in one place.

- **Create one** with Save as prefab in a node's right-click menu, or drag the
  node onto the Assets panel. The node and its children go to
  `assets/prefabs/<id>.scene.json`, and an instance takes their place.
- **Place one** by dragging the file from Assets into the viewport.
- **Change one instance** in the inspector, which lists the nodes inside the
  prefab. Those changes are stored in your scene, and an arrow resets them.
- **Change all instances** with **Open**, which opens the prefab as a scene; the
  **Back to** button above the tree saves it and returns. While it is open by
  itself, a prefab without a sun or a camera is lit from where you look. Or change one instance
  and press **Apply** to write its changes into the prefab.
- **Unpack** turns an instance into ordinary nodes.
- **Place one from code** with
  [`spawn_prefab`](scenes.md#placing-a-prefab-from-code).

Undo restores the scene but not the prefab's file.

## The viewport

The viewport draws the scene with your game's own renderer, so it looks as it
does in the game. A component that the game no longer has is left out: the
editor lists it when the scene opens and keeps its values until you remove it. The grid, icons for lights, cameras and sounds, and the
gizmo are drawn on top. Particles and sprite animations play while you edit.

| Do this | To |
|---|---|
| Click | Select. Shift or Ctrl adds to the selection |
| Drag from an empty spot | Select everything in the rectangle |
| W, E, R | Switch the gizmo to move, rotate or scale |
| Hold Ctrl while dragging | Turn snapping on, or off when Snap is on |
| End | Drop the selection onto whatever is below it |
| F | Frame the selection |
| Hold the right button | Look around, and fly with W, A, S, D, E (up) and Q (down). Shift is faster, the wheel changes the speed |
| Drag the middle button, or Alt and the left one | Orbit. With Shift, pan |
| Wheel | Zoom |
| Num 1, 3, 7 | View from the front, the right or above. With Ctrl, from the opposite side |

To aim a camera or a light, fly to where it should be and choose Edit > Move to
the view's camera. View > Look through selection does the reverse.

Models, pictures and prefabs dropped from Assets land on what is under the
pointer.

### The 2D view

Scenes with a 2D camera open in the 2D view. The **2D** and **3D** buttons switch
at any time.

- Click a sprite to select it. The front one comes first; click again for the one
  behind it.
- Drag to move the selection. Shift keeps it on one axis. With Snap on, edges and
  centers align to the grid.
- Drag the handles of a sprite to change its size. Shift keeps its proportions,
  Alt keeps its center in place.
- Drag either the right or the middle button to pan.

A frame around each camera shows what a 16:9 window will show.

### Game UI

[UI components](game-ui.md) show in the viewport at the size they have in the
game. Click one to select it, drag to move it, and use its handles to resize it.
A panel that arranges its children in a row, a column or a grid decides their
position, so those can only be resized. View > Game UI hides the UI.

If a scene has [several levels](whole-games.md), the viewport shows the level
that the selected node is in. The View menu switches between them.

## Assets

The Assets panel shows the project's asset folder, with previews of pictures,
models, prefabs, materials, sprite sheets and tile maps. Files that other
programs add or change show up by themselves.

Drag a file into the viewport to add it to the scene:

| File | Becomes |
|---|---|
| `.glb`, `.gltf`, `.model.json` | A `Mesh`, with an `Animation` if the model has clips |
| `.png` | A `Sprite` |
| `.sprites.json` | A `Sprite` with an `Animation` |
| `.tilemap.json`, `.tmj` | A `TileMap` |
| `.particles.json` | `Particles` |
| `.material.json` | The material of the object you drop it on |
| Sounds | A `Sound` |
| `.scene.json` | A prefab instance |

You can also drop a file onto a node in the tree, which adds it as a child, or
onto a field in the inspector. A double-click opens tile maps, sprite sheets,
particle effects and materials for editing, plays sounds, and adds anything else
to the scene.

Right-click a file for more. **Rename or move…** also updates every reference to
the file in all of the project's scenes. **Find uses** lists them. **Delete**
moves the file to `.quasar/trash` in the project. Paths in your Rust code are not
updated.

For pictures other than PNG, turn on `quasar`'s `jpeg`, `webp`, `gif` or `bmp`
feature in `game/Cargo.toml`.

### Tile maps

Add > Tile map makes a node for a map. Press **New tile map…** in the inspector
and choose a picture of tiles and the size of one tile in pixels. The map grows as
you paint, unless you give it a width and a height. **Edit tiles** in the
inspector, or a double-click in Assets, opens an existing map. The panel needs the
`tilemap` feature in the game, which 2D projects have.

The Tiles panel has these modes:

| Mode | |
|---|---|
| Brush | Paints the chosen tile. Shift erases, Ctrl+drag fills a rectangle |
| Erase, Rectangle | |
| Fill | Fills a connected area |
| Pick | Takes the tile under the pointer |
| Select | Selects an area. Copy turns it into a stamp for the brush |

Flip X, Flip Y and Rotate turn the tile before you paint it.

**Collision.** Choose **Solid**, **Platform** (stand on it, jump through it from
below) or **Ladder** above the tiles, then click the tiles that should have it.
**All of it is solid** does this for a whole layer. The node also needs a
`Collider`, which Add > Tile map includes.

**Layers.** Each layer has an opacity, an offset and a parallax factor, and can be
hidden, renamed and reordered. Object layers hold the points and areas from
[tile worlds](tile-worlds.md).

**+ Tiles from a picture…** adds another tileset; all tiles of a map have the same
size. If the map has tiles with automatic edges, painting picks the fitting tile.
You can open maps from [Tiled](https://www.mapeditor.org) (`.tmj`), except
isometric and hexagonal ones.

### Sprite sheets

A sprite sheet is a picture with many frames and a `.sprites.json` file that says
how to cut it. Right-click a picture in Assets and choose **Cut into frames…**, or
use the same button under a `Sprite` in the inspector. The Sprites panel opens:

- Set the frame size under **All frames**. **Edge around all** and **Gap between**
  are for sheets with margins.
- Add a clip for each animation, and give it a name and a speed in frames a
  second.
- Click frames of the picture to add them to the clip. Each frame of a clip can
  have its own duration, and an event name in **Tells the game**, such as `step`,
  which your code receives when the frame shows.
- **Show on** puts the sheet and the clip on the selected node.

See [2D scenes](rendering-2d.md) for playing clips from code.

### Materials

A `.material.json` file holds a material that several objects share. Choose
**New material…** in the right-click menu of Assets and start from an example such
as plastic, wood or gold, or press **Save as a file…** under a `Material` in the
inspector. Drop the file on an object to use it.

Double-click it to edit it in the Material panel. The scene updates while you drag
a value. [Realistic materials and light](realistic-lighting.md) explains the
fields. While an object uses a file, its own material fields are ignored and the
inspector hides them.

**New shader…** makes a [shader for materials](material-shaders.md). Name it in the
`shader` field of a material, and its parameters appear below. The viewport follows
while you edit the shader in the Code panel. **New material graph…** makes one from
blocks and wires in the [Graph panel](material-graphs.md) instead. Drop either on an
object to use it.

### Animations of models

Adding a model that has animation clips also adds an `Animation`. Choose a clip in
the inspector and press **Preview** to see it move in the viewport. Previewing
doesn't change the scene.

### Clips on a timeline

[Clips](animation.md#doors-lights-and-everything-else) change any field of a node
over time: a door opens, a lamp flickers. To make one, give the node a
`PropertyClips` and press **New clips…** in the inspector, or double-click a
`.clips.json` file. **Edit clips** opens the ones it has.

The Timeline panel shows the clips of the file, and a row for each field that the
clip changes. Drag along the times to see the clip in the viewport at that moment.
**Show** goes back to the scene as it is, which a clip never changes.

To animate something, move the playhead and change it: in the viewport with the
handles, or in the inspector. If the field has a row, it gets a key there. With
**Record** on, every field you change gets a row and a key. **+ Track…** adds a row
without that.

- Drag keys to move them, with a box around several of them or with Shift to
  select more. A double-click in a row adds a key.
- Below the rows are the time and value of the selected key, and how the value goes
  on from there: evenly, gently, with a jump, past the next key and back, or along
  a curve of your own.
- Click the name of a row to see its values as lines, and to choose how it goes
  between all its keys.
- **+ Marker…** adds a moment that your game hears of as an
  [`AnimationEvent`](animation.md#events-in-a-clip).
- The wheel over the times shows a shorter stretch.
- A red row changes something that isn't there, for example after you renamed a
  node.

If the node also shows a model, its clip of the same name plays along. Undo, redo
and saving work as for the scene.

### Particle effects

**New particle effect…** in the right-click menu of Assets makes a
`.particles.json` file from an example: fire, smoke, sparks, an explosion, dust,
magic, rain or snow. If the 2D view is open, you get a flat effect. **Add to
scene** in the Particles panel places it, and it plays while you edit.

An effect is made of parts, such as the flames and the smoke of a fire. The panel
shows the settings of one part at a time; [Particles](particles.md) explains them.

### Sounds

Double-click a sound to hear it, or drag it into the scene to add a `Sound`.
**Listen** in the inspector plays it with the volume and pitch set there. The
`sound` feature has to be on in the game.

### Where agents can walk

Select a node with an `Agent` and press **Show walkable** in the inspector: the
viewport shows [everywhere it can go](nav.md#seeing-where-an-agent-can-walk), and
a click shows the path there. A **Way across** is a
[link](nav.md#ledges-ladders-doors-and-portals) over a gap or through a door:
press **Set the end** and click where it leads. Comes with the `navigation` feature.

### What characters do

Double-click a `.tree.json` to edit a [behaviour
tree](behaviour-trees.md#in-the-editor) in the **Behaviour** panel, with the
actions and facts of your game. While the game plays, the panel shows what the
selected character is doing and how its choices score. Comes with the
`behaviour-trees` feature.

### Preparing the assets

The **Cooking** panel [prepares the assets](cooking.md#in-the-editor) for the finished
game, and lists mistakes in shaders, models and materials. Comes with the `cook` feature.

### Block worlds, landscapes and content

The editor has tools for other kinds of worlds:

- Place, sculpt and copy blocks in a [block world](block-worlds.md), and build
  structures to stamp into it. Comes with the `voxel-world` feature.
- Raise, paint and plant a [landscape](outdoor-worlds.md). Comes with the `terrain`
  feature.
- Browse, change and place the things you defined in [content
  files](content.md). Comes with the `content` feature.

`editor-tools` is a feature of `quasar` that turns on all of these. Add it beside
`editor-gui` in the project's `editor/Cargo.toml`.

## Play mode

F5 plays the scene as it is now, saved or not, inside the viewport. The game runs
on a copy, so nothing it does changes your scene. If it panics or quits, play mode
ends with the reason in the status line.

| Key | |
|---|---|
| F5 | Play, or resume |
| F6 | Pause |
| F7 | Run one tick |
| F8 | Stop |

The game has the keyboard and mouse while the viewport has a blue outline. Click
outside the viewport to take them back and inside it to return them. F1 and the
keys above always go to the editor.

**Scene view** shows the running game through the editor's camera. The inspector
shows the live values. The scene can't be edited while the game runs. If the game
has [states](whole-games.md), such as a pause menu, a menu in the toolbar switches
between them.

To keep what changed during play, stop with the action `stop keep=true` from the
console or the command palette. It writes the running game's values into the scene
as one undo step.

If your code changed, Play first rebuilds the editor in the background, reopens it
where you were and then starts the game. If the build fails, the editor stays open
and lists the errors under Problems.

### In a separate process

Play > Play as separate process runs the game in its own window with the command
in `quasar.toml`, so a crash or a hang can't affect the editor:

```toml
play_command = ["cargo", "run", "-p", "mygame", "--", "--scene", "{scene}", "--remote", "{addr}"]
play_watch = ["game/src"]
```

The editor fills in `{scene}` and `{addr}` and controls the game over [remote
control](tools.md). When a file in `play_watch` changes, it rebuilds and restarts
the game.

## Writing code

The Code panel edits the project's files, next to the viewport. It has multiple
cursors, find and replace, project search, folding, and syntax colors for Rust,
TOML, JSON, WGSL and Markdown.

| Key | |
|---|---|
| Ctrl+P | Open a file by name |
| Ctrl+Shift+F | Search the project |
| Ctrl+F, Ctrl+H | Find, find and replace |
| Ctrl+D, Alt+click | Another cursor: at the next occurrence, or where you click |
| Ctrl+/ | Toggle comments |
| Ctrl+G | Go to line |
| Ctrl+B | Run `cargo check` |
| Ctrl+Space, F12, F2 | Completion, go to definition, rename |

Completion, errors as you type and the other language features need rust-analyzer:
`rustup component add rust-analyzer`.

F12 also leads into code outside the project, such as the standard library. Those
files are only shown.

The Code menu can write the first version of a component or a system for you:

- **New component...** writes `game/src/components/<name>.rs` with the struct, its
  fields and defaults, and registers it.
- **New system...** writes `game/src/systems/<name>.rs` with a query over the
  components you name, and adds it to a schedule.
- **Add field...** adds a field to a component and its default.

They also maintain the `mod.rs` files of those two folders and add a line to
`lib.rs`. A file that is there already is never replaced, and neither is a `mod.rs`
that you wrote yourself: the editor then says which lines to add. New components show up in the inspector after a rebuild, which starts by
itself after these commands. After writing one by hand, press Ctrl+Shift+R. The
editor reopens with the same scene, layout and open files, including unsaved
changes, but without terminals and undo history.

You can use any other code editor at the same time. Files that change on disk are
reloaded, or you are asked first if you have unsaved changes to them.

## Building the finished game

File > Build finished game, or `cargo editor build`, makes a release build in
`dist/` with the scenes and assets beside the program. The folder runs from
anywhere and doesn't contain the editor. Copy or zip it to share the game.

In a project with a `cook.toml` the assets are [cooked](cooking.md), so that they load
faster. The project's editor needs the feature `cook` for that.

Without the editor:

```sh
cargo build --release
mkdir -p dist && cp -r target/release/mygame assets scenes dist/
```

## Shortcuts and preferences

Edit > Preferences sets the theme, the size of the interface, formatting on save,
and whether the editor reopens where you left off. The settings apply to all your
projects and are in `editor.toml` in `~/.config/quasar` (`%APPDATA%\quasar` on
Windows, or the folder in `QUASAR_CONFIG_DIR`):

```toml
theme = "light"
ui_scale = 1.25          # leave out to follow the screen
format_on_save = true
reopen = false           # start with the main scene

[shortcuts]
"ctrl+shift+b" = "build.check"
"ctrl+alt+z" = "camera.zoom factor=0.5"
```

A shortcut runs an [action](editor-automation.md#actions), with arguments if it
needs them. A key is a letter, a digit, `num0` to `num9`, `f1` to `f12`, a sign
such as `/`, or `delete`, `escape`, `home`, `end`, `pageup`, `pagedown`, `insert`,
`backspace`, `enter`, `tab`, `space`, `up`, `down`, `left` or `right`; an unknown
one is refused. The same table in `quasar.toml` sets shortcuts for one project. Your
own settings win over the project's.

## Autosave and recovery

Every 20 seconds the editor writes a copy of unsaved work to `.quasar/recovery` in
the project. Your files only change when you save. After a crash, the editor offers
to restore the copy when you open the scene or file again. Closing the window with
unsaved changes asks first.

If another program changes the scene, code file, tile map, material or other asset
that you have open, it reloads. If you have unsaved changes to it, the editor asks
which version to keep.

`.quasar/` also remembers the open scene, layout and files. It is safe to delete
and ignored by Git.

## Working without the editor

A project is ordinary Rust code and text files. All of this works on a computer
where the editor was never built:

| Task | |
|---|---|
| Run the game | `cargo run` |
| Change a scene | Edit `scenes/*.scene.json`. [Scene files](scenes.md) has the format |
| Add a component or system | Add a file under `game/src/components/` or `game/src/systems/` and list it in the folder's `mod.rs`, as in [Getting started](getting-started.md) |
| Check a scene | `cargo run -- --ticks 1` loads it and reports the first mistake |
| See a scene | `cargo run -- --screenshot shot.png` |
| Play from a script or an AI agent | `cargo run -- --remote 127.0.0.1:7777`, then [remote control](tools.md) |

These are the formats the editor writes:

| Files | Format |
|---|---|
| Scenes and prefabs | JSON, one value per line in a stable order, so diffs stay small |
| Tile maps, sprite sheets, materials, particle effects, animation clips, block and landscape edits | JSON |
| `quasar.toml`, preferences | TOML |
| Code | Rust |

To use the editor's own operations without its window, see [Scripting the
editor](editor-automation.md).
