# quasar-math

Vectors, matrices and camera math for [Quasar](../../README.md). It re-exports
[glam](https://docs.rs/glam) and adds functions that follow Quasar's coordinate
conventions.

```rust
use quasar_math::{look_at, perspective, project, Vec3, Viewport};

let view = look_at(Vec3::new(0.0, 2.0, 5.0), Vec3::ZERO, Vec3::Y).unwrap();
let projection = perspective(60f32.to_radians(), 16.0 / 9.0, 0.1, 100.0).unwrap();
let screen = project(projection * view, Vec3::ZERO, Viewport::new(1280.0, 720.0)).unwrap();
assert!((screen.x - 640.0).abs() < 1e-3 && (screen.y - 360.0).abs() < 1e-3);
```

```toml
quasar-math = { git = "https://github.com/HungLo2020/Quasar" }
```

The conventions, in every Quasar crate:

- Right-handed, with +X right and +Y up. Cameras look along -Z.
- Angles are in radians. A yaw of 0 faces -Z, and positive yaw turns left.
- Matrices are column-major: `a * b` applies `b` first.
- Clip depth goes from 0 (near) to 1 (far), as in wgpu.
- Screen positions are physical pixels from the top-left corner.

glTF models face +Z. `yaw_rotation_for(GLTF_FORWARD, yaw)` turns them to match.

There are also `orthographic`, `unproject` and `screen_ray` for picking,
`damp_factor` for smoothing that doesn't depend on the frame rate, and `Frustum`
for visibility tests. `AimMount` turns a turret or a searchlight with limited speed
and angles, and `lead` finds where to shoot to hit what moves: see
[Aiming](../../docs/aiming.md). The `serde` feature makes the types serializable.

In the `quasar` crate, use the `math` feature.
