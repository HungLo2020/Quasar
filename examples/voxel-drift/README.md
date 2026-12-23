# Voxel Drift

Fly around an asteroid that you can drill into, and build on a ship or cut it in
two. There is also a small planet in the shape of a cube, with ground on every
side.

```sh
cargo run --release -p voxel-drift
cargo run --release -p voxel-drift -- --walk          # start on the planet
```

| Input | Action |
|---|---|
| `W/A/S/D`, mouse | Fly, look |
| `Space`, `Left Ctrl` | Up, down |
| `Left Shift` | Boost |
| Left mouse | Drill or fill the asteroid, or place a block on a ship |
| Right mouse | Remove the outlined block |
| `R` | Turn the next block |
| `G` | Land on the planet, take off again |
| `W/A/S/D`, mouse, `Space` on the planet | Walk, look, jump |
| `1`-`8`, wheel | Drill, filler, armor, dark armor, slope, window, thruster, light |
| `F11`, `Escape` | Fullscreen, quit |

Nothing is saved.

## How it is made

It uses the voxel crates directly, without the ECS.

- **Asteroid** ([src/asteroid.rs](src/asteroid.rs)). A smooth surface made from
  densities with Surface Nets, at three levels of detail. Digging makes only the
  touched pieces again. What you fly into is the same surface.
- **Ships** ([src/ship.rs](src/ship.rs)). Each is a grid of blocks on a body of
  its own, which weighs what its blocks weigh. Blocks can be turned 24 ways and
  take more than one cell. When a cut leaves two halves, the smaller one gets its
  own grid and body and drifts off.
- **Planet** ([src/planet.rs](src/planet.rs)). Up is away from the middle
  (`Up::Radial`), so the sky lights every side, and tunnels are dark but for
  their crystals. The walker's up follows a rounded cube, which turns it over
  smoothly at an edge. A lander hovers over the ground; its lamp lights the
  ground, and its shadow moves along, without new geometry.
- **Drawing** ([src/render.rs](src/render.rs)). Voxels and ordinary meshes share
  one HDR picture through `HybridFrame`: marks on dug rock, dust and sparks, and
  a drone whose outline shows through the asteroid. Places are `f64` and moved to
  the camera each frame, so things far away don't shake.

## Without a window

```sh
cargo run --release -p voxel-drift -- --headless --autoplay --ticks 600 --screenshot /tmp/drift.png
cargo run --release -p voxel-drift -- --headless --walk --autoplay --ticks 600 --screenshot /tmp/planet.png
```

The first drills, builds and cuts the ship in two; the second walks over an edge
of the planet and digs a hole. Both print a hash that is the same with any number
of threads.

Guide: [Voxels](../../docs/voxel.md). All examples: [docs/examples.md](../../docs/examples.md).
