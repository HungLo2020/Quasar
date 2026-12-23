# Game components

Most of a game's scene is made of ready components: things that are drawn,
bump into each other, make sound, or sit on the screen in front of the game.
They are plain data. You can add them in the [editor](editor.md)'s inspector,
write them in a [scene file](scenes.md), or spawn them from Rust, and they do
the same thing each time.

A new project has all of them. In a project without them, ask for the umbrella
crate's features and add the plugins:

```toml
quasar = { ..., features = ["render", "physics-3d", "sound", "input"] }
```

What only some games have is a feature of its own, so the others don't carry it:

| Feature | Components |
|---|---|
| `terrain` | `Terrain`, `Foliage`, `LoosePlant` |
| `sky` | `Sky`, `DayTime`, `Weather` |
| `water` | `Water` |
| `tilemap` | `TileMap`, `TileWorld`, `TileViewer` |
| `liquid` | water and lava in tile maps and blocks |
| `particles` | `Particles` |
| `vehicles` | `Vehicle`, `Wheel`, `Seat`, `ChaseCamera` |
| `lights-2d` | `Lighting2d`, `Light2d`, `BlocksLight` |
| `voxel-world` | `VoxelWorld` and what belongs to it |

When a scene has one of them and the game was built without its feature, the game
says so where it prints its problems.

```rust
app.add_plugins((
    ComponentsPlugin, // Transform, and smooth movement
    StandardRenderPlugin::default(),   // drawing and the on-screen UI
    PhysicsPlugin::three_d(),          // or two_d(), with physics-2d
    SoundPlugin,
));
```

### Picture and sound formats

PNG pictures and WAV and Ogg Vorbis sound always work. Each other format is a
feature of the umbrella crate, so a game only holds the decoders it uses:

| Feature | Files |
|---|---|
| `jpeg` | JPEG pictures |
| `webp`, `gif`, `bmp` | these pictures, and JPEG; of an animation, the first picture |
| `mp3`, `flac` | this sound, with exactly the length it had before |
| `aac` | AAC sound, alone or in an MP4 file (`.m4a`). It starts and ends with a moment of silence, so do not use it for loops |

They work everywhere a picture or sound is loaded: components, the screen, the
editor, `quasar-pictures` and `Clip::load`. A file whose format is off says which
feature reads it. The sound decoders for these formats come from
[Symphonia](https://github.com/pdeljanov/Symphonia), which is under the MPL 2.0.

### The components

| What for | Components |
|---|---|
| Drawing | `Camera`, `Mesh`, `Sprite`, `TileMap`, `Light`, `Text`, `Animation`, `Animator`, `Particles`, `Look`, `ShaderPack`, `FollowCamera` ([the standard renderer](render-graph.md#standard-renderer)) |
| Realistic light | `Material`, `Lighting3d`, `BouncedLight`, `ReflectionProbe` ([guide](realistic-lighting.md)) |
| Big 2D worlds | `TileWorld`, `TileViewer`, `Lighting2d`, `Light2d`, `BlocksLight`, `Floats` |
| Outdoor worlds | `Terrain`, `Foliage`, `LoosePlant`, `Sky`, `DayTime`, `Weather`, `Water`, `Floats` ([guide](outdoor-worlds.md)) |
| Block worlds | `VoxelWorld`, `VoxelViewer`, `VoxelOutline`; `quasar::systems::physics::SolidBlocks` for ground that the game keeps itself |
| Physics | `Body`, `Collider`, `Character`, `Velocity`, `Force`, `Joint` |
| Vehicles | `Vehicle`, `Wheel`, `Seat`, `Sitting`, `ChaseCamera` ([guide](vehicles.md)) |
| Finding a way | `Agent` |
| Places and saved games | `Level`, `Persistent`, `Keep`, `KeepsAwake`, `MovingOrigin`, `WorldPosition` ([guide](whole-games.md)) |
| Objects from files, behaviours | `Kind`, which stands for a [file](content.md) with components; `Turn` and `Dice`, for [behaviours](behaviours.md) |
| Friends who join | `Shared`, `EachPlayer`, `Owner`, `SeenByOthers` ([guide](multiplayer.md)) |
| Sound | `Sound`, `SoundListener` |
| On-screen UI | `UiPlace`, `UiPanel`, `UiLabel`, `UiButton`, `UiPicture`, `UiBar`, `UiSlider`, `UiToggle`, `UiTextBox`, `UiChoice`, `UiSlot`, `UiSlots`, `UiTip`, `UiEffect` |

In a scene file, fields that are left out have their usual value:

```json
{
  "id": "crate",
  "components": {
    "Transform": { "translation": [0, 4, 0] },
    "Mesh": { "shape": "cube", "color": [0.7, 0.45, 0.2, 1] },
    "Body": {},
    "Collider": {}
  }
}
```

`cargo editor schema` lists every component with its fields and their usual
values, for scripts and AI agents.

For a menu, a pause, several scenes and saved games, go on with
[Menus, scenes, levels and saves](whole-games.md), and then with
[Playing together](multiplayer.md). For many kinds of objects and blocks, see
[Content in files](content.md) and [Behaviours](behaviours.md).

## Smooth movement

A game's systems in `FixedTick` run at a fixed rate, 60 times a second in a new
project (`app.set_clock(Clock::new(60.0, 8))`). The screen is drawn as fast as
it can show pictures. What a tick moved is drawn on its way there, so movement
is smooth at any rate. The game itself always sees where things really are.

* A teleport is drawn sliding across the level unless you say so:
  `motion.jump()` on the entity's `Motion` component.
* What a `Frame` system moves (looking around with the mouse) is drawn exactly
  where it put it.
* A `Frame` system that follows something reads where it is drawn from the
  `DrawnTransforms` resource, and `SmoothMotion(false)` turns all of it off.

## Shadows and animated models

Lights cast shadows, and meshes cast and receive them. Turn that off for one
light or one mesh with its `shadows` field. A sun's `shadow_distance` says how
far from the camera shadows go: shorter is sharper. `Camera.ambient` is the
light that is everywhere, and so how dark the shadows are.

`Mesh` loads `.glb` and `.gltf` models, also ones with a skeleton. `Animation`
next to it plays one of the model's clips:

```json
"Mesh": { "shape": { "model": "fox.glb" } },
"Animation": { "clip": "Walk" }
```

```rust
fn run(mut foxes: Query<(&Velocity, &mut Animation)>) {
    for (velocity, mut animation) in &mut foxes {
        // Does nothing while it is playing already; else fades over to it.
        animation.play(if velocity.linear.length() > 0.1 { "Run" } else { "Survey" });
    }
}
```

`play_once` holds the last pose at the end, and `AnimationState` says how far
the clip is. Without a name the first clip plays. The inspector shows the
model's clips in a drop-down; `cargo editor` action `asset.clips {"path":
"fox.glb"}` lists them.
Press **Preview** there to [watch a clip](editor.md#animations-of-models) without playing
the game.

## Choosing animations by rules

Once a character has more than a few clips, `Animator` beside the `Animation` keeps the
rules in one place: states, and what leads from one to another. It works for models and
for sprites.

```json
"Animator": {
  "start": "idle",
  "states": {
    "idle": { "clip": "Survey" },
    "run": { "clip": "Run", "speed": 1.2 },
    "jump": { "clip": "Jump", "looping": false }
  },
  "transitions": [
    { "to": "jump", "duration": 0.1, "condition": { "Trigger": "jump" } },
    { "from": "jump", "to": "idle", "duration": 0.2, "condition": { "StateTimeGreater": 0.8 } },
    { "from": "idle", "to": "run", "duration": 0.2,
      "condition": { "Float": { "parameter": "speed", "compare": "Greater", "value": 0.1 } } },
    { "from": "run", "to": "idle", "duration": 0.2,
      "condition": { "Float": { "parameter": "speed", "compare": "LessOrEqual", "value": 0.1 } } }
  ]
}
```

The game only says what is going on:

```rust
animator.set("speed", velocity.linear.length());
animator.set("swimming", true);
animator.trigger("jump"); // counts until a transition uses it
```

The first transition that fits is taken; one without `from` leads out of any state.
`duration` is how many seconds the clips fade over, and nothing else changes until then.
Conditions can be joined with `All` and `Any`. `AnimatorState` says which state it is in,
and a mistake in the rules is printed when the entity appears. In code, write the same with
`Animator::new("idle").with_state(…).with_transition(…)`. Playing parts of two clips at once,
such as waving while walking, needs [`StateMachine`](animation.md) without components.

## Sprite sheets

A sheet is a picture with many frames, and a small `.sprites.json` file that
says how it is cut and which clips the frames make:

```json
{
  "image": "sprites/hero.png",
  "frame": [16, 24],
  "clips": {
    "idle": { "frames": [0, 1], "fps": 3 },
    "run": { "frames": [4, 5, 6, 7], "events": { "1": "step", "3": "step" } }
  }
}
```

Name the file where a picture would go, and add an `Animation` to play a clip:

```json
"Sprite": { "image": "sprites/hero.sprites.json", "smooth": false },
"Animation": { "clip": "idle" }
```

Frames are counted from 0 at the top left, row by row. `margin` and `spacing`
are for sheets with pixels around or between them, `times` gives every frame its
own number of seconds, and `areas` lists frames that differ in size.
[`SpriteSheet`](https://github.com/HungLo2020/Quasar/blob/main/crates/quasar-components/src/sprites.rs)
explains every field. The editor makes sheets and clips [by hand](editor.md#sprite-sheets).
`smooth: false` keeps pixel art sharp. Without an
`Animation`, `frame` says which frame to show.

`play`, `play_once` and `AnimationState` work as they do for models; only
fading is left out. A clip can also tell the game when it comes to a frame, so
that the sound of a step is heard when the foot is down:

```rust
fn steps(mut events: MessageReader<AnimationEvent>) {
    for event in events.read().filter(|e| e.event == "step") {
        println!("{} put a foot down", event.entity);
    }
}
```

`events` are counted by the place in `frames`, from 0. Clips move on with the
ticks, so events also come on a server that draws nothing. The standard
renderer adds all of this. A server without it uses the feature `sprites` and
`SpritePlugin`.

Sprites from the same picture are drawn together, so thousands of them cost
little. A PNG that is only a collection of pictures needs no sheet: `area` picks
the part to show, in pixels.

In the editor, `asset.sheet {"path": "sprites/hero.png", "width": 16, "height":
24}` makes a sheet of a picture to start from. Dropped into a scene, a sheet
plays while you edit, and a changed file shows within a second.

## Tile maps

```json
{ "id": "level", "components": {
    "TileMap": { "map": "maps/cave.tmj", "tile_size": 1 },
    "Collider": {} } }
```

draws a map made with [Tiled](https://www.mapeditor.org/) (`.tmj`) or in the
[editor](editor.md#tile-maps) (`.tilemap.json`), its top left corner at the entity.
Pictures of tiles are named from the map's folder and may be anywhere in the asset
folder (`../pictures/tiles.png`).
With a `Collider` beside it (feature `physics-2d` or `physics-3d`), tiles stop
what moves if they, or their whole layer, have the boolean property `solid`.
Neighbouring solid tiles are joined, so nothing gets caught on the edges
between them.

`layer` is the `Sprite` layer of the map's furthest layer; each next one is one
higher. A sprite on the same layer as a layer of trees is drawn among them.

`TileGrid`, added beside it, has the tiles as they are now. Change them and
what is drawn, solid and in the way of agents follows:

```rust
fn dig(mut maps: Query<(&mut TileGrid, &TileMap, &GlobalTransform)>, pick: Res<Pick>) {
    for (mut grid, map, place) in &mut maps {
        let (x, y) = grid.tile_at(map, place, pick.at);
        if let Some(ground) = grid.layer("ground") {
            let _ = grid.set_tile(ground, x, y, 0); // 0 is no tile
        }
    }
}
```

The map's file stays as it is. `TileGrid::write_to` puts the changed tiles into
a `Map` that can be saved. A file that is changed while the game runs is loaded
again. More on the format: [`quasar-tilemap`](https://github.com/HungLo2020/Quasar/blob/main/crates/quasar-tilemap/README.md).

Tiles that pick their own edges, worlds too big for memory, light and darkness,
water, platforms and ladders: [Big 2D worlds](tile-worlds.md).

## A camera for 2D

A camera with `"projection": {"kind": "orthographic", "height": 12}` shows 12
units from top to bottom. Put it at 100 on z to look at a flat scene. With
`FollowCamera` it comes after the node it is in:

```json
{"id": "camera", "parent": "player",
 "components": {
   "Transform": {"translation": [0, 0, 100]},
   "Camera": {"projection": {"kind": "orthographic", "height": 12}},
   "FollowCamera": {"room": [1.5, 1], "offset": [0, 1.5]}}}
```

| Field | |
| --- | --- |
| `speed` | how quickly it comes after; 0 is always right with it |
| `room` | how far the node may go sideways and up or down before the camera comes along |
| `offset` | where the middle of the view is, from the node |
| `inside_maps` | on by default: it never shows what is outside of the level's tile maps. Those with a `Collider` count, or all if none has one |
| `open_sky` | on by default: what is above the maps may be seen. Turn it off for a cave, or a map seen from above |
| `area` | the left, bottom, width and height of what it may show, instead of the maps |

It is there at once when the scene opens and after a
[`Motion::jump`](#smooth-movement) of the node. In the editor's Add list it is
**2D follow camera**.

## Block worlds

```json
{ "id": "land", "components": {
    "VoxelWorld": { "blocks": "blocks.toml", "terrain": "hills", "seed": 7 } } }
```

is a world of blocks without end, loaded around the camera, lit, solid and
ready to dig in (feature `voxel-world`, plugin `VoxelPlugin`). Its own page
shows everything: [Block worlds](block-worlds.md).

## Particles

`Particles` lets out smoke, sparks, rain or magic where the entity is:

```json
"Particles": { "file": "effects/campfire.particles.json" }
```

The file is one effect, or a list of effects that belong together (smoke, then
flames, then sparks; each is drawn over the one before). Every field has a usual
value, so a file only says what is different:

```json
{
  "rate": 60, "life": [0.6, 1.1], "spread": 12, "speed": [0.8, 1.6],
  "size": [0.7, 0.2], "glow": true,
  "colors": [[1, 0.7, 0.2, 0], [1, 0.4, 0.1, 0.6], [0.3, 0, 0, 0]]
}
```

Two numbers are the least and the most, except for `size`, which goes from the
first to the second while a particle lives, as `colors` do. `rate` is how many
appear a second and `burst` how many at once. Set `flat` in a 2D game.
[`ParticleEffect`](https://github.com/HungLo2020/Quasar/blob/main/crates/quasar-particles/src/effect.rs)
explains every field. An effect can also be written in the component itself, as
`effect`.

```rust
commands.spawn((Particles::once("effects/explosion.particles.json"), place)); // gone when it is over
```

An effect can have up to 20,000 particles in the air. With `"many": true` the graphics
card moves them, and there can be a million: for a snowstorm or a waterfall. Those
are not sorted, so ones that glow or are small look best, and they don't light up a
2D scene.

`playing` turns one on and off. Particles are only for show: they don't bump
into anything, and a server without a renderer doesn't move them. The editor
plays them while you edit, shows a changed file within a second, and has
[a panel](editor.md#particle-effects) to make them, with examples.

## Fog, bloom and colors

`Look` sets the mood, for the whole scene or for a box around the entity:

```json
{ "id": "mood", "components": {
    "Look": { "tone": "film", "bloom": 0.3, "vignette": 0.2,
              "fog": { "color": [0.5, 0.55, 0.6], "start": 20, "end": 120 } } } },
{ "id": "cave", "components": {
    "Transform": { "translation": [40, -5, 0] },
    "Look": { "area": [30, 12, 30], "blend": 4, "ambient": [0.2, 0.2, 0.3], "exposure": 0.7 } } }
```

The camera blends into an area's look over `blend` units as it goes in and out;
the editor shows the area as a blue box. Where areas overlap, the one with the
highest `priority` covers the others. An area's look replaces the whole one
around it, so repeat what should stay the same.

* `exposure`, `saturation`, `contrast`, `tint` and `vignette` change the
  colors, `ambient` the light that is everywhere.
* `tone` fits what is too bright to the screen: `natural` keeps all other colors
  as they are, `soft` is flatter and `film` has more contrast.
* `bloom` makes bright things glow: anything brighter than `bloom_from`, such as
  a `Mesh` with a high `emissive`.
* `fog` has fog by distance (`start`, `end`), which also covers the background,
  and fog on the ground (`ground`, `ground_height`, `ground_falloff`).
* `sun_rays` and `outline` are what they say.

A `ShaderPack` draws the whole picture through a pack of shaders instead:
`"ShaderPack": { "file": "packs/dusk/pipeline.json" }`. `buffers` and `options`
change its settings, also while the game runs, and a changed file shows at once.
See [Shader packs](render-graph.md#shader-packs-data-defined-pipelines).

The usual values change nothing, and a scene without a `Look` is drawn as
before at no cost. For slower computers, offer the `LookQuality` resource in the
game's settings: `Low` keeps fog and colors only.

### Smooth edges

Slanted and round edges are drawn in steps of a pixel. The resource
`EdgeSmoothing` blends them away in the finished picture, below the UI. `auto`
does it in scenes with a [`Lighting3d`](realistic-lighting.md), `on` in every
scene, and `off` in none. Leave it off for pixel art. It is one pass over the
picture, so it costs the same however much there is in the scene. Details that
are thinner than a pixel, such as wires far away, still flicker as they move.

## Physics

* A `Collider` is something to bump into. Its `shape` fits the entity's `Mesh`
  or `Sprite` by itself, or say what it is: `{"kind": "capsule", "radius": 0.4,
  "height": 1.8}`, a `box` (`size`), a `sphere` (`radius`) or a `cylinder`. The
  viewport shows its outline.
* A `Body` makes it move: `dynamic` falls and gets pushed, `kinematic` goes
  where its `Velocity` says (doors, moving platforms), `static` stays.
* `Character` is for what a player or enemy walks with. Set `walk` to the speed
  it should go and `jump` to jump; it climbs steps and slopes, rides
  platforms and ships, keeps their speed when it leaves them (`CharacterState::carried`)
  and pushes bodies. `CharacterState::on_ground` says whether it can jump.
* `Force` keeps pushing. `Joint` ties a body to the entity it is under in the
  scene: `hinge`, `slider`, `ball`, `rope`, `spring` or `fixed`. A long arm of
  many tied bodies sags; `joint_steps` on one of the bodies makes it stiff.
* With `trigger` a collider lets things through and only reports them.
  `layer` and `ignores` say what passes through what.
* A `one_way` collider is a platform to jump up onto, and a `climb` one a ladder:
  see [Platforms and ladders](tile-worlds.md#platforms-and-ladders).

```rust
fn control(input: Res<Input>, mut players: Query<(&mut Character, &CharacterState)>) {
    let axis = |a, b| f32::from(input.0.held(a)) - f32::from(input.0.held(b));
    for (mut character, state) in &mut players {
        character.walk = 5.0 * Vec3::new(axis(Key::KeyD, Key::KeyA), 0.0, axis(Key::KeyS, Key::KeyW));
        if input.0.pressed(Key::Space) && state.on_ground {
            character.jump = 6.0;
        }
    }
}

fn collect(mut touches: MessageReader<Touch>, coins: Query<&Coin>, mut commands: Commands) {
    for touch in touches.read().filter(|t| t.started) {
        for entity in touch.entities {
            if coins.contains(entity) {
                commands.entity(entity).despawn();
            }
        }
    }
}
```

`Touching` on an entity lists what touches it now. The `Physics` resource
answers questions: `cast_ray`, `within`. `PhysicsSettings` has the gravity.
2D works the same with `PhysicsPlugin::two_d()`: everything stays in the XY
plane. More about the engine underneath: [Physics](physics.md).

## Finding a way

An `Agent` walks to its `target` by itself: around walls, over steps, up slopes
and past other agents. Add `NavigationPlugin` after the physics plugin (feature
`navigation`).

```json
{ "id": "guard", "components": {
    "Agent": { "speed": 3, "target": { "kind": "entity", "name": "player" } },
    "Character": {}, "Collider": { "shape": { "kind": "capsule" } } } }
```

```rust
fn patrol(mut guards: Query<(&mut Agent, &AgentState)>) {
    for (mut guard, state) in &mut guards {
        if state.status == AgentStatus::Arrived {
            guard.go_to(Vec3::new(8.0, 0.0, -3.0)); // or guard.follow("player"), guard.stop()
        }
    }
}
```

* There is nothing to prepare: what is in the way are the colliders and solid
  tiles of the scene as they are now. Close a door or dig a tunnel and agents
  find another way.
* With a `Character` or a moving `Body` physics moves it; set nothing else on
  their `walk` meanwhile. With neither, the agent moves the entity directly.
* `radius`, `height`, `step_height` and `max_slope` say where it fits. In a 2D
  game without gravity it goes anywhere in X and Y, as seen from above. With
  gravity and a `Character` it walks, jumps, falls and climbs:
  [Creatures that jump and climb](tile-worlds.md#creatures-that-jump-and-climb).
* When there is no way, `AgentState::status` is `Unreachable` and it goes as
  near as it can.
* `Navigation::find_path` answers the same question without an agent.
  `NavigationSettings` sets how finely and how often to look.

Searches run beside the game and take a tick or more to answer. Set
`NavigationSettings::fixed_delay` when every run must go exactly the same
(replays, lock-step multiplayer). For your own graphs, flow fields and grids,
use [`quasar-nav`](nav.md) itself.

## Sound

```json
"Sound": { "file": "music.ogg", "looping": true, "group": "music" }
```

plays a `.wav` or `.ogg` file from the asset folder ([other
formats](#picture-and-sound-formats) are optional). With a `reach` it comes
from where the entity is and gets quieter with distance, heard from the camera
or from the entity with a `SoundListener`. From code:

```rust
commands.spawn(Sound::once("coin.wav"));                    // gone when it is over
commands.spawn((Sound::once("bang.wav").from_place(30.0), place));
```

`SoundSettings` holds the player's volumes: `volume` for everything, `muted`,
and `groups` for each `Sound::group`. Sounds pause with the game unless they
have `while_paused`. A game without a window, such as a test, plays them
silently, so nothing depends on a sound card.

## On-screen UI

Anything with a `Ui...` component is on the screen. `UiPlace` says where:
against an edge, a corner or the middle (`anchor`), moved from there by
`offset`. What is below a `UiPanel` in the scene goes inside that panel, in a
column, a row, a grid, or freely placed.

A panel with `scroll` lets the mouse wheel move what does not fit in it. Its
`scroll_bar` (a width in points) adds a bar at the right edge to drag, in
`scroll_bar_color`.

Sizes are in points. A 1280 by 720 window has one pixel to a point and the UI
grows and shrinks with the window; change that with `UiSettings`.

```json
{ "id": "menu", "components": {
    "UiPanel": { "align": "stretch", "menu": true },
    "UiPlace": { "anchor": "center", "hidden": true } } },
{ "id": "title", "parent": "menu", "components": {
    "UiLabel": { "text": "Paused", "size": 36, "align": "center" } } },
{ "id": "volume", "parent": "menu", "components": {
    "UiSlider": { "value": 100, "max": 100, "step": 5, "action": "volume" } } },
{ "id": "resume", "parent": "menu", "components": {
    "UiButton": { "text": "Resume", "action": "resume" } } }
```

Controls send a `UiAction` with their `action`'s name, and keep their value in
their own component:

```rust
fn answer(
    mut actions: MessageReader<UiAction>,
    sliders: Query<&UiSlider>,
    mut settings: ResMut<SoundSettings>,
) {
    for action in actions.read() {
        if action.clicked("resume") {
            // ...
        }
        if action.changed("volume")
            && let Ok(slider) = sliders.get(action.entity)
        {
            settings.volume = slider.value / 100.0;
        }
    }
}
```

To show something else, change the component: `label.text = "Score 10".into()`,
`place.hidden = false`, `bar.value = health`.

* A panel with `menu` takes over while it is shown: arrow keys, Tab, Enter and
  a gamepad work its controls, the mouse cursor is let go, and the game gets no
  input except Escape and the gamepad's Start.
* On a page of sliders, `UiSlider.edit_first` lets the arrow keys move on until
  Enter or Space is pressed on one. `key_step` is how far a key press moves it.
* A click on the UI does not reach the game, nor does an action bound to it. While
  someone types or picks from a list, the keyboard and the gamepad's directions, A
  and B belong to the UI; sticks and other buttons still play. `UiScreen` tells what is going on:
  `pointer_over()`, `typing()`, `menu()`.
* Text boxes copy to and paste from other programs when the game runs in a window with
  the `render` feature. Without one, text stays in the game.
* Systems in the `Input` schedule that read input themselves run `after(UiSystems)`.
* Boxes can have round corners, a border or a stretched picture (`image` with
  `slice` for the edges). The font is DejaVu Sans, or
  `UiSettings::font`: a `.ttf` or `.otf`, or a `.fnt` for
  [letters drawn on a picture](text.md#picture-fonts).
* A server without a renderer adds `UiPlugin` (feature `game-ui`) to load
  scenes that have a UI in them.

In the editor the UI is shown over the scene. Click a part to select it, drag
it to move it, and drag its edges to size it; Snap rounds to ten points. What
is in a column, row or grid is placed by its panel. View > Game UI hides it
(`view.ui {"shown": false}`). A drag writes `UiPlace.offset` and
`UiPlace.size`, the same fields the inspector and the scene file have.

[Island Chase](https://github.com/HungLo2020/Quasar/tree/main/examples/island-chase)
is a small 2D game made this way: map, warden, campfire and moods are in its
scene file, and the code has only the rules.

For debug tools and editors that build a UI in code each frame, use
[`quasar-ui`](ui.md) itself.

## Slots to drag from

`UiSlots` shows rows of slots, each with a picture and a number: a backpack, a
chest, a hand of cards. What is in them is up to the game. It fills `UiStacks` on
the entity they belong to, and `UiSlots` names that entity:

```json
{ "id": "hotbar", "components": {
    "UiPlace": { "anchor": "bottom" },
    "UiSlots": { "stacks": "player", "count": 8, "columns": 8, "selected": 0 } } }
```

```rust
fn show(mut bags: Query<(&Bag, &mut UiStacks), Changed<Bag>>) {
    for (bag, mut shown) in &mut bags {
        shown.0 = bag.slots.iter().map(|slot| slot.as_ref().map(|item| UiStack {
            image: item.image.clone(),
            count: item.count,
            tip: UiTip::new(&item.name, &item.tip), // shown under the mouse
            ..default()
        })).collect();
    }
}
```

Run it at the end of `Frame`, so that the picture is never behind. When code opens
a chest, it sets `UiSlots::entity` instead of the name. The slots work by
themselves, in a menu and outside:

| | Mouse | Keyboard, in a menu | Gamepad, in a menu |
|---|---|---|---|
| Take a stack, or put it down | drag, or click twice | Enter | A |
| Take half, or put down one | right button | Ctrl+Enter | X |
| Send it to the other slots on the screen | Shift+click | Shift+Enter | Y |
| Let go | click where it was | Escape | B |

The UI never changes a stack. It sends a `UiStackMove`, and the game does what
its rules allow:

```rust
fn carry(mut moves: MessageReader<UiStackMove>, mut bags: Query<&mut Bag>) {
    for wish in moves.read() {
        // Up to `count` of slot `from`/`slot`, to any of `slots` of `to`.
        // `to: None`: dragged out of the UI, to throw it away.
    }
}
app.add_systems(InputSchedule, carry.after(UiSystems));
```

What someone picked up stays in its slot until it is put down, so closing a menu
or leaving the game loses nothing. In a multiplayer game the client sends its
moves to the host, which checks them.

`UiSlot` is a single slot. Without `stacks` it is a button with a picture and a
number, for recipes and shops. `UiTip` beside any part of the UI shows more about
it while the mouse is there, or the keyboard is on it, and always stays on the
screen.

Two examples have items to copy from:
[Outpost](https://github.com/HungLo2020/Quasar/blob/main/examples/outpost/src/items.rs)
has inventories with stack limits, chests and slots that take only some things;
[Delve](https://github.com/HungLo2020/Quasar/blob/main/examples/delve/src/items.rs)
has eight slots in a hundred lines.

### Turning, masks and blending

`UiEffect` beside any part of the UI changes how it looks without moving
anything, so it can change every frame:

```rust
// A round map that turns with the player, with a mark that always shows.
let frame = (UiPanel::invisible(UiLayout::Free), UiEffect::masked("ui/round.png"));
let map = (UiPicture::new("ui/map.png"), UiEffect::turned(-heading));
let mark = (UiPicture::new("ui/cross.png"), UiEffect::blended(UiBlend::Invert));
```

`angle` (in degrees, clockwise), `scale` and `mask` work on it and everything in
it. `pivot` is the point it turns around: `[0.5, 1.0]` is the middle of its lower
edge, for a needle. `blend` is for it alone: `add` for glows, `multiply` to
darken, `invert` to show on any background. The mouse finds a control where it
would be without the effect. In a mask within a mask only the inner one counts.
