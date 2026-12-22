# Machines

Drills, furnaces, belts, power and pipes that work on while the player is on the
other side of the world, or while nobody plays. For factories, and for the bases
of survival games. Turn on the `machines` feature of `quasar` and add
`MachinesPlugin`.

The sample [Gearworks](https://github.com/HungLo2020/Quasar/tree/main/examples/gearworks)
is a small factory to build on:

```sh
cargo run --release -p gearworks
```

## What there is

A readable file says what the machines of your game can do:

```json
{
  "recipes": {
    "dig": { "makes": { "ore": 1 }, "ticks": 60 },
    "smelt": { "takes": { "ore": 2 }, "makes": { "plate": 1 }, "ticks": 90 },
    "burn": { "takes": { "coal": 1 }, "ticks": 240 }
  },
  "machines": {
    "drill": { "recipes": ["dig"], "power": 10 },
    "furnace": { "recipes": ["smelt"], "power": 5 },
    "generator": { "recipes": ["burn"], "gives": 60 },
    "chest": { "holds": 1000 },
    "pole": {}
  }
}
```

| A machine's | Means |
|---|---|
| `recipes` | what it can do; it does the first that it has everything for, unless told which |
| `power`, `gives` | the power it needs, or gives, in each tick while it works. A kind without recipes, such as a solar panel, gives all the time |
| `battery` | how much power it stores |
| `holds` | how many things fit into a chest |
| `tank` | how much more fits into the pipes it is on |

Change the file while the game runs, and the machines change.

## In a scene

One `Factory` holds the machines of a level. Each `Machine` is a node that
shows one of them:

```json
{ "id": "factory", "components": { "Factory": { "rules": "machines.json" }, "Persistent": null } },
{ "id": "furnace", "name": "furnace", "components": {
    "Transform": { "translation": [6, 0, 0] },
    "Machine": { "kind": "furnace" }, "Persistent": null } },
{ "id": "drill", "name": "drill", "components": {
    "Transform": {}, "Persistent": null,
    "Machine": { "kind": "drill" },
    "Connects": {
      "belts": [{ "to": "furnace", "ticks": 90, "gap": 8 }],
      "wires": ["pole"] } } }
```

`Connects` finds the others by name, once, when the scene begins.

## In code

What a player builds is an entity with a `Machine`. `InFactory` has its number
from the next tick on, and a `Factory` does the rest:

```rust
commands.spawn((Machine::new("furnace"), Transform::from_translation(at), Persistent));

fn connect(mut factories: Query<&mut Factory>, /* the two that were clicked: &InFactory */) {
    let mut factory = factories.single_mut().unwrap();
    factory.belt(drill.0, furnace.0, BeltKind { ticks: 90, gap: 8, ..default() })?;
    factory.wire(pole.0, drill.0)?;
    factory.pipe(pump.0, farm.0, "water", 100)?;
}
```

Despawn the entity and its machine is gone, with its belts. To give the player
what was in it, call `factory.remove(id)` first: it returns all of it.

| To | Ask or tell the `Factory` |
|---|---|
| put things in, take them out | `put`, `take` |
| see what it has | `holds` (made, or in a chest), `stock` (to be used), `piped` |
| choose a recipe, turn it off | `recipe` and `off` of the `Machine` |
| let the sun shine on a panel | `set_gives` |
| know what was made and used | `made_and_used`, `done` |

## Belts, power and pipes

**Belts** take what a machine made to one that can use it. `ticks` is how long
it takes, `gap` how far apart things are, `load` how many go at once, and `only`
lets nothing else on. With a long time and a large load a belt is a drone or a
train. When the end is full they queue up, and in the end the drill waits.

**Wires** share power among all that is connected. With too little, everything
works slower. Batteries fill with what is left over, and help out when it isn't
enough.

**Pipes** share what is in them at once, each for one thing. A machine that takes
or makes it uses them by itself.

## Showing it

`MachineState` tells what each machine that is there does: `Working`, `NoPower`,
`Lacks` something, is `Full`... and its `progress`, for its picture, its sound
or a bar above it. For what is between them there are `factory.belts()`,
`on_belt(id)` with how far along each thing is, and `wires()`. Draw them again
when `changes()` is another number.

## While nobody looks

Machines are not their entities. When a part of the world
[sleeps](whole-games.md#things-that-sleep), or the player is in another level, the
entities go and the machines work on. They make exactly what they would have
made if you had watched.

A tick costs what happens in it, not how many machines there are: one that works
costs nothing until it is done, and one that waits costs nothing at all. In
Gearworks, 50,000 machines on the same wires take less than a millisecond of a
tick
([budgets.json](https://github.com/HungLo2020/Quasar/blob/main/examples/gearworks/budgets.json)).

For the time that the game was closed, add its ticks to `behind`. The factory
catches up over the next ticks without a stutter: `hurry` is how much may happen
in each.

## Good to know

* A saved `Factory` with `Persistent` goes on exactly where it was. If the file
  has changed since, machines whose kind is gone are gone.
* In [games with friends](multiplayer.md) the host has the factory. Let friends
  ask it to build with an `Ask`, and share `MachineState` for what they see.
* Without entities, or in a game of your own, use the crate
  [`quasar-machines`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-machines)
  alone.
* Belts connect two machines. For one that splits, put a small chest between.
