//! One file of each format, whole and damaged. The files hold a quarter of a
//! second at 48 kHz: 440 Hz at half volume on the left, 1000 Hz at a quarter
//! on the right.
#![cfg_attr(
    not(any(feature = "mp3", feature = "flac", feature = "aac")),
    allow(dead_code)
)]
use quasar_audio::{
    AudioFormat, Clip, Mixer, MixerConfig, PlaybackConfig, SoundSource, StreamSource,
};
use std::time::Duration;

const FRAMES: usize = 12_000;

/// How loud one frequency is in a channel.
fn volume(clip: &Clip, channel: usize, hertz: f32) -> f32 {
    let samples: Vec<f32> = (clip.samples().iter().skip(channel).step_by(2))
        .copied()
        .collect();
    let (mut a, mut b) = (0.0, 0.0);
    for (i, sample) in samples.iter().enumerate() {
        let angle = std::f32::consts::TAU * hertz * i as f32 / 48_000.0;
        a += sample * angle.sin();
        b += sample * angle.cos();
    }
    2.0 * a.hypot(b) / FRAMES as f32
}

/// The sound is right, and is as long as it was before it was packed, but
/// for `extra` frames that a format without a length adds.
fn check(file: &[u8], format: AudioFormat, extra: usize) {
    assert_eq!(AudioFormat::detect(&file[..64]), Some(format));
    let clip = Clip::from_bytes(file, None, "tone").unwrap();
    assert_eq!((clip.channels(), clip.sample_rate()), (2, 48_000));
    assert_eq!(clip.frames() as usize, FRAMES + extra);
    for (channel, hertz, wanted) in [(0, 440.0, 0.5), (1, 1000.0, 0.25), (0, 1000.0, 0.0)] {
        let got = volume(&clip, channel, hertz);
        assert!((got - wanted).abs() < 0.04, "{hertz} Hz at {got}");
    }
}

/// Files cut short, and with bytes changed: an error or some sound, but no
/// crash and no endless loop.
fn damage(file: &[u8]) {
    for end in (0..file.len()).step_by(7) {
        let _ = Clip::from_bytes(&file[..end], None, "cut");
    }
    assert!(Clip::from_bytes(&file[..60], None, "cut").is_err());
    let mut broken = file.to_vec();
    for at in 0..file.len() {
        // Headers matter most, and are short.
        if at > 400 && at % 41 != 0 {
            continue;
        }
        for change in [0x01, 0x80, 0xff] {
            broken[at] ^= change;
            let _ = Clip::from_bytes(&broken, None, "broken");
            broken[at] ^= change;
        }
    }
}

#[cfg(feature = "mp3")]
#[test]
fn mp3() {
    let file = include_bytes!("files/tone.mp3");
    check(file, AudioFormat::Mp3, 0);
    damage(file);
}

#[cfg(feature = "flac")]
#[test]
fn flac() {
    let file = include_bytes!("files/tone.flac");
    check(file, AudioFormat::Flac, 0);
    damage(file);
}

#[cfg(feature = "aac")]
#[test]
fn aac_alone_and_in_mp4() {
    // AAC comes in blocks of 1024 frames, the first of them silent.
    let extra = 13 * 1024 - FRAMES;
    let file = include_bytes!("files/tone.m4a");
    check(file, AudioFormat::Aac, extra);
    damage(file);
    let file = include_bytes!("files/tone.aac");
    check(file, AudioFormat::Aac, extra);
    damage(file);
}

/// What a listener hears of a sound.
fn play(source: SoundSource) -> Vec<f32> {
    let config = MixerConfig {
        sample_rate: 48_000,
        ..Default::default()
    };
    let mut mixer = Mixer::new(config).unwrap();
    mixer.play(source, PlaybackConfig::default()).unwrap();
    let mut output = Vec::new();
    while output.len() < 2 * FRAMES {
        // A stream is decoded on a thread of its own: give it time.
        std::thread::sleep(Duration::from_millis(10));
        output.extend(mixer.render(256).unwrap());
    }
    assert_eq!(mixer.diagnostics().underruns, 0);
    output
}

/// A stream plays the same sound as the clip.
#[test]
fn streams_play_every_format() {
    let files: [(AudioFormat, &[u8]); 4] = [
        (AudioFormat::Mp3, include_bytes!("files/tone.mp3")),
        (AudioFormat::Flac, include_bytes!("files/tone.flac")),
        (AudioFormat::Aac, include_bytes!("files/tone.m4a")),
        (AudioFormat::Aac, include_bytes!("files/tone.aac")),
    ];
    for (format, file) in files {
        let stream = StreamSource::from_bytes(file, "tone");
        if !format.is_enabled() {
            assert!(stream.is_err());
            continue;
        }
        let stream = stream.unwrap();
        assert_eq!((stream.channels(), stream.sample_rate()), (2, 48_000));
        let clip = Clip::from_bytes(file, None, "tone").unwrap();
        let (whole, streamed) = (play(clip.into()), play(SoundSource::Stream(stream)));
        assert!(whole.iter().any(|sample| sample.abs() > 0.4));
        assert!(whole == streamed, "{format:?}");
    }
}

#[test]
fn formats_that_are_off_say_which_feature_plays_them() {
    assert!(AudioFormat::Wav.is_enabled() && AudioFormat::Ogg.is_enabled());
    if !AudioFormat::Mp3.is_enabled() {
        let error = Clip::from_bytes(include_bytes!("files/tone.mp3"), None, "tone").unwrap_err();
        assert!(error.to_string().contains("`mp3`"), "{error}");
    }
    assert_eq!(AudioFormat::detect(b"hello, this is text"), None);
}
