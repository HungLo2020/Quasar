# Behaviours

A behaviour is a small, reusable piece of game logic that you attach to
entities: a door that opens when someone is near, a lamp that flickers, a turret
that follows a target. It works like a script in Unity or Godot. An entity can
have any number of them.

A behaviour is a component plus a function that runs for one entity at a time:

```rust
use serde::{Deserialize, Serialize};

/// A lamp whose brightness changes at random.
#[derive(Component, Serialize, Deserialize)]
#[require(Dice, Light)]
struct Flickers {
    low: f32,
    high: f32,
}

fn flicker(In(me): In<Entity>, mut lamps: Query<(&Flickers, &mut Dice, &mut Light)>) {
    let Ok((flickers, mut dice, mut light)) = lamps.get_mut(me) else { return };
    light.intensity = dice.range_f32(flickers.low..flickers.high);
}

app.add_behaviour::<Flickers, _>(flicker);
```

The function is a normal system with the entity as its input, so it can use
queries, resources and `Commands`. `add_behaviour` also registers the component
for scene files, so you can attach it as data, in a scene or in an [object
kind](content.md#object-kinds):

```json
{
  "like": "door",
  "components": {
    "Light": { "kind": "point" },
    "Flickers": { "low": 0.2, "high": 1.5 }
  }
}
```

The animals in Voxel Blocks combine eight behaviours, all in
[`creatures.rs`](https://github.com/HungLo2020/Quasar/blob/main/examples/voxel-blocks/src/creatures.rs).

## When to use one

Use behaviours when many kinds of objects share a set of abilities, or when the
order in which entities act matters. For a single rule that applies to thousands
of similar entities, write a normal system. It is faster, and can run in
parallel with others.

All behaviours run on one thread.

For a character who has to choose between many things, use a
[behaviour tree](behaviour-trees.md). It is a file that says which of your
actions comes first and what may interrupt it.

## Order

Behaviours run in `FixedTick`, one entity at a time. An entity runs all of its
behaviours in the order they were added to the app, then the next entity
follows. Entities go in the order they were created, which is stored in their
`Turn` component and saved with them.

- Each behaviour sees the changes made by the ones before it, including those
  made through `Commands`. If one robot picks up the last battery, the next
  robot finds none.
- The result is the same on every run and doesn't depend on the number of
  threads.
- A new entity acts for the first time in the next tick.
- In multiplayer, behaviours run on the host. Entities that a client received
  from the host don't act.

`add_behaviour_before::<C, Other, _>` puts a behaviour before another one, and
`Behaviours::set_order` sets the whole order from a list of names. Systems that
must run before all behaviours use `.before(BehaviourSystems)`.

## Random numbers

`Dice` is a random number generator that belongs to one entity. It is seeded
from the game's seed and the entity's `Turn` and saved with the entity, so the
same game gives the same rolls. Add it with `#[require(Dice)]`. Set
`Turns::seed` to change the seed of the game.

## Profiling

Set `Behaviours::measure` to true to time every behaviour, and read the results
with `Behaviours::iter`. In a running game, the [remote control](tools.md) query
`behaviours` does the same with `{"measure": true}`, and with `{"entity": ID}`
it lists what one entity runs.
