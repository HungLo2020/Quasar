# Building

How Outpost puts pieces together. This is code of the game and not of the
engine: for a building game of your own, copy [src/building.rs](src/building.rs).

`BuildPlugin` lets players put pieces together: floors, walls, doors, machines. A JSON file says what there is:

```json
{
  "floor": {
    "scene": "pieces/floor.scene.json", "size": [4, 0.2, 4],
    "sockets": [
      { "at": [0, 0.2, 2], "turn": 0, "kind": "edge", "takes": ["foot"], "spin": 180 },
      { "at": [0, 0, 2], "turn": 0, "kind": "side", "takes": ["side"] }
    ]
  },
  "wall": {
    "scene": "pieces/wall.scene.json", "size": [3.7, 3, 0.2], "needs_socket": true,
    "sockets": [{ "kind": "foot" }]
  }
}
```

A piece is a scene file with its looks and `Collider`s, and `size` is the room it
needs. Two pieces join where a socket of the new one is of a `kind` that a socket
of the standing one `takes`; they meet there face to face. Here a wall goes on the
edge of a floor and floors lie side by side. Make `size` a little smaller than the
piece where neighbours may overlap, as walls do in a corner.

```rust
app.insert_resource(PieceKinds::read(assets.join("pieces.json"))?);

fn click(input: Res<Input>, mut build: ResMut<BuildMode>, mut actions: MessageWriter<BuildAction>) {
    build.piece = Some("wall".into()); // None stops building
    if input.0.pressed(Key::KeyR) {
        build.turn += 90.0;
    }
    if input.0.mouse_pressed(MouseButton::Left) {
        actions.write(BuildAction::Place);
    }
}
```

While `piece` is set, a see-through preview shows where it would go, green where
it fits and red where it doesn't. `ghost` in `BuildMode` has the place and what is
wrong with it.

* **Where:** at what the camera looks at, the mouse (`Aim::Mouse`), or any place a
  script or an AI says (`Aim::At`). It joins a piece near there, or else goes on
  the surface. `grid` keeps places on multiples of a size.
* **What is wrong:** something is in the way, the floor is too steep (`slope`), it
  goes on another kind of surface (`on`: floor, wall or ceiling), nothing holds it
  up (`support`), or it has to join something (`needs_socket`).
* **The game's own rules:** a system between `BuildSystems::Aim` and
  `BuildSystems::Act` calls `build.refuse("Not enough wood")`.
* **What it costs:** `Built` and `Unbuilt` say when a piece came or went.
* `BuildAction::Remove` takes a piece away, such as `BuildMode::target`, the one
  the player looks at. `Undo` takes back the last step, and `BuildMode::undo` says
  what that would be.

A built piece is an entity with a `Piece`, and its scene is below it. Pieces can
also be placed in a scene file that way, and others will join them.

To build blocks, set `grid` to their size and `grid_offset` to where their middles
are, and leave `scene` empty: the preview is a box, and `Built` says where the
game puts its block.
