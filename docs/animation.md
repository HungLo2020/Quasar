# Animation

The `Animation` component plays a clip from a 3D model, a sprite sheet or a
[file of your own](#doors-lights-and-everything-else) that changes other
components. `Animator` chooses the clip with a state machine. The library behind
it, `quasar-animation`, also works without components, as the
[second half](#without-components) of this page explains.

`StandardRenderPlugin` plays animations, so there is nothing else to set up.

| What you want to animate | Where to start |
| --- | --- |
| A 3D model and its skeleton | [Playing a clip](#playing-a-clip) |
| Sprites | [Sprite sheets](#sprite-sheets) |
| A light, door or other component property | [Doors, lights and everything else](#doors-lights-and-everything-else) |
| Which clip plays, and when | [Choosing clips with a state machine](#choosing-clips-with-a-state-machine) |
| Your own animation runtime | [Without components](#without-components) |

The
[Courtyard](https://github.com/HungLo2020/Quasar/tree/main/examples/courtyard)
example has two figures that use most of this page.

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
too. Animations advance with the fixed tick and are drawn smoothly in between, so
events come at the same tick in every run, also on a server that draws nothing.
There, use the feature `models` and add `ModelPlugin` yourself.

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

### Reaching, looking and other changes to bones

`MovesBone` is the reverse of `OnBone`: it moves a bone to where the entity is,
after the animation. Put it on a child of the entity with the model, and move
that child to where the bone should go:

```json
{
  "id": "left_grip",
  "parent": "driver",
  "components": {
    "MovesBone": { "bone": "hand.L", "change": { "kind": "reach" } },
    "Transform": { "translation": [0.3, 1.0, 0.5] }
  }
}
```

The `kind` of `change` says how:

| `kind` | The bone |
|---|---|
| `place` (default) | Goes there and turns like the entity. `position: false` or `rotation: false` leaves one of them out |
| `reach` | Gets there because the bones above it bend (inverse kinematics): a hand on a wheel, a foot on a stair |
| `look` | Turns to look there, by at most `limit` degrees (90) |
| `add` | Moves, turns and grows by the entity's `Transform`, on top of the animation |
| `limit` | Bends no further than `limit` allows |

`weight`, from 0 to 1, is how much of the change is made. Raise and lower it over
a few ticks to blend the change in and out. If several entities change one model,
those with a lower `order` go first, and each builds on the ones before. For
example, bend the spine first, then let the hand reach.

Directions, such as `forward` of `look`, are those of the whole model in its rest
pose, where Y is up and Z is where it looks. How the axes of a bone lie doesn't
matter.

`reach` has these fields:

- `bones` is how many bones bend. The default 2 is right for hands and feet. Use
  more for a tail or a tentacle.
- `bend` is the direction the elbow or knee points in, such as `[0, 0, 1]` for a
  knee. Without it they bend as in the animation.
- `rotation: true` also turns the hand like the entity.
- `limits` says how far joints can bend, by the name of their bone.

If the target is too far away, the limb is straight and points at it.

A limit is a cone or a hinge, in degrees from the rest pose:

```json
"change": { "kind": "reach", "limits": {
  "thigh.L": { "kind": "cone", "swing": 70, "twist": 20 },
  "shin.L": { "kind": "hinge", "axis": [1, 0, 0], "range": [0, 140] }
} }
```

A target in the world has to be converted to the model's space:

```rust
fn look_at_player(
    player: Query<&GlobalTransform, With<Character>>,
    models: Query<&GlobalTransform, With<Mesh>>,
    mut eyes: Query<(&MovesBone, &mut Transform, &ChildOf)>,
) {
    let Ok(player) = player.single() else { return };
    for (_, mut target, model) in &mut eyes {
        if let Ok(model) = models.get(model.parent()) {
            target.translation = model.0.inverse().transform_point3(player.translation());
        }
    }
}
```

For feet on uneven ground, cast a ray down from each foot, and put the target
where it hits. `stand` in the Courtyard example does that, and lowers the hips on
stairs.

The entity can also be on something the model holds, for a sword with two hands:
the sword is `OnBone` of `hand.R`, and an entity on the sword moves `hand.L`.

As with `OnBone`, only the picture changes. You see the result in the editor
while you move the target.

### Clips of another model

Characters can share clips, also if they are of different size and their bones
have other names. Write a `.model.json` file and name it wherever you would name
the `.glb`:

```json
{
  "model": "characters/robot.glb",
  "clips": [
    {
      "from": "characters/dancer.glb",
      "bones": { "pelvis": "Hips", "back": "Spine", "upper.L": "LeftArm" }
    }
  ]
}
```

The model now has its own clips and those of `dancer.glb`, by the same names. If
both have a clip of the same name, its own one plays. The file with the clips
doesn't need to have any shapes, and one character can take clips from several.

`bones` has a bone of the model on the left and its counterpart on the right. You
only need those whose names differ. If a bone has the same name as another one but
does something else, map it to `""`.

- Both models have to look the same way in their rest pose. Arms that are held
  out in one and hang down in the other are fine.
- `"moves"` says which bones move and not only turn: `body` (the default) down
  to the hips, as far as the size of the model asks for, `all` for faces that
  stretch, or `none`.
- Feet can end up tilted if one model has high heels. List them in `"keep"`, and
  they keep the way they lie in the rest pose.
- How much bones grow in a clip is left out.

A clip is converted once, when the model loads, and then costs as much as any
other. If a name is wrong, or a bone hangs on another one than its counterpart
does, the error says which.

The same file can name [simpler models for far away](rendering-3d.md#detailed-models-far-away).

### How much memory clips take

Clips are made smaller when a model loads: keys that the others already say are
left out, and the rest take less room. A recorded clip of 60 bones shrinks from
400 to about 65 KB. No bone is further off than a 2000th of the model's
size, which is a millimetre for a person.

To change that, write a `.model.json` file with `"model"` and `"clip_error"`.
`0.002` allows four times as much, and `0` keeps the clips as they are.

### Clips that walk

Some clips move the whole model along while it walks, called root motion. By
default the picture walks away from its entity and jumps back when the clip
starts over. With `RootMotion` the entity moves instead, exactly as fast as the
feet:

```json
"Animation": { "clip": "Walk" },
"RootMotion": { "moves": "character" },
"Character": {}
```

- `moves` is what gets the movement. `transform` (the default) moves the entity
  through everything. `character` sets `Character::walk`, so walls stop it and
  it falls. With `nothing`, read how far to go from `RootMoved` each tick.
- `turn` (on by default) also turns the entity when the clip turns. `height`
  also moves it up and down.
- `bone` is the bone that carries the model. If empty, it is the first bone that
  the clip moves.

During a crossfade the movement of both clips is mixed like their poses. Clips on
`AnimationLayers` don't move the entity. On a server, add `ModelPlugin`.

### Falling over: ragdolls

With a `Ragdoll`, physics can take over the bones of a model. List the parts of
the body that should fall by themselves:

```json
"Ragdoll": { "parts": [
  { "bone": "hips", "radius": 0.12 },
  { "bone": "chest", "radius": 0.13, "limit": { "kind": "cone", "swing": 30, "twist": 25 } },
  { "bone": "head", "radius": 0.1, "length": 0.1, "limit": { "kind": "cone", "swing": 40, "twist": 45 } },
  { "bone": "arm.L", "radius": 0.05, "limit": { "kind": "cone", "swing": 95, "twist": 40 } },
  { "bone": "forearm.L", "radius": 0.04, "limit": { "kind": "hinge", "axis": [0, 1, 0], "range": [-135, 0] } }
] }
```

Each part is a capsule from its bone to the next one. `length` makes it longer
or shorter, `radius` says how thick it is. All parts have to hang on one, such
as the hips. Bones without a part, such as fingers, keep still on the part they
belong to. Ten to fifteen parts are enough for a person.

`limit` is how far a part bends from the rest pose of the model. A `cone` bends
any way by up to `swing` degrees and turns by `twist`. A `hinge` turns around
`axis`, for knees and elbows. Select the model in the editor to see the parts.

Set `limp` to let it fall, and unset it to let it get up:

```rust
use quasar::prelude::*;

#[derive(Component)]
struct Health(f32);

fn faint(mut all: Query<(&Health, &mut Ragdoll)>) {
    for (health, mut ragdoll) in &mut all {
        ragdoll.limp = health.0 <= 0.0;
    }
}
```

- The body goes on as fast as the figure and each bone just moved.
- To throw someone back, set `CharacterState::carried` before they go limp, or
  change the `Velocity` of a part afterwards.
- While it is limp, every part is an entity with a `Body`. A ray hits the arm
  and not only the person: `LimbOf` on what it hit names the figure and the
  bone. `Limbs` on the figure lists all of them.
- The figure's own `Character` or `Body` pauses and bumps into nothing. Its
  entity follows the body, so it gets up where it fell.
- `blend` is how many seconds getting up takes. The body goes straight to the
  animation, so play a clip of someone getting up if you have one.
- `mass` is what the whole body weighs. Friction, bounce and layers come from the
  figure's `Collider`.
- In multiplayer, send who is limp. Every computer lets the body fall by itself,
  so arms and legs may lie differently.

A falling person of 11 parts takes about 0.1 ms for each physics step, and next
to nothing once they lie still. Ragdolls are for 3D physics.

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

## Doors, lights and everything else

`PropertyClips` plays clips that change any component: a door that opens, a lamp
that flickers, a lift. Write the clips to a `.clips.json` file:

```json
{
  "open": {
    "tracks": {
      "Transform.rotation": { "smooth": true, "keys": [[0, [0, 0, 0]], [1.5, [0, 110, 0]]] },
      "lamp:Light.intensity": { "keys": [[0, 0], [0.5, 3]] },
      "lamp:Light.shadows": { "keys": [[0, false], [0.5, true]] }
    },
    "markers": [{ "time": 0.1, "name": "creak" }]
  }
}
```

You can also make them on the editor's [timeline](editor.md#clips-on-a-timeline),
which reads and writes the same file.

Then name the file, and play its clips with `Animation` as you would those of a
model:

```json
"PropertyClips": { "file": "door.clips.json" },
"Animation": { "clip": "open", "looping": false }
```

- A track is called `Component.field`. Put an ID and a colon in front to change an
  entity below this one, such as `lamp:Light.intensity`. Every component that can
  be in a scene works, yours too.
- A key is a time in seconds and a value: a number, two to four numbers, or `true`
  or `false`. Between keys the value goes in a straight line. With
  `"smooth": true` it starts and stops gently at every key, with `"cubic": true`
  it runs through the keys in a curve, and with `"step": true` it jumps.
- A third part of a key says how the value goes on from this key alone: `"step"`,
  `"linear"`, `"smooth"`, or the four numbers of a curve as in CSS
  (`cubic-bezier`). `[0.5, [0, 90, 0], [0.3, 0, 0.4, 1.6]]` swings past the next
  key and comes back.
- Rotations are three angles in degrees around X, Y and Z, as in the editor.
  They can go beyond 360 for a wheel. Four numbers are a quaternion.
- A color with three numbers leaves its transparency alone.
- `duration` is the time of the last key unless you give one.
- `markers` send an `AnimationEvent`, as [in sprites](#events).

`Animator`, crossfades and [blends](#walking-at-any-speed) work too. A value that
only one of the clips has isn't mixed.

Values change with the fixed tick, before physics, so a `Body` of the kind
`kinematic` pushes what is in its way. Once a clip that doesn't loop is over, or
while `playing` is off, it leaves the values alone and your code can change them.

If the entity also shows a model or a sprite sheet, a clip plays along with the
one of the same name there, for example to make a sword glow during `Attack`.

A track that doesn't fit is reported once, and the others still play. On a server
without a renderer, use the feature `property-clips` and add `PropertyClipPlugin`.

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
  (seconds since the state was entered), and `All` and `Any`, which take a list
  of conditions.
- `Bool` is written `{ "Bool": { "parameter": "on_ground", "equals": true } }`.
  `Float` compares with `Less`, `LessOrEqual`, `Equal`, `GreaterOrEqual` or
  `Greater`.

`AnimatorState` holds the current state and the time spent in it. Mistakes in the
rules, such as an unknown state, are printed when the entity spawns. In code,
build the same thing with `Animator::new("idle").with_state(...)
.with_transition(...)`.

### Walking at any speed

A walking clip only fits one speed; at any other the feet slide. A blend mixes
clips by a parameter instead:

```json
"Animator": {
  "blends": {
    "move": { "along": ["speed"], "points": [
      { "at": [0], "plays": "Idle" },
      { "at": [1.5], "plays": "Walk" },
      { "at": [5], "plays": "Run" }
    ] }
  },
  "states": { "moving": { "clip": "move" } }
}
```

At 1.5 metres a second only `Walk` plays, at 3 it is mixed with `Run`, and above
5 only `Run` plays. A state names the blend like a clip. `Animation` and the
layers of `AnimationLayers` can too, so an `Animator` with only blends, without
states, also works.

Use two parameters to walk in every direction:

```json
"move": { "along": ["right", "ahead"], "points": [
  { "at": [0, 0], "plays": "Idle" },
  { "at": [0, 1.5], "plays": "Walk" },
  { "at": [1.5, 0], "plays": "WalkRight" },
  { "at": [-1.5, 0], "plays": "WalkLeft" },
  { "at": [0, -1.5], "plays": "Walk", "speed": -1 }
] }
```

- The points can lie anywhere and in any order. The nearest ones count most.
- All clips play in step: when one is halfway, all are. For that, let the clips
  start with the same foot.
- `speed` makes one clip faster or slower, or plays it backwards.
- A point can hold another blend, in place of the clip's name after `plays`.
- Events come from the clip that counts most, so that a step sounds once.
- Clips that the model doesn't have are left out.
- [`RootMotion`](#clips-that-walk) goes as fast as the mix.

A blend follows its parameters at once. If they jump, for example because a
keyboard only knows on and off, let the game move them there over some ticks.

### Motion matching

A blend mixes a few short clips. Motion matching takes long ones instead, of
someone who sets out, stops, turns and changes speed, and goes from moment to
moment of them. Ten times a second it looks for the moment where the figure is
posed most like now, and that then goes most like it should:

```json
"Animator": {
  "matches": {
    "move": { "clips": ["Walking", "Running", "Sideways"], "bones": ["Foot.L", "Foot.R"] }
  }
},
"Animation": { "clip": "move" },
"RootMotion": { "moves": "character" }
```

`bones` are the ones that must not jump: mostly the feet. The clips have to carry
the figure along, and the entity needs [`RootMotion`](#clips-that-walk).

Say each tick where the figure should go, in its own directions. The parameters
have the names of the blend above, so that you can change from one to the other
by its name:

<!-- sample:
use quasar::prelude::*;
#[derive(Component)] struct Hero { wanted: quasar::math::Vec3 } -->
```rust
fn steer(mut heroes: Query<(&Hero, &Transform, &mut Animator)>) {
    for (hero, at, mut animator) in &mut heroes {
        // Metres a second. +Z is ahead, and +X to the left.
        let way = at.rotation.inverse() * hero.wanted;
        animator.set("right", -way.x);
        animator.set("ahead", way.z);
        // Degrees to the left.
        animator.set("turn", way.x.atan2(way.z).to_degrees());
    }
}
```

| Field | Default | What it does |
|---|---|---|
| `right`, `ahead`, `turn` | the same names | the parameters to ask |
| `looks` | `[0.2, 0.4, 0.6]` | how many seconds ahead to compare where a clip goes |
| `obeys` | 1 | more goes where it should sooner, less looks smoother |
| `reacts` | 0.15 | in how many seconds the figure should be half as far from how it should go |
| `every` | 0.1 | seconds from one search to the next |
| `fade` | 0.2 | seconds to fade over to another moment |

What to use when:

- A blend needs five short clips and goes at any speed in any direction. While it
  turns or changes speed, the feet slide a little.
- Motion matching needs minutes of clips, and can only do what is in them. A
  figure that should go at a speed that no clip has goes at the nearest. In the
  [Courtyard](https://github.com/HungLo2020/Quasar/tree/main/examples/courtyard)
  example feet slide a third less than with its blend; M changes between the two.
- A search through two and a half minutes of clips takes about 9 microseconds, and
  through 25 minutes about 60. That is for each figure, ten times a second. The
  table of all moments takes 200 KB for a minute and is made when the first figure
  needs it, which takes 12 milliseconds a minute.

Clips work best with a bone on the ground that only carries the figure along,
above the hips. If the hips do that, how they sway counts as where the figure
goes. A clip that ends in the pose it starts in goes on from its start.

If a clip or bone is missing, that is printed once, and the first clip of the list
plays on its own.

### Limits of one Animator

An `Animator` plays one state at a time, plus the crossfade. For a character that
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

`StateMachine::add_blend` adds a state that plays a [blend](#walking-at-any-speed).
For a game that plays the clips itself, `Mix::new` gives the weights of a `Blend`.

`ClipSet` reads and writes clips as a [`.clips.json`
file](#doors-lights-and-everything-else) (feature `serde`).

`passed` lists the markers between two times, and `CurrentState` has only the
state, its time and its crossfade, for a game that plays the clips itself.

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
- `ModelRig` is a skeleton of all nodes of a model, for models with several skins.
  `clips_of` gives it the [clips of another model](#clips-of-another-model), and
  `ModelFile` reads `.model.json` files.
- `node_local_matrices` is for models made of rigid parts without a skin.

To pose a skeleton from many clips quickly, look up the bones once with
`Skeleton::bind` and use `SkeletonClip::apply`. `Skeleton::pack` (feature `math`)
does the same, but the clip [takes less memory](#how-much-memory-clips-take).

With the feature `math`, `Skeleton::change` does what `MovesBone` does. It takes
a list of `BoneStep`s and changes a pose in that order:

<!-- sample:
use quasar_animation::{Bone, Skeleton, Transform};
let at = |x| Transform { translation: [x, 0.0, 0.0], ..Transform::default() };
let skeleton = Skeleton::new(vec![Bone::new("upper", None, at(0.0))?, Bone::new("lower", Some(0), at(1.0))?, Bone::new("hand", Some(1), at(1.0))?])?;
let cup = at(1.5);
let mut pose = skeleton.rest_pose(); -->
```rust
use quasar_animation::{BoneChange, BoneStep};

if let Some(hand) = skeleton.find("hand") {
    skeleton.change(&mut pose, &[BoneStep::new(hand, BoneChange::REACH, cup)]);
}
```

Looking and reaching take a few microseconds for a skeleton of 60 bones. A long
chain that can hardly reach its target takes up to 50.

`RootMotion` finds how far a clip carries a skeleton between two times
(`moved`) and takes that out of the pose (`stay`).

`Retarget` converts clips from one skeleton to another, with a `BoneMap` that says
which bones belong together.

`Ragdoll` makes a list of capsules and joint limits from a skeleton and the bones
that should fall. It knows no physics engine: `places` says where the bodies start,
and `steps` turns where they are into steps for `Skeleton::change`.

`MotionIndex` is the table that [motion matching](#motion-matching) looks in, and
`Matched` plays what it finds:

<!-- sample:
use quasar_animation::*;
use quasar_math::Vec3;
let skeleton = Skeleton::new(vec![Bone::new("root", None, Transform::default())?])?;
let walk = skeleton.bind(&Clip::new("walk", 1.0, vec![], vec![])?);
let mut pose = skeleton.rest_pose();
let seconds = 1.0 / 60.0; -->
```rust
let how = MotionMatching::new(["walk"], ["root"]);
let index = MotionIndex::new(&skeleton, &[&walk], RootMotion::new(0), &how)?;
let mut matched = Matched::default();

// Each tick:
matched.advance(seconds, &index, WantedMotion { velocity: Vec3::Z * 1.5, turn: 0.0 });
for (part, weight) in matched.parts() {
    println!("{} at {}: {weight}", part.clip(), part.time());
}
```

### Features

None are on by default.

| Feature | |
|---|---|
| `model` | Clips and skeletons from glTF models |
| `sprite` | `Clip::to_sprite_clip` converts a step track named `sprite.frame` for `quasar-render-2d` |
| `serde` | Save and load clips, conditions and transitions |
| `math` | Posing bones from code, root motion, ragdolls, clips of other skeletons, and conversions to `quasar-math` types |
