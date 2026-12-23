# quasar-audio

Audio for [Quasar](../../README.md): decoding, mixing, positional sound and
output to a device or a file. It works without the rest of the engine.

```rust
use quasar_audio::{AudioEngine, Clip, EngineConfig, LoopMode, PlaybackConfig};

let engine = AudioEngine::open(None, EngineConfig::default())?;
let music = engine.create_bus("music", 0.7, 0)?;
let theme = Clip::load("theme.ogg")?;
let voice = engine.play(
    theme,
    PlaybackConfig { bus: music, looping: LoopMode::Whole, ..Default::default() },
)?;
engine.set_voice_volume(&voice, 0.5)?;
```

```toml
quasar-audio = { git = "https://github.com/HungLo2020/Quasar" }
```

`Mixer` renders the same sounds to memory or a WAV file without a device.

| Feature | Default | |
|---|---|---|
| `native` | yes | Device output through PulseAudio/PipeWire, ALSA, WASAPI or Core Audio |
| `mp3`, `flac`, `aac` | no | Decoders besides WAV and Ogg Vorbis |
| `settings` | no | Save volumes and the chosen device as JSON |
| `diagnostics` | no | Report failures to `quasar-diagnostics` |

In the `quasar` crate, `audio` is this library and `sound` adds the `Sound`
component.

Guide: [Audio](../../docs/audio.md)
