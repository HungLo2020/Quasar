# Sunroom

A small house to walk through, to see what light does in Quasar: the sun through
the open side, the sky, a lamp in each room, and what bounces between the walls.
Polished tiles, metal, glaze, glass, wood and plaster are in it to look at.

```sh
cargo run --release -p sunroom
cargo run --release -p sunroom -- --from floor --hour 18 --screenshot /tmp/sunroom.png
cargo run --release -p sunroom -- --without bounced,probes --screenshot /tmp/without.png
```

| Key | What it does |
|---|---|
| W A S D, mouse | walk, look around (click to hold on to the mouse, Escape to let go) |
| E | the lamp of the room you are in |
| Q | the shutter in front of the open side |
| T, held | the time of day |
| 1 | bounced light off and on |
| 2 | darker corners |
| 3 | reflections of what the camera sees |
| 4 | reflections of the rooms |
| 5 | smooth edges |

Try this: turn the lamp off and shut the shutter. The room is dark but for what
comes through the door. Then turn bounced light off: the sky shines through the
walls, as it does in a scene without it.

`--from` looks from the `room`, the `floor`, the `store` next door, the
`terrace` or past the `glass`, and `--without` leaves out `bounced`, `occlusion`, `screen`, `probes`
or `edges`.

What is a file and what is code:

* [scenes/house.scene.json](scenes/house.scene.json): the house and all of its
  light. `Lighting3d` and `BouncedLight` are at the top, and the two
  `ReflectionProbe`s after the lamps. The `Sky` has the colors of real `air`.
* [assets/materials](assets/materials): what things are made of. The pictures
  come from [assets/generate.py](assets/generate.py).
* [src/lib.rs](src/lib.rs): walking, the lamps, the shutter and the keys above.

```sh
cargo test -p sunroom                            # walks, works the lamps
cargo test -p sunroom -- --include-ignored       # looks at the light too, on a GPU
```

Guide: [Realistic materials and lighting](../../docs/realistic-lighting.md). All
examples: [docs/examples.md](../../docs/examples.md).
