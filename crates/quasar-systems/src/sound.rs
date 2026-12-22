//! Sound for games on Quasar's runtime: [`SoundPlugin`] plays the entities
//! that have a [`Sound`].
//!
//! The components are plain data from `quasar-components`. A game in a
//! window (or playing in the editor) is heard on the computer's speakers.
//! Anywhere else, such as a test, a server or a `--ticks` run, the same
//! sounds are mixed as game time passes but not heard, so a game's logic
//! never depends on a sound card.
//!
//! ```
//! use quasar_systems::sound::{Sound, SoundPlugin, SoundState};
//! use quasar_runtime::prelude::*;
//! use std::time::Duration;
//!
//! # let dir = std::env::temp_dir().join(format!("quasar-sound-doc-{}", std::process::id()));
//! # std::fs::create_dir_all(&dir).unwrap();
//! # let mut wav = hound::WavWriter::create(dir.join("beep.wav"), hound::WavSpec {
//! #     channels: 1, sample_rate: 8000, bits_per_sample: 16, sample_format: hound::SampleFormat::Int }).unwrap();
//! # for _ in 0..4000 { wav.write_sample(1000i16).unwrap(); }
//! # wav.finalize().unwrap();
//! let mut app = App::new();
//! # app.insert_resource(quasar_components::AssetRoot(dir.clone()));
//! app.add_plugins(SoundPlugin);
//! let beep = app.world_mut().spawn(Sound::new("beep.wav")).id();
//! app.startup();
//! // It is half a second long.
//! for _ in 0..12 {
//!     app.frame(Duration::from_millis(50));
//! }
//! assert!(app.world().get::<SoundState>(beep).unwrap().finished);
//! # std::fs::remove_dir_all(dir).unwrap();
//! ```

pub use quasar_components::sound::*;

use quasar_audio::{
    AudioError, AudioResult, BusId, Clip, Listener, LoopMode, Mixer, MixerConfig, MultichannelMode,
    PlaybackConfig, SoundSource, SpatialConfig, SpatialGain, SpatialModel, SpatialModelKind,
    StreamSource, VoiceHandle, VoiceStatus, evaluate_spatial,
};
use quasar_components::assets::ReadAhead;
use quasar_components::multiplayer::Elsewhere;
use quasar_components::render::{Camera, Projection};
use quasar_components::{
    AssetRoot, DrawnTransforms, GlobalTransform, InLevel, Preloads, ViewedLevel,
};
use quasar_ecs::prelude::*;
use quasar_reflect::TypeRegistry;
use quasar_runtime::{App, Clock, Frame, FrameTime, Plugin, Shutdown, WindowState};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

/// Plays the game's [`Sound`]s, adds the [`Sounds`] and [`SoundSettings`]
/// resources, and registers the components for scenes and the editor.
pub struct SoundPlugin;

/// The system that plays sounds, in `Frame`. A sound spawned before it in
/// the same frame starts right away.
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct SoundSystems;

impl Plugin for SoundPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<TypeRegistry>()
            .init_resource::<AssetRoot>()
            .init_resource::<SoundSettings>()
            .init_resource::<Sounds>()
            .init_resource::<Preloads>()
            .add_systems(Frame, play.in_set(SoundSystems))
            .add_systems(Shutdown, |mut sounds: ResMut<Sounds>| {
                *sounds = Sounds::default();
            });
        app.world_mut()
            .resource_mut::<TypeRegistry>()
            .register_component::<Sound>()
            .with_default::<Sound>()
            .register_component::<SoundListener>()
            .with_default::<SoundListener>()
            .register_resource::<SoundSettings>()
            .with_default::<SoundSettings>();
        let mut ahead = app.world_mut().resource_mut::<Preloads>();
        ahead.add(&["ogg", "wav", "mp3", "flac", "aac", "m4a"], |file| {
            AHEAD.read(file, |f| load(f).ok());
        });
    }
}

/// Compressed files over this size are decoded while they play.
const STREAMED: u64 = 256 * 1024;
/// How long a missing file or sound card is left alone.
const RETRY: Duration = Duration::from_secs(1);
/// The part of [`Sound::reach`] around a sound where it is at its loudest.
const NEAR: f32 = 0.05;

/// What sounds are played with.
enum Output {
    /// Mixed as game time passes; nobody hears it. The lock only makes it
    /// shareable between threads.
    Unheard(Box<Mutex<Mixer>>),
    #[cfg(feature = "sound-device")]
    Device(Box<quasar_audio::AudioEngine>),
}

/// Calls the same method on either output.
macro_rules! output {
    ($output:expr, $o:ident => $body:expr) => {
        match $output {
            Output::Unheard(mixer) => {
                let $o = own(mixer);
                $body
            }
            #[cfg(feature = "sound-device")]
            Output::Device($o) => $body,
        }
    };
}

fn own(mixer: &mut Mutex<Mixer>) -> &mut Mixer {
    mixer.get_mut().unwrap_or_else(PoisonError::into_inner)
}

impl Output {
    fn unheard() -> Self {
        let mixer = Mixer::new(MixerConfig::default()).expect("the default mixer is valid");
        Self::Unheard(Box::new(Mutex::new(mixer)))
    }

    #[cfg(feature = "sound-device")]
    fn heard(&self) -> bool {
        !matches!(self, Self::Unheard(_))
    }

    fn set_paused(&mut self, voice: &VoiceHandle, paused: bool) -> AudioResult<()> {
        match self {
            Self::Unheard(mixer) => {
                own(mixer).set_voice_paused(voice, paused);
                Ok(())
            }
            #[cfg(feature = "sound-device")]
            Self::Device(engine) => engine.set_voice_paused(voice, paused),
        }
    }

    fn stop(&mut self, voice: &VoiceHandle) {
        match self {
            Self::Unheard(mixer) => {
                own(mixer).stop(voice);
            }
            #[cfg(feature = "sound-device")]
            Self::Device(engine) => {
                let _ = engine.stop(voice);
            }
        }
    }
}

/// How a voice is set.
#[derive(Clone, Copy, PartialEq)]
struct Tuning {
    volume: f32,
    pitch: f32,
    paused: bool,
    /// Where it is and how far it reaches.
    place: Option<([f32; 3], f32)>,
}

struct Voice {
    handle: VoiceHandle,
    file: String,
    group: String,
    looping: bool,
    rate: f32,
    tuning: Tuning,
}

/// Sounds that a scene on its way will need.
static AHEAD: ReadAhead<(SoundKind, f32)> = ReadAhead::new(256);

fn load(file: &Path) -> Loaded {
    let ending = file.extension().and_then(|e| e.to_str());
    let compressed = !ending.is_some_and(|e| e.eq_ignore_ascii_case("wav"));
    if compressed && std::fs::metadata(file).is_ok_and(|m| m.len() > STREAMED) {
        StreamSource::from_path(file).map(|s| {
            let rate = s.sample_rate() as f32;
            (SoundKind::Stream(s), rate)
        })
    } else {
        Clip::load(file).map(|c| {
            let rate = c.sample_rate() as f32;
            (SoundKind::Clip(c), rate)
        })
    }
    .map_err(|e| e.to_string())
}

/// A decoded file, or why there is none.
type Loaded = Result<(SoundKind, f32), String>;

#[derive(Clone)]
enum SoundKind {
    Clip(Clip),
    Stream(StreamSource),
}

struct FileEntry {
    changed: Option<SystemTime>,
    checked: Instant,
    loaded: Loaded,
}

/// What plays the game's sounds (a resource).
#[derive(Resource, Default)]
pub struct Sounds {
    output: Option<Output>,
    /// When a sound card was last looked for.
    #[cfg_attr(not(feature = "sound-device"), allow(dead_code))]
    tried: Option<Instant>,
    voices: HashMap<Entity, Voice>,
    files: HashMap<String, FileEntry>,
    groups: HashMap<String, (BusId, f32)>,
    master: Option<f32>,
    listener: Option<Listener>,
    problems: BTreeMap<String, String>,
    /// Game time not yet mixed by an output nobody hears, in frames.
    left: f64,
    /// The loudest sample since the last look, of an output nobody hears.
    peak: [f32; 2],
}

impl Sounds {
    /// The sound card the game is heard on, or `None` when nobody hears it.
    pub fn device(&self) -> Option<&str> {
        match self.output.as_ref()? {
            Output::Unheard(_) => None,
            #[cfg(feature = "sound-device")]
            Output::Device(engine) => Some(&engine.device().name),
        }
    }

    /// How many sounds play now.
    pub fn playing(&self) -> usize {
        self.voices
            .values()
            .filter(|v| !v.tuning.paused && v.handle.is_active())
            .count()
    }

    /// The loudest the left and right side were since the last call, when
    /// nobody hears them: lets a test listen to the game.
    pub fn take_peak(&mut self) -> [f32; 2] {
        std::mem::take(&mut self.peak)
    }

    /// What can't be played and why. Each is also printed once.
    pub fn problems(&self) -> impl Iterator<Item = &str> {
        self.problems.values().map(String::as_str)
    }

    fn problem(&mut self, about: &str, why: String) {
        let text = if about.is_empty() {
            why
        } else {
            format!("{about}: {why}")
        };
        if self.problems.get(about) != Some(&text) {
            eprintln!("sound: {text}");
            self.problems.insert(about.to_owned(), text);
        }
    }

    /// Opens the sound card once somebody can hear it, and again after it
    /// was unplugged.
    #[cfg(feature = "sound-device")]
    fn listen(&mut self, audience: bool) {
        let lost = matches!(&self.output, Some(Output::Device(e)) if e.device_lost());
        let heard = self.output.as_ref().is_some_and(Output::heard);
        if (!audience && !lost) || (heard && !lost) {
            return;
        }
        if lost {
            self.start_over(Output::unheard());
        }
        if self.tried.is_some_and(|t| t.elapsed() < RETRY * 3) {
            return;
        }
        self.tried = Some(Instant::now());
        match quasar_audio::AudioEngine::open_or_default(
            None,
            quasar_audio::EngineConfig::default(),
        ) {
            Ok(engine) => {
                self.problems.remove("");
                self.start_over(Output::Device(Box::new(engine)));
            }
            Err(e) => self.problem("", format!("no sound: {e}")),
        }
    }

    #[cfg(not(feature = "sound-device"))]
    fn listen(&mut self, _audience: bool) {}

    /// Changes the output. Everything that plays starts again on it.
    #[cfg(feature = "sound-device")]
    fn start_over(&mut self, output: Output) {
        self.output = Some(output);
        self.voices.clear();
        self.groups.clear();
        self.master = None;
        self.listener = None;
    }

    fn file(&mut self, root: &Path, path: &str) -> Loaded {
        let full = root.join(path);
        if let Some(entry) = self.files.get(path) {
            let settled = entry.checked.elapsed() < RETRY;
            if settled {
                return entry.loaded.clone();
            }
        }
        let meta = std::fs::metadata(&full);
        let changed = meta.as_ref().ok().and_then(|m| m.modified().ok());
        if let Some(entry) = self.files.get_mut(path)
            && entry.changed == changed
            && changed.is_some()
        {
            entry.checked = Instant::now();
            return entry.loaded.clone();
        }
        let loaded = match AHEAD.take(&full) {
            Some(sound) => Ok(sound),
            None => load(&full),
        };
        self.files.insert(
            path.to_owned(),
            FileEntry {
                changed,
                checked: Instant::now(),
                loaded: loaded.clone(),
            },
        );
        loaded
    }

    fn bus(&mut self, group: &str, settings: &SoundSettings) -> AudioResult<BusId> {
        if group.is_empty() {
            return Ok(BusId::MASTER);
        }
        if let Some((bus, _)) = self.groups.get(group) {
            return Ok(*bus);
        }
        let volume = group_volume(settings, group);
        let output = self.output.as_mut().ok_or(AudioError::NotFound)?;
        let bus = output!(output, o => o.create_bus(group, volume, 0))?;
        self.groups.insert(group.to_owned(), (bus, volume));
        Ok(bus)
    }

    fn settle(&mut self, settings: &SoundSettings, listener: Listener) -> AudioResult<()> {
        let Some(output) = &mut self.output else {
            return Ok(());
        };
        let master = if settings.muted {
            0.0
        } else {
            sane(settings.volume, 0.0, 4.0)
        };
        if self.master != Some(master) {
            output!(output, o => o.set_master_volume(master))?;
            self.master = Some(master);
        }
        for (group, (bus, now)) in &mut self.groups {
            let volume = group_volume(settings, group);
            if *now != volume {
                output!(output, o => o.set_bus_volume(*bus, volume))?;
                *now = volume;
            }
        }
        if self.listener != Some(listener) {
            output!(output, o => o.set_listener(listener))?;
            self.listener = Some(listener);
        }
        Ok(())
    }

    fn start(
        &mut self,
        root: &Path,
        sound: &Sound,
        tuning: Tuning,
        settings: &SoundSettings,
    ) -> Result<Voice, Refused> {
        let (kind, rate) = self.file(root, &sound.file).map_err(Refused::File)?;
        let source = match kind {
            SoundKind::Clip(clip) => SoundSource::Clip(clip),
            SoundKind::Stream(stream) => SoundSource::Stream(stream),
        };
        let bus = self.bus(&sound.group, settings).map_err(Refused::Mixer)?;
        let config = PlaybackConfig {
            bus,
            volume: tuning.volume,
            pitch: tuning.pitch,
            looping: if sound.looping {
                LoopMode::Whole
            } else {
                LoopMode::None
            },
            // An effect never cuts the music off.
            priority: i32::from(sound.looping),
            policy: if sound.looping {
                quasar_audio::VoicePolicy::StealLowestPriority
            } else {
                quasar_audio::VoicePolicy::StealOldest
            },
            spatial: tuning.place.map(spatial),
            ..PlaybackConfig::default()
        };
        let output = self
            .output
            .as_mut()
            .ok_or(Refused::Mixer(AudioError::NotFound))?;
        let handle = output!(output, o => o.play(source, config)).map_err(Refused::Mixer)?;
        Ok(Voice {
            handle,
            file: sound.file.clone(),
            group: sound.group.clone(),
            looping: sound.looping,
            rate,
            // Voices always start unpaused.
            tuning: Tuning {
                paused: false,
                ..tuning
            },
        })
    }

    /// Tells the output what changed about a voice. What it is too busy to
    /// hear is told again next frame.
    fn tune(output: &mut Output, voice: &mut Voice, to: Tuning) -> AudioResult<()> {
        let now = &mut voice.tuning;
        if now.volume != to.volume {
            output!(output, o => o.set_voice_volume(&voice.handle, to.volume))?;
            now.volume = to.volume;
        }
        if now.pitch != to.pitch {
            output!(output, o => o.set_voice_pitch(&voice.handle, to.pitch))?;
            now.pitch = to.pitch;
        }
        if now.place != to.place {
            output!(output, o => o.set_voice_spatial(&voice.handle, to.place.map(spatial)))?;
            now.place = to.place;
        }
        if now.paused != to.paused {
            output.set_paused(&voice.handle, to.paused)?;
            now.paused = to.paused;
        }
        Ok(())
    }

    /// Lets game time pass for an output nobody hears.
    fn pass(&mut self, time: Duration) {
        let Some(Output::Unheard(mixer)) = &mut self.output else {
            return;
        };
        let mixer = own(mixer);
        self.left += time.as_secs_f64() * f64::from(mixer.sample_rate());
        let frames = self.left as usize;
        self.left -= frames as f64;
        if mixer.active_voices() == 0 {
            return;
        }
        // Long frames are mixed in parts to keep the buffer small.
        let mut left = frames;
        while left > 0 {
            let part = left.min(4800);
            left -= part;
            let Ok(samples) = mixer.render(part) else {
                return;
            };
            for frame in samples.chunks_exact(usize::from(mixer.channels()).max(1)) {
                self.peak[0] = self.peak[0].max(frame[0].abs());
                self.peak[1] = self.peak[1].max(frame[frame.len().min(2) - 1].abs());
            }
        }
    }
}

enum Refused {
    File(String),
    Mixer(AudioError),
}

fn group_volume(settings: &SoundSettings, group: &str) -> f32 {
    sane(settings.groups.get(group).copied().unwrap_or(1.0), 0.0, 4.0)
}

fn sane(value: f32, min: f32, max: f32) -> f32 {
    if value.is_finite() {
        value.clamp(min, max)
    } else {
        min
    }
}

/// Quieter with distance, silent from `reach` on.
struct Reach(f32);

impl SpatialModel for Reach {
    fn evaluate(&self, listener: &Listener, emitter: [f32; 3]) -> SpatialGain {
        let linear = SpatialModelKind::Linear {
            min_distance: self.0 * NEAR,
            max_distance: self.0,
        };
        let mut out = evaluate_spatial(listener, emitter, &linear, 1.0);
        out.gain *= out.gain;
        // Something right beside a listener is still heard with both ears,
        // and what is very near is everywhere.
        let near = distance(listener.position, emitter) / (self.0 * NEAR).max(1e-6);
        out.pan *= 0.8 * near.min(1.0);
        out
    }
}

fn distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    a.iter()
        .zip(b)
        .map(|(a, b)| (a - b) * (a - b))
        .sum::<f32>()
        .sqrt()
}

fn spatial((position, reach): ([f32; 3], f32)) -> SpatialConfig {
    SpatialConfig {
        position,
        model: SpatialModelKind::Custom(Arc::new(Reach(reach))),
        multichannel: MultichannelMode::Spatialize,
        ..SpatialConfig::default()
    }
}

/// Where the game is heard from, and whether it is flat: then how far
/// something is in front of the camera doesn't matter.
#[allow(clippy::type_complexity)]
fn ears(
    listeners: &Query<
        (Entity, &GlobalTransform, &InLevel),
        (With<SoundListener>, Without<Elsewhere>),
    >,
    cameras: &Query<(Entity, &Camera, &GlobalTransform, &InLevel), Without<Elsewhere>>,
    drawn: Option<&DrawnTransforms>,
    level: InLevel,
) -> (Listener, bool) {
    let camera = cameras
        .iter()
        .filter(|(_, c, _, l)| c.active && **l == level)
        .min_by_key(|(e, c, _, _)| (c.order, *e));
    let flat =
        camera.is_some_and(|(_, c, _, _)| matches!(c.projection, Projection::Orthographic { .. }));
    let own = listeners.iter().filter(|(_, _, l)| **l == level);
    let own = own.map(|(e, g, _)| (e, g)).min_by_key(|(e, _)| *e);
    let Some((entity, global)) = own.or(camera.map(|(e, _, g, _)| (e, g))) else {
        return (Listener::default(), flat);
    };
    let at = drawn.map_or(*global, |d| d.get(entity, global)).0;
    let (_, turn, position) = at.to_scale_rotation_translation();
    if !position.is_finite() || !turn.is_finite() {
        return (Listener::default(), flat);
    }
    let listener = Listener {
        position: position.to_array(),
        forward: (turn * quasar_math::Vec3::NEG_Z).to_array(),
        up: (turn * quasar_math::Vec3::Y).to_array(),
    };
    (listener, flat)
}

#[allow(clippy::too_many_arguments)]
#[allow(clippy::type_complexity)]
fn play(
    mut commands: Commands,
    mut sounds: ResMut<Sounds>,
    settings: Res<SoundSettings>,
    root: Res<AssetRoot>,
    clock: Res<Clock>,
    time: Res<FrameTime>,
    window: Option<Res<WindowState>>,
    drawn: Option<Res<DrawnTransforms>>,
    viewed: Option<Res<ViewedLevel>>,
    mut entities: Query<(
        Entity,
        &Sound,
        &mut SoundState,
        Option<&GlobalTransform>,
        Option<&InLevel>,
    )>,
    listeners: Query<
        (Entity, &GlobalTransform, &InLevel),
        (With<SoundListener>, Without<Elsewhere>),
    >,
    cameras: Query<(Entity, &Camera, &GlobalTransform, &InLevel), Without<Elsewhere>>,
) {
    let sounds = &mut *sounds;
    if entities.is_empty() && sounds.output.is_none() {
        return;
    }
    let drawn = drawn.as_deref();
    sounds.pass(time.delta);
    if !entities.is_empty() {
        sounds.listen(window.is_some_and(|w| w.drawable));
    }
    sounds.output.get_or_insert_with(Output::unheard);
    // Sounds whose entity is gone.
    let Sounds { voices, output, .. } = &mut *sounds;
    if let Some(output) = output {
        voices.retain(|entity, voice| {
            let there = entities.contains(*entity);
            if !there {
                output.stop(&voice.handle);
            }
            there
        });
    }
    let viewed = viewed.map_or_else(ViewedLevel::default, |v| *v);
    let (listener, flat) = ears(&listeners, &cameras, drawn, viewed.level());
    // Fails only while the output is too busy; tried again next frame.
    let _ = sounds.settle(&settings, listener);
    let frozen = clock.is_frozen();

    for (entity, sound, mut state, global, level) in &mut entities {
        if state.bypass_change_detection().take_restart()
            && let Some(old) = sounds.voices.remove(&entity)
            && let Some(output) = &mut sounds.output
        {
            output.stop(&old.handle);
        }
        let place = (sound.reach > 0.0 && sound.reach.is_finite())
            .then(|| {
                let global = global.map(|g| drawn.map_or(*g, |d| d.get(entity, g)))?;
                let mut at = global.translation();
                if flat {
                    let forward = quasar_math::Vec3::from_array(listener.forward);
                    let ears = quasar_math::Vec3::from_array(listener.position);
                    at -= forward * (at - ears).dot(forward);
                }
                at.is_finite().then(|| (at.to_array(), sound.reach))
            })
            .flatten();
        let tuning = Tuning {
            // What is elsewhere goes on, but nobody is there to hear it.
            volume: if viewed.shows(level) {
                sane(sound.volume, 0.0, 4.0)
            } else {
                0.0
            },
            pitch: sane(sound.pitch, 0.01, 16.0),
            paused: !sound.playing || (frozen && !sound.while_paused),
            place,
        };
        if let Some(voice) = sounds.voices.get(&entity) {
            let other = voice.file != sound.file
                || voice.looping != sound.looping
                || voice.group != sound.group;
            if other {
                let voice = sounds.voices.remove(&entity);
                if let (Some(voice), Some(output)) = (voice, &mut sounds.output) {
                    output.stop(&voice.handle);
                }
                state.finished = false;
            }
        }
        if let Some(voice) = sounds.voices.get_mut(&entity) {
            let at = voice.handle.position_frames() as f32 / voice.rate;
            match voice.handle.status() {
                VoiceStatus::Finished => {
                    sounds.voices.remove(&entity);
                    state.finished = true;
                    state.time = at;
                }
                // Another sound took its place.
                VoiceStatus::Stopped => {
                    let looping = voice.looping;
                    sounds.voices.remove(&entity);
                    if !looping {
                        state.finished = true;
                    }
                }
                _ => {
                    if state.time != at {
                        state.time = at;
                    }
                    if let Some(output) = &mut sounds.output {
                        let _ = Sounds::tune(output, voice, tuning);
                    }
                }
            }
        } else if !state.finished && !sound.file.is_empty() {
            if tuning.paused {
                // Ready for when it plays.
                if let Err(why) = sounds.file(&root.0, &sound.file) {
                    sounds.problem(&sound.file, why);
                }
                continue;
            }
            match sounds.start(&root.0, sound, tuning, &settings) {
                Ok(voice) => {
                    sounds.problems.remove(&sound.file);
                    sounds.voices.insert(entity, voice);
                }
                Err(Refused::File(why)) => {
                    sounds.problem(&sound.file, why);
                    // An effect that can't be heard is over, so that the
                    // game goes on; anything else waits for its file.
                    if sound.despawn {
                        state.finished = true;
                    }
                }
                Err(Refused::Mixer(AudioError::QueueFull)) => {}
                Err(Refused::Mixer(e)) => {
                    if !sound.looping {
                        state.finished = true;
                    }
                    if !matches!(e, AudioError::VoiceLimit) {
                        sounds.problem(&sound.file, e.to_string());
                    }
                }
            }
        }
        if state.finished && sound.despawn {
            commands.entity(entity).despawn();
        }
    }
}
