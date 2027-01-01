# Scenes and levels

This page covers menus and pausing, changing scenes behind a loading screen,
several places in one world, and worlds that are very large. For saving and
loading, see [Saved games](saves.md).

States and levels are always available. Changing scenes needs the `scene`
feature of `quasar`.

[`examples/cellar-key`](https://github.com/HungLo2020/Quasar/tree/main/examples/cellar-key)
is a small game that uses a menu, two scenes, a cellar and saves. Run it with
`cargo run -p cellar-key`.

## States

A state is a phase of the game, such as the menu or playing. Define the states
as an enum and register it with the first one:

<!-- sample:
fn walk() {}
fn show_cursor() {}
fn stop_music() {}
-->
```rust
#[derive(States, Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Screen {
    Menu,
    Loading,
    Playing,
    Paused,
}

app.init_state(Screen::Menu)
    .add_systems(FixedTick, walk.run_if(in_state(Screen::Playing)))
    .add_systems(OnEnter(Screen::Menu), show_cursor)
    .add_systems(OnExit(Screen::Playing), stop_music);
```

Any system can change the state through `NextState`. The change takes effect
before the next tick or at the end of the frame, never halfway through one.

| Call | Effect |
|---|---|
| `set(state)` | Leaves every current state and enters this one |
| `push(state)` | Enters a state on top; the ones below stay active |
| `pop()` | Leaves the topmost state |
| `leave(state)` | Leaves this state, wherever it is in the stack |
| `restart(state)` | Like `set`, but also leaves and enters the state if it is already active |

`State::get()` returns the topmost state. The run condition `in_state` is true
for every state in the stack, and `on_top` only for the topmost.

An entity with `OnlyIn::state(Screen::Playing)`, or `"OnlyIn": "Playing"` in a
scene file, is despawned when that state ends. A game can use several state
enums at the same time. If more than one has a `Playing`, write
`"Screen::Playing"`; if two plugins both have a `Screen`, put the module in
front: `"menus::Screen::Playing"`. A name that still fits several states ends
with none of them, and the error output says which ones it fits. `OnlyIn::state`
always means exactly the enum it was given.

### Pausing

`pause_in` stops the clock while a state is on, so fixed ticks no longer run.
Push the pause screen on top of the game so that nothing of the game is torn
down:

<!-- sample:
#[derive(States, Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Screen { Menu, Loading, Playing, Paused }
app.init_state(Screen::Playing);
-->
```rust
fn pause(
    input: Res<Input>,
    state: Res<State<Screen>>,
    mut next: ResMut<NextState<Screen>>,
) {
    if input.0.pressed(Key::Escape) {
        match state.get() {
            Screen::Playing => next.push(Screen::Paused),
            Screen::Paused => next.pop(),
            _ => {}
        }
    }
}

app.pause_in(Screen::Paused).add_systems(Frame, pause);
```

The pause system belongs in `Frame`, because `FixedTick` doesn't run while the
clock is stopped. In a multiplayer game the clock keeps running, since other
players can't be paused. Use `pause_in_if` to add a condition of your own.

## Changing scenes

`ScenesPlugin` makes every `*.scene.json` in a folder available by name:

```rust
fn next_level(mut scenes: ResMut<Scenes>) {
    scenes.open("cave"); // replaces what is open
    scenes.add("house"); // opens another scene next to it
    scenes.close("house");
}

app.add_plugins(ScenesPlugin::new("scenes"));
```

The scene file and its models, textures and sounds load in the background while
the game continues. The entities then appear all at once and a `SceneReady`
message is sent, or `SceneFailed` if something could not be loaded.

`open` despawns the previous scene together with everything spawned while it was
running. Entities with a `Keep` component (`"Keep": null` in a scene file)
survive, which is how a player moves from one scene to the next. This system places them at a node called `entrance`:

```rust
#[derive(Component)]
struct Player;

fn arrive(
    mut ready: MessageReader<SceneReady>,
    places: Query<&Transform, Without<Player>>,
    mut players: Query<&mut Transform, With<Player>>,
) {
    for scene in ready.read().filter(|scene| !scene.loaded) {
        let Some(entrance) = scene.node("entrance").and_then(|e| places.get(e).ok()) else {
            continue;
        };
        for mut player in &mut players {
            player.translation = entrance.translation;
        }
    }
}
```

`loaded` is true when the scene comes from a saved game. The player is then
already where they were saved.

To add the same scene more than once, give each copy a name with
`scenes.add("house").called("house-2")`. `.at(transform)` moves it, and
`.as_level(level)` puts it in a [level](#levels) of its own. `define` registers
a scene built in code. `close_all` removes all scenes and everything spawned
with them, for going back to the menu.

### Menus and loading screens

Menus are scenes as well. `add_state_scene` shows a scene for as long as a state
is on, and `LoadingState` switches state when loading is done:

<!-- sample:
#[derive(States, Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Screen { Menu, Loading, Playing, Paused }
app.init_state(Screen::Menu);
-->
```rust
app.add_state_scene(Screen::Menu, "menu")
    .add_state_scene(Screen::Loading, "loading")
    .add_plugins(LoadingState::new(Screen::Loading, Screen::Playing, Screen::Menu));
```

`LoadingState` takes the state to watch, the one to enter when everything is
ready, and the one to return to if loading fails. `.at_least(duration)` keeps a
loading screen from flashing by. State scenes load on the main thread, so keep
them small.

For a progress bar, read `scenes.progress()`, from 0 to 1. Loading includes the
blocks around the player in a block world, saved games, and joining a
multiplayer game. If your game generates its own world, call `scenes.wait_for`
to make the loading screen wait for that too.

Buttons in a scene send `UiAction` messages; see [Game UI](game-ui.md).

## Levels

A `Level` is a separate place within the running world, such as the inside of a
house or another dimension. Every entity below it in the hierarchy belongs to
it:

```json
[
  { "id": "cellar", "components": { "Transform": {}, "Level": { "name": "cellar" } } },
  { "id": "floor", "parent": "cellar", "components": { "Transform": {}, "Mesh": {}, "Collider": {} } }
]
```

Entities in different levels never interact, even at the same coordinates. Each
level has its own physics, lights, sounds, fog, block and tile worlds and
navigation. All levels keep running, so a creature can go down to the cellar and
come back while the player is somewhere else. Entities below no `Level` are in
the main level.

To send whoever touches a door to another level, give the door a [trigger
collider](physics.md#detecting-contact) and a component with the destination:

```rust
#[derive(Component)]
struct Door {
    to: String,
    arrive_at: quasar::math::Vec3,
}

fn use_doors(doors: Query<(&Door, &Touching)>, levels: Levels, mut commands: Commands) {
    for (door, touching) in &doors {
        let Some(level) = levels.find(&door.to) else { continue };
        for entity in touching.iter() {
            commands
                .entity(*entity)
                .move_to_level(level, Transform::from_translation(door.arrive_at));
        }
    }
}
```

The entity's children and its velocity move with it.

- The camera's level is the one that is drawn and heard.
- Give every place a `name` of its own. Saves and other players know a level by its
  name: levels that share one count as one place, and levels without one count as
  part of the main level.
- `gravity` overrides gravity in that level.
- `"rests": true` suspends the level while it contains no camera, `VoxelViewer`,
  `TileViewer` or `KeepsAwake`. Queries skip entities in a suspended level
  unless they use the filter `Allow<Resting>`.
- Every entity has an `InLevel`. A system that compares the positions of two
  entities should also check that they are in the same level.
- To go through the entities of one level in the order they came to it, mark them
  with `InOrder<M>`, call `LevelOrders::<M>::start(world)` once and then
  `run_in_order_of::<M>(world, level, ..)`. Both are in
  `quasar::components::level_order`.

## Sleeping entities

In a level with a `VoxelWorld` or `TileWorld`, a `Persistent` entity is removed
from the world when the ground below it unloads, and spawned again when the
ground comes back. In between it exists only as saved data and costs no time per
tick, so a large world can hold far more creatures than could be simulated at
once.

- Cameras, viewers and entities with `KeepsAwake`, and anything they are
  attached to, never sleep.
- Other kinds of level only do this if you set a distance in `Sleepers::beyond`.
- Sleeping entities don't appear in queries. If you need a total, such as the
  number of villagers, keep the count yourself.

## Very large worlds

`Transform` uses 32-bit floats. At 100,000 units from the origin they are only
accurate to about a hundredth, and movement becomes visibly jerky. Put a
`MovingOrigin` on the player and the engine shifts the coordinates so that the
player stays near zero:

```json
{
  "id": "ship",
  "components": {
    "MovingOrigin": {},
    "WorldPosition": [3.0e9, 0, 0.5],
    "Transform": {}
  }
}
```

`WorldPosition` is the true position in 64-bit numbers. Set it on entities that
start far from zero. Positions in scene files, saves and block coordinates are
always true positions. `Origins::to_world` and `Origins::to_local` convert
between the two.

If a component of yours stores a position, register it so that it shifts with
everything else:

```rust
#[derive(Component)]
struct Home(quasar::math::Vec3);

app.follow_origin(|home: &mut Home, by| home.0 -= by);
```

Observe `OriginMoved` for data outside components.

Each level has one origin and follows the first `MovingOrigin` in it. On a
server whose players are far apart, put each group in a level of its own. The
levels can share [the same blocks](block-worlds.md). When groups meet, use
`move_to_level` with `Origins::to_local(level, position)`; velocities and joints
are kept if everything that is connected moves in the same tick. Moving large
ships that rest on the ground takes longer than moving them in the air, so spread
unconnected ones over several ticks.

Give each of these levels the name of the place it is part of (none for the main
level) and a higher `order` than the place itself. Players are then sent what is
in any of the groups, and see no change when something moves between groups at the
same position. What is loaded from a save goes to the level of that name with the
lowest `order`, and your game sorts it into groups again. On the computer that has
the groups, a camera still shows only its own level.

A server can also set the origin itself with
`quasar::components::position::set_origin(world, level, place)`.

## In the editor

View > Level selects which level the editor shows; selecting a node switches to
its level. While the game is running, a menu in the toolbar changes its state,
so you can work on the pause screen without pressing Escape in the game. The
same is available to scripts as `view.level level=cellar` and
`play.state push=Paused`, and in a running game as the `state` command over
[remote control](tools.md).
