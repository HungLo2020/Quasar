# quasar-particles

Smoke, sparks, rain and magic: what particles look like and how they move. It
draws nothing and knows no entities.

* `ParticleEffect` says what an effect does: how many particles appear, how they
  fly, how large they are and which colors they go through. It is what a
  `.particles.json` file has (`read_effects`).
* `Clouds` runs one or more effects at a place that may move: `play`, then
  `advance` each frame, and draw what is in `clouds()`.
* `Particle::new` makes one particle for a game that lets them out itself, and
  `Particle::step` moves one.
* An effect with `many` is for tens of thousands and more. `Clouds` then only
  hands out the new particles, and `ParticleSystem` of `quasar-render-3d` moves
  and draws them on the graphics card, by the same rules.

The `Particles` component uses this crate, and the standard renderer draws it
either way.

## Using it

```toml
[dependencies]
quasar-particles = { git = "https://github.com/HungLo2020/Quasar" }
```

Add `tag = "vX.Y.Z"` to pin a release. Through the `quasar` umbrella crate it is
`quasar::particles`, with the feature `particles` or `render-3d`.

Guides: [Particles](../../docs/components.md#particles),
[Particles on the graphics card](../../docs/effects-3d.md#particles).
All crates: [docs/crates.md](../../docs/crates.md).
