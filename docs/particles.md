# Particles

Particles draw smoke, fire, sparks, rain and magic as many small moving images.
The `Particles` component plays an effect at an entity, in 2D and 3D scenes.
Effects are JSON files that you write by hand or in the editor's **Particles**
panel, and the running game reloads them when they change.

Turn on the `particles` feature of `quasar`. `StandardRenderPlugin` then draws
them.

## A first effect

Save this as `assets/campfire.particles.json`. It has two parts, and each part
is drawn over the one before it:

```json
[
  {
    "rate": 12, "life": [2, 3], "spread": 10, "speed": [0.6, 1],
    "size": [0.3, 1.2],
    "colors": [[0.3, 0.3, 0.3, 0], [0.3, 0.3, 0.3, 0.4], [0.3, 0.3, 0.3, 0]]
  },
  {
    "rate": 40, "life": [0.4, 0.8], "area": [0.4, 0, 0.4], "size": [0.4, 0.05],
    "colors": [[1, 0.8, 0.3, 1], [1, 0.2, 0, 0]], "glow": true
  }
]
```

Play it in a scene file:

```json
{
  "id": "fire",
  "components": {
    "Transform": { "translation": [2, 0, 0] },
    "Particles": { "file": "campfire.particles.json" }
  }
}
```

or from code:

```rust
commands.spawn((Particles::new("campfire.particles.json"), Transform::from_xyz(2.0, 0.0, 0.0)));
```

## One-shot effects

For an explosion or a puff of dust, use `Particles::once`. It removes the
entity when the last particle is gone:

```rust
commands.spawn((Particles::once("explosion.particles.json"), Transform::from_xyz(0.0, 1.0, 0.0)));
```

The effect has to end by itself. Give it a `burst` and set `rate` to 0, or give
it a `duration`:

```json
{ "rate": 0, "burst": 60, "life": [0.3, 0.7], "spread": 180, "speed": [2, 6], "drag": 2, "glow": true }
```

With the default `rate` of 20 and no `duration`, an effect plays forever and
the entity stays.

## Starting and stopping

Set `playing` to `false` to stop new particles from appearing. Those in the
air finish their lives. Setting it back to `true` starts the effect from the
beginning.

```rust
fn exhaust(input: Res<Input>, mut engines: Query<&mut Particles>) {
    for mut engine in &mut engines {
        let throttle = input.0.held(Key::KeyW);
        if engine.playing != throttle {
            engine.playing = throttle;
        }
    }
}
```

| Field | Default | Meaning |
|---|---|---|
| `file` | none | A `.particles.json` file under the asset folder |
| `effect` | default effect | The effect itself, used when there is no `file` |
| `playing` | `true` | Whether new particles appear |
| `despawn` | `false` | Remove the entity when the effect is over |

## Effect fields

Every field is optional. Where a field takes two numbers for a range, each
particle gets a random value between them.

When and how many:

| Field | Default | Meaning |
|---|---|---|
| `rate` | `20` | Particles per second |
| `burst` | `0` | Particles released at once at the start |
| `duration` | `0` | Seconds the effect runs; 0 is forever |
| `repeat` | `false` | Start again after `duration`, with another burst |
| `delay` | `0` | Seconds to wait before the start |
| `life` | `[0.8, 1.2]` | Range of seconds a particle lives |

Movement. `area` and `direction` turn with the entity, and `pull` follows the
world's axes:

| Field | Default | Meaning |
|---|---|---|
| `area` | `[0, 0, 0]` | Size of the box particles appear in |
| `direction` | `[0, 1, 0]` | Direction they start in |
| `spread` | `20` | Largest angle from `direction`, in degrees. 180 is every direction |
| `speed` | `[1, 1.5]` | Range of starting speeds |
| `pull` | `[0, 0, 0]` | Acceleration, such as `[0, -9.8, 0]` for gravity |
| `drag` | `0` | Slows particles down. At 1 they lose about 63% of their speed each second |
| `sway` | `0` | Sideways wavering, in units per second |
| `follow` | `false` | Particles keep moving with the entity after they appear |

Appearance:

| Field | Default | Meaning |
|---|---|---|
| `size` | `[0.2, 0]` | Size at the start and at the end of a particle's life |
| `size_varies` | `0` | Random size difference; 0.5 is up to half larger or smaller |
| `colors` | white to transparent | RGBA colors a particle passes through during its life |
| `image` | soft dot | An image under the asset folder |
| `spin` | `[0, 0]` | Range of rotation speeds, in degrees per second |
| `stretch` | `0` | Lengthens fast particles into streaks. The value is seconds of travel |
| `glow` | `false` | Add to the picture instead of covering it, for fire and magic |
| `flat` | `false` | Keep particles in the entity's XY plane, for 2D games |
| `layer` | `0` | Sprite layer to draw on |
| `many` | `false` | Simulate on the GPU |

## Large effects

Each part of an effect can have 20,000 particles at a time. With `many: true`
the GPU moves them and the limit is 1,048,576. GPU particles aren't sorted by
distance, so they look best small or with `glow`, and they don't light up a
[2D scene with lighting](tile-worlds.md).

Particles are only visual. They don't collide, and a headless server doesn't
simulate them, although `despawn` still works there. Don't let game rules
depend on them.

## Without components

The `quasar-particles` crate (`quasar::particles`) has the same effects without
the ECS or a renderer. `Clouds` runs one or more effects at a moving place:

```rust
use quasar::math::{Affine3A, Vec3};
use quasar::particles::{read_effects, Clouds};
use std::sync::Arc;

let json = r#"{ "rate": 100, "pull": [0, -9, 0], "glow": true }"#;
let effects = read_effects(json)?.into_iter().map(Arc::new);

let mut clouds = Clouds::default();
let seed = 7;
clouds.play(effects, true, || seed);

// Every frame, with the time passed and the emitter's place.
clouds.advance(1.0 / 60.0, &Affine3A::from_translation(Vec3::Y));
for cloud in clouds.clouds() {
    for particle in &cloud.live {
        // Draw a quad at `particle.at`.
        println!("{} at age {}", particle.at, particle.age);
    }
}
```

`over()` tells you when every particle is gone. For an effect with `follow`,
positions are relative to the emitter.

### On the GPU

`ParticleSystem` in `quasar-render-3d` simulates and draws one effect on the
GPU. You create the particles with `Particle::new` and hand them over:

```rust
use quasar::frame::Gpu;
use quasar::math::{look_at, perspective, Affine3A, Vec3};
use quasar::particles::{Particle, ParticleEffect};
use quasar::render_3d::{ParticleCamera, ParticleSystem, SceneTarget};
use std::sync::Arc;

let gpu = Gpu::headless()?;
let scene = SceneTarget::new(&gpu, 1280, 720)?;
let effect = Arc::new(ParticleEffect { glow: true, ..ParticleEffect::default() });
let mut system = ParticleSystem::new(&gpu, effect.clone(), 100_000)?;
let mut rng = quasar::core::Rng::seed_from_u64(7);

// Every frame:
let place = Affine3A::IDENTITY;
system.emit((0..500).map(|_| Particle::new(&effect, &place, &mut rng)));
let gravity = Vec3::new(0.0, -9.8, 0.0);
let simulate = system.simulate(&gpu, gravity, 1.0 / 60.0, 1)?;
let camera = ParticleCamera::from_view(
    look_at(Vec3::new(0.0, 2.0, 6.0), Vec3::ZERO, Vec3::Y).unwrap(),
    perspective(1.0, 16.0 / 9.0, 0.1, 500.0).unwrap(),
);
let draw = system.draw(&gpu, &scene.target(), camera, &place)?;
gpu.queue.submit(simulate.into_iter().chain(draw));
```

Draw particles after the solid objects. They are hidden behind what is already
in the depth buffer and don't write to it. When the system is full, new
particles replace the oldest. `set_sprite` sets an image, and
`set_soft_distance` fades particles near surfaces so they don't cut into them
with a hard edge.

[The 3D rendering library](render-3d-library.md) explains `Gpu`, `SceneTarget`
and how to draw the rest of the scene.
