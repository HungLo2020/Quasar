# Courtyard

A walled yard with two people in it, to see how characters move in Quasar.

```sh
cargo run --release -p courtyard
cargo run --release -p courtyard -- --from stairs --screenshot /tmp/courtyard.png
cargo run --release -p courtyard-editor          # the same yard in the editor
```

| Key | What it does |
|---|---|
| W A S D, mouse | walk, look around (click to hold on to the mouse, Escape to let go) |
| Shift | run |
| Q, held | keep looking ahead and walk sideways or backwards |
| E, near the lever at the gate | open and shut the gate |
| X | go limp, and get up again |
| M | change between the blend and motion matching |
| C | 24 visitors go in and out through the gate |

`--from` starts at the `stairs`, the `lever` or the `guard`.

What to look at:

* **Any speed.** `Animator` mixes standing, walking, running and steps to the
  side along two numbers, `right` and `ahead`. The code only sets those.
* **Motion matching.** After M, the hero goes from moment to moment of three long
  clips that also have every start, stop and turn. Watch the feet when you turn
  around: with the blend they slide more.
* **Feet that don't slide.** The clips walk by themselves, and `RootMotion`
  moves the `Character` as far as they do.
* **Feet on the ground.** On the stairs and the loose slabs each foot stands on
  what is below it. `stand` in the code casts a ray for each, and `MovesBone`
  bends the legs.
* **A hand on the lever.** `pull` moves the target of the hand along with the
  grip.
* **The gate.** One clip moves the lever, both wings and the lamp:
  [gate.clips.json](assets/gate.clips.json).
* **The guard.** Their model has no clips and other bones.
  [guard.model.json](assets/figures/guard.model.json) says which of them match
  the hero's, and they walk and wave with the hero's clips.
* **The guard's round.** Their `Agent` finds the way: up the stairs, down over
  the ledge of the terrace, and out through the gate. Two `NavLink`s in the scene lead
  over the ledge and through the gate. The one at the gate `waits`, so the guard
  stops there until `open_gate` has opened it. In the editor, select the guard and press
  **Show walkable**.
* **What the guard does.** [guard.tree.json](assets/figures/guard.tree.json) is
  their [behaviour tree](../../docs/behaviour-trees.md): wave to the hero if they
  are close, and otherwise walk to one of four posts. Each post is scored by how
  long the guard hasn't been there and how near it is.
  [guard.rs](src/guard.rs) has what they can do and know. In the editor, select the
  guard, press **Edit tree** and then **Play** to see the scores change.
* **A crowd.** C calls twelve visitors outside and twelve inside, who change
  places. They get past each other in the gate, around the hero, who has an `Agent`
  without a target, and make way for the guard, whose `priority` is higher.
* **Falling.** `Ragdoll` in the scene lists the bodies of both figures. X lets
  the hero fall, also in the middle of a run or down the stairs. Run into the
  guard to throw them over.

* **Banners and embers.** [banner.wgsl](assets/shaders/banner.wgsl) moves flat cloth
  and draws the pattern on it; the two banners only have other parameters.
  [embers.wgsl](assets/shaders/embers.wgsl) makes a plain ball glow. In the editor,
  select `banner_west` and press **Edit shader**.
* **Moss.** [mossy_stone.shader.json](assets/shaders/mossy_stone.shader.json) is a
  [material graph](../../docs/material-graphs.md): moss grows at the foot of the walls
  and on what faces up. Double-click it in Assets to see its blocks. One of them is
  another graph, [patches.shader.json](assets/shaders/patches.shader.json).
* **The screen beside the gate.** It shows who stands outside. `gate_camera` has a
  [`CameraPicture`](../../docs/rendering-3d.md#cameras-that-draw-into-a-picture), and the
  material of `gate_screen` glows with `camera:gate`.

* **Cooked files.** `quasar-cook` [prepares](../../docs/cooking.md) the figures, paving and
  shaders as [cook.toml](cook.toml) says. The yard looks the same and is there sooner:

  ```sh
  cargo run --release -p quasar-cook -- --project examples/courtyard
  cargo run --release -p courtyard -- --assets examples/courtyard/cooked
  ```

  In the editor, open the **Cooking** panel.

What is a file and what is code:

* [scenes/yard.scene.json](scenes/yard.scene.json): the yard, the figures, their
  blends, the motion matching and what moves their bones.
* [assets](assets): the gate's clips, the shaders, and the figures, cloth and paving,
  which [generate.py](assets/generate.py) makes.
* [src/lib.rs](src/lib.rs): the keys, the feet, the lever and who falls.
* [src/guard.rs](src/guard.rs): the guard's actions and facts.
* [editor](editor): the editor for this game. It is never part of the game.

```sh
cargo test -p courtyard -p courtyard-editor
cargo test -p courtyard -- --include-ignored     # also draws it, on a GPU
```

Guides: [Animation](../../docs/animation.md), [Pathfinding](../../docs/nav.md),
[Behaviour trees](../../docs/behaviour-trees.md),
[Shaders for materials](../../docs/material-shaders.md),
[Material graphs](../../docs/material-graphs.md),
[Cooking assets](../../docs/cooking.md). All examples:
[docs/examples.md](../../docs/examples.md).
