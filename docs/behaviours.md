# Behaviours

A behaviour is one small thing that an object does: a door opens for whoever is near, a
lamp flickers, a turret turns to its target. You write it once, as a component and
a function, and give it to every object that should do it. A broken security door can
have the door's behaviour and the lamp's. If you know Unity or Godot: they are
like small scripts, and an object can have as many as you like.

```rust
use quasar::prelude::*;

/// The light is never quite still.
#[derive(Component, Serialize, Deserialize)]
#[require(Dice, Light)]
struct Flickers { low: f32, high: f32 }

fn flicker(In(me): In<Entity>, mut all: Query<(&Flickers, &mut Dice, &mut Light)>) {
    let Ok((flickers, mut dice, mut light)) = all.get_mut(me) else { return };
    light.intensity = dice.range_f32(flickers.low..flickers.high);
}

app.add_behaviour::<Flickers, _>(flicker)
    .add_behaviour::<OpensWhenNear, _>(open_when_near)
    .add_behaviour::<TurnsToTarget, _>(turn_to_target);
```

The function acts for one entity (`me`). It can ask for anything a system can:
queries, resources, `Commands`.

Which object has which behaviours is data. They are in a scene, or in the
[file of its kind](content.md#objects), here a broken door that is `like` the normal one:

```json
{"like": "door", "components": {"Light": {"kind": "Point"}, "Flickers": {"low": 0.2, "high": 1.5}}}
```

You don't have to use them. A normal system that goes over all lamps does the same
and is faster. Behaviours are for objects that share many small abilities, and for games
where the order in which things act matters.

[`creatures.rs`](https://github.com/HungLo2020/Quasar/blob/main/examples/voxel-blocks/src/creatures.rs)
of Voxel Blocks has eight of them for its animals: a hare walks about and runs away
like a sheep, and it hops.

## Who acts when

* **One after the other.** In each tick an entity does all of its behaviours, in the
  order you added them. Then the next entity has its turn, the oldest first.
* **Everyone sees what those before did.** If the first robot takes the last battery, there is none for
  the second. That also holds for what happens through `Commands`.
* **The same every time.** Two runs do exactly the same, on any number of threads.
  `Dice` are random numbers that belong to an entity, and are saved with it.
* **New ones wait for the next tick.** Who is gone or asleep does nothing any more.
* **Friends who joined** only watch: objects act on the host's computer.

An entity's place in the order is its `Turn`. It is saved, so nothing changes when a
world is loaded or an object wakes up.

A plugin can put a behaviour before that of another one with `add_behaviour_before`.
`Behaviours::set_order` takes the whole order from a list of names, such as one in
a file. A normal system comes before all turns with `.before(BehaviourSystems)`.

## What it costs

About 35 nanoseconds for each behaviour of each object more than one loop written by hand:
5,000 objects with 4 behaviours each take 1.1 ms instead of 0.4 ms in our
[benchmark](https://github.com/HungLo2020/Quasar/blob/main/crates/quasar-components/examples/behaviour_benchmark.rs),
which also checks that both do the same. Our release checks fail if it gets much slower.

Turns don't run at the same time on several threads, since each sees what those
before did. For ten thousand sparks where order means nothing, write a normal
system.

To see which behaviour is slow, set `Behaviours::measure`, or ask the running game with
the [remote](tools.md) query `behaviours` and `{"measure": true}`. With an entity it tells
what that one does.

## When it has to be exactly like another game

If you bring an older game here, its objects have to act in the same order as
before. Turns are made for that. [Swap a part, keep the game exact](exact-games.md) shows how
to prove it.
