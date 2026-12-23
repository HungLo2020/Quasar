# quasar-audio

Independent Quasar audio: WAV/Ogg decoding, deterministic mixing, buses and
voice groups, voice limits, scheduled playback, spatialization, procedural
sources, HRTF, surround output, streaming Ogg, offline PCM/WAV rendering, and
real-time output through a device (PulseAudio/PipeWire on Linux, CPAL
everywhere) or to nobody.

The crate depends only on `crossbeam-channel`, `hound`, `lewton`, and optionally
`cpal` and, on Linux and FreeBSD, `libloading` (and `serde`/`quasar-storage` for the `settings` adapter). It has no
dependency on VulkanicGAL, the renderers, `quasar-window`, Qt/KDE, an ECS, a
scene graph or a Quasar application loop.

```toml
[dependencies]
quasar-audio = { path = "../Quasar/crates/quasar-audio" }

# Headless/offline only:
# quasar-audio = { path = "../Quasar/crates/quasar-audio", default-features = false }

# More formats:
# quasar-audio = { path = "../Quasar/crates/quasar-audio", features = ["mp3", "flac", "aac"] }

# Optional schema-versioned settings file:
# quasar-audio = { path = "...", features = ["settings"] }
```

`native` is on by default and adds CPAL and the PulseAudio backend. Offline rendering and the
[silent output](#without-a-device) work with `default-features = false`. The `settings` feature is independent of `native`.
A game on the engine layer adds `Sound` components to its entities instead
([guide](../../docs/components.md#sound)).

## Quick start

```rust
use quasar_audio::{Clip, LoopMode, Mixer, MixerConfig, PlaybackConfig};

let clip = Clip::load("music.ogg")?;
let mut mixer = Mixer::new(MixerConfig::default())?;
let music = mixer.create_bus("music", 0.7, 4)?;
let handle = mixer.play(
    clip,
    PlaybackConfig {
        bus: music,
        looping: LoopMode::Whole,
        ..Default::default()
    },
)?;
let pcm = mixer.render(48_000)?; // interleaved f32, one second
assert!(handle.is_active());
# Ok::<(), Box<dyn std::error::Error>>(())
```

For a device:

```rust
use quasar_audio::{AudioEngine, EngineConfig, PlaybackConfig};

let engine = AudioEngine::open(None, EngineConfig::default())?;
let sfx = engine.create_bus("sfx", 0.8, 32)?;
let handle = engine.play(clip, PlaybackConfig { bus: sfx, ..Default::default() })?;
// engine.stop(&handle)?;
// engine.set_voice_paused(&handle, true)?;
```

### Without a device

`AudioEngine::open` returns an error when no device opens. For tests, build
machines and headless tools there is the silent output, the same engine with
nobody listening:

```rust
let engine = AudioEngine::silent(EngineConfig::default())?; // or `backend: AudioBackend::Silent`
```

It mixes at the pace of a device and drops the samples: voices end when they
would have, streams are read at real speed and `play_at` counts frames as usual.
It is 48 kHz stereo in blocks of 10 ms unless the configuration says otherwise,
and `is_silent()` tells it apart. It opens no sound library. Linux builds with
`native` still need ALSA's library to start; without that feature `AudioEngine`
has only this output and needs none.

A game that should also run without sound sets `silent_fallback: true`.
`open_or_default` and `reopen` then end up silent when no device opens, and
`reopen` looks for a device again each time.

To render faster than real time, use `Mixer` alone: `render` and `render_wav`.

## Devices

`AudioEngine::devices()` lists outputs as `DeviceInfo { name, id, is_default }`:
the name the player knows from the desktop's sound settings, and the system's
own id. `AudioEngine::open(Some(name), ...)` takes either; save the id.

`EngineConfig::backend` picks the system to play through:

| `AudioBackend` | Plays through |
|---|---|
| `Auto` (default) | On Linux and FreeBSD, the sound server if one runs, else ALSA. Elsewhere CPAL. |
| `Pulse` | PulseAudio, or PipeWire through its PulseAudio service. `libpulse.so.0` is opened at run time: nothing to link, and a machine without it still starts the game. |
| `Cpal` | WASAPI, Core Audio or ALSA. |
| `Silent` | Nothing: see [without a device](#without-a-device). |

`AudioBackend::devices` and `default_device` ask one system. `EngineConfig::channels`
is `None` for the device's own layout, so a 5.1 or 7.1 device gets 5.1 or 7.1
(see [surround](#surround)).

To follow the default device and survive an unplugged one, a game checks once a
second:

```rust
if engine.device_lost() || AudioEngine::default_device() != last_default {
    engine = engine.reopen()?; // then create buses and restart music
}
```

- `default_device()` and `default_device_name()` are cheap to poll (`devices()`
  is not: ALSA opens every device to name it).
- `reopen` opens the device the game first asked for, or the default if that one
  has gone or none was asked for. `open_or_default` does the same at the start.
  `device()` is what was opened and `requested_device()` what was asked for.
- A sound server can move the sound by itself, when a device is unplugged, the
  default changes or the player picks another output for the game. The sound goes
  on, `device_lost` stays false, and `current_device()` tells where it plays.

## Sources

- `Clip::load` / `Clip::from_bytes` decode WAV (PCM 8/16/24/32 and IEEE float
  32) and Ogg Vorbis. The features `mp3`, `flac` and `aac` (also `.m4a`) add
  those formats, with the pure Rust decoders of Symphonia (MPL 2.0); without
  them, none of that is compiled. MP3 and FLAC keep their exact length. AAC
  keeps the silence its encoder adds at both ends. Opus is not supported yet.
  Decoded assets are immutable `Arc` buffers shared by
  voices; a voice start does not copy PCM.
- `StreamSource` decodes any of the compressed formats on a bounded background thread. Container
  detection uses bytes, not the filename extension. Streaming WAV is explicitly
  unsupported; load WAV as a `Clip` because it is uncompressed. A stream does
  not expose a total frame count without decoding; use a `Clip` when the game
  needs the duration before playback.
- `ProceduralSource` generates one frame at a time on the mixing thread. It must
  be real-time safe and must generate at the mixer's sample rate; use a `Clip`
  for pitch, speed or looping.
- `SoundSource` is `Clip`, `Stream`, or `Procedural`; game code never names a
  Rodio/CPAL type.

## Buses, groups and voice admission

A `Mixer` always has bus 0 (`BusId::MASTER`). `create_bus` adds named
categories such as music, effects, UI, ambient or voice. Each bus has volume,
mute and an optional voice limit.

`PlaybackConfig` carries a bus, gain, pitch, speed, pan, loop mode, priority,
admission policy, optional spatial config and an optional `VoiceGroup`.
Groups provide per-entity or per-subsystem limits that are independent of
mixing buses, so a game does not need to create a bus for every entity.
`Mixer::set_group_limit` tracks at most `MAX_VOICE_GROUPS` groups and returns an
error rather than growing without bound.

`VoicePolicy::Reject`, `StealOldest` and `StealLowestPriority` are applied to
the global, bus and group limits in that order. A new request is rejected if its
priority is not higher than the chosen victim under `StealLowestPriority`.

`VoiceHandle` is a stable identity, not a slot. It remains queryable after the
voice finishes or is stopped and never aliases a later voice. It exposes status,
source position, active/terminal state, stop, pause/resume, gain, pitch, speed,
pan, spatial updates, seek and restart.

## Scheduling and clocks

Four clocks are intentionally distinct:

1. **Simulation time** — owned by the game; fixed-step ticks, pauses and replays
   follow the game's rules.
2. **Mixer frame time** — an exact 64-bit sample-frame count. It advances only
   while the mixer is not globally paused.
3. **Requested playback time** — the absolute mixer frame passed to `play_at`.
   A past frame starts on the next rendered frame and increments
   `MixerDiagnostics::late_starts`; it is never silently backdated.
4. **Device presentation time** — later than mixer time by the device buffer,
   driver and OS. `EngineDiagnostics` reports the negotiated format, requested
   buffer frames, queue occupancy and counters, but does not claim
   input-to-photon accuracy.

Offline rendering of decoded clips and procedural sources is sample-frame exact.
Streamed decode is asynchronous, so streamed offline output is useful for smoke
and latency tests but is not a golden-hash source. Native presentation is not
sample-accurate at the speaker. A fixed-step game can convert its own clock to
mixer frames (`tick * mixer_rate / tick_rate`) and call `play_at`; audio never
requires an ECS, window, renderer or application loop.

`LoopMode::Region { start, end }` is end-exclusive and sample-frame exact for
clips at unity rate: the intro plays once, then the region repeats until stop.
When pitch/speed or rate conversion makes the read position fractional,
interpolation can blend an output frame across the seam. For streams, the
decoder restarts and discards to the region start; this is bounded and explicit,
but not a gapless seek implementation, with the same one-frame seam caveat.

## Spatial audio

Set a `Listener` position/forward/up and a `SpatialConfig` per voice. Built-in
`None`, `Linear`, `Inverse` (default) and `Exponential` models produce gain and
pan. `SpatialModelKind::Custom` accepts a `SpatialModel` implementation for a
game's exact attenuation/positioning rules. Custom models run on the audio
thread and must not block, allocate or perform I/O; non-finite results are
rejected to zero rather than poisoning the mix. The mixer asks a model once per
voice and block (up to `MIX_BLOCK_FRAMES`, 1024 frames), not once per frame.

### HRTF

`Hrtf` places sounds around a listener with headphones. The game supplies the
measurements; the engine finds and blends the directions around a sound, delays each
ear, cross-fades when a sound or the listener moves, and lets the tail of a
sound ring out.

```rust
let set = HrtfSet::from_rings(48_000, &rings)?; // Vec<Vec<HrtfResponse>>, from the game's data
let hrtf: Arc<dyn SpatialModel> =
    Arc::new(Hrtf::new(&set, mixer.sample_rate(), distance_model)?);
// per voice: SpatialModelKind::Custom(hrtf.clone())
```

An `HrtfResponse` is a direction (azimuth clockwise from the front, elevation),
an impulse response per ear and the delay before each. Most measured sets are
rings: one elevation each, with evenly spaced azimuths. `HrtfSet::from_rings`
blends such a set along elevation and azimuth, as OpenAL Soft does, and its cost
does not grow with the number of directions. `HrtfSet::new` takes directions in
any layout, blends the nearest four and searches the whole set each time the
direction changes. `Hrtf::new` resamples the
set to the mixer's rate. One `Arc` serves every voice, and switching HRTF on or
off is a `set_voice_spatial`. A stereo source plays as two sounds 30 degrees to
either side of its direction. Put the emitter at the listener, with
`MultichannelMode::Spatialize`, for music that stays in front of the head.
HRTF is for stereo output; on surround it plays on the front pair.

A game with its own filter implements `SpatialModel::render_block` instead
(`renders_blocks` returns true). It gets both source channels with as much
history as `history()` asks for (up to `MAX_RENDER_HISTORY`), and the state that
`voice_state()` made for the voice, and fills a left and a right block.

### Surround

`MixerConfig::channels` can be 1, 2, 4 (quad), 6 (5.1) or 8 (7.1).
`ChannelLayout` names them and documents the order of the channels in a frame;
the native backends reorder for the device. On surround output:

- Voices with a built-in distance model come from the speakers around their
  direction, at constant power. Sounds above, below or at the listener spread
  over all speakers, as does a lower `pan_strength`. The LFE stays silent.
- Voices without a position, `MultichannelMode::Direct` and `Attenuate` play on
  the front pair, as in stereo.
- A custom model gives a gain per speaker from `SpatialModel::speaker_gains`;
  `ChannelLayout::pan` offers the built-in directions to combine with the game's
  own distance rule. A model with only `channel_gains` or `evaluate` knows two
  speakers and plays on the front pair.

### Matching another audio API

For a game that must sound like another audio API:

- `MixerConfig::pan_law` (and `EngineConfig::pan_law`) picks how pan
  becomes left and right gains: `PanLaw::Balance` (default: the far side
  fades, the near side stays at 1), `EqualPower` (cos/sin, centre 0.707) or
  `Linear` (constant sum). A custom model can return its own left and right
  gains, distance included, from `SpatialModel::channel_gains`. They may be
  slightly negative, as ambisonic panners need (limits `-4..=4`).
- `SpatialConfig::multichannel` decides what a two-channel source does with
  its position: `Spatialize` (default: gain and pan), `Attenuate` (distance
  gain only, the stereo image stays) or `Direct` (position ignored, as
  OpenAL plays multi-channel buffers, so music and UI stay stereo).
- Frame hook: a model whose `renders()` is true renders each output frame
  itself from the voice's last `RENDER_HISTORY` (64) mono input samples,
  newest first (`SpatialModel::render`). It is simple but slow; `render_block`
  (above) is the one for real filters. Voice, bus and master volume still
  apply to both.
- `MixerConfig::resampler` picks how clips and streams are interpolated for
  pitch, speed and rate changes: `Resampler::Point`, `Linear` (default),
  `Cubic` (Catmull-Rom) or `Lagrange` (the 4-point polynomial, OpenAL Soft's
  default).
- `MixerConfig::gain_ramp_frames` moves every gain to its new value over that
  many frames (default 0: at once), also to silence on stop and pause and back
  on resume. 64 hides the clicks and the zipper noise of positions updated once
  a tick. A voice starts at its gain. A stopped voice reports `Stopped` and
  frees its slot at once while its last frames fade.
- `MixerConfig::limiter` turns loud passages down instead of cutting samples
  off at 1 (`LimiterConfig`: ceiling, look-ahead of 1 ms, release). It delays
  the output by the look-ahead, `Mixer::latency_frames`.
- Separate pools with their own caps that refuse instead of stealing: give
  each pool a `VoiceGroup`, `Mixer::set_group_limit(group, n)`, and play
  with `VoicePolicy::Reject`; a full pool returns `AudioError::VoiceLimit`
  and the game drops or stops voices by its own rule.

## Real-time behavior and limits

The mixer works voice by voice through blocks of up to `MIX_BLOCK_FRAMES`, so
settings changed between two `render` calls (or device callbacks) apply from the
next block, and one long `render_interleaved` costs far less than many
`next_frame` calls. `mix_benchmark` prints the cost of 28 voices; on a shared
4-core cloud machine a second of sound takes 1.2 ms with a custom pan law, 7 ms
resampled from 44.1 kHz with `Cubic`, and 20 ms with a moving 64-tap HRTF.

Native CPAL streams are created, played and destroyed on one dedicated device
thread because some backends mark them `!Send`. `AudioEngine` itself is
`Send + Sync`; dropping it signals and joins the device thread after the stream
has stopped.

The audio callback owns the mixer and drains a bounded `crossbeam-channel`
command queue with `try_recv`. Ordinary control calls use `try_send` and return
`AudioError::QueueFull` instead of blocking the game thread. Validation that
needs mixer state (bus existence, loop bounds, source limits and numeric
configuration) happens before queueing where possible; live updates and
metadata commands are revalidated by the callback, and failures appear in
`EngineDiagnostics::command_errors` and the affected handle's status. Streaming
`StreamSource` decoders are started on the caller thread and send decoded chunks
through a bounded queue; the callback does not open files, decode, spawn
threads, or grow ordinary voice/stream buffers. Decoded assets are capped at
256 MiB each, voice counts and group tables are bounded, and commands that would
exceed a table return an explicit error.

Native device loss is reported through `EngineDiagnostics::device_lost` and
`error`; the callback emits silence after a backend failure. `reopen` rebuilds
the engine and device ([devices](#devices)). Active voices are not restored: the
game must replay from its authoritative simulation state. A voice that is moved
to another rendering model while it plays gets that model's state on the audio
thread; one that starts with it gets the state on the caller's.

## Diagnostics

The optional `diagnostics` feature adds an explicit `quasar-diagnostics` handle
for startup, command/queue and device failure records (`open_with_diagnostics`);
it is not enabled by default. The existing counter snapshots below remain
independent of that hook.

`MixerDiagnostics` reports active/scheduled voices, starts, finishes, explicit
stops, steals, late starts, streaming underruns, decode errors, clipped frames,
the current mixer frame and peak. `EngineDiagnostics` adds queue occupancy and
capacity, command errors, device-loss state, the last backend error, negotiated
rate/channels and configured buffer frames (`buffered_frames`,
`buffered_seconds`).

## Settings adapter

With `features = ["settings"]`, `AudioSettings` persists schema-versioned JSON
for master volume, mute, preferred device name and named bus settings. The
caller supplies the path (typically from `quasar-storage::GamePaths`), so no game
directory is hardcoded. Missing files return `None`; corrupt, unsupported or
out-of-range files are errors and are not overwritten.

```rust
let settings = AudioSettings::load(&path)?.unwrap_or_default();
let engine = settings.open(EngineConfig::default())?; // the saved device, or the default
let music = engine.bus_id("music");
// After the player changed something, and after `reopen`:
settings.apply(&engine)?;
```

`apply` changes a running engine and creates missing named buses. A game with a
`Mixer` of its own uses `apply_mixer` and `from_mixer`, which reads the settings
back.

## Platform support and verified scope

- The PulseAudio backend is tested against a real PulseAudio server with virtual
  devices (`tests/pulse.rs`): names, default changes, 5.1 output, an unplugged
  device and a server that goes away. PipeWire's PulseAudio service speaks the
  same protocol but is not part of the test.
- Surround output through CPAL (WASAPI, Core Audio, ALSA) has not been heard on
  real speakers.
- Linux ALSA through CPAL was exercised on the development host, including
  device enumeration, clip playback, streaming playback and a device-missing
  error path.
- CI is configured to compile-check Windows and macOS native builds; neither was
  hardware-validated in this change. arm64 and riscv64 remain unverified.
  Offline rendering is platform-independent.
- HRTF response sets (none are bundled), OpenAL EFX, WMA/XMA/Wwise, automatic device-loss recovery, band-limited
  resampling and independent pitch-preserving time-stretch are not implemented.
  `pitch` and `speed` both change the resampling step; there is no separate
  time-stretch algorithm. Procedural sources run only at the mixer rate.

## Verification

```sh
cargo test -p quasar-audio --all-features
cargo test -p quasar-audio --no-default-features
cargo test -p quasar-audio --no-default-features --features settings
cargo clippy -p quasar-audio --all-targets --all-features -- -D warnings
cargo run --release -p quasar-audio --example mix_benchmark -- --check
cargo test -p quasar-audio --test pulse -- --ignored  # needs pulseaudio, pactl, parec
```

`tests/offline.rs` covers decode, mixing, resampling, buses, groups, mute,
pause, exact loop regions, scheduling, pitch/speed, pan/spatial/custom models,
procedural audio, limits, streaming, invalid inputs, reference timing and golden
mix hashes. `tests/mixing.rs` covers block sizes, ramps, resamplers, the limiter
and surround; `tests/hrtf.rs` the block hook and `Hrtf`. `tests/native.rs` contains opt-in device tests and a compile-time
`AudioEngine: Send + Sync` assertion. `tests/settings.rs` covers settings
round-trips and corrupt-file rejection.

See [the audit and feature matrix](../../docs/history/audio-audit.md) and
[the implementation report](../../docs/history/audio-implementation-report.md).
