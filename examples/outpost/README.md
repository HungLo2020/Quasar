# Outpost

A small building game. Take wood from trees and stone from rocks, make floors,
walls, doors and chests of them, and put up a hut. You start with enough for a
small one.

```sh
cargo run -p outpost
cargo run -p outpost -- --ticks 90 --screenshot /tmp/outpost.png
```

| | Keyboard and mouse | Gamepad |
|---|---|---|
| Walk, look, jump | WASD, mouse, Space | sticks, A |
| What is in your hand | 1 to 8, wheel | bumpers |
| Build, or take from a tree or rock | left button | right trigger |
| Remove a piece, turn it, undo | right button, R, Z | left trigger, right and left on the pad |
| Open a door or a chest | E | X |
| Backpack, and making things | Tab, then Escape | Select, then Start |

A controller needs the `gamepads` feature (`cargo run -p outpost --features gamepads`),
and on Linux `libudev-dev` to build.

Drag things between the backpack, a chest and the bar, or Shift+click them. Drag
something out of the menu to throw it away.

What is a file and what is code:

* [scenes/outpost.scene.json](scenes/outpost.scene.json): the land, the trees and
  the whole UI.
* [assets/items.json](assets/items.json), [recipes.json](assets/recipes.json) and
  [pieces.json](assets/pieces.json): the items, what they are made of, and how
  pieces snap together. Each piece is a scene in
  [assets/pieces](assets/pieces/wall.scene.json).
* [src/lib.rs](src/lib.rs): walking, taking, making, and what a piece costs.
* [src/items.rs](src/items.rs): the backpack, the chests, and what fits where.
* [src/slots.rs](src/slots.rs): the slots on the screen, and what dragging a stack
  does (`UiDrag`, `UiDrop`).
* [src/building.rs](src/building.rs): where a piece would go, what is in the way,
  and snapping pieces together.
* [assets/generate.py](assets/generate.py) draws the pictures of the items.

```sh
cargo test -p outpost                      # builds a hut and fills a chest
cargo test -p outpost -- --include-ignored # also draws it (needs a GPU)
```

Guide: [Drag and drop](../../docs/game-ui.md#drag-and-drop) and
[Building](BUILDING.md). All examples:
[docs/examples.md](../../docs/examples.md).
