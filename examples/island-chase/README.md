# Island Chase

Find three beacons on the island, then go to the gate in the southeast. A warden
leaves the ruins as soon as it sees you, and brings you back to camp when it
catches you. You are faster; it knows the way.

```sh
cargo run -p island-chase
cargo run -p island-chase -- --ticks 90 --screenshot /tmp/island.png
```

WASD or the arrow keys move.

The world is one file, [scenes/island.scene.json](scenes/island.scene.json): the
map and what is solid (`TileMap`, `Collider`), the warden that walks around walls
and water (`Agent`), the sheets their steps come
from (`Animation`), the campfire (`Particles`), the gloom of the swamp (`Look`),
the camera and the text on the screen. [src/lib.rs](src/lib.rs) has only the rules
and three small components of the game's own. The map
([assets/island.tmj](assets/island.tmj)) opens in Tiled, and
[assets/generate.py](assets/generate.py) makes it and the pictures.

```sh
cargo test -p island-chase                      # plays it to the end
cargo test -p island-chase -- --include-ignored # also draws it (needs a GPU)
```

Guide: [Game components](../../docs/components.md). All examples: [docs/examples.md](../../docs/examples.md).
