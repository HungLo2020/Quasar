# Audio

Quasar plays sound effects, music and positional sound. In most games you
spawn a `Sound` component. The mixer behind it, with buses, scheduling and
offline rendering, is the `quasar-audio` crate, described in the
[second half](#without-components) of this page.

## Setup

Turn on the feature `sound` in `quasar` and add the plugin:

```rust
app.add_plugins((ComponentsPlugin, SoundPlugin));
```

Sound files live in the [asset folder](asset-management.md).

## Playing a sound

A `Sound` starts when its entity appears and stops when the entity is
despawned:

```rust
// An effect. The entity despawns when the sound ends.
commands.spawn(Sound::once("coin.wav"));
// Music. It loops.
commands.spawn(Sound::music("theme.ogg").with_volume(0.6));
```

Or in a scene file:

```json
{ "id": "music", "components": { "Sound": { "file": "theme.ogg", "looping": true, "group": "music" } } }
```

| Field | Default | |
|---|---|---|
| `file` | | The sound file |
| `volume` | 1 | 0 to 4 |
| `pitch` | 1 | Playback speed: 2 is twice as fast and an octave higher |
| `looping` | false | Start again at the end |
| `playing` | true | Set to false to pause |
| `reach` | 0 | Distance at which a positional sound becomes silent. 0 is not positional |
| `group` | | Volume group, see [volume settings](#volume-settings) |
| `while_paused` | false | Keep playing while the game is paused |
| `despawn` | false | Despawn the entity when the sound ends |

You can change the fields while the sound plays; a new `file`, `group` or
`looping` starts it again. `SoundState`, added automatically, has the current
`time` in seconds, whether the sound has `finished`, and `restart()`.

At most 64 sounds play at once. A new effect replaces the oldest effect and
never music or other looping sounds.

## Positional sound

Give the sound a `reach` and a `Transform`. It gets quieter with distance and
moves between the left and right speaker:

```rust
commands.spawn((Sound::once("explosion.wav").from_place(30.0), Transform::from_xyz(4.0, 0.0, -2.0)));
```

The listener is the active camera. To hear from somewhere else, such as the
player in a third-person game, put `SoundListener` on that entity. Under an
orthographic camera only the distance across the screen counts, so 2D games
don't need to care about Z.

## Volume settings

The `SoundSettings` resource holds what a settings menu changes: a master
`volume`, `muted`, and a volume for each `Sound::group`. `Sound::once` uses the
group `effects` and `Sound::music` uses `music`; use any other names you like.

```rust
fn quieter_music(mut settings: ResMut<SoundSettings>) {
    settings.groups.insert("music".into(), 0.3);
}
```

## File formats

WAV and Ogg Vorbis always work. The others are features of `quasar`, so a game
includes only the decoders it needs:

| Feature | Files |
|---|---|
| `mp3` | `.mp3` |
| `flac` | `.flac` |
| `aac` | `.aac` and `.m4a`. The encoder adds a short silence at both ends, so don't use it for loops |

Use WAV for short effects and Ogg for music. Compressed files over 256 KB are
decoded while they play instead of being loaded whole. These extra decoders come
from [Symphonia](https://github.com/pdeljanov/Symphonia), which is licensed under
the MPL 2.0. Opus is not supported.

## Tests and headless games

A game without a window mixes its sounds at the pace of game time but opens no
sound card, so `SoundState` works the same on a server or in a test.
`Sounds::take_peak` returns the loudest left and right sample since the last
call, which lets a test check that something was audible.

Files that can't be played are printed once and listed by `Sounds::problems`. If
the file of looping music turns out to be damaged while it plays, the music
waits until the file changes.
If the sound card is unplugged, the game switches to the default one.

## Without components

`quasar-audio` works without the ECS and without a window. `AudioEngine` plays
through a device; `Mixer` produces samples and leaves the output to you.

```rust
use quasar_audio::{AudioEngine, Clip, EngineConfig, LoopMode, PlaybackConfig, StreamSource};

let engine = AudioEngine::open_or_default(None, EngineConfig {
    silent_fallback: true, // run without sound if there is no device
    ..Default::default()
})?;

let music = engine.create_bus("music", 0.7, 0)?;
engine.play_stream(
    StreamSource::from_path("theme.ogg")?,
    PlaybackConfig { bus: music, looping: LoopMode::Whole, ..Default::default() },
)?;

let coin = Clip::load("coin.wav")?;
let voice = engine.play(coin.clone(), PlaybackConfig::default())?;
engine.set_voice_pitch(&voice, 1.2)?;
```

Sources:

- `Clip` is decoded into memory and cheap to clone. Decode it once and play it
  as often as you like.
- `StreamSource` decodes a compressed file on a background thread. WAV files
  can't be streamed, and a stream doesn't know its length. A file is
  opened again for each voice and each time it loops. If it was replaced by one
  with another sample rate or channel count, the voice ends and
  `VoiceHandle::error` says why: make a new source for the new file.
- `ProceduralSource` is a trait for sounds you generate. It is called on the
  audio thread, so it must not block or allocate, and it has to produce samples
  at the mixer's rate. Pitch and speed don't apply to it.

`play` returns a `VoiceHandle`, which tells you the status and position of that
voice and is what `stop`, `seek` and the `set_voice_*` functions take. The
engine's ordinary control calls queue commands without waiting for the audio
callback. They return `AudioError::QueueFull` when the queue is full, or
`AudioError::DeviceLost` when the callback has stopped. Some preparation, such
as creating a stream decoder, happens on the caller. Opening, reopening and
dropping an engine can wait for the device thread.

A successfully queued command is not confirmation that the mixer accepted it.
For example, an asynchronous voice admission failure stops the returned handle
and increments `EngineDiagnostics::command_errors`. A `Mixer` call, in contrast,
returns the result of admission directly. Monitor the handle and diagnostics
when it matters whether a sound actually started.

The audio thread applies waiting commands in order before it mixes its next
buffer. Its per-buffer work budget estimates cost from the command and number
of voices, targeting about a tenth of the buffer's time; it is not a measured
wall-clock deadline. Commands queued during processing wait for the next
buffer, and at least one waiting command is applied even if it exceeds the
budget. After a large burst the rest follows with the next buffers, so a
`play_at` among them can start late. `EngineDiagnostics::command_backlogs`
counts processing rounds that hit the budget with commands left waiting.
If it keeps growing, send fewer commands.

`pitch` and `speed` both change the playback rate. There is no time-stretching
that keeps the pitch. `PlaybackConfig::with_variation` applies a small random
pitch and volume change, so that repeated footsteps don't sound identical.

### Buses and voice limits

A bus has a volume, a mute switch and an optional voice limit. Every voice
plays on one; `BusId::MASTER` is the default. A `VoiceGroup` limits voices
without a bus, for example to four sounds per creature.

When a limit is reached, `PlaybackConfig::policy` decides: `Reject` refuses
admission with `AudioError::VoiceLimit`, `StealOldest` stops the oldest voice,
and `StealLowestPriority` (the default) stops the least important one if the new
sound's `priority` is higher. The engine handles this asynchronously as described
above.

The mixer's own limit, the bus's and the group's are checked together. A sound
that is refused stops no other, and one that is let in stops as few as
possible: if its bus and its group are both full, one sound that is in both
makes room for it. Lowering a limit stops nothing at once. The next sound under
it stops as many as it takes.

### Rendering without a device

`Mixer` has the same playback functions and renders on demand, faster than real
time. Use it for exporting audio, in tests, or to feed your own output:

```rust
use quasar_audio::{Clip, Mixer, MixerConfig, PlaybackConfig};

let mut mixer = Mixer::new(MixerConfig::default())?; // 48 kHz stereo
let beep: Vec<f32> = (0..24_000).map(|i| (i as f32 * 0.06).sin() * 0.3).collect();
let beep = Clip::from_samples(beep, 1, 48_000, "beep")?;
mixer.play(beep.clone(), PlaybackConfig::default())?;
mixer.play_at(beep, PlaybackConfig::default(), 48_000)?; // one second in
mixer.render_wav("beeps.wav", 96_000)?;
```

Clips and deterministic procedural sources can produce repeatable output with
the same mixer configuration and scheduling. Streams are decoded on another
thread, so their timing can vary.

`AudioEngine::silent` is an engine without a device that mixes in real time,
for tests of code that expects one.

### Timing

`play_at` starts a sound at an exact mixer frame. To schedule from a fixed-step
game, use `tick * sample_rate / tick_rate`. The mixer's clock stops while the
mixer is paused. A frame that has already passed starts immediately and counts
in `MixerDiagnostics::late_starts`. What you hear is later by the device's
buffer.

`LoopMode::Region` plays an intro once and then repeats a range of frames. It is
seamless for clips at their own rate; streams restart the decoder and can have
an audible seam.

### Positional sound and surround

Set the listener with `set_listener` and give a voice a `SpatialConfig` with a
position and a distance model: `None`, `Linear`, `Inverse` or `Exponential`.
`MultichannelMode` decides what happens to stereo files, which are treated like
mono ones by default. For your own rule, implement `SpatialModel`; it runs on
the audio thread, so it must not block or allocate.

The mixer outputs mono, stereo, quad, 5.1 or 7.1. By default an engine uses the
device's own layout. Positional sounds use all speakers, everything else plays
on the front pair.

`Hrtf` places sounds around a listener who wears headphones. Load a measured
data set (none is included), build an `HrtfSet` from it and use the `Hrtf` as a
custom model for each voice:

<!-- sample: let rings: Vec<Vec<quasar_audio::HrtfResponse>> = vec![]; let position = [0.0; 3]; -->
```rust
use quasar_audio::{Hrtf, HrtfSet, SpatialConfig, SpatialModelKind};
use std::sync::Arc;

let set = HrtfSet::from_rings(44_100, &rings)?; // Vec<Vec<HrtfResponse>>, one ring per elevation
let distance = SpatialModelKind::Inverse { min_distance: 1.0, max_distance: 64.0, rolloff: 1.0 };
let hrtf = Arc::new(Hrtf::new(&set, 48_000, distance)?);
let spatial = SpatialConfig { position, model: SpatialModelKind::Custom(hrtf), ..Default::default() };
```

`HrtfSet::new` takes measurements in any arrangement, but is slower than rings.

### Mixing options

`MixerConfig` and `EngineConfig` share these:

- `gain_ramp_frames` fades every volume change over that many frames. The
  default is 0. Set it to 64 if you hear clicks when sounds stop, pause or move.
- `limiter` turns loud passages down instead of clipping them, and delays the
  output by about 1 ms.
- `resampler` is `Point`, `Linear` (default), `Cubic` or `Lagrange`.
- `pan_law` is `Balance` (default), `EqualPower` or `Linear`.

### Devices

`AudioEngine::devices` lists the outputs with a `name` for a menu and an `id`
to save in your settings. `open` takes either and fails if the device is
missing; `open_or_default` falls back to the default device.

On Linux and FreeBSD the engine uses PulseAudio, or PipeWire through its
PulseAudio service, and ALSA if neither runs. Windows uses WASAPI and macOS uses
Core Audio. `EngineConfig::backend` overrides the choice.

To survive an unplugged device and follow the system's default, check about
once a second:

<!-- sample:
use quasar_audio::{AudioEngine, EngineConfig};
let mut engine = AudioEngine::open(None, EngineConfig::default())?;
let mut last_default = AudioEngine::default_device(); -->
```rust
let current_default = AudioEngine::default_device();
if engine.device_lost() || current_default != last_default {
    engine = engine.reopen()?;
    last_default = current_default;
    // Create your buses and group limits again, and restart the sounds.
}
```

`reopen` consumes the old engine even if opening a new device fails. It tries
the original named device if one was requested, falling back to the default;
if none was requested, it follows the default. Active handles are not carried
across. For recovery after an error, keep the selected configuration and play
state outside the engine and retry opening on a later check. Device queries can
be slow on ALSA, so don't call them every frame.

### Saved settings

`AudioSettings` (feature `settings`) keeps the volumes, the buses and the chosen device in a
JSON file:

<!-- sample: skip, needs the settings feature -->
```rust
let settings = AudioSettings::load(&path)?.unwrap_or_default();
let engine = settings.open(EngineConfig::default())?; // the saved device, or the default
let music = engine.bus_id("music");
// After the player changed something, and after `reopen`:
settings.apply(&engine)?;
```

### Features

| Feature | Default | |
|---|---|---|
| `native` | yes | Output to a device. Without it, `AudioEngine` is always silent |
| `mp3`, `flac`, `aac` | no | [File formats](#file-formats) |
| `settings` | no | [Saved settings](#saved-settings) |
| `diagnostics` | no | Reports failures to a [`Diagnostics`](diagnostics.md) handle |
