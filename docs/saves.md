# Saved games

A saved game stores what differs from the scene files: the entities you mark as
persistent, changes to block and tile worlds, and the resources you choose. Turn
on the `saves` feature of `quasar` and add `SavesPlugin` with the folder to save
in:

<!-- sample:
#[derive(Resource, Clone, Default, serde::Serialize, serde::Deserialize)]
struct Score(u32);
-->
```rust
let paths = quasar::storage::GamePaths::discover(None)?;
app.add_plugins(
    SavesPlugin::new(paths.save)
        .keeping(3) // copies to keep of each game
        .with_resource::<Score>(),
);
```

A save contains:

- every entity with a `Persistent` component, with everything below it
- which scenes are open
- changes to blocks, tiles, terrain and plants
- the resources named with `with_resource`

Everything else is read from the scene files again on loading. When you update a
scene in a new version of the game, old saves get the update too, also what is new
in it with `Persistent`. Put
`Persistent` (`"Persistent": null` in a scene file) on whatever the player can
change: the player character, a chest, a door that can be open.

A save identifies a [level](whole-games.md#levels) by its `name`. What is in a level
without a name is saved as part of the main level and comes back there.

Start, save, load and list games with the `Saves` resource. A *slot* is one saved
game:

```rust
fn new_game(mut saves: ResMut<Saves>) {
    saves.start("first", "My world"); // slot and display name
    saves.autosave = Some(std::time::Duration::from_secs(300));
}

fn list_games(saves: Res<Saves>) {
    for game in saves.list() {
        println!("{}: {:.0} s played", game.info.name, game.info.played);
    }
}
```

| Call | Effect |
|---|---|
| `start(slot, name)` | Starts a new game in a slot |
| `save()` | Saves now |
| `load(slot)` | Loads the newest intact save of a slot |
| `load_copy(slot, n)` | Loads an older one |
| `go_on_in(slot, name)` | "Save as": continues the running game in another slot |
| `leave()` | Stops playing the current slot, without saving |
| `slots()` | Deletes and copies slots, finds free names |

Saving captures the state in one tick and writes in the background. `GameSaved`,
`GameLoaded` and `SaveFailed` messages report the result. To save on the way to
the menu, call `save()`, wait until `is_saving()` is false, then `leave()`.
Tests and tools can use `save_now` and `load_now` from `quasar::systems::saves`,
which wait until the work is done.

A save includes a screenshot for the list of games (`game.picture()`, size set
by `picture_size`). Put anything else the list should show, such as the current
day, in `saves.details`.

## Files on disk

Every save is a new numbered folder, mostly JSON:

```text
saves/first/000007/
  world.json               open scenes, resources, entities
  blocks/  tiles/          changed blocks and tiles
  things/main/0.-1.jsonl   entities by position, one per line
  picture.png
  save.json                name, time played, file list; written last
```

A folder without a complete `save.json` doesn't count, so a crash or power cut
while saving leaves the previous save usable. `load` also falls back to it when
a file is damaged. Unchanged files are shared between copies.

On a full disk the save fails with "the disk is full" in `SaveFailed`. To warn
players before that, check the space after a save:

```rust
use quasar::storage::free_space;
use quasar::systems::saves::{GameSaved, Saves};

fn warn(mut saved: MessageReader<GameSaved>, saves: Res<Saves>) {
    if saved.read().count() > 0
        && free_space(saves.slots().root()).is_ok_and(|bytes| bytes < 64 << 20)
    {
        println!("Low disk space!");
    }
}
```

Call `saves.set_slots(folder)` to save somewhere else from now on, for instance
if every world has a folder of its own. To keep a single save at a fixed path
instead of numbered copies, use `in_place`:

```rust
use quasar::systems::saves::Slots;

fn choose_world(mut saves: ResMut<Saves>) {
    saves.set_slots(Slots::new("worlds").in_place(".quasar"));
    saves.start("north", "North"); // worlds/north/world.json, ...
}
```

An interrupted save can't damage the previous one here either, but there is no
older copy to load if a file gets damaged later. If `save.json` itself is
damaged, the slot is missing from the list and appears in `Slots::damaged`. Saving
into it works, and the damaged file stays as `damaged.json`. Your own files can sit next to
such a save, since Quasar only touches files it wrote. Don't put any in a
numbered folder or in `.quasar`; those are cleaned up.

To control the names and contents of the files as well, see [A save
format](exact-games.md#a-save-format).

## Files of your own

`SavesPlugin` writes in the background by itself. A game that keeps files of its own,
such as one per player or statistics, can do the same with `FileSaver`. It works
without the plugin and without an `App`:

```rust
use quasar::storage::{FileSaver, SaveOptions};
use std::path::Path;

let world = Path::new("worlds/north");
let saver = FileSaver::new()?; // one for the whole program
saver.save(&world.join("player.json"), b"{}".to_vec(), SaveOptions::default());

// When the world closes: wait for its files, not for those of other worlds.
for (file, error) in saver.finish(world) {
    eprintln!("{}: {error}", file.display());
}
```

`save` returns at once. If a file is saved again before its turn, only the newest contents
are written. `read` and `exists` already know contents that still wait.

A file that could not be saved, for example on a full disk, stays in memory. `failed`
lists such files, `retry` saves them again and `forget` gives them up. To close a world without
stopping the frame, ask `is_saving(folder)` each frame instead of calling `finish`.

A program that is killed loses what still waits. Use `save_file` for a file that must be on
the disk before you go on.

## Changing components between versions

New fields take their `#[serde(default)]` value, and components that no longer
exist are dropped. For other changes, raise the version and convert the old
entities:

```rust
app.add_plugins(SavesPlugin::new("saves").with_version(2).upgrade_entities(
    1,
    |components| {
        // Version 1 called this component Speed.
        if let Some(speed) = components.remove("Speed") {
            components.insert("Walker".into(), serde_json::json!({ "speed": speed }));
        }
    },
));
```

`upgrade_resources` does the same for resources. A save from a newer version of
the game is refused and left as it is.

## References to other entities

An `Entity` value is different after loading. Store the other entity's
`GameUuid` instead, which every `Persistent` entity has, and look it up in the
`Uuids` resource.

## Saving single entities

`Persistent` entities are saved together with the game. `ThingSaves` saves
individual ones whenever your game decides to, such as a ship when nobody is
near it. It needs `SavesPlugin` and uses its format and version. Don't mark
these entities `Persistent`.

```rust
use quasar::systems::saves::{Commit, Slots, ThingSaves};

fn park(world: &mut World, ships: &mut ThingSaves, ship: Entity) -> Result<(), String> {
    ships.save(world, Commit::new().put(ship))?;
    world.entity_mut(ship).despawn();
    Ok(())
}

let slots = Slots::new("worlds").in_place(".quasar");
let mut ships = ThingSaves::open(app.world_mut(), slots, "north")?;
```

- `save` captures the entity with everything below it and writes in the
  background, so you can despawn it right away.
- A `Commit` is saved completely or not at all. If a ship breaks in two, put
  both halves in one commit. `remove` deletes an entity from the save.
- `things()` lists what is saved, with level, position and size. `load(id)`
  brings one back.
- Call `update(world)` every tick. It returns what was saved, loaded or failed.
  Failed writes are tried again. An entity whose file is damaged is listed in
  `problems()` and doesn't affect the others.
- Call `finish(world)` before the game exits.

A commit can also contain files of your own, for changes that must be saved
together with an entity, such as the terrain a ship was dug out of. Add them
with `Commit::file(name, bytes)`. After `ThingNews::Saved`, copy the file to its
usual place and use `remove_file` in a later commit. When you open a world,
first copy whatever `files()` still lists.
