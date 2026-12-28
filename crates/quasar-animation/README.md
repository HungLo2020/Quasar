# quasar-animation

Keyframe animation for [Quasar](../../README.md): clips of named properties,
playback with events, blending, layered state machines, skeleton poses and
inverse kinematics. It works without the rest of the engine and draws nothing itself.

```rust
use quasar_animation::{Clip, Interpolation, Keyframe, LoopMode, Player, Track, Value};
use std::sync::Arc;

let clip = Arc::new(Clip::new(
    "pulse",
    1.0,
    vec![Track::new("scale", Interpolation::Linear, vec![
        Keyframe::new(0.0, Value::Float(1.0)),
        Keyframe::new(1.0, Value::Float(2.0)),
    ])?],
    vec![],
)?);
let mut player = Player::new(clip, LoopMode::Loop);
player.advance(0.25)?;
assert_eq!(player.sample().f32("scale"), Some(1.25));
```

```toml
quasar-animation = { git = "https://github.com/HungLo2020/Quasar" }
```

| Feature | Default | |
|---|---|---|
| `model` | no | Clips and skeletons from glTF models |
| `sprite` | no | Convert to a `quasar-render-2d` sprite animation |
| `serde` | no | Save and load clips and transitions |
| `math` | no | Pose bones from code, inverse kinematics, root motion, and conversions to `quasar-math` types |

Run `cargo run -p quasar-animation --example skeletal_blend` for a blended
skeleton. In the `quasar` crate, `animation` is this library. The `Animation` and
`Animator` components come with `render` or `sprites`.

Guide: [Animation](../../docs/animation.md)
