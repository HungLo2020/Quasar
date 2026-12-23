# quasar-particles

Particle effects for [Quasar](../../README.md): smoke, sparks, rain and magic.
An effect is plain data that you write in code or load from JSON. This crate
moves the particles, and you draw them with any renderer.

```rust
use quasar_math::{Affine3A, Vec3};
use quasar_particles::{Clouds, ParticleEffect};
use std::sync::Arc;

let sparks = ParticleEffect { rate: 100.0, pull: [0.0, -9.0, 0.0], ..Default::default() };
let mut clouds = Clouds::default();
clouds.play([Arc::new(sparks)], true, || 7);

// Every frame, with the time passed and the emitter's place.
clouds.advance(0.25, &Affine3A::from_translation(Vec3::Y));
assert_eq!(clouds.clouds()[0].live.len(), 25);
```

```toml
quasar-particles = { git = "https://github.com/HungLo2020/Quasar" }
```

In the `quasar` crate, use the `particles` feature, which adds the `Particles`
component. `ParticleSystem` in
[`quasar-render-3d`](../quasar-render-3d/README.md) runs the same effects on the
GPU, with up to a million particles.

Guide: [Particles](../../docs/particles.md)
