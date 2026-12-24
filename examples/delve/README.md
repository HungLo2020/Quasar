# Delve

A small digging game in a big world seen from the side: 8,400 by 2,400 tiles of
hills, caves, ore, lakes, lava and old mines. Find five crystals, and don't let
the crawlers get you.

```sh
cargo run -p delve
cargo run -p delve -- --saves /tmp/delve            # keeps what you dig
cargo run -p delve -- --ticks 90 --screenshot /tmp/delve.png
```

| | Keyboard and mouse | Gamepad |
|---|---|---|
| Walk | A, D | left stick |
| Jump, swim up | Space | A |
| Climb, fall through a platform | W, S | left stick |
| Dig, or hit a crawler | left button | right stick and trigger |
| Put down what is in your hand | right button | right stick and left trigger |
| What is in your hand | 1 to 8, wheel | bumpers |

A controller needs the `gamepads` feature (`cargo run -p delve --features gamepads`),
and on Linux `libudev-dev` to build. It shakes when something hurts you.

Dig under a lake and it runs out. Water puts torches out, and lava that meets
water turns to stone. Crawlers come out of the dark and find their way to you,
over gaps, up ledges and along ladders, also through what you dug.

What is a file and what is code:

* [scenes/delve.scene.json](scenes/delve.scene.json): the world (`TileMap`,
  `TileWorld`), its light (`Lighting2d`), the player with a lamp (`Light2d`),
  and the UI.
* [assets/world.tilemap.json](assets/world.tilemap.json): the layers and the
  tiles, with what is `solid`, a `platform`, to `climb`, or gives `light`.
  [tiles.json](assets/tiles.json) says how they join up and
  [liquids.json](assets/liquids.json) how water and lava flow.
  [assets/generate.py](assets/generate.py) draws the pictures and writes the
  first two.
* [src/land.rs](src/land.rs): makes the world, chunk by chunk.
* [src/items.rs](src/items.rs): what the player carries, and the bar it is dragged
  around in.
* [src/lib.rs](src/lib.rs): digging, placing, hearts, and where crawlers come
  from.

```sh
cargo test -p delve                      # digs, floods, climbs and is hunted
cargo test -p delve -- --include-ignored # also draws it (needs a GPU)
cargo run --release -p delve -- --measure race   # across the world, 60 tiles a second
cargo run --release -p delve -- --measure hunt   # 60 crawlers after one player
```

`tools/check_budgets.py` runs the last two and holds them to
[budgets.json](budgets.json).

Guide: [Big worlds of tiles](../../docs/tile-worlds.md) and
the sections after it. All examples: [docs/examples.md](../../docs/examples.md).
