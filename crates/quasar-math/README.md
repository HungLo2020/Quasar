# quasar-math

Shared math types for Quasar crates and games.

`quasar-math` re-exports `glam` so every crate and game uses the same
`Vec2`/`Vec3`/`Vec4`/`Quat`/`Mat4` types and interoperates with the wider
Rust ecosystem (Rapier/parry use the same glam release). It adds only what
glam leaves to the caller: one documented set of conventions and checked
helpers that follow them.

## Conventions

* **Right-handed, Y up.** +X is right, +Y is up, and the camera looks down
  **−Z**. A yaw of 0 faces −Z; positive yaw turns left (counter-clockwise
  seen from above), so `forward_from_yaw(FRAC_PI_2)` is −X.
* **Column-major, column vectors.** `Mat4 * Vec4` transforms a point;
  `a * b` applies `b` first. Arrays from `Mat4::to_cols_array_2d` are the
  layout WGSL `mat4x4<f32>` uniforms expect.
* **Clip depth `[0, 1]`, NDC +Y up** — wgpu's convention, which glam
  calls `camera::rh::proj::directx`: the near plane maps to 0 and the far
  plane to 1.
* **Screen space** is in physical pixels with the origin at the top-left
  and +Y down, matching windows and `quasar-render-2d`.
* Angles are radians.

`Frustum` tells whether a box or a ball can be seen through a camera.

```rust
use quasar_math::{Vec3, look_at, perspective, project, Viewport};

let view = look_at(Vec3::new(0.0, 2.0, 5.0), Vec3::ZERO, Vec3::Y).unwrap();
let projection = perspective(60f32.to_radians(), 16.0 / 9.0, 0.1, 100.0).unwrap();
let viewport = Viewport::new(1280.0, 720.0);
let screen = project(projection * view, Vec3::ZERO, viewport).unwrap();
assert!((screen.x - 640.0).abs() < 1e-3 && (screen.y - 360.0).abs() < 1e-3);
```

## Using it

```toml
[dependencies]
quasar-math = { git = "https://github.com/HungLo2020/Quasar" }
```

Add `tag = "vX.Y.Z"` to pin a release. Through the `quasar` umbrella crate it is the `math` feature (`quasar::math`).

All crates: [docs/crates.md](../../docs/crates.md).
