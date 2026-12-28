# Terra Nova

A bare planet that turns green. Dig out blue crystals, build machines from them,
and the sky clears, rain falls, the sea comes back, and grass and trees grow.
Take the machines away and it all goes back.

```sh
cargo run --release -p terra-nova
cargo run --release -p terra-nova -- --saves /tmp/nova           # keeps the game
cargo run --release -p terra-nova -- --life 1 --hour 18          # green, in the evening
cargo run --release -p terra-nova -- --life 0.6 --screenshot /tmp/nova.png
```

| | Keyboard and mouse | Gamepad |
|---|---|---|
| Look, walk | mouse (click to catch it, Escape lets go), W A S D | sticks |
| Run | Shift | left stick pressed |
| Jump, swim up | Space | A |
| Fly, and land again | F | |
| Dig out a crystal, fell a tree, take a machine back | left button | right trigger |
| Put down a machine (4 crystals) | E | X |
| Put down a raft (2 wood) | R | Y |
| Get into the rover, and out | G | right stick pressed |
| Drive, brake | W A S D, Space | left stick, A |
| Let time fly | hold T | |

A controller needs the `gamepads` feature (`cargo run -p terra-nova --features gamepads`),
and on Linux `libudev-dev` to build.

What is a file and what is code:

* [scenes/planet.scene.json](scenes/planet.scene.json): the land without an end
  (`Terrain`, `Foliage`), the sky with a sun and two moons (`Sky`, `DayTime`,
  `Atmosphere`), the sea (`Water`), and the player.
* [assets/planet.values.json](assets/planet.values.json): what one number, `life`,
  changes, and when. [src/values.rs](src/values.rs) runs it.
* [assets/grounds.json](assets/grounds.json) and [assets/plants.json](assets/plants.json):
  the kinds of ground and plants, and where they are.
  [generate.py](assets/generate.py) draws the pictures.
* [assets/weather.json](assets/weather.json): the kinds of weather.
  [src/weather.rs](src/weather.rs) picks one after the other and blends between them.
* [src/land.rs](src/land.rs): the shape of the hills, basins and craters.
* [src/lib.rs](src/lib.rs): `EdgeSmoothing::Temporal` for calm grass, walking, driving, flying, digging, machines and rafts.

```sh
cargo test -p terra-nova                      # plays it, saves it and loads it
cargo test -p terra-nova -- --include-ignored # also draws it (needs a GPU)
cargo run --release -p terra-nova -- --measure fly    # low over the land, 200 units a second
cargo run --release -p terra-nova -- --measure grow   # bare, green and back in ten seconds
```

`tools/check_budgets.py` runs the last two and holds them to
[budgets.json](budgets.json).

Guides: [Outdoor worlds](../../docs/outdoor-worlds.md), [Vehicles](../../docs/vehicles.md). All examples:
[docs/examples.md](../../docs/examples.md).
