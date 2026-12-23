# quasar-physics

2D and 3D physics for [Quasar](../../README.md), built on
[Rapier](https://rapier.rs). It adds fixed stepping, raycasts, walking
characters, vehicles and voxel colliders. Rapier's own API stays fully
accessible.

```rust
use quasar_physics::dim3::PhysicsWorld;
use quasar_physics::rapier3d::prelude::*;

let mut world = PhysicsWorld::default();
world.insert_collider(ColliderBuilder::cuboid(10.0, 0.5, 10.0), None);
let ball = world.insert_body(RigidBodyBuilder::dynamic().translation(Vector::new(0.0, 5.0, 0.0)));
world.insert_collider(ColliderBuilder::ball(0.5), Some(ball));
world.step_fixed();
```

```toml
quasar-physics = { git = "https://github.com/HungLo2020/Quasar", default-features = false, features = ["dim3", "dynamics", "events"] }
```

The default features are 2D only (`dim2`, `dynamics`, `events`). In the
`quasar` crate, use `physics-2d` or `physics-3d`, which also add the `Body`,
`Collider` and `Character` components.

Guide: [Physics](../../docs/physics.md)
