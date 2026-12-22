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

```rust
app.add_plugins((
    ComponentsPlugin::default(),       // Transform, and smooth movement
    StandardRenderPlugin::default(),   // drawing and the on-screen UI
    PhysicsPlugin::three_d(),          // or two_d(), with physics-2d
    SoundPlugin,
));
```

| What for | Components |
|---|---|
| Drawing | `Camera`, `Mesh`, `Sprite`, `Light`, `Text`, `Animation` ([the standard renderer](render-graph.md#standard-renderer)) |
| Physics | `Body`, `Collider`, `Character`, `Velocity`, `Force`, `Joint` |
| Sound | `Sound`, `SoundListener` |
| On-screen UI | `UiPlace`, `UiPanel`, `UiLabel`, `UiButton`, `UiPicture`, `UiBar`, `UiSlider`, `UiToggle`, `UiTextBox`, `UiChoice` |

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

## Physics

* A `Collider` is something to bump into. Its `shape` fits the entity's `Mesh`
  or `Sprite` by itself, or say what it is: `{"kind": "capsule", "radius": 0.4,
  "height": 1.8}`, a `box` (`size`), a `sphere` (`radius`) or a `cylinder`. The
  viewport shows its outline.
* A `Body` makes it move: `dynamic` falls and gets pushed, `kinematic` goes
  where its `Velocity` says (doors, moving platforms), `static` stays.
* `Character` is for what a player or enemy walks with. Set `walk` to the speed
  it should go and `jump` to jump; it climbs steps and slopes, rides platforms
  and pushes bodies. `CharacterState::on_ground` says whether it can jump.
* `Force` keeps pushing. `Joint` ties a body to the entity it is under in the
  scene: `hinge`, `slider`, `ball`, `rope`, `spring` or `fixed`.
* With `trigger` a collider lets things through and only reports them.
  `layer` and `ignores` say what passes through what.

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

## Sound

```json
"Sound": { "file": "music.ogg", "looping": true, "group": "music" }
```

plays a `.wav` or `.ogg` file from the asset folder. With a `reach` it comes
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
* A click on the UI does not reach the game. `UiScreen` tells what is going on:
  `pointer_over()`, `typing()`, `menu()`.
* Systems in the `Input` schedule that read input themselves run `after(UiSystems)`.
* Boxes can have round corners, a border or a stretched picture (`image` with
  `slice` for the edges). The font is DejaVu Sans, or `UiSettings::font`.
* A server without a renderer adds `UiPlugin` (feature `game-ui`) to load
  scenes that have a UI in them.

In the editor the UI is shown over the scene. Click a part to select it, drag
it to move it, and drag its edges to size it; Snap rounds to ten points. What
is in a column, row or grid is placed by its panel. View > Game UI hides it
(`view.ui {"shown": false}`). A drag writes `UiPlace.offset` and
`UiPlace.size`, the same fields the inspector and the scene file have.

For debug tools and editors that build a UI in code each frame, use
[`quasar-ui`](ui.md) itself.
