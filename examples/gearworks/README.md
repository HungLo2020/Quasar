# Gearworks

A small factory game seen from above. Drills dig ore, furnaces make plates of
it, assemblers make gears, and generators burn coal to give power to all of
them. The first factory lacks a little power. Help it.

```sh
cargo run --release -p gearworks
cargo run --release -p gearworks -- --saves /tmp/gearworks   # F5 saves
cargo run --release -p gearworks -- --ticks 1500 --screenshot /tmp/gearworks.png
```

| Key | What it does |
|---|---|
| W A S D, wheel | look around, closer |
| 1 to 7, left click | place a drill, furnace, assembler, generator, chest, battery or pole |
| 8, two clicks | a belt from one machine to another |
| 9, left click | remove |

A drill needs ore or coal under it. A pole gives power to all that is near, and
to other poles.

What is a file and what is code:

* [assets/machines.json](assets/machines.json): the machines and their recipes.
  Change it while the game runs.
* [scenes/gearworks.scene.json](scenes/gearworks.scene.json): the land, and the
  first factory with its belts and wires.
* [src/lib.rs](src/lib.rs): building, and drawing machines, belts and what is on
  them.
* [src/machines](src/machines/mod.rs): how machines, belts, power and pipes work,
  without entities. [src/factory.rs](src/factory.rs) puts them into the game.

```sh
cargo test -p gearworks                                  # builds with mouse and keys
cargo run --release -p gearworks -- --measure many       # with 50,000 machines
```

`tools/check_budgets.py` runs the last one and holds it to
[budgets.json](budgets.json).

How the machines work: [MACHINES.md](MACHINES.md). All examples:
[docs/examples.md](../../docs/examples.md).
