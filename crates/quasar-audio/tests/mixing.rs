//! Block mixing, gain ramps, resamplers and the limiter (#192), and output
//! to surround speakers (#194).
use quasar_audio::*;
use std::{
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

const RATE: u32 = 48_000;

fn clip(samples: Vec<f32>) -> Clip {
    Clip::from_samples(samples, 1, RATE, "test").unwrap()
}
fn noise(frames: usize, channels: u16, rate: u32) -> Clip {
    let mut rng = quasar_core::Rng::seed_from_u64(5);
    let samples = (0..frames * channels as usize)
        .map(|_| rng.next_f32() * 0.2 - 0.1)
        .collect();
    Clip::from_samples(samples, channels, rate, "noise").unwrap()
}
fn channel(output: &[f32], channels: usize, index: usize) -> Vec<f32> {
    output
        .iter()
        .skip(index)
        .step_by(channels)
        .copied()
        .collect()
}

/// Every resampler, loop, rate and late start gives the same samples however
/// the output is cut into blocks.
#[test]
fn blocks_and_single_frames_give_the_same_samples() {
    let loops = [
        LoopMode::None,
        LoopMode::Whole,
        LoopMode::Region(LoopRegion::new(40, 173).unwrap()),
        LoopMode::Region(LoopRegion::new(40, 42).unwrap()),
    ];
    for resampler in [
        Resampler::Point,
        Resampler::Linear,
        Resampler::Cubic,
        Resampler::Lagrange,
    ] {
        let mixer = || {
            let mut mixer = Mixer::new(MixerConfig {
                resampler,
                ..Default::default()
            })
            .unwrap();
            for (index, looping) in loops.into_iter().enumerate() {
                for (pitch, rate, channels) in [
                    (1.0, RATE, 1),
                    (0.37, RATE, 2),
                    (1.0, 44_100, 1),
                    (9.7, RATE, 1),
                ] {
                    mixer
                        .play_at(
                            noise(1500, channels, rate),
                            PlaybackConfig {
                                pitch,
                                looping,
                                pan: 0.3,
                                ..Default::default()
                            },
                            index as u64 * 311,
                        )
                        .unwrap();
                }
            }
            mixer
        };
        let whole = mixer().render(4000).unwrap();
        let mut single = mixer();
        let mut frames = Vec::new();
        for _ in 0..4000 {
            let mut frame = [0.0; 2];
            single.next_frame(&mut frame).unwrap();
            frames.extend(frame);
        }
        assert!(whole == frames, "{resampler:?} differs by block size");
        assert!(whole.iter().any(|sample| *sample != 0.0));
        assert_eq!(single.frame(), 4000);
    }
}

#[test]
fn lagrange_follows_a_cubic_curve_exactly() {
    let curve = |x: f32| 0.3 + 0.01 * x - 0.002 * x * x + 0.00006 * x * x * x;
    let source = clip((0..30).map(|x| curve(x as f32)).collect());
    let worst = |resampler| {
        let mut mixer = Mixer::new(MixerConfig {
            resampler,
            ..Default::default()
        })
        .unwrap();
        let config = PlaybackConfig {
            pitch: 0.25,
            ..Default::default()
        };
        mixer.play(source.clone(), config).unwrap();
        let output = channel(&mixer.render(100).unwrap(), 2, 0);
        (4..100)
            .map(|n| (output[n] - curve(n as f32 * 0.25)).abs())
            .fold(0.0, f32::max)
    };
    assert!(worst(Resampler::Lagrange) < 1e-6);
    assert!(worst(Resampler::Linear) > 1e-4);
}

#[test]
fn streams_use_the_configured_resampler() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("test-data/tone.ogg");
    let decoded = Clip::load(&path).unwrap();
    let render = |resampler, stream: bool| {
        let mut mixer = Mixer::new(MixerConfig {
            sample_rate: 44_100,
            resampler,
            ..Default::default()
        })
        .unwrap();
        let source = if stream {
            SoundSource::Stream(StreamSource::from_path(&path).unwrap())
        } else {
            SoundSource::Clip(decoded.clone())
        };
        mixer.play(source, PlaybackConfig::default()).unwrap();
        // The decoder runs on its own thread: wait for it before each part.
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut output = Vec::new();
        while output.len() < 2 * 2048 {
            std::thread::sleep(Duration::from_millis(20));
            output.extend(mixer.render(256).unwrap());
            assert!(Instant::now() < deadline);
        }
        assert_eq!(mixer.diagnostics().underruns, 0);
        output
    };
    for resampler in [Resampler::Point, Resampler::Linear, Resampler::Lagrange] {
        let (stream, clip) = (render(resampler, true), render(resampler, false));
        let worst = stream
            .iter()
            .zip(&clip)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0, f32::max);
        assert!(worst < 1e-4, "{resampler:?} streams differ by {worst}");
    }
}

fn ramped(frames: u32) -> Mixer {
    Mixer::new(MixerConfig {
        gain_ramp_frames: frames,
        ..Default::default()
    })
    .unwrap()
}

/// The largest step between neighbouring frames.
fn jump(samples: &[f32]) -> f32 {
    samples
        .windows(2)
        .map(|pair| (pair[1] - pair[0]).abs())
        .fold(0.0, f32::max)
}

#[test]
fn gains_move_in_a_straight_line() {
    let mut mixer = ramped(64);
    let voice = mixer
        .play(clip(vec![0.5; 10_000]), PlaybackConfig::default())
        .unwrap();
    // A voice starts at its gain.
    assert_eq!(mixer.render(1).unwrap(), [0.5, 0.5]);
    mixer.set_voice_volume(&voice, 0.0).unwrap();
    let mut output = channel(&mixer.render(10).unwrap(), 2, 0);
    // The ramp carries on across blocks.
    output.extend(channel(&mixer.render(90).unwrap(), 2, 0));
    for (index, sample) in output.iter().enumerate() {
        let expected = 0.5 * (1.0 - (index + 1) as f32 / 64.0).max(0.0);
        assert!((sample - expected).abs() < 1e-5, "frame {index}: {sample}");
    }
    // Every other gain does the same.
    let step = 0.5 / 64.0 + 1e-5;
    let bus = mixer.create_bus("bus", 1.0, 0).unwrap();
    let config = PlaybackConfig {
        bus,
        ..Default::default()
    };
    let voice = mixer.play(clip(vec![0.5; 10_000]), config).unwrap();
    let mut heard = channel(&mixer.render(100).unwrap(), 2, 0);
    for change in 0..6 {
        match change {
            0 => mixer.set_bus_volume(bus, 0.2).unwrap(),
            1 => mixer.set_bus_muted(bus, true).unwrap(),
            2 => mixer.set_bus_muted(bus, false).unwrap(),
            3 => mixer.set_voice_pan(&voice, 1.0).unwrap(),
            4 => mixer.set_muted(true),
            _ => mixer.set_master_volume(0.5).unwrap(),
        }
        heard.extend(channel(&mixer.render(100).unwrap(), 2, 0));
        assert!(jump(&heard) <= step, "change {change} jumped");
    }
}

#[test]
fn stopping_and_pausing_fade_out() {
    let mut mixer = ramped(64);
    let play = |mixer: &mut Mixer| {
        mixer
            .play(clip(vec![0.5; 10_000]), PlaybackConfig::default())
            .unwrap()
    };
    let step = 0.5 / 64.0 + 1e-5;
    let voice = play(&mut mixer);
    let mut heard = channel(&mixer.render(50).unwrap(), 2, 0);

    // Paused, the voice moves on only while it fades, then waits.
    mixer.set_voice_paused(&voice, true);
    assert_eq!(voice.status(), VoiceStatus::Paused);
    heard.extend(channel(&mixer.render(500).unwrap(), 2, 0));
    assert_eq!(voice.position_frames(), 50 + 64);
    mixer.set_voice_paused(&voice, false);
    heard.extend(channel(&mixer.render(100).unwrap(), 2, 0));
    assert_eq!(voice.position_frames(), 50 + 64 + 100);
    assert_eq!(*heard.last().unwrap(), 0.5);

    // The same for the whole mixer, whose clock stops at once.
    let clock = mixer.frame();
    mixer.set_paused(true);
    heard.extend(channel(&mixer.render(100).unwrap(), 2, 0));
    assert_eq!(*heard.last().unwrap(), 0.0);
    assert_eq!(mixer.frame(), clock);
    mixer.set_paused(false);
    heard.extend(channel(&mixer.render(100).unwrap(), 2, 0));

    // A stopped voice is gone for the game while it fades.
    assert!(mixer.stop(&voice));
    assert_eq!(voice.status(), VoiceStatus::Stopped);
    assert_eq!(mixer.active_voices(), 0);
    heard.extend(channel(&mixer.render(100).unwrap(), 2, 0));
    assert_eq!(*heard.last().unwrap(), 0.0);
    assert!(jump(&heard) <= step, "{}", jump(&heard));

    // Without ramps a stop is immediate.
    let mut mixer = ramped(0);
    let voice = play(&mut mixer);
    mixer.render(10).unwrap();
    mixer.stop(&voice);
    assert_eq!(mixer.render(10).unwrap(), vec![0.0; 20]);
}

#[test]
fn the_limiter_keeps_loud_mixes_whole() {
    let config = |limiter| MixerConfig {
        limiter,
        ..Default::default()
    };
    let limit = LimiterConfig {
        ceiling: 0.9,
        ..Default::default()
    };
    let mut rng = quasar_core::Rng::seed_from_u64(3);
    let samples: Vec<f32> = (0..20_000)
        .map(|n| {
            // Quiet, then loud, then quiet.
            let level = if (5_000..9_000).contains(&n) {
                0.9
            } else {
                0.1
            };
            (rng.next_f32() * 2.0 - 1.0) * level
        })
        .collect();
    let render = |limiter| {
        let mut mixer = Mixer::new(config(limiter)).unwrap();
        for _ in 0..3 {
            mixer
                .play(clip(samples.clone()), PlaybackConfig::default())
                .unwrap();
        }
        let output = channel(&mixer.render(20_000).unwrap(), 2, 0);
        (output, mixer.diagnostics(), mixer.latency_frames())
    };
    let (cut, diagnostics, latency) = render(None);
    assert!(diagnostics.clipped_frames > 100);
    assert_eq!(latency, 0);
    assert!(cut.iter().any(|sample| sample.abs() == 1.0));

    let (limited, diagnostics, latency) = render(Some(limit));
    assert_eq!(latency, 48);
    assert_eq!(diagnostics.clipped_frames, 0);
    assert!(diagnostics.peak <= 0.9 + 1e-5, "{}", diagnostics.peak);
    assert!(diagnostics.peak > 0.8);
    // Quiet parts only arrive later.
    for n in 0..4_900 {
        assert!((limited[n + 48] - samples[n] * 3.0).abs() < 1e-6);
    }
    // Loud ones are turned down, not cut: they keep their shape.
    let (mut same, mut a2, mut b2) = (0.0, 0.0, 0.0);
    for n in 5_000..9_000 {
        let (a, b) = (limited[n + 48], samples[n]);
        same += a * b;
        a2 += a * a;
        b2 += b * b;
    }
    let likeness = same / (a2 * b2).sqrt();
    assert!(likeness > 0.99, "{likeness}");

    for bad in [
        LimiterConfig {
            ceiling: 0.0,
            ..Default::default()
        },
        LimiterConfig {
            lookahead_seconds: f32::NAN,
            ..Default::default()
        },
    ] {
        assert!(Mixer::new(config(Some(bad))).is_err());
    }
}

/// Gives each speaker its own gain, and may be negative.
struct Fixed;
impl SpatialModel for Fixed {
    fn evaluate(&self, _: &Listener, _: [f32; 3]) -> SpatialGain {
        unreachable!("the gains replace it")
    }
    fn channel_gains(&self, _: &Listener, _: [f32; 3]) -> Option<[f32; 2]> {
        Some([1.0, -0.25])
    }
    fn speaker_gains(
        &self,
        _: &Listener,
        _: [f32; 3],
        layout: ChannelLayout,
        gains: &mut [f32],
    ) -> bool {
        assert_eq!(gains.len(), layout.channels());
        if layout.is_surround() {
            for (index, gain) in gains.iter_mut().enumerate() {
                *gain = index as f32 * -0.5;
            }
        }
        layout.is_surround()
    }
}

fn play_at(channels: u16, source: Clip, position: [f32; 3], model: SpatialModelKind) -> Vec<f32> {
    let mut mixer = Mixer::new(MixerConfig {
        channels,
        ..Default::default()
    })
    .unwrap();
    assert_eq!(mixer.layout().channels(), channels as usize);
    let config = PlaybackConfig {
        spatial: Some(SpatialConfig {
            position,
            model,
            ..Default::default()
        }),
        ..Default::default()
    };
    mixer.play(source, config).unwrap();
    mixer.render(1).unwrap()
}

#[test]
fn models_choose_a_gain_for_every_speaker() {
    let model = || SpatialModelKind::Custom(Arc::new(Fixed));
    let source = || clip(vec![0.2; 4]);
    assert_eq!(play_at(2, source(), [0.0; 3], model()), [0.2, -0.05]);
    let quad = play_at(4, source(), [0.0; 3], model());
    for (index, sample) in quad.iter().enumerate() {
        assert!((sample + index as f32 * 0.1).abs() < 1e-6, "{quad:?}");
    }
}

#[test]
fn surround_speakers_play_what_is_near_them() {
    let at = |channels, position| {
        play_at(
            channels,
            clip(vec![0.5; 4]),
            position,
            SpatialModelKind::None,
        )
    };
    let loudest = |output: &[f32]| {
        (0..output.len())
            .max_by(|a, b| output[*a].total_cmp(&output[*b]))
            .unwrap()
    };
    // The listener looks along -Z with +X to the right.
    let left_front = [-0.5, 0.0, -0.866];
    let right_back = [0.9, 0.0, 1.0];
    for (channels, front, back) in [(4, 0, 3), (6, 0, 5), (8, 0, 5)] {
        assert_eq!(loudest(&at(channels, left_front)), front);
        assert_eq!(loudest(&at(channels, right_back)), back);
    }
    assert_eq!(loudest(&at(6, [0.0, 0.0, -1.0])), 2);
    assert_eq!(loudest(&at(8, [-3.0, 0.0, 0.0])), 6);
    // The power stays the same in every direction, and the LFE stays silent.
    for channels in [4u16, 6, 8] {
        let lfe = ChannelLayout::from_channels(channels).unwrap().lfe();
        for step in 0..50 {
            let angle = step as f32 * 0.7;
            let output = at(
                channels,
                [angle.sin(), (step as f32 * 0.9).sin(), angle.cos()],
            );
            let power: f32 = output.iter().map(|sample| sample * sample).sum();
            assert!((power - 0.25).abs() < 1e-4, "{output:?}");
            assert!(lfe.is_none_or(|lfe| output[lfe] == 0.0));
        }
        // At the listener it comes from everywhere.
        let output = at(channels, [0.0; 3]);
        let silent = output.iter().filter(|sample| **sample == 0.0).count();
        assert_eq!(silent, usize::from(lfe.is_some()));
    }
    // Music without a position keeps to the front pair.
    let mut mixer = Mixer::new(MixerConfig {
        channels: 6,
        ..Default::default()
    })
    .unwrap();
    let stereo = Clip::from_samples(vec![0.4, -0.2], 2, RATE, "stereo").unwrap();
    mixer.play(stereo, PlaybackConfig::default()).unwrap();
    assert_eq!(mixer.render(1).unwrap(), [0.4, -0.2, 0.0, 0.0, 0.0, 0.0]);
    for channels in [0, 3, 5, 7, 9] {
        let config = MixerConfig {
            channels,
            ..Default::default()
        };
        assert!(matches!(
            Mixer::new(config),
            Err(AudioError::Unsupported(_))
        ));
    }
}

#[test]
fn a_loud_mono_sound_is_not_cut_on_mono_output() {
    let mut mixer = Mixer::new(MixerConfig {
        channels: 1,
        ..Default::default()
    })
    .unwrap();
    mixer
        .play(clip(vec![0.8; 4]), PlaybackConfig::default())
        .unwrap();
    assert_eq!(mixer.render(2).unwrap(), [0.8, 0.8]);
    assert_eq!(mixer.diagnostics().clipped_frames, 0);
}

#[test]
fn a_reach_ends_softly_and_wraps_around_who_is_near() {
    use quasar_audio::{Listener, Reach, SpatialModel};
    let at = |x: f32| Reach(20.0).evaluate(&Listener::default(), [x, 0.0, 0.0]);
    let seen = [0.0, 0.5, 1.0, 10.5, 20.0, 50.0].map(|x| (at(x).gain, at(x).pan));
    let wanted = [
        (1.0, 0.0),
        (1.0, 0.4),
        (1.0, 0.8),
        (0.25, 0.8),
        (0.0, 0.8),
        (0.0, 0.8),
    ];
    for (seen, wanted) in seen.iter().zip(wanted) {
        let same = (seen.0 - wanted.0).abs() < 1e-5 && (seen.1 - wanted.1).abs() < 1e-5;
        assert!(same, "{seen:?} {wanted:?}");
    }
}
