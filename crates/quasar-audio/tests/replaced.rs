//! Streams whose file is replaced while they are in use.

use quasar_audio::{
    Clip, LoopMode, LoopRegion, Mixer, MixerConfig, PlaybackConfig, StreamSource, VoiceHandle,
};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

const TONE: &[u8] = include_bytes!("../test-data/tone.ogg");

/// The same Ogg file with another sample rate in its header.
fn at_rate(rate: u32) -> Vec<u8> {
    let mut file = TONE.to_vec();
    // The first page: 27 bytes, its segment table, and the Vorbis header with
    // the rate after a type, "vorbis", a version and the channels.
    let body = 27 + usize::from(file[26]);
    let end = body
        + file[27..body]
            .iter()
            .map(|&n| usize::from(n))
            .sum::<usize>();
    assert_eq!(&file[body + 1..body + 7], b"vorbis");
    file[body + 12..body + 16].copy_from_slice(&rate.to_le_bytes());
    file[22..26].fill(0);
    let sum = file[..end].iter().fold(0, |sum, &byte| {
        (0..8).fold(sum ^ (u32::from(byte) << 24), |sum: u32, _| {
            (sum << 1) ^ if sum >> 31 == 1 { 0x04c1_1db7 } else { 0 }
        })
    });
    file[22..26].copy_from_slice(&sum.to_le_bytes());
    file
}

struct File(tempfile::TempDir);
impl File {
    fn new() -> Self {
        let file = Self(tempfile::tempdir().unwrap());
        file.write(TONE);
        file
    }
    fn path(&self) -> PathBuf {
        self.0.path().join("tone.ogg")
    }
    fn write(&self, bytes: &[u8]) {
        // In one step: who reads the old file goes on with it.
        let new = self.0.path().join("new");
        std::fs::write(&new, bytes).unwrap();
        std::fs::rename(new, self.path()).unwrap();
    }
}

fn play(source: &StreamSource, looping: LoopMode) -> (Mixer, VoiceHandle) {
    let mut mixer = Mixer::new(MixerConfig::default()).unwrap();
    let config = PlaybackConfig {
        looping,
        ..Default::default()
    };
    let voice = mixer.play_stream(source.clone(), config).unwrap();
    (mixer, voice)
}

/// Renders until the voice ends or has played `frames`.
fn render(mixer: &mut Mixer, voice: &VoiceHandle, frames: u64) {
    let start = Instant::now();
    while voice.is_active() && voice.position_frames() < frames {
        assert!(start.elapsed() < Duration::from_secs(20));
        mixer.render(256).unwrap();
        std::thread::yield_now();
    }
}

fn assert_refused(mixer: &Mixer, voice: &VoiceHandle, new_rate: u32) {
    assert!(!voice.is_active());
    let error = voice.error().unwrap();
    assert!(error.contains("the file was replaced"), "{error}");
    assert!(error.contains(&format!("at {new_rate} Hz now")), "{error}");
    assert_eq!(mixer.diagnostics().decode_errors, 1);
}

#[test]
fn a_file_replaced_before_it_plays_must_keep_its_rate() {
    let file = File::new();
    let source = StreamSource::from_path(file.path()).unwrap();
    let new_rate = source.sample_rate() / 2;
    file.write(&at_rate(new_rate));
    let (mut mixer, voice) = play(&source, LoopMode::None);
    render(&mut mixer, &voice, u64::MAX);
    assert_refused(&mixer, &voice, new_rate);
    assert_eq!(voice.position_frames(), 0);

    // A new source plays it, and the old one plays its own format again.
    let new = StreamSource::from_path(file.path()).unwrap();
    assert_eq!(new.sample_rate(), new_rate);
    let (mut mixer, voice) = play(&new, LoopMode::None);
    render(&mut mixer, &voice, u64::MAX);
    assert_eq!(voice.error(), None);
    file.write(TONE);
    let (mut mixer, voice) = play(&source, LoopMode::None);
    render(&mut mixer, &voice, u64::MAX);
    assert_eq!(
        (voice.error(), mixer.diagnostics().decode_errors),
        (None, 0)
    );
}

#[test]
fn a_file_replaced_while_it_loops_must_keep_its_rate() {
    let length = Clip::from_bytes(TONE, None, "tone").unwrap().frames();
    let region = LoopMode::Region(LoopRegion::new(length / 4, length / 2).unwrap());
    for looping in [LoopMode::Whole, region] {
        let file = File::new();
        let source = StreamSource::from_path(file.path()).unwrap();
        let (mut mixer, voice) = play(&source, looping);
        // The same file, and one with the same format, loop on.
        render(&mut mixer, &voice, 1);
        file.write(TONE);
        render(&mut mixer, &voice, length * 4);
        assert!(voice.is_active() && voice.error().is_none());
        let new_rate = source.sample_rate() + 1000;
        file.write(&at_rate(new_rate));
        render(&mut mixer, &voice, u64::MAX);
        assert_refused(&mixer, &voice, new_rate);
    }
}

#[test]
fn a_sound_in_memory_never_changes() {
    let length = Clip::from_bytes(TONE, None, "tone").unwrap().frames();
    let source = StreamSource::from_bytes(TONE, "tone").unwrap();
    let (mut mixer, voice) = play(&source, LoopMode::Whole);
    render(&mut mixer, &voice, length * 3);
    assert!(voice.is_active() && voice.error().is_none());
}
