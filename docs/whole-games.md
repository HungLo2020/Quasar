# Menus, scenes, levels and saves

What turns a scene that moves into a whole game: a menu, a loading screen, a
pause, going from place to place, and going on tomorrow where you stopped
today. Quasar has each of these as a part you add. Take the ones you need.

| You want | Use |
|---|---|
| A menu, a pause, a game-over screen | [states](#states) |
| To go from one scene file to the next, with a loading bar | [scenes](#going-from-scene-to-scene) |
| Another dimension, a house behind a door, two planets | [levels](#several-places-at-once) |
| Saved games | [saves](#saved-games) |
| Creatures all over a big world | [sleeping](#things-that-sleep) |
| Worlds a billion units wide | [a moving origin](#very-far-away) |
| Friends who join | [Playing together](multiplayer.md) |

Two samples use all of it. Begin with the small one:

```sh
cargo run -p cellar-key      # about 300 lines: menu, two scenes, a cellar, saves
cargo run -p voxel-blocks    # a block game: a list of worlds, a second dimension, creatures
```

They need the feature `scene` of the `quasar` crate, and `saves` for saved games.
`use quasar::prelude::*` has nearly everything named here.

## States

A state says what the game is doing. Name them in an enum:

```rust
#[derive(States, Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Screen { Menu, Loading, Playing, Paused }

app.init_state(Screen::Menu)
    .pause_in(Screen::Paused)                                       // time stands still
    .add_systems(FixedTick, walk.run_if(in_state(Screen::Playing)))
    .add_systems(OnEnter(Screen::Menu), show_worlds)
    .add_systems(OnExit(Screen::Playing), stop_music);
```

Change it from any system:

```rust
fn keys(input: Res<Input>, now: Res<State<Screen>>, mut next: ResMut<NextState<Screen>>) {
    if input.0.pressed(Key::Escape) {
        match now.get() {
            Screen::Playing => next.push(Screen::Paused),  // on top: Playing goes on below
            Screen::Paused => next.pop(),
            _ => {}
        }
    }
}
```

* `set` ends all states and begins one. `push` puts one on top, and `pop` takes
  it away again. While the pause menu is on top, `in_state(Screen::Playing)` is
  still true and nothing of the game is gone. `on_top(..)` asks for the topmost.
* `OnlyIn::state(Screen::Playing)` on an entity takes it away when that state
  ends.
* A change happens before the next tick, or at the end of the frame, never in
  the middle of either.
* A game can have several kinds of state, each an enum of its own.

## Going from scene to scene

`ScenesPlugin::new("scenes")` finds the [scene files](scenes.md) `scenes/*.scene.json`. Then ask
for one by its name:

```rust
fn next_level(mut scenes: ResMut<Scenes>) {
    scenes.open("cave");   // instead of all that is there
    // scenes.add("house");   beside it
    // scenes.close("house");
}
```

The scene and the pictures, models and sounds in it are read in the background
while the game goes on. Then it appears all at once, and a `SceneReady` message
says so. The player goes along with a `Keep` component:

```rust
fn arrive(mut ready: MessageReader<SceneReady>, places: Query<&Transform, Without<Player>>,
          mut players: Query<&mut Transform, With<Player>>) {
    for scene in ready.read().filter(|s| !s.loaded) {
        if let Some(at) = scene.node("entrance").and_then(|e| places.get(e).ok()) {
            for mut player in &mut players { player.translation = at.translation; }
        }
    }
}
```

`loaded` tells that a saved game was loaded. The player is where it was saved
then, and should stay there.

Menus are scenes too, and a loading screen needs one line of code:

```rust
app.add_state_scene(Screen::Menu, "menu")          // there as long as the state is
    .add_state_scene(Screen::Loading, "loading")
    .add_plugins(LoadingState::new(Screen::Loading, Screen::Playing, Screen::Menu));
```

`LoadingState` goes on to `Playing` when everything is there, and back to `Menu`
if it can't be loaded. `scenes.progress()` is for a bar, from 0 to 1. It waits
for the blocks around the player by itself; your own generator can take part
with `wait_for`. `scenes.close_all()` clears the world on the way back to the
menu, also of what was spawned while playing.

A button in a scene sends a `UiAction` with the name you give it: see
[on-screen UI](components.md#on-screen-ui).

## Several places at once

An entity with a `Level` is a place of its own, and all that is below it is in
it. In a scene file:

```json
{"id": "cellar", "components": {"Transform": {}, "Level": {"name": "cellar", "gravity": [0, -9.8, 0]}}},
{"id": "floor", "parent": "cellar", "components": {"Transform": {}, "Mesh": {}, "Collider": {}}}
```

Things in different levels never meet, even at the same spot: each level has
its own physics, light, sound, fog, block and tile worlds, and ways for
creatures to find. All of them run at once, so a cat can walk down to the
cellar and come back while the player is elsewhere. What is below no level is in the main one.

```rust
fn door(touching: Query<(&Doorway, &Touching)>, levels: Levels, mut commands: Commands) {
    for (door, who) in &touching {
        let Some(level) = levels.find(&door.to) else { continue };
        for entity in who.iter() {
            commands.entity(*entity).move_to_level(level, Transform::from_translation(door.out));
        }
    }
}
```

What it carries comes along, and so does its speed.

* The screen shows the level that the camera is in, and you hear that one.
* `"rests": true` makes a level stand still while no camera, `VoxelViewer`,
  `TileViewer` or `KeepsAwake` is in it. Queries leave out what rests; add
  `Allow<Resting>` to find it anyway.
* `gravity` is the level's own; without it the level has the usual one.
* `InLevel` on every entity says where it is. A system that compares places
  should compare that too.
* Levels of one name are one place to saves and to other players, and levels
  without a name are part of the main one. So give every place a name of its own,
  and see [far places](#very-far-away) for when to use a name twice.

## Saved games

```rust
app.add_plugins(
    SavesPlugin::new(paths.save)        // a folder
        .keeping(3)                     // the last three of every game
        .with_resource::<TimeOfDay>(),  // saved along
);
```

Put `Persistent` on what is progress: the player, a chest, a door that can be
open. It is saved with everything below it. So are the scenes that are open,
and the blocks and tiles that were changed. The rest comes from the scene files
again, so a game that is updated also changes in old saves.

```rust
saves.start("first", "My world");    // a new game in a slot
saves.save();                        // now
saves.autosave = Some(Duration::from_secs(300));
saves.load("first");
saves.leave();                       // back in the menu
for game in saves.list() { /* game.info.name, .played, .details; game.picture() */ }
```

Saving doesn't stop the game: it only takes note of what is there, and writes in the
background. `GameSaved`, `GameLoaded` and `SaveFailed` messages tell how it
went. To save once more on the way out, call `save`, wait until `is_saving()`
is false, and `leave` then. When the program ends, a save that was asked for is still
done. `save_now` and `load_now` (in
`quasar::systems::saves`) are for tests and tools.

A picture of the game is saved with it, for the list. `saves.details` takes a few words of
your own for that list, such as the day.

A save is a folder of text you can read. In names of files, `%43_` stands for a capital `C`, so
that `Cave` and `cave` are two files on every system:

```text
saves/first/000007/
  world.json            open scenes, resources, entities
  blocks/…  tiles/…     what was dug and built, by place
  things/main/0.-1.jsonl   what lives there, one on each line
  picture.png
  save.json             name, time played; written last
```

Each save is a new folder beside the ones before, and only counts when it is
complete. If the computer goes off in the middle, the one before is still
there, and `load` takes it by itself. If a single file with things far away can't be read when
somebody comes near, it stays in the save as it is and the rest of the game goes on;
`Sleepers::problems` says so. Files that didn't change are shared
between them.

### Where saves go

That is up to your game. `paths.save` is only the usual place. If each world has a
folder of its own, choose it when the player picks the world:

```rust
saves.set_slots("worlds/north");     // leaves the game that is played
saves.start("things", "North");      // worlds/north/things/000001/
```

A save can also stay in one place instead of getting a new folder every time:

```rust
saves.set_slots(Slots::new("worlds").in_place(".quasar"));
saves.start("north", "North");       // worlds/north/world.json, …
```

Changed files are then written to the side, in `worlds/north/.quasar/`, and moved to
their places once all of them are on the disk. If the computer goes off before that, the
save before is still there. If it goes off later, the next look at the slot finishes the moves.

| | Numbered folders | In place |
| --- | --- | --- |
| Stopped in the middle of a save | The one before is there | The one before, or the new one |
| The disk damages a file | An older save is loaded | There is no older one |
| Paths of the files | Change with each save | Stay the same |

Your own files can be in the same folder, even inside a slot. Quasar only changes and deletes
what it made: `slots().delete("north")` leaves the rest alone. In place, a save fails with an
error if another file already has a name it needs. If the disk damages `save.json` itself, the
game can't be loaded, `slots().damaged()` names it, and the next save there writes over files
with the names it needs. Keep nothing of yours in a numbered
folder or in `.quasar`, because those are cleared away.

With a [format](exact-games.md#a-save-format) you also choose the name and the bytes of each file.

### Saving some things on their own

What is `Persistent` is saved with the whole game. For the rest, your game decides what
to save and when, with `ThingSaves` (in
`quasar::systems::saves`): a ship when it is left alone, a car when it is parked.

```rust
let slots = Slots::new("worlds").in_place(".quasar");
let mut things = ThingSaves::open(world, slots, "north")?;

things.save(world, Commit::new().put(ship))?;  // with everything below it
for news in things.update(world) { /* in every tick: saved, loaded, failed */ }

for (id, place) in things.things() { /* place.level, place.at, place.reach */ }
things.load(id);
things.finish(world)?;                         // before the game ends
```

* `save` only takes note, so you may take the ship out of the world right after. The files
  are written in the background. Of a voxel grid, only the parts that changed are written.
* All of a `Commit` is saved, or nothing. When a ship breaks in two, `put` both halves in one.
  `remove` takes a thing out of the save.
* A full disk loses nothing: `update` says what is wrong and tries again.
* A thing whose file is damaged doesn't stop the others. `problems` names it.
* Nothing sleeps or wakes by itself here. Which things to load is for your game to say.
* It needs the `SavesPlugin`, and takes its format, version and upgrades.

**Your own files in the same save.** If a ship is built from the ground, both have to be on
the disk or neither. When the ground is in files of your own, put that part of it in the commit:

```rust
Commit::new().put(ship).file("areas/3.-7", bytes)
```

1. Don't write that part to your own file yet.
2. When `update` says `Saved`, write it there, and `remove_file` it in a later commit.
3. Write it in the usual way again only once that commit is saved too.

When a world is opened, go through `things.files()` first: those had not been copied, or not
been removed. Copy them, then open your own files.

### When your game changes

**When your components change.** A new field takes its `#[serde(default)]`, and
components that are gone are left out. For anything else, count up a version
and say how to bring old entities along:

```rust
SavesPlugin::new(folder).with_version(2).upgrade_entities(1, |components| {
    if let Some(speed) = components.remove("Speed") {
        components.insert("Walker".into(), json!({"speed": speed}));
    }
})
```

A save of a newer version of the game is refused, not damaged.

**When a node gets another name,** what was built on it finds no place any more:
`GameLoaded::problems` says so, and it is left out of the next save.

**Links between entities.** An `Entity` is another one after loading. Remember a
`GameUuid` instead, which every `Persistent` entity has, and ask `Uuids` for the
entity.

If your game already has a format for its files, [keep it](exact-games.md#a-save-format).

## Things that sleep

In a level with a `VoxelWorld` or `TileWorld`, what is `Persistent` goes to
sleep when the ground below it unloads and wakes when that comes back. Asleep
it is a line of text, not an entity, and far away only in the save. So a world
can be full of creatures, and only those near a player cost time. None gets lost or doubled, also not when the game
is saved in between.

* Players, cameras, viewers and what has a `KeepsAwake` never sleep.
* A ship made of blocks sleeps with all of its blocks, once there is no ground
  below any part of it.
* In other levels nothing sleeps unless you set `Sleepers::beyond`, the
  distance.
* A system that has to count all of something must keep the count itself:
  those asleep are in no query.

`voxel-blocks` is held to this at every release: 1,056 creatures over the whole
way through a loaded world, saved every four seconds, no tick over 40 ms, and
all of them there at the end.

## Very far away

`Transform` holds 32-bit numbers, which get coarse far from zero: at 100,000
units everything moves in steps of a hundredth. Put a `MovingOrigin` on the
player, and zero follows them:

```json
{"id": "ship", "components": {"MovingOrigin": {}, "WorldPosition": [3.0e9, 0, 0.5], "Transform": {}}}
```

* `WorldPosition` is where something really is. Give it to what starts far
  away. Scene files, saves and block coordinates always mean this one.
* `Origins::to_world` and `to_local` go from one to the other.
* A place that you keep in a component of your own has to move along:
  `app.follow_origin(|home: &mut Home, by| home.0 -= by)`. Everything else can
  listen for `OriginMoved`.
* On a server with players far apart in one level, only what is near the first
  of them has fine numbers. Give each group that is far from the others a
  `Level` of its own, with its own `MovingOrigin`: a level has its own physics
  and its own zero. They can share
  [ground that the game keeps](block-worlds.md#ground-that-the-game-keeps-itself).
  When groups meet, `move_to_level` brings things over, to
  `Origins::to_local(level, world_position.0)`, and they keep their speed, their
  joints and their finished shapes. Move what touches or is tied together in one
  tick.
  Five hollow ships of 200x50x50 blocks take 3 ms together in the air. On the
  ground they take 15 ms, as every block of their bottoms is compared with the
  new ground once. If that is too long for a tick, move ships that touch nothing
  but the ground in different ticks.
* Give such a group the name of the place it is in (none for the main level), and
  a higher `order` than the place has. To players and saves the two are one:
  everyone in the place is sent what is in any of its groups, and sees nothing
  when something changes groups at the same spot. What is loaded or wakes up is
  in the place itself, the level of that name with the lowest `order`, and your
  game sorts it into groups again. On the computer that has the groups, a camera
  still shows only the level it is in.
* A server without players among its entities says itself where a level's zero
  is: `position::set_origin(world, level, place)`, right after making the level or
  at any other time. It stays there until the next call.

Games that don't use it pay nothing.

## In the editor

All of it is in scene files, so the [editor](editor.md) opens it. Selecting a node
shows the level it is in, and so does View > Level. While you play, the toolbar
has a menu of the game's states: see how the pause menu looks without looking for
the key. For agents and scripts that is `view.level level=cellar` and
`play.state push=Paused`; a running game takes `states` and `state` over
[remote control](tools.md).
