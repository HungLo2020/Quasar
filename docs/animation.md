# Animation

The `Animation` component plays a clip from a 3D model or a sprite sheet, and
`Animator` chooses the clip with a state machine. To animate anything else, or
to blend several clips on one skeleton, use the `quasar-animation` library in
the [second half](#without-components) of this page.

`StandardRenderPlugin` plays animations, so there is nothing else to set up.

## Playing a clip

Put `Animation` next to a `Mesh` that shows a glTF model (`.glb` or `.gltf`):

```json
{
  "id": "fox",
  "components": {
    "Transform": {},
    "Mesh": { "shape": { "model": "fox.glb" } },
    "Animation": { "clip": "Walk" }
  }
}
```

Change clips with `play`. It does nothing if the clip is already playing, so
you can call it every tick:

```rust
fn animate(mut foxes: Query<(&Velocity, &mut Animation)>) {
    for (velocity, mut animation) in &mut foxes {
        animation.play(if velocity.linear.length() > 0.1 { "Run" } else { "Survey" });
    }
}
```

`play_once` plays a clip once and holds its last pose. Models fade from the old
clip to the new one over `fade` seconds (0.2 by default); sprites switch at once.
`speed`, `looping` and `playing` are fields of the component. Without a `clip`
name the first clip in the file plays.

`AnimationState` has the current `time` and `duration`, tells you whether a
clip has `finished`, and can `restart` it.

The inspector in the [editor](editor.md) lists the clips of a model and can
preview them without running the game.

### Several clips at once

`AnimationLayers` plays clips on parts of a model, over its `Animation`: a
character waves while it walks, or bites while it runs. Name the bone it starts
at:

```json
"Animation": { "clip": "Walk" },
"AnimationLayers": { "layers": { "spine": { "clip": "Wave" } } }
```

The clip moves that bone and everything on it. Each layer has the fields of an
`Animation`, and fades in and out over its `fade` seconds. From code:

```rust
fn attack(mut animals: Query<&mut AnimationLayers>) {
    for mut layers in &mut animals {
        layers.play_once("neck", "Bite");
    }
}
```

After `play_once` the layer fades out by itself. `stop` ends one early, and
`is_playing` tells whether one is still going. If one layer's bone is on
another's, such as `hand.R` and `spine`, the layer on the hand wins there.

Layers are for models, not sprites. The editor shows only the main clip in its
preview.

### Events in a clip

`AnimationEvents` sends a message when a model's clip reaches a time, in
seconds:

```json
"AnimationEvents": { "clips": {
  "Run": [{ "time": 0.1, "name": "step" }, { "time": 0.4, "name": "step" }],
  "Bite": [{ "time": 0.25, "name": "snap" }]
} }
```

Read `AnimationEvent` as for [sprites](#events). Clips on layers send theirs
too. Models are animated by the renderer, once per frame, so a server without a
renderer gets no events from them. Use them for sounds and effects there, and a
timer for damage.

### Holding something

`OnBone` keeps an entity on a bone of an animated model: a sword in a hand, a
hat on a head. Make it a child of the entity with the model. Its `Transform`
then counts from the bone, and whatever is below it comes along:

```json
{
  "id": "sword",
  "parent": "knight",
  "components": {
    "OnBone": { "bone": "hand.R" },
    "Transform": { "translation": [0, 0.1, 0] },
    "Mesh": { "shape": { "model": "sword.glb" } }
  }
}
```

The entity follows the position and rotation of the bone, but not its scale.
Only the picture follows. `GlobalTransform` and physics know nothing of the
pose. To start a spark at the tip of the sword, read where it was last drawn
with `DrawnTransforms::get`.

In the editor, choose the bone from the list in the inspector. The handles are
then at the bone.

## Sprite sheets

A sprite sheet is an image with many frames and a `.sprites.json` file that says
how it is divided and which frames make up each clip:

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

Use the file as the image of a `Sprite` and add an `Animation`:

```json
"Sprite": { "image": "sprites/hero.sprites.json", "smooth": false },
"Animation": { "clip": "idle" }
```

Frames are numbered from 0 at the top left, row by row. `frame` is the size of
one frame in pixels. `margin` and `spacing` describe pixels around and between
frames, and `areas` lists the rectangles of frames that differ in size. In a clip,
`times` sets the duration of each frame in seconds instead of `fps` (default 10).
The editor can create sheets and clips for you.

### Events

`events` in a clip sends a message when the animation reaches a frame. The key
is the position in the clip's `frames` list, starting at 0:

```rust
fn footsteps(mut events: MessageReader<AnimationEvent>, mut commands: Commands) {
    for _step in events.read().filter(|e| e.event == "step") {
        commands.spawn(Sound::once("step.wav"));
    }
}
```

Sprite animations advance with the fixed tick, so events also work on a server
that draws nothing. There, use the feature `sprites` and add `SpritePlugin`
yourself.

## Choosing clips with a state machine

When a character has more than a few clips, put `Animator` next to its
`Animation`. It has states, each playing a clip, and transitions between them:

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

Your systems only set parameters:

```rust
fn animate(mut heroes: Query<(&CharacterState, &mut Animator)>) {
    for (state, mut animator) in &mut heroes {
        animator.set("speed", state.velocity.length());
        animator.set("on_ground", state.on_ground);
    }
}
```

`animator.trigger("jump")` sets a parameter that stays on until a transition uses
it.

- The first transition in the list whose condition holds is taken. One without
  `from` can leave any state.
- `duration` is the length of the crossfade in seconds. No other transition is
  taken until it ends.
- A state with a negative `speed` plays its clip from the end to the start.
- The conditions are `Always`, `Trigger`, `Bool`, `Float`, `StateTimeGreater`
  (seconds since the state was entered), and `All` and `Any`, which take a list of conditions.
- `Bool` is written `{ "Bool": { "parameter": "on_ground", "equals": true } }`.
  `Float` compares with `Less`, `LessOrEqual`, `Equal`, `GreaterOrEqual` or
  `Greater`.

`AnimatorState` holds the current state and the time spent in it. Mistakes in the
rules, such as an unknown state, are printed when the entity spawns. In code,
build the same thing with `Animator::new("idle").with_state(...)
.with_transition(...)`.

An `Animator` plays one clip at a time, plus the crossfade. For a character that
waves while it walks, add [`AnimationLayers`](#several-clips-at-once).

## Without components

`quasar-animation` animates named properties. A `Clip` has tracks of keyframes,
a `Player` moves through it, and sampling gives a `Pose` with the value of each
property. What the properties mean is up to you: a sprite frame, a bone, a door
angle or a UI color.

```rust
use quasar_animation::{Clip, Interpolation, Keyframe, LoopMode, Marker, Player, Track, Value};
use std::sync::Arc;

let clip = Arc::new(Clip::new(
    "open",
    1.5, // seconds
    vec![Track::new("angle", Interpolation::Smooth, vec![
        Keyframe::new(0.0, Value::Float(0.0)),
        Keyframe::new(1.5, Value::Float(90.0)),
    ])?],
    vec![Marker::new(0.1, "creak")],
)?);

let mut player = Player::new(clip, LoopMode::Once);

// Each tick:
let playback = player.advance(1.0 / 60.0)?;
for event in &playback.events {
    println!("{}", event.marker);
}
let angle = player.sample().f32("angle").unwrap_or(0.0);
```

Interpolation is `Step`, `Linear` or `Smooth`. Loop modes are `Once`, `Loop` and
`PingPong`, and a negative speed plays backwards. Players can share a clip. To
avoid allocating a pose per sample, reuse one with `sample_into`. Markers are
reported in the order they are passed, so backwards the last one comes first.

If a single `advance` covers several loops, the markers of the skipped loops
are not reported; `Playback::skipped_loops` counts them.

### Blending and layers

`Pose::blend` mixes two poses. Properties that only one of them has are kept.

`StateMachine` uses the same transitions and conditions as `Animator`, with any
number of layers that play at once:

<!-- sample:
use quasar_animation::Clip;
use std::sync::Arc;
let (walk, wave) = (Arc::new(Clip::new("walk", 1.0, vec![], vec![])?), Arc::new(Clip::new("wave", 1.0, vec![], vec![])?)); -->
```rust
use quasar_animation::{LoopMode, StateMachine};

let mut machine = StateMachine::new();
let legs = machine.add_layer("legs");
machine.add_state(legs, "walk", walk, LoopMode::Loop, 1.0)?;
let arms = machine.add_layer("arms");
machine.add_state(arms, "wave", wave, LoopMode::Loop, 1.0)?;
machine.set_layer_weight(arms, 0.8)?;

// Each tick:
machine.update(1.0 / 60.0)?;
let pose = machine.pose();
```

Where layers animate the same property, their weights decide the mix.

`passed` lists the markers between two times, and `CurrentState` has only the state, its time and its crossfade, for a game that
plays the clips itself.

### Skeletons

A `Skeleton` is a list of named bones, parents first. `Skeleton::sample` reads
the properties `bone.<name>.translation`, `.rotation` and `.scale` from a pose
and uses the bone's rest transform for the ones that are missing.

With the feature `model`, `quasar_animation::model` converts what
`quasar-assets` loads from glTF files:

- `clips_from_model` and `clip_from_model_with_markers` make clips. glTF has no
  markers, so you supply them.
- `skeleton_from_model` makes the skeleton of a skin and a `SkinBinding`, whose
  `joint_matrices` are what `quasar_render_3d::SkinningPass` takes.
- `node_local_matrices` is for models made of rigid parts without a skin.

There is no inverse kinematics or motion matching.

### Features

None are on by default.

| Feature | |
|---|---|
| `model` | Clips and skeletons from glTF models |
| `sprite` | `Clip::to_sprite_clip` converts a step track named `sprite.frame` for `quasar-render-2d` |
| `serde` | Save and load clips, conditions and transitions |
| `math` | Convert bone transforms to and from `quasar-math` types |
