# Getting started

This tutorial makes a small 3D game: a player walks around, collects a coin and
sees a score. You write it in code and a scene file. If you would rather work in
the editor, or want a 2D game, start with [Your first 2D game](first-2d-game.md).

## Install

### Platforms and toolchains

| What you are building | Rust version |
| --- | --- |
| Game libraries and the editor without asset cooking | Declared minimum 1.95 |
| The asset cooker, or an editor with cooking enabled | 1.98 or newer |
| Every package in the Quasar workspace | 1.98 or newer, because it includes the cooker |

The manifests are the source of these minimum versions. CI uses the stable
Rust toolchain; the documented minimum is not a separate tested CI matrix.

| Platform | Verification |
| --- | --- |
| Linux x86-64 | Main runtime test platform, with automated window, GPU, test and example runs |
| Windows and macOS | CI compile checks; runtime and hardware behavior are not established by these checks |
| Other target architectures | Project goals, not a tested support guarantee |

See [Checks and releases](releasing.md) for the actual validation matrix and
[Cooking assets](cooking.md) for the separate cooking tool.

### Linux system libraries

On Debian and Ubuntu, install the libraries that windows, sound and gamepads need:

```sh
sudo apt install build-essential pkg-config libasound2-dev libudev-dev \
    libwayland-dev libx11-dev libxkbcommon-dev libxkbcommon-x11-0
```

The game also needs a graphics driver with Vulkan. In a virtual machine or on a
server without a graphics card, install Mesa's software driver with `sudo apt
install mesa-vulkan-drivers`.

### Install the project tool

Then install the project tool, which is also the editor:

```sh
cargo install --locked --git https://github.com/HungLo2020/Quasar --features gui quasar-editor
```

This command follows the current source. To reproduce a specific release, add
`--tag vX.Y.Z` with a published [release tag](https://github.com/HungLo2020/Quasar/releases),
and use that version for the game as described in [Crates](crates.md).

## Create a project

```sh
quasar-editor new orbit
cd orbit
cargo run
```

The first build compiles the whole engine and takes several minutes. Later
builds only compile your code. You should see a blue post with a yellow coin
going around it.

The project is a normal Cargo workspace:

```text
quasar.toml              project name, main scene, asset folder
scenes/main.scene.json   what is in the world at the start
assets/                  models, pictures, sounds
game/src/lib.rs          the game's plugin: which engine parts it uses
game/src/components/     your components, one file each
game/src/systems/        your systems, one file each
editor/                  this game's editor, for `cargo editor`
```

## Put a player in the scene

Open `scenes/main.scene.json`. A scene is a list of nodes, and each node has an
`id` and some components. Add this one to the list:

```json
{
  "id": "player",
  "components": {
    "Transform": { "translation": [-3, 1, 2], "scale": [0.8, 1.6, 0.8] },
    "Mesh": { "shape": "cylinder", "color": [0.9, 0.4, 0.3, 1] },
    "Player": {},
    "Character": {},
    "Collider": {}
  }
}
```

`Character` is the engine's component for things that walk. It needs a floor to
stand on, so give the `ground` node a collider too, and make the coin's collider
a trigger, which detects the player without blocking it:

```json
"id": "ground",  "components": { "Collider": {}, ... }
"id": "coin",    "components": { "Collider": { "trigger": true }, ... }
```

A collider without a shape uses the shape of the node's mesh.

## Write a component

`Player` is yours to define. Create `game/src/components/player.rs`:

```rust
use quasar::prelude::*;
use serde::{Deserialize, Serialize};

/// The character that the keyboard moves.
#[derive(Component, Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Player {
    /// Units per second.
    pub speed: f32,
    pub score: u32,
}

impl Default for Player {
    fn default() -> Self {
        Self { speed: 4.0, score: 0 }
    }
}

/// Lets scenes and the editor use the component.
pub fn register(app: &mut App) {
    app.register_component::<Player>();
    app.world_mut()
        .resource_mut::<TypeRegistry>()
        .with_default::<Player>();
}
```

List it in `game/src/components/mod.rs`, next to the two that are there:

<!-- sample: skip, shows lines of a file -->
```rust
pub mod player;
pub use player::*;
// and in register():
player::register(app);
```

## Write the systems

Create `game/src/systems/player.rs`:

<!-- sample: skip, uses the component above; checked by following this page -->
```rust
use crate::components::*;
use quasar::input::Key;
use quasar::math::Vec3;
use quasar::prelude::*;

pub fn walk(input: Res<Input>, mut players: Query<(&Player, &mut Character, &CharacterState)>) {
    let axis = |plus, minus| f32::from(input.0.held(plus)) - f32::from(input.0.held(minus));
    for (player, mut character, state) in &mut players {
        let direction = Vec3::new(axis(Key::KeyD, Key::KeyA), 0.0, axis(Key::KeyS, Key::KeyW));
        character.walk = direction.normalize_or_zero() * player.speed;
        if input.0.pressed(Key::Space) && state.on_ground {
            character.jump = 5.0;
        }
    }
}

pub fn collect(
    mut players: Query<(&mut Player, &Touching)>,
    pickups: Query<&Pickup>,
    mut commands: Commands,
) {
    for (mut player, touching) in &mut players {
        for &entity in touching.iter() {
            if let Ok(pickup) = pickups.get(entity) {
                player.score += pickup.points;
                commands.entity(entity).despawn();
            }
        }
    }
}

pub fn show_score(
    players: Query<&Player, Changed<Player>>,
    mut labels: Query<(&Name, &mut UiLabel)>,
) {
    for player in &players {
        for (name, mut label) in &mut labels {
            if name.as_str() == "score" {
                label.text = format!("Score: {}", player.score);
            }
        }
    }
}

pub fn register(app: &mut App) {
    app.add_systems(FixedTick, (walk, collect, show_score));
}
```

Add it to `game/src/systems/mod.rs` the same way. `FixedTick` runs 60 times a
second whatever the frame rate, and the renderer smooths the movement in
between. The coin's `Pickup` component came with the project.

If you know Bevy, this looks familiar: Quasar's ECS is `bevy_ecs`. The rest of
the engine is its own.

## Show the score

The label is another node in the scene. Its `name` becomes the `Name` component
that `show_score` looks for:

```json
{
  "id": "score",
  "name": "score",
  "components": {
    "UiPlace": { "anchor": "top_left", "offset": [16, 16] },
    "UiLabel": { "text": "Score: 0", "size": 28 }
  }
}
```

Run `cargo run` again, walk with W, A, S and D, and catch the coin.

If the scene has an unknown component or a value of the wrong type, the game
prints which node and component is wrong and exits. For a misspelled field
name it prints a warning, and the field keeps its default.

## Test without a window

The game also runs headless, which helps in tests and CI:

```sh
cargo run -- --ticks 60                               # load the scene and run one second
cargo run -- --ticks 60 --screenshot shot.png         # and save a picture
cargo run -- --headless --remote 127.0.0.1:7777       # let a script play it
```

The last one accepts key presses and other commands over a socket; see [remote
control](tools.md#remote-control).

## Build the finished game

```sh
cargo editor build
```

This puts a release build in `dist/`, together with the scenes and assets. The
folder runs from anywhere and doesn't contain the editor.

## Where to go next

- [Game components](components.md): what else you can put on a node
- [Scenes, levels and saves](whole-games.md): menus, several levels, saved games
- [Physics](physics.md), [UI](game-ui.md), [audio](audio.md),
  [animation](animation.md)
- [Editor](editor.md): run `cargo editor` in the project
- [Examples](examples.md): larger games to read
