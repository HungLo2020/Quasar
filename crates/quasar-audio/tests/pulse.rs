//! Output through a sound server (#194). The test starts a PulseAudio of its
//! own with made-up devices, so it needs `pulseaudio`, `pactl` and `parec`
//! but no sound card:
//!
//! `cargo test -p quasar-audio --test pulse -- --ignored`
#![cfg(all(feature = "native", target_os = "linux"))]

use quasar_audio::*;
use std::{
    io::Read,
    path::Path,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

struct Server(Child);
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
impl Server {
    fn start(directory: &Path, socket: &Path) -> Self {
        let sink = |name: &str, label: &str, map: &str, channels: u8| {
            format!(
                "module-null-sink sink_name={name} rate=48000 channels={channels} \
                 channel_map={map} sink_properties=device.description='{label}'"
            )
        };
        let surround = "front-left,front-right,rear-left,rear-right,front-center,lfe";
        let child = Command::new("pulseaudio")
            .args([
                "-n",
                "--daemonize=no",
                "--exit-idle-time=-1",
                "--use-pid-file=no",
            ])
            .args(["-L", &sink("room", "Living\\ Room", surround, 6)])
            .args([
                "-L",
                &sink("headset", "USB\\ Headset", "front-left,front-right", 2),
            ])
            .args(["-L", "module-rescue-streams"])
            .args([
                "-L",
                &format!(
                    "module-native-protocol-unix auth-anonymous=1 socket={}",
                    socket.display()
                ),
            ])
            .env("XDG_RUNTIME_DIR", directory)
            .env("HOME", directory)
            .stderr(Stdio::null())
            .spawn()
            .expect("this test needs pulseaudio");
        let server = Self(child);
        wait("the server to start", || {
            !AudioBackend::Pulse.devices().unwrap_or_default().is_empty()
        });
        server
    }
}

fn wait(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done() {
        assert!(Instant::now() < deadline, "waited in vain for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn pactl(arguments: &[&str]) {
    let status = Command::new("pactl").args(arguments).status().unwrap();
    assert!(status.success(), "pactl {arguments:?}");
}

/// Loudest sample of each channel that a device plays in half a second.
fn listen<const CHANNELS: usize>(device: &str, map: &str) -> [f32; CHANNELS] {
    let mut recorder = Command::new("parec")
        .args([
            &format!("--device={device}.monitor"),
            "--format=float32le",
            "--rate=48000",
        ])
        .args([
            &format!("--channels={CHANNELS}"),
            &format!("--channel-map={map}"),
        ])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut bytes = vec![0; 24_000 * CHANNELS * 4];
    recorder
        .stdout
        .take()
        .unwrap()
        .read_exact(&mut bytes)
        .unwrap();
    let _ = recorder.kill();
    let _ = recorder.wait();
    let mut peaks = [0.0f32; CHANNELS];
    for frame in bytes.chunks_exact(CHANNELS * 4) {
        for (peak, sample) in peaks.iter_mut().zip(frame.as_chunks::<4>().0) {
            *peak = peak.max(f32::from_le_bytes(*sample).abs());
        }
    }
    peaks
}

fn tone() -> (Clip, PlaybackConfig) {
    let samples = (0..48_000).map(|n| (n as f32 * 0.05).sin() * 0.5).collect();
    let config = PlaybackConfig {
        looping: LoopMode::Whole,
        ..Default::default()
    };
    (
        Clip::from_samples(samples, 1, 48_000, "tone").unwrap(),
        config,
    )
}

#[test]
#[ignore = "needs pulseaudio, pactl and parec"]
fn plays_on_and_follows_the_sound_servers_devices() {
    let directory = tempfile::tempdir().unwrap();
    let socket = directory.path().join("sound");
    // SAFETY: the only test of this program, before it starts threads.
    unsafe { std::env::set_var("PULSE_SERVER", format!("unix:{}", socket.display())) };
    let pulse = AudioBackend::Pulse;
    let config = || EngineConfig {
        backend: pulse,
        ..Default::default()
    };

    // Without a server there is an error or nothing, not a crash or a wait.
    assert!(pulse.devices().is_err());
    assert_eq!(pulse.default_device(), None);
    assert!(AudioEngine::open(None, config()).is_err());

    let server = Server::start(directory.path(), &socket);
    pactl(&["set-default-sink", "room"]);
    let devices = AudioEngine::devices().unwrap();
    let named = |name: &str| devices.iter().find(|device| device.is_named(name)).unwrap();
    assert_eq!(devices.len(), 2);
    assert_eq!(named("Living Room").id, "room");
    assert_eq!(named("headset").name, "USB Headset");
    assert_eq!(AudioEngine::default_device_name().unwrap(), "Living Room");
    let started = Instant::now();
    for _ in 0..100 {
        AudioEngine::default_device();
    }
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "too slow to poll"
    );

    // The default device has six speakers, and a sound at the back left
    // comes from the one there.
    let engine = AudioEngine::open(None, EngineConfig::default()).unwrap();
    assert_eq!(engine.backend(), pulse);
    assert_eq!(engine.device_name(), Some("Living Room"));
    assert_eq!(engine.diagnostics().channels, 6);
    let (clip, playback) = tone();
    let spatial = Some(SpatialConfig {
        position: [-0.94, 0.0, 0.342],
        model: SpatialModelKind::None,
        ..Default::default()
    });
    let voice = engine
        .play(
            clip,
            PlaybackConfig {
                spatial,
                ..playback
            },
        )
        .unwrap();
    wait("the voice to play", || voice.position_frames() > 9_600);
    let map = "front-left,front-right,front-center,lfe,rear-left,rear-right";
    let [_, _, _, _, back_left, back_right] = listen("room", map);
    assert!((back_left - 0.5).abs() < 0.02, "{back_left}");
    assert!(back_right < 0.01);
    assert!(engine.current_device().unwrap().is_named("room"));
    assert!(!engine.device_lost());
    drop(engine);

    // A named device, which is then unplugged: the server moves the sound,
    // and reopening falls back to the default until it is back.
    let engine = AudioEngine::open(Some("USB Headset"), config()).unwrap();
    assert_eq!(engine.device().id, "headset");
    assert_eq!(engine.diagnostics().channels, 2);
    let (clip, playback) = tone();
    let voice = engine.play(clip, playback).unwrap();
    wait("the voice to play", || voice.position_frames() > 9_600);
    let [left, right] = listen("headset", "front-left,front-right");
    assert!((left - 0.5).abs() < 0.02 && (right - 0.5).abs() < 0.02);
    pactl(&["unload-module", "module-null-sink"]);
    pactl(&[
        "load-module",
        "module-null-sink",
        "sink_name=speakers",
        "sink_properties=device.description=Speakers",
    ]);
    wait("the device to go", || {
        engine.device_lost()
            || engine
                .current_device()
                .is_none_or(|device| device.id == "speakers")
    });
    assert_eq!(AudioEngine::default_device_name().unwrap(), "Speakers");
    assert!(matches!(
        AudioEngine::open(Some("USB Headset"), config()),
        Err(AudioError::NotFound)
    ));
    let engine = engine.reopen().unwrap();
    assert_eq!(engine.device_name(), Some("Speakers"));
    assert_eq!(engine.requested_device(), Some("USB Headset"));

    // The server itself goes.
    drop(server);
    wait("the loss", || engine.device_lost());
    assert!(engine.diagnostics().error.is_some());
    assert_eq!(pulse.default_device(), None);
}
