//! `AudioEngine` on the silent output. Needs no device, no sound library and
//! no `native` feature.

use quasar_audio::{
    AudioBackend, AudioEngine, AudioError, Clip, EngineConfig, PlaybackConfig, ProceduralSource,
    SoundSource, SpatialConfig, StreamSource, VoiceHandle, VoiceStatus,
};
use std::{
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

const RATE: u32 = 48_000;

fn tone(frames: usize) -> Clip {
    Clip::from_samples(vec![0.25; frames], 1, RATE, "tone").unwrap()
}

fn wait(what: &str, done: impl Fn() -> bool) -> Duration {
    let start = Instant::now();
    while !done() {
        assert!(start.elapsed() < Duration::from_secs(20), "waiting: {what}");
        std::thread::sleep(Duration::from_millis(1));
    }
    start.elapsed()
}

fn wait_finished(voice: &VoiceHandle) -> Duration {
    wait("voice ends", || voice.status() == VoiceStatus::Finished)
}

/// Never early. How late depends on how busy the machine is.
fn assert_paced(took: Duration, seconds: f64) {
    let took = took.as_secs_f64();
    assert!(
        took > seconds - 0.03 && took < seconds + 1.0,
        "{took} s instead of {seconds} s"
    );
}

#[test]
fn a_one_second_clip_takes_a_second() {
    let engine = AudioEngine::silent(EngineConfig::default()).unwrap();
    assert!(engine.is_silent());
    assert_eq!(engine.backend(), AudioBackend::Silent);
    assert_eq!(engine.current_device().as_ref(), Some(engine.device()));
    let voice = engine
        .play(tone(RATE as usize), PlaybackConfig::default())
        .unwrap();
    assert_paced(wait_finished(&voice), 1.0);
    wait("counters", || {
        engine.diagnostics().mixer.voices_finished == 1
    });
    let diagnostics = engine.diagnostics();
    assert_eq!((diagnostics.sample_rate, diagnostics.channels), (RATE, 2));
    assert_eq!(diagnostics.buffered_seconds(), Some(0.01));
    assert_eq!(diagnostics.mixer.underruns, 0);
    assert!(!diagnostics.device_lost && diagnostics.error.is_none());
}

#[test]
fn the_format_asked_for_is_used() {
    let engine = AudioEngine::silent(EngineConfig {
        sample_rate: Some(44_100),
        channels: Some(6),
        buffer_frames: Some(1000),
        ..Default::default()
    })
    .unwrap();
    let diagnostics = engine.diagnostics();
    assert_eq!((diagnostics.sample_rate, diagnostics.channels), (44_100, 6));
    assert_eq!(diagnostics.buffer_frames, Some(1000));
    let start = Instant::now();
    wait("frames", || engine.diagnostics().mixer.frame >= 22_050);
    assert_paced(start.elapsed(), 0.5);
    assert!(matches!(
        AudioEngine::silent(EngineConfig {
            channels: Some(5),
            ..Default::default()
        }),
        Err(AudioError::Unsupported(_))
    ));
}

#[test]
fn streams_are_read_at_real_speed() {
    let bytes: &[u8] = include_bytes!("../test-data/tone.ogg");
    let clip = Clip::from_bytes(bytes, None, "tone").unwrap();
    let seconds = clip.duration_seconds();
    let engine = AudioEngine::silent(EngineConfig::default()).unwrap();
    let stream = StreamSource::from_bytes(bytes, "tone").unwrap();
    let voice = engine
        .play_stream(stream, PlaybackConfig::default())
        .unwrap();
    assert_paced(wait_finished(&voice), seconds);
    assert_eq!(engine.diagnostics().mixer.decode_errors, 0);
}

/// Counts the frames it is asked for.
struct Counter(Arc<AtomicU64>);
impl ProceduralSource for Counter {
    fn sample_rate(&self) -> u32 {
        RATE
    }
    fn channels(&self) -> u16 {
        1
    }
    fn next_frame(&mut self, output: &mut [f32]) -> bool {
        self.0.fetch_add(1, Ordering::Relaxed);
        output.fill(0.0);
        true
    }
}

#[test]
fn pausing_scheduling_buses_and_places_work_as_on_a_device() {
    let engine = AudioEngine::silent(EngineConfig::default()).unwrap();
    let frame = || engine.diagnostics().mixer.frame;
    // A voice that starts later is not read before its frame.
    let read = Arc::new(AtomicU64::new(0));
    let start = frame() + u64::from(RATE) / 4;
    let later = engine
        .play_at(
            SoundSource::Procedural(Box::new(Counter(read.clone()))),
            PlaybackConfig::default(),
            start,
        )
        .unwrap();
    wait("a little", || frame() > start - u64::from(RATE) / 8);
    if frame() < start {
        assert_eq!(read.load(Ordering::Relaxed), 0);
    }
    wait("scheduled voice", || {
        frame() >= start + u64::from(RATE) / 10
    });
    let heard = read.load(Ordering::Relaxed);
    assert!(heard >= u64::from(RATE) / 10, "{heard}");
    assert_eq!(engine.diagnostics().mixer.late_starts, 0);
    engine.stop(&later).unwrap();
    wait("stop", || later.status() == VoiceStatus::Stopped);

    // A paused voice waits, on a bus and with a place in the world.
    let bus = engine.create_bus("sfx", 0.5, 1).unwrap();
    let config = PlaybackConfig {
        bus,
        spatial: Some(SpatialConfig::default()),
        ..Default::default()
    };
    let voice = engine.play(tone(4_800), config).unwrap();
    engine.set_voice_paused(&voice, true).unwrap();
    std::thread::sleep(Duration::from_millis(300));
    assert!(voice.is_active());
    engine.set_voice_paused(&voice, false).unwrap();
    wait_finished(&voice);

    // So does everything while the whole mixer is paused.
    engine.set_paused(true).unwrap();
    std::thread::sleep(Duration::from_millis(100));
    let stopped = frame();
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(frame(), stopped);
    engine.set_paused(false).unwrap();
    wait("resumed", || frame() > stopped);
    assert_eq!(engine.diagnostics().command_errors, 0);
}

/// A generator with a bug.
struct Broken;
impl ProceduralSource for Broken {
    fn sample_rate(&self) -> u32 {
        RATE
    }
    fn channels(&self) -> u16 {
        1
    }
    fn next_frame(&mut self, _: &mut [f32]) -> bool {
        panic!("a bug in a generator")
    }
}

#[test]
fn playing_after_the_audio_thread_ended_is_an_error() {
    let engine = AudioEngine::silent(EngineConfig::default()).unwrap();
    engine
        .play(
            SoundSource::Procedural(Box::new(Broken)),
            PlaybackConfig::default(),
        )
        .unwrap();
    wait("the thread ends", || engine.set_muted(false).is_err());
    assert!(matches!(
        engine.play(tone(8), PlaybackConfig::default()),
        Err(AudioError::DeviceLost(_))
    ));
}

#[test]
fn a_missing_device_can_fall_back_to_silence() {
    // PulseAudio is asked for by name, and no machine has this device.
    let config = EngineConfig {
        backend: AudioBackend::Pulse,
        ..Default::default()
    };
    let missing = Some("__quasar_audio_missing_device__");
    assert!(AudioEngine::open(missing, config.clone()).is_err());
    let config = EngineConfig {
        silent_fallback: true,
        ..config
    };
    // `open` never falls back; that would hide the reason.
    assert!(AudioEngine::open(missing, config.clone()).is_err());
    let mut engine = AudioEngine::open_or_default(missing, config).unwrap();
    for _ in 0..2 {
        // On a machine with PulseAudio its default device plays instead.
        assert!(matches!(
            engine.backend(),
            AudioBackend::Silent | AudioBackend::Pulse
        ));
        assert_eq!(engine.requested_device(), missing);
        let voice = engine.play(tone(480), PlaybackConfig::default()).unwrap();
        wait_finished(&voice);
        engine = engine.reopen().unwrap();
    }
}
