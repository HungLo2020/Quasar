//! Real-time output: through the system's sound server or CPAL (feature
//! `native`), or silent.
//!
//! The audio callback owns the mixer, drains a bounded lock-free command queue,
//! renders exact frames and updates atomics for the control thread. It never
//! opens files, decodes, allocates command storage or waits on a mutex.

#[cfg(feature = "native")]
mod cpal;
#[cfg(all(feature = "native", any(target_os = "linux", target_os = "freebsd")))]
mod pulse;
mod silent;

use crate::error::{AudioError, AudioResult};
use crate::mixer::{
    BusConfig, BusId, Frame, Mixer, MixerConfig, MixerDiagnostics, PlaybackConfig, PreparedSource,
    Renderer, SoundSource, VoiceGroup, VoiceHandle, VoiceStatus, validate_gain, validate_listener,
    validate_multiplier, validate_pan, validate_spatial,
};
use crate::spatial::{Listener, SpatialConfig};
use crate::stream::StreamSource;
use crossbeam_channel::{Receiver, Sender, TrySendError};
#[cfg(feature = "diagnostics")]
use quasar_diagnostics::{Diagnostics, Field};
use std::{
    collections::BTreeMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
    },
};

/// Output configuration. `None` sample rate/channels select the device
/// default; requests that cannot be matched fail rather than silently changing
/// the requested format.
#[derive(Debug, Clone)]
pub struct EngineConfig {
    /// Requested output sample rate.
    pub sample_rate: Option<u32>,
    /// Requested output channels: 1, 2, 4 (quad), 6 (5.1) or 8 (7.1).
    /// `None` uses the device's own layout, or stereo if it is another one.
    pub channels: Option<u16>,
    /// Maximum simultaneous voices.
    pub max_voices: usize,
    /// Bounded control queue capacity.
    pub command_capacity: usize,
    /// Requested device buffer frames; `None` uses the backend default.
    pub buffer_frames: Option<u32>,
    /// Pan law of the mixer ([`MixerConfig::pan_law`]).
    pub pan_law: crate::PanLaw,
    /// Clip resampler of the mixer ([`MixerConfig::resampler`]).
    pub resampler: crate::Resampler,
    /// Frames over which gains change ([`MixerConfig::gain_ramp_frames`]).
    pub gain_ramp_frames: u32,
    /// Output limiter ([`MixerConfig::limiter`]).
    pub limiter: Option<crate::LimiterConfig>,
    /// Which system to play through.
    pub backend: AudioBackend,
    /// Whether [`AudioEngine::open_or_default`] and
    /// [`AudioEngine::reopen`] go on with the silent output
    /// ([`AudioBackend::Silent`]) when no device opens.
    pub silent_fallback: bool,
}
impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            sample_rate: None,
            channels: None,
            max_voices: 64,
            command_capacity: 256,
            buffer_frames: None,
            pan_law: crate::PanLaw::Balance,
            resampler: crate::Resampler::Linear,
            gain_ramp_frames: 0,
            limiter: None,
            backend: AudioBackend::Auto,
            silent_fallback: false,
        }
    }
}

/// The system an [`AudioEngine`] plays through.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum AudioBackend {
    /// On Linux and FreeBSD, PulseAudio if it runs and ALSA if not.
    /// Elsewhere the same as [`Cpal`](Self::Cpal).
    #[default]
    Auto,
    /// PulseAudio, or PipeWire through its PulseAudio service, on Linux and
    /// FreeBSD. Its library is loaded at run time, so a game also starts on
    /// a machine without it.
    Pulse,
    /// The platform's own interface through CPAL: WASAPI, Core Audio or
    /// ALSA.
    Cpal,
    /// No device: sounds are mixed at a device's pace and dropped, so voices
    /// end, streams are read and [`AudioEngine::play_at`] counts as usual.
    /// Opens no sound library, takes any device name and works without the
    /// `native` feature, for tests, build machines and headless tools.
    Silent,
}
impl AudioBackend {
    /// Lists the output devices. Without the `native` feature there are
    /// none but the silent one.
    pub fn devices(self) -> AudioResult<Vec<DeviceInfo>> {
        if self == Self::Silent {
            return Ok(vec![silent::device()]);
        }
        #[cfg(all(feature = "native", any(target_os = "linux", target_os = "freebsd")))]
        if self != Self::Cpal {
            match pulse::devices() {
                Err(_) if self == Self::Auto => {}
                result => return result,
            }
        }
        #[cfg(feature = "native")]
        if self != Self::Pulse {
            return cpal::devices();
        }
        Ok(Vec::new())
    }
    /// The device that plays when none is named, or `None` without one.
    pub fn default_device(self) -> Option<DeviceInfo> {
        if self == Self::Silent {
            return Some(silent::device());
        }
        #[cfg(all(feature = "native", any(target_os = "linux", target_os = "freebsd")))]
        if self != Self::Cpal {
            match pulse::default_device() {
                Ok(device) => return device,
                Err(_) if self == Self::Pulse => return None,
                Err(_) => {}
            }
        }
        #[cfg(feature = "native")]
        if self != Self::Pulse {
            return cpal::default_device();
        }
        None
    }
}

/// A selectable output device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceInfo {
    /// Name for people, as the platform's sound settings show it.
    pub name: String,
    /// The system's own name for it. PulseAudio's stays the same between
    /// sessions and languages; elsewhere it equals `name`.
    pub id: String,
    /// Whether this is the default output.
    pub is_default: bool,
}
impl DeviceInfo {
    /// Whether `name` is this device's name or id.
    pub fn is_named(&self, name: &str) -> bool {
        self.name == name || self.id == name
    }
}

/// Native diagnostics. `mixer` is the same data available offline.
#[derive(Debug, Clone)]
pub struct EngineDiagnostics {
    /// Mixer state and counters.
    pub mixer: MixerDiagnostics,
    /// Pending control commands.
    pub queue_occupancy: usize,
    /// Commands rejected by the callback (invalid arguments or limits).
    pub command_errors: u64,
    /// How often the audio thread left commands waiting for its next round,
    /// because applying all of them would have held up the sound. If it keeps
    /// growing, the game sends more than can be applied: it starts and stops
    /// too many sounds, or sets values more often than they change.
    pub command_backlogs: u64,
    /// Set when the backend reports a stream/device failure.
    pub device_lost: bool,
    /// Last backend error text, if any.
    pub error: Option<String>,
    /// Negotiated output sample rate.
    pub sample_rate: u32,
    /// Negotiated output channels.
    pub channels: u16,
    /// Configured device buffer frames, when reported.
    pub buffer_frames: Option<u32>,
    /// Capacity of the bounded control queue.
    pub queue_capacity: usize,
}
impl EngineDiagnostics {
    /// Approximate device-side buffering in frames. Real presentation latency
    /// also includes the OS, driver and compositor; this is not input-to-photon
    /// accuracy.
    pub fn buffered_frames(&self) -> u32 {
        self.buffer_frames.unwrap_or(0)
    }
    /// Approximate device buffering in seconds. `None` when the backend did not
    /// report a buffer size; it is not a measured round-trip latency.
    pub fn buffered_seconds(&self) -> Option<f64> {
        if self.sample_rate == 0 {
            return None;
        }
        self.buffer_frames
            .map(|frames| f64::from(frames) / f64::from(self.sample_rate))
    }
}

struct Shared {
    frame: AtomicU64,
    active: AtomicU64,
    scheduled: AtomicU64,
    started: AtomicU64,
    finished: AtomicU64,
    stopped: AtomicU64,
    stolen: AtomicU64,
    late: AtomicU64,
    underruns: AtomicU64,
    decode_errors: AtomicU64,
    clipped: AtomicU64,
    peak_bits: AtomicU32,
    command_errors: AtomicU64,
    command_backlogs: AtomicU64,
    device_lost: AtomicBool,
    error: Mutex<Option<String>>,
    sample_rate: u32,
    channels: u16,
    buffer_frames: Option<u32>,
    backend: AudioBackend,
    /// The device as it was opened.
    device: DeviceInfo,
    /// Id of the device that plays now.
    current: Mutex<String>,
}
impl Shared {
    #[cfg(feature = "native")]
    fn lose_device(&self, error: String) {
        self.device_lost.store(true, Ordering::Release);
        *self
            .error
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(error);
    }
    fn publish(&self, mixer: &Mixer) {
        let d = mixer.diagnostics();
        self.frame.store(d.frame, Ordering::Relaxed);
        self.active.store(d.active_voices as u64, Ordering::Relaxed);
        self.scheduled
            .store(d.scheduled_voices as u64, Ordering::Relaxed);
        self.started.store(d.voices_started, Ordering::Relaxed);
        self.finished.store(d.voices_finished, Ordering::Relaxed);
        self.stopped.store(d.voices_stopped, Ordering::Relaxed);
        self.stolen.store(d.voices_stolen, Ordering::Relaxed);
        self.late.store(d.late_starts, Ordering::Relaxed);
        self.underruns.store(d.underruns, Ordering::Relaxed);
        self.decode_errors.store(d.decode_errors, Ordering::Relaxed);
        self.clipped.store(d.clipped_frames, Ordering::Relaxed);
        self.peak_bits.store(d.peak.to_bits(), Ordering::Relaxed);
    }
    fn diagnostics(&self, queue_occupancy: usize, queue_capacity: usize) -> EngineDiagnostics {
        EngineDiagnostics {
            mixer: MixerDiagnostics {
                active_voices: self.active.load(Ordering::Relaxed) as usize,
                scheduled_voices: self.scheduled.load(Ordering::Relaxed) as usize,
                voices_started: self.started.load(Ordering::Relaxed),
                voices_finished: self.finished.load(Ordering::Relaxed),
                voices_stopped: self.stopped.load(Ordering::Relaxed),
                voices_stolen: self.stolen.load(Ordering::Relaxed),
                late_starts: self.late.load(Ordering::Relaxed),
                underruns: self.underruns.load(Ordering::Relaxed),
                decode_errors: self.decode_errors.load(Ordering::Relaxed),
                clipped_frames: self.clipped.load(Ordering::Relaxed),
                frame: self.frame.load(Ordering::Relaxed),
                peak: f32::from_bits(self.peak_bits.load(Ordering::Relaxed)),
            },
            queue_occupancy,
            command_errors: self.command_errors.load(Ordering::Relaxed),
            command_backlogs: self.command_backlogs.load(Ordering::Relaxed),
            device_lost: self.device_lost.load(Ordering::Relaxed),
            error: self
                .error
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .clone(),
            sample_rate: self.sample_rate,
            channels: self.channels,
            buffer_frames: self.buffer_frames,
            queue_capacity,
        }
    }
}

enum Command {
    Play {
        handle: VoiceHandle,
        source: PreparedSource,
        renderer: Option<Box<Renderer>>,
        config: PlaybackConfig,
        /// `None` starts at the next rendered frame.
        start: Option<Frame>,
    },
    Stop(VoiceHandle),
    Pause(VoiceHandle, bool),
    Volume(VoiceHandle, f32),
    Pitch(VoiceHandle, f32),
    Speed(VoiceHandle, f32),
    Pan(VoiceHandle, f32),
    Spatial(VoiceHandle, Option<SpatialConfig>),
    Seek(VoiceHandle, Frame),
    Restart(VoiceHandle),
    StopAll,
    StopBus(BusId),
    AddBus(BusId, BusConfig),
    BusVolume(BusId, f32),
    BusMuted(BusId, bool),
    BusLimit(BusId, usize),
    GroupLimit(VoiceGroup, usize),
    RemoveBus(BusId),
    Master(f32),
    Muted(bool),
    Paused(bool),
    Listener(Listener),
    Shutdown,
}

impl Command {
    /// What it costs the callback while `voices` are active, in voices looked
    /// at.
    fn work(&self, voices: usize) -> usize {
        match self {
            // These go through all voices or move them.
            Self::Play { .. }
            | Self::Stop(_)
            | Self::StopAll
            | Self::StopBus(_)
            | Self::RemoveBus(_)
            | Self::Paused(_)
            | Self::Shutdown => 16 + voices,
            _ => 4,
        }
    }
}

/// Real-time audio engine. It owns a bounded command queue and a dedicated
/// device-owner thread; ordinary control calls are non-blocking (`try_send`).
///
/// The audio thread applies the waiting commands in order before it mixes its
/// next buffer. It spends at most about a tenth of its time on them, so after a
/// very large burst some take effect one or a few buffers later
/// ([`EngineDiagnostics::command_backlogs`]).
///
/// CPAL streams are deliberately created and destroyed on one thread because
/// some backends mark them `!Send`. The handle itself is `Send + Sync`, so a
/// game can share it or send it to a control thread. Dropping the handle joins
/// the device thread after the stream has stopped.
pub struct AudioEngine {
    commands: Sender<Command>,
    shared: Arc<Shared>,
    /// The device the game asked for, or `None` for the default.
    requested: Option<String>,
    config: EngineConfig,
    next_bus: AtomicU32,
    next_voice: AtomicU64,
    token: Arc<()>,
    /// Names of the buses there are.
    buses: Mutex<BTreeMap<BusId, Arc<str>>>,
    shutdown: Option<Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
    #[cfg(feature = "diagnostics")]
    diagnostics: Option<Diagnostics>,
}
impl AudioEngine {
    /// Lists output devices, as [`AudioBackend::Auto`] finds them.
    ///
    /// This can take a while, because some systems open every device to
    /// name it. To watch for changes, poll
    /// [`default_device`](Self::default_device) instead.
    pub fn devices() -> AudioResult<Vec<DeviceInfo>> {
        AudioBackend::Auto.devices()
    }
    /// The device that plays when none is named, as [`AudioBackend::Auto`]
    /// finds it. Cheap enough to poll once a second: a game that follows the
    /// default compares it with the last answer and
    /// [`reopen`](Self::reopen)s when it changes.
    pub fn default_device() -> Option<DeviceInfo> {
        AudioBackend::Auto.default_device()
    }
    /// The name of [`default_device`](Self::default_device).
    pub fn default_device_name() -> Option<String> {
        Self::default_device().map(|device| device.name)
    }
    /// Opens the default output, or the device whose name or id
    /// ([`DeviceInfo`]) is given.
    ///
    /// The output is created on a dedicated device thread. If opening fails,
    /// the error is returned from this call and no engine is produced.
    pub fn open(device_name: Option<&str>, config: EngineConfig) -> AudioResult<Self> {
        validate_engine_config(&config)?;
        Self::open_internal(device_name, config)
    }
    /// Opens the named device, or the default output if that fails, for
    /// example because the device was unplugged. [`device`](Self::device)
    /// tells which it is. With [`EngineConfig::silent_fallback`] the last
    /// resort is the silent output instead of an error.
    pub fn open_or_default(device_name: Option<&str>, config: EngineConfig) -> AudioResult<Self> {
        validate_engine_config(&config)?;
        let mut opened = Self::open_internal(device_name, config.clone());
        if opened.is_err() && device_name.is_some() {
            opened = Self::open_internal(None, config.clone());
        }
        if opened.is_err() && config.silent_fallback {
            opened = Self::silent(config.clone());
        }
        let mut engine = opened?;
        // What to look for when it is opened again.
        engine.requested = device_name.map(str::to_owned);
        engine.config = config;
        Ok(engine)
    }
    /// Opens the silent output ([`AudioBackend::Silent`]): the same engine at
    /// the same pace, without a device. 48 kHz stereo in blocks of 10 ms
    /// unless the configuration says otherwise.
    pub fn silent(config: EngineConfig) -> AudioResult<Self> {
        Self::open(
            None,
            EngineConfig {
                backend: AudioBackend::Silent,
                ..config
            },
        )
    }
    /// Opens a device and attaches an explicit diagnostics handle, capturing both
    /// startup failures and subsequent command/device failure paths.
    #[cfg(feature = "diagnostics")]
    pub fn open_with_diagnostics(
        device_name: Option<&str>,
        config: EngineConfig,
        diagnostics: Option<Diagnostics>,
    ) -> AudioResult<Self> {
        match Self::open(device_name, config) {
            Ok(mut engine) => {
                engine.set_diagnostics(diagnostics);
                Ok(engine)
            }
            Err(error) => {
                if let Some(diagnostics) = diagnostics {
                    diagnostics.failure("quasar.audio", "open", &error);
                }
                Err(error)
            }
        }
    }
    fn open_internal(device_name: Option<&str>, config: EngineConfig) -> AudioResult<Self> {
        let (sender, receiver) = crossbeam_channel::bounded(config.command_capacity);
        let (startup_sender, startup_receiver) = crossbeam_channel::bounded(1);
        let (shutdown_sender, shutdown_receiver) = crossbeam_channel::bounded(1);
        let thread_config = config.clone();
        let token = Arc::new(());
        let thread_token = token.clone();
        let requested_name = device_name.map(str::to_owned);
        let thread = std::thread::Builder::new()
            .name("quasar-audio-device".into())
            .spawn(move || {
                match open_device(
                    requested_name.as_deref(),
                    &thread_config,
                    receiver,
                    thread_token,
                ) {
                    Ok((output, shared)) => {
                        if startup_sender.send(Ok(shared)).is_err() {
                            return;
                        }
                        // Keep the stream and its callback alive on this
                        // thread until the handle is dropped.
                        output.play_until(&shutdown_receiver);
                    }
                    Err(error) => {
                        let _ = startup_sender.send(Err(error));
                    }
                }
            })
            .map_err(|error| AudioError::Device(format!("spawn audio device thread: {error}")))?;
        let shared = match startup_receiver.recv() {
            Ok(Ok(shared)) => shared,
            Ok(Err(error)) => {
                let _ = thread.join();
                return Err(error);
            }
            Err(_) => {
                let _ = thread.join();
                return Err(AudioError::Device(
                    "audio device thread exited during initialization".into(),
                ));
            }
        };
        Ok(Self {
            commands: sender,
            shared,
            requested: device_name.map(str::to_owned),
            config,
            next_bus: AtomicU32::new(1),
            next_voice: AtomicU64::new(1),
            token,
            buses: Mutex::new(BTreeMap::from([(BusId::MASTER, "master".into())])),
            shutdown: Some(shutdown_sender),
            thread: Some(thread),
            #[cfg(feature = "diagnostics")]
            diagnostics: None,
        })
    }
    /// Attaches an explicit diagnostics handle for queue/device failures.
    #[cfg(feature = "diagnostics")]
    pub fn set_diagnostics(&mut self, diagnostics: Option<Diagnostics>) {
        self.diagnostics = diagnostics;
    }
    /// Explicit diagnostics handle attached with [`Self::set_diagnostics`].
    #[cfg(feature = "diagnostics")]
    pub fn diagnostics_handle(&self) -> Option<&Diagnostics> {
        self.diagnostics.as_ref()
    }
    /// Opens the default device, returning `None` when no device is available.
    pub fn try_open(config: EngineConfig) -> Option<Self> {
        Self::open(None, config).ok()
    }
    /// Name of the device that was opened.
    pub fn device_name(&self) -> Option<&str> {
        Some(&self.shared.device.name)
    }
    /// The device that was opened. `is_default` tells whether it was the
    /// default at that time.
    pub fn device(&self) -> &DeviceInfo {
        &self.shared.device
    }
    /// The device the game asked for, or `None` for the default. It differs
    /// from [`device`](Self::device) when
    /// [`open_or_default`](Self::open_or_default) or
    /// [`reopen`](Self::reopen) had to fall back.
    pub fn requested_device(&self) -> Option<&str> {
        self.requested.as_deref()
    }
    /// The device that plays now. A sound server can move the sound to
    /// another device by itself: when the open one is unplugged, when the
    /// default changes, or because the player chose so in its settings.
    /// `None` if that device has gone too.
    pub fn current_device(&self) -> Option<DeviceInfo> {
        let id = self
            .shared
            .current
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        if id == self.shared.device.id && self.shared.backend == AudioBackend::Cpal {
            return Some(self.shared.device.clone());
        }
        let devices = self.shared.backend.devices().ok()?;
        devices.into_iter().find(|device| device.id == id)
    }
    /// The system it plays through, never [`AudioBackend::Auto`].
    pub fn backend(&self) -> AudioBackend {
        self.shared.backend
    }
    /// Whether it plays to nobody ([`AudioBackend::Silent`]).
    pub fn is_silent(&self) -> bool {
        self.shared.backend == AudioBackend::Silent
    }
    /// Plays immediately.
    pub fn play(
        &self,
        source: impl Into<SoundSource>,
        config: PlaybackConfig,
    ) -> AudioResult<VoiceHandle> {
        self.start(source.into(), config, None)
    }
    /// Schedules at an absolute mixer frame.
    pub fn play_at(
        &self,
        source: impl Into<SoundSource>,
        config: PlaybackConfig,
        start: Frame,
    ) -> AudioResult<VoiceHandle> {
        self.start(source.into(), config, Some(start))
    }
    fn start(
        &self,
        source: SoundSource,
        config: PlaybackConfig,
        start: Option<Frame>,
    ) -> AudioResult<VoiceHandle> {
        if !self.bus_exists(config.bus) {
            return Err(AudioError::NotFound);
        }
        let handle = VoiceHandle::new(
            self.next_voice.fetch_add(1, Ordering::Relaxed),
            self.token.clone(),
        );
        // Create any decoder thread on the caller, not in the audio callback.
        let source = source.prepare(config.looping)?;
        // Reject invalid gain/pan/spatial/loop/source settings synchronously.
        source.validate_prepared(&config, self.shared.sample_rate)?;
        let command = Command::Play {
            handle: handle.clone(),
            source,
            renderer: Renderer::of(&config),
            config,
            start,
        };
        if let Err(error) = self.send(command) {
            handle.set_status(VoiceStatus::Stopped);
            return Err(error);
        }
        Ok(handle)
    }
    /// Plays a stream immediately.
    pub fn play_stream(
        &self,
        stream: StreamSource,
        config: PlaybackConfig,
    ) -> AudioResult<VoiceHandle> {
        self.play(SoundSource::Stream(stream), config)
    }
    /// Stops a voice.
    pub fn stop(&self, handle: &VoiceHandle) -> AudioResult<()> {
        self.send(Command::Stop(handle.clone()))
    }
    /// Pauses or resumes a voice.
    pub fn set_voice_paused(&self, handle: &VoiceHandle, paused: bool) -> AudioResult<()> {
        self.send(Command::Pause(handle.clone(), paused))
    }
    /// Sets voice gain.
    pub fn set_voice_volume(&self, handle: &VoiceHandle, volume: f32) -> AudioResult<()> {
        validate_gain(volume)?;
        self.send(Command::Volume(handle.clone(), volume))
    }
    /// Sets voice pitch.
    pub fn set_voice_pitch(&self, handle: &VoiceHandle, pitch: f32) -> AudioResult<()> {
        validate_multiplier(pitch)?;
        self.send(Command::Pitch(handle.clone(), pitch))
    }
    /// Sets voice speed.
    pub fn set_voice_speed(&self, handle: &VoiceHandle, speed: f32) -> AudioResult<()> {
        validate_multiplier(speed)?;
        self.send(Command::Speed(handle.clone(), speed))
    }
    /// Sets voice pan.
    pub fn set_voice_pan(&self, handle: &VoiceHandle, pan: f32) -> AudioResult<()> {
        validate_pan(pan)?;
        self.send(Command::Pan(handle.clone(), pan))
    }
    /// Updates voice spatial placement.
    pub fn set_voice_spatial(
        &self,
        handle: &VoiceHandle,
        spatial: Option<SpatialConfig>,
    ) -> AudioResult<()> {
        if let Some(spatial) = &spatial {
            validate_spatial(spatial)?;
        }
        self.send(Command::Spatial(handle.clone(), spatial))
    }
    /// Seeks a clip voice.
    pub fn seek(&self, handle: &VoiceHandle, frame: Frame) -> AudioResult<()> {
        self.send(Command::Seek(handle.clone(), frame))
    }
    /// Restarts a voice.
    pub fn restart(&self, handle: &VoiceHandle) -> AudioResult<()> {
        self.send(Command::Restart(handle.clone()))
    }
    /// Stops all voices.
    pub fn stop_all(&self) -> AudioResult<()> {
        self.send(Command::StopAll)
    }
    /// Stops a bus.
    pub fn stop_bus(&self, bus: BusId) -> AudioResult<()> {
        self.send(Command::StopBus(bus))
    }
    /// Creates a bus with a stable producer-assigned identity.
    pub fn create_bus(
        &self,
        name: impl Into<Arc<str>>,
        volume: f32,
        max_voices: usize,
    ) -> AudioResult<BusId> {
        validate_gain(volume)?;
        let name = name.into();
        let id = self.next_bus.fetch_add(1, Ordering::Relaxed);
        let id = u16::try_from(id)
            .map(BusId)
            .map_err(|_| AudioError::Internal("bus identity exhausted".into()))?;
        self.send(Command::AddBus(
            id,
            BusConfig {
                name: name.clone(),
                volume,
                muted: false,
                max_voices,
            },
        ))?;
        let mut buses = self
            .buses
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        buses.insert(id, name);
        Ok(id)
    }
    /// Changes bus volume.
    pub fn set_bus_volume(&self, bus: BusId, volume: f32) -> AudioResult<()> {
        validate_gain(volume)?;
        if !self.bus_exists(bus) {
            return Err(AudioError::NotFound);
        }
        self.send(Command::BusVolume(bus, volume))
    }
    /// Mutes a bus.
    pub fn set_bus_muted(&self, bus: BusId, muted: bool) -> AudioResult<()> {
        if !self.bus_exists(bus) {
            return Err(AudioError::NotFound);
        }
        self.send(Command::BusMuted(bus, muted))
    }
    /// Changes a per-bus voice limit. `0` uses the global limit.
    pub fn set_bus_max_voices(&self, bus: BusId, max_voices: usize) -> AudioResult<()> {
        if !self.bus_exists(bus) {
            return Err(AudioError::NotFound);
        }
        self.send(Command::BusLimit(bus, max_voices))
    }
    /// Sets or replaces a game-owned voice-group limit. `0` removes the limit.
    pub fn set_group_limit(&self, group: VoiceGroup, max_voices: usize) -> AudioResult<()> {
        self.send(Command::GroupLimit(group, max_voices))
    }
    /// Removes a non-master bus. Subsequent play requests targeting it fail
    /// synchronously.
    pub fn remove_bus(&self, bus: BusId) -> AudioResult<()> {
        if bus == BusId::MASTER {
            return Err(AudioError::InvalidArgument(
                "the master bus cannot be removed".into(),
            ));
        }
        if !self.bus_exists(bus) {
            return Err(AudioError::NotFound);
        }
        self.send(Command::RemoveBus(bus))?;
        let mut buses = self
            .buses
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        buses.remove(&bus);
        Ok(())
    }
    /// Whether this engine has created a bus identity. The device thread also
    /// validates the identifier when the command is executed.
    pub fn bus_exists(&self, bus: BusId) -> bool {
        self.buses
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .contains_key(&bus)
    }
    /// Finds a bus by the name it was created with, the first of several.
    pub fn bus_id(&self, name: &str) -> Option<BusId> {
        self.buses
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .find(|(_, bus)| &***bus == name)
            .map(|(id, _)| *id)
    }
    /// Sets master volume.
    pub fn set_master_volume(&self, volume: f32) -> AudioResult<()> {
        validate_gain(volume)?;
        self.send(Command::Master(volume))
    }
    /// Mutes/unmutes the mixer.
    pub fn set_muted(&self, muted: bool) -> AudioResult<()> {
        self.send(Command::Muted(muted))
    }
    /// Pauses/resumes the whole mixer.
    pub fn set_paused(&self, paused: bool) -> AudioResult<()> {
        self.send(Command::Paused(paused))
    }
    /// Updates the listener.
    pub fn set_listener(&self, listener: Listener) -> AudioResult<()> {
        validate_listener(&listener)?;
        self.send(Command::Listener(listener))
    }
    /// Current diagnostics.
    pub fn diagnostics(&self) -> EngineDiagnostics {
        self.shared
            .diagnostics(self.commands.len(), self.commands.capacity().unwrap_or(0))
    }
    /// Whether the device stream reported a loss/error.
    pub fn device_lost(&self) -> bool {
        self.shared.device_lost.load(Ordering::Acquire)
    }
    /// Opens the output again with the same configuration: the device the
    /// game first asked for, or the default if it asked for none or that
    /// device has gone. [`device`](Self::device) tells which it is.
    ///
    /// Active voices, their handles, named buses and group limits are not
    /// restored; the game must recreate them and replay from its own
    /// authoritative state. If reopening fails, this engine has already been
    /// consumed.
    pub fn reopen(self) -> AudioResult<Self> {
        let requested = self.requested.clone();
        let config = self.config.clone();
        drop(self);
        Self::open_or_default(requested.as_deref(), config)
    }
    fn send(&self, command: Command) -> AudioResult<()> {
        let result = match self.commands.try_send(command) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(_)) => Err(AudioError::QueueFull),
            Err(TrySendError::Disconnected(_)) => {
                Err(AudioError::DeviceLost("audio callback has stopped".into()))
            }
        };
        #[cfg(feature = "diagnostics")]
        if let Err(error) = &result
            && let Some(diagnostics) = &self.diagnostics
        {
            diagnostics.failure_with_fields(
                "quasar.audio",
                "command",
                error,
                [Field::new("device", self.shared.device.name.as_str())],
            );
        }
        result
    }
}
impl Drop for AudioEngine {
    fn drop(&mut self) {
        let _ = self.commands.try_send(Command::Shutdown);
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.send(());
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn validate_engine_config(config: &EngineConfig) -> AudioResult<()> {
    if config.command_capacity == 0 {
        return Err(AudioError::InvalidArgument(
            "command_capacity must be positive".into(),
        ));
    }
    if config.max_voices == 0 || config.max_voices > 65_536 {
        return Err(AudioError::InvalidArgument(
            "max_voices must be 1..=65536".into(),
        ));
    }
    // What the mixer would refuse, with the formats that are still open.
    MixerConfig {
        channels: config.channels.unwrap_or(2),
        gain_ramp_frames: config.gain_ramp_frames,
        limiter: config.limiter,
        ..MixerConfig::default()
    }
    .validate()?;
    if let Some(rate) = config.sample_rate
        && !(crate::MIN_SAMPLE_RATE..=crate::MAX_SAMPLE_RATE).contains(&rate)
    {
        return Err(AudioError::InvalidArgument(format!(
            "sample rate {rate} Hz is outside {}..={}",
            crate::MIN_SAMPLE_RATE,
            crate::MAX_SAMPLE_RATE
        )));
    }
    if config.buffer_frames == Some(0) {
        return Err(AudioError::InvalidArgument(
            "buffer_frames must be positive when specified".into(),
        ));
    }
    Ok(())
}

/// An open output. Dropping it stops the callback.
enum Output {
    #[cfg(feature = "native")]
    Cpal { _stream: ::cpal::Stream },
    #[cfg(all(feature = "native", any(target_os = "linux", target_os = "freebsd")))]
    Pulse { _stream: pulse::Stream },
    /// Boxed: a mixer is large.
    Silent(Box<Playing>),
}
impl Output {
    /// Plays until `shutdown` gets a message or closes.
    fn play_until(self, shutdown: &Receiver<()>) {
        match self {
            Self::Silent(playing) => silent::run(*playing, shutdown),
            #[cfg(feature = "native")]
            _ => {
                let _ = shutdown.recv();
            }
        }
    }
}

fn open_device(
    device_name: Option<&str>,
    config: &EngineConfig,
    receiver: Receiver<Command>,
    token: Arc<()>,
) -> AudioResult<(Output, Arc<Shared>)> {
    let start = Start {
        config,
        receiver,
        token,
    };
    if config.backend == AudioBackend::Silent {
        let (playing, shared) = silent::open(&start)?;
        return Ok((Output::Silent(Box::new(playing)), shared));
    }
    open_native(device_name, &start)
}

#[cfg(feature = "native")]
fn open_native(device_name: Option<&str>, start: &Start<'_>) -> AudioResult<(Output, Arc<Shared>)> {
    let backend = start.config.backend;
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    if backend != AudioBackend::Cpal {
        match pulse::open(device_name, start) {
            Ok((stream, shared)) => return Ok((Output::Pulse { _stream: stream }, shared)),
            // No sound server, or a name of the other system's.
            Err(error) if backend == AudioBackend::Pulse => return Err(error),
            Err(_) => {}
        }
    }
    if backend == AudioBackend::Pulse {
        return Err(AudioError::Unsupported(
            "PulseAudio is only available on Linux and FreeBSD".into(),
        ));
    }
    let (stream, shared) = cpal::open(device_name, start)?;
    Ok((Output::Cpal { _stream: stream }, shared))
}

#[cfg(not(feature = "native"))]
fn open_native(_: Option<&str>, _: &Start<'_>) -> AudioResult<(Output, Arc<Shared>)> {
    Err(AudioError::Unsupported(
        "playing through a device needs quasar-audio's `native` feature".into(),
    ))
}

/// What a backend needs to start a mixer on the device it opened.
struct Start<'a> {
    config: &'a EngineConfig,
    receiver: Receiver<Command>,
    token: Arc<()>,
}
/// The format and identity of an opened device.
struct Opened {
    backend: AudioBackend,
    device: DeviceInfo,
    sample_rate: u32,
    channels: u16,
    buffer_frames: Option<u32>,
}
impl Start<'_> {
    fn begin(&self, opened: Opened) -> AudioResult<(Playing, Arc<Shared>)> {
        let config = self.config;
        let shared = Arc::new(Shared {
            frame: AtomicU64::new(0),
            active: AtomicU64::new(0),
            scheduled: AtomicU64::new(0),
            started: AtomicU64::new(0),
            finished: AtomicU64::new(0),
            stopped: AtomicU64::new(0),
            stolen: AtomicU64::new(0),
            late: AtomicU64::new(0),
            underruns: AtomicU64::new(0),
            decode_errors: AtomicU64::new(0),
            clipped: AtomicU64::new(0),
            peak_bits: AtomicU32::new(0),
            command_errors: AtomicU64::new(0),
            command_backlogs: AtomicU64::new(0),
            device_lost: AtomicBool::new(false),
            error: Mutex::new(None),
            sample_rate: opened.sample_rate,
            channels: opened.channels,
            buffer_frames: opened.buffer_frames,
            backend: opened.backend,
            current: Mutex::new(opened.device.id.clone()),
            device: opened.device,
        });
        let mixer = Mixer::new_with_token(
            MixerConfig {
                sample_rate: opened.sample_rate,
                channels: opened.channels,
                max_voices: config.max_voices,
                command_capacity: config.command_capacity,
                pan_law: config.pan_law,
                resampler: config.resampler,
                gain_ramp_frames: config.gain_ramp_frames,
                limiter: config.limiter,
            },
            self.token.clone(),
        )?;
        Ok((
            Playing {
                mixer,
                commands: self.receiver.clone(),
                shared: shared.clone(),
            },
            shared,
        ))
    }
}

/// How much work commands may make for each frame that is mixed, in voices
/// looked at. That takes about 20 ns for one, so this is about a tenth of the
/// time a frame lasts.
const WORK_PER_FRAME: usize = 80;

/// The mixer and its commands, owned by a backend's callback.
struct Playing {
    mixer: Mixer,
    commands: Receiver<Command>,
    shared: Arc<Shared>,
}
impl Playing {
    /// Applies waiting commands. Called once per callback, with the frames
    /// that it has to fill.
    ///
    /// What is sent meanwhile waits for the next callback, and so does what
    /// would take too long for this one.
    fn begin(&mut self, frames: usize) {
        let mut work = frames.saturating_mul(WORK_PER_FRAME);
        // At least one each time, however short the callback is.
        for index in 0..self.commands.len() {
            if index > 0 && work == 0 {
                self.shared.command_backlogs.fetch_add(1, Ordering::Relaxed);
                break;
            }
            let Ok(command) = self.commands.try_recv() else {
                break;
            };
            work = work.saturating_sub(command.work(self.mixer.active_voices()));
            if apply_command(&mut self.mixer, command).is_err() {
                self.shared.command_errors.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
    /// Mixes interleaved frames. Silent once the device is lost.
    fn render(&mut self, output: &mut [f32]) {
        let frames = output.len() / usize::from(self.shared.channels);
        if self.shared.device_lost.load(Ordering::Acquire)
            || self.mixer.render_interleaved(frames, output).is_err()
        {
            output.fill(0.0);
        }
    }
    fn end(&self) {
        self.shared.publish(&self.mixer);
    }
}

fn apply_command(mixer: &mut Mixer, command: Command) -> AudioResult<()> {
    match command {
        Command::Play {
            handle,
            source,
            renderer,
            config,
            start,
        } => {
            let result = mixer.play_prepared_at(source, renderer, config, start, handle.clone());
            if result.is_err() {
                handle.set_status(VoiceStatus::Stopped);
            }
            result
        }
        Command::Stop(handle) => {
            mixer.stop(&handle);
            Ok(())
        }
        Command::Pause(handle, paused) => {
            if mixer.set_voice_paused(&handle, paused) {
                Ok(())
            } else {
                Err(AudioError::NotFound)
            }
        }
        Command::Volume(handle, value) => mixer.set_voice_volume(&handle, value),
        Command::Pitch(handle, value) => mixer.set_voice_pitch(&handle, value),
        Command::Speed(handle, value) => mixer.set_voice_speed(&handle, value),
        Command::Pan(handle, value) => mixer.set_voice_pan(&handle, value),
        Command::Spatial(handle, value) => mixer.set_voice_spatial(&handle, value),
        Command::Seek(handle, frame) => mixer.seek(&handle, frame),
        Command::Restart(handle) => mixer.restart(&handle),
        Command::StopAll => {
            mixer.stop_all();
            Ok(())
        }
        Command::StopBus(bus) => {
            mixer.stop_bus(bus);
            Ok(())
        }
        Command::AddBus(id, config) => {
            mixer.add_bus(id, config.name, config.volume, config.max_voices)
        }
        Command::BusVolume(id, volume) => mixer.set_bus_volume(id, volume),
        Command::BusMuted(id, muted) => mixer.set_bus_muted(id, muted),
        Command::BusLimit(id, limit) => mixer.set_bus_max_voices(id, limit),
        Command::GroupLimit(group, limit) => mixer.set_group_limit(group, limit),
        Command::RemoveBus(id) => mixer.remove_bus(id),
        Command::Master(volume) => mixer.set_master_volume(volume),
        Command::Muted(muted) => {
            mixer.set_muted(muted);
            Ok(())
        }
        Command::Paused(paused) => {
            mixer.set_paused(paused);
            Ok(())
        }
        Command::Listener(listener) => mixer.set_listener(listener),
        Command::Shutdown => {
            mixer.stop_all();
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clip() -> SoundSource {
        let clip = crate::Clip::from_samples(vec![0.1; 48_000], 1, 48_000, "clip");
        SoundSource::Clip(clip.unwrap())
    }

    fn play(id: u64, source: SoundSource, start: Option<Frame>) -> (VoiceHandle, Command) {
        let handle = VoiceHandle::new(id, Arc::new(()));
        let command = Command::Play {
            handle: handle.clone(),
            source: source.prepare(crate::LoopMode::None).unwrap(),
            renderer: None,
            config: PlaybackConfig::default(),
            start,
        };
        (handle, command)
    }

    fn playing(capacity: usize) -> (Sender<Command>, Playing) {
        let (sender, receiver) = crossbeam_channel::bounded(capacity);
        let config = EngineConfig {
            max_voices: 1000,
            ..Default::default()
        };
        let (playing, _) = silent::open(&Start {
            config: &config,
            receiver,
            token: Arc::new(()),
        })
        .unwrap();
        (sender, playing)
    }

    /// Queues a command whenever the audio thread looks at it.
    struct Refills(Sender<Command>);
    impl crate::ProceduralSource for Refills {
        fn sample_rate(&self) -> u32 {
            48_000
        }
        fn channels(&self) -> u16 {
            let next = SoundSource::Procedural(Box::new(Refills(self.0.clone())));
            let _ = self.0.try_send(play(1, next, None).1);
            1
        }
        fn next_frame(&mut self, _: &mut [f32]) -> bool {
            true
        }
    }

    #[test]
    fn commands_sent_during_a_callback_wait_for_the_next() {
        let (sender, mut playing) = playing(8);
        let first = SoundSource::Procedural(Box::new(Refills(sender.clone())));
        sender.try_send(play(1, first, None).1).unwrap();
        for round in 1..4 {
            playing.begin(480);
            assert_eq!(playing.mixer.active_voices(), round);
            assert!(!sender.is_empty());
        }
        // New ones are no backlog.
        assert_eq!(playing.shared.command_backlogs.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn a_large_burst_is_spread_over_callbacks_in_order() {
        let (sender, mut playing) = playing(1000);
        let mut output = vec![0.0; 2 * 48];
        let mut round = |playing: &mut Playing| {
            playing.begin(48);
            playing.render(&mut output);
            assert!(output.iter().all(|sample| sample.is_finite()));
        };
        let started: Vec<_> = (1..=600)
            .map(|id| {
                let (handle, command) = play(id, clip(), None);
                sender.try_send(command).unwrap();
                handle
            })
            .collect();
        // Due before its turn comes.
        let (scheduled, command) = play(601, clip(), Some(60));
        sender.try_send(command).unwrap();
        sender.try_send(Command::StopAll).unwrap();
        let (last, command) = play(602, clip(), None);
        sender.try_send(command).unwrap();

        round(&mut playing);
        let first = playing.mixer.active_voices();
        assert!((10..200).contains(&first), "{first}");
        let mut before = first;
        let mut rounds = 1;
        while !sender.is_empty() {
            round(&mut playing);
            rounds += 1;
            assert!(rounds < 200);
            let now = playing.mixer.active_voices();
            // Later ones cost more, as there are more voices.
            assert!(now.saturating_sub(before) <= first, "{now} {before}");
            before = now;
        }
        assert!(started.iter().all(|voice| !voice.is_active()));
        assert!(!scheduled.is_active() && last.is_active());
        let diagnostics = playing.mixer.diagnostics();
        assert_eq!(diagnostics.voices_stopped, 601);
        assert_eq!(diagnostics.late_starts, 1);
        assert_eq!(
            playing.shared.command_backlogs.load(Ordering::Relaxed),
            rounds - 1
        );
    }

    #[test]
    fn what_a_game_sends_in_a_frame_is_applied_at_once() {
        let (sender, mut playing) = playing(1000);
        for id in 1..=64 {
            sender.try_send(play(id, clip(), None).1).unwrap();
        }
        for index in 0..900 {
            sender
                .try_send(Command::Master(index as f32 / 900.0))
                .unwrap();
        }
        playing.begin(480);
        assert!(sender.is_empty());
        assert_eq!(playing.shared.command_backlogs.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn only_a_missed_start_time_counts_as_late() {
        let mut mixer = Mixer::new(MixerConfig::default()).unwrap();
        mixer.render(100).unwrap();
        for (start, late) in [(None, 0), (Some(100), 0), (Some(99), 1)] {
            let clip = crate::Clip::from_samples(vec![0.1; 8], 1, 48_000, "clip").unwrap();
            let command = Command::Play {
                handle: VoiceHandle::new(1, Arc::new(())),
                source: PreparedSource::Clip(clip),
                renderer: None,
                config: PlaybackConfig::default(),
                start,
            };
            apply_command(&mut mixer, command).unwrap();
            assert_eq!(mixer.diagnostics().late_starts, late, "{start:?}");
        }
    }
}
