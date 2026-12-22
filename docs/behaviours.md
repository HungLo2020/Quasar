# Creatures made of small behaviours

A fox walks about, runs from you, and sleeps at night. Don't write one big
`update_fox` for that. Write three small behaviours, and give each creature those that it needs:
a hare walks and runs away as well, and it hops.

```rust
use quasar::prelude::*;

/// Walks about.
#[derive(Component, Serialize, Deserialize)]
#[require(Dice, Transform)]
struct Wanders { pace: f32 }

fn wander(In(me): In<Entity>, mut all: Query<(&Wanders, &mut Dice, &mut Transform)>) {
    let Ok((wanders, mut dice, mut place)) = all.get_mut(me) else { return };
    place.translation.x += wanders.pace * dice.range_f32(-1.0..1.0);
}

app.add_behaviour::<Wanders, _>(wander)
    .add_behaviour::<Shy, _>(run_away)
    .add_behaviour::<Hops, _>(hop);
```

A behaviour is a component and a function that acts for one entity (`me`). The
function can ask for anything a system can: queries, resources, `Commands`.

Which creature has which behaviours is data. They are in a scene, or in the
[file of its kind](content.md#creatures):

```json
{"like": "sheep", "components": {"Wanders": {"pace": 1.4}, "Shy": {"sees": 7}, "Hops": {"high": 0.6}}}
```

[`creatures.rs`](https://github.com/HungLo2020/Quasar/blob/main/examples/voxel-blocks/src/creatures.rs)
of Voxel Blocks has eight behaviours, which sheep, cats, hares, crawlers and mice
share.

## Who acts when

* **One after the other.** In each tick an entity does all of its behaviours, in the
  order you added them. Then the next entity has its turn, the oldest first.
* **Everyone sees what those before did.** If the first fox eats the berry, there is none for
  the second. That also holds for what happens through `Commands`.
* **The same every time.** Two runs do exactly the same, on any number of threads.
  `Dice` are random numbers that belong to an entity, and are saved with it.
* **New ones wait for the next tick.** Who is gone or asleep does nothing any more.
* **Friends who joined** only watch: the creatures act on the host's computer.

An entity's place in the order is its `Turn`. It is saved, so nothing changes when a
world is loaded or a creature wakes up.

A plugin can put a behaviour before that of another one with `add_behaviour_before`.
`Behaviours::set_order` takes the whole order from a list of names, such as one in
a file. A normal system comes before all turns with `.before(BehaviourSystems)`.

## What it costs

About 35 nanoseconds for each behaviour of each creature more than one loop written by hand:
5,000 creatures with 4 behaviours each take 1.1 ms instead of 0.4 ms in our
[benchmark](https://github.com/HungLo2020/Quasar/blob/main/crates/quasar-components/examples/behaviour_benchmark.rs),
which also checks that both do the same. Our release checks fail if it gets much slower.

Turns don't run at the same time on several threads, since each sees what those
before did. For ten thousand sparks where order means nothing, write a normal
system.

To see which behaviour is slow, set `Behaviours::measure`, or ask the running game with
the [remote](tools.md) query `behaviours` and `{"measure": true}`. With an entity it tells
what that one does.

## When it has to be exactly like another game

If you bring an older game here, its creatures have to act in the same order as
before. Turns are made for that. [Swap a part, keep the game exact](exact-games.md) shows how
to prove it.
