//! The block hook for spatial models and the built-in HRTF (#193).
use quasar_audio::*;
use std::{any::Any, sync::Arc};

const RATE: u32 = 48_000;

fn play(
    mixer: &mut Mixer,
    clip: Clip,
    position: [f32; 3],
    model: Arc<dyn SpatialModel>,
) -> VoiceHandle {
    let config = PlaybackConfig {
        spatial: Some(SpatialConfig {
            position,
            model: SpatialModelKind::Custom(model),
            ..Default::default()
        }),
        ..Default::default()
    };
    mixer.play(clip, config).unwrap()
}
fn ears(output: &[f32]) -> [Vec<f32>; 2] {
    [0, 1].map(|ear| output.iter().skip(ear).step_by(2).copied().collect())
}

/// Writes what it was given: the left ear hears the first channel 200 frames
/// late, the right ear counts the voice's frames, in hundredths.
struct Echo;
impl SpatialModel for Echo {
    fn evaluate(&self, _: &Listener, _: [f32; 3]) -> SpatialGain {
        unreachable!("the block hook replaces it")
    }
    fn renders_blocks(&self) -> bool {
        true
    }
    fn history(&self) -> usize {
        200
    }
    fn voice_state(&self) -> Box<dyn Any + Send> {
        Box::new(0u32)
    }
    fn render_block(
        &self,
        input: &RenderInput<'_>,
        state: &mut (dyn Any + Send),
        left: &mut [f32],
        right: &mut [f32],
    ) {
        let frames = state.downcast_mut::<u32>().unwrap();
        assert_eq!(input.history, 200);
        assert_eq!(input.sample_rate, RATE);
        for samples in input.channels {
            assert_eq!(samples.len(), input.history + left.len());
        }
        left.copy_from_slice(&input.channels[0][..left.len()]);
        for right in right {
            *frames += 1;
            *right = *frames as f32 / 1000.0;
        }
    }
}

#[test]
fn a_model_renders_blocks_with_history_and_state() {
    let samples: Vec<f32> = (0..300).map(|n| n as f32 / 1000.0).collect();
    for blocks in [vec![600], vec![1, 7, 150, 42, 100, 300]] {
        let mut mixer = Mixer::new(MixerConfig::default()).unwrap();
        let clip = Clip::from_samples(samples.clone(), 1, RATE, "ramp").unwrap();
        let voice = play(&mut mixer, clip, [0.0; 3], Arc::new(Echo));
        let output: Vec<f32> = blocks
            .into_iter()
            .flat_map(|frames| mixer.render(frames).unwrap())
            .collect();
        let [left, right] = ears(&output);
        for n in 0..600 {
            // The last 200 frames are the tail after the source's end.
            let expected = if (200..500).contains(&n) {
                samples[n - 200]
            } else {
                0.0
            };
            assert!((left[n] - expected).abs() < 1e-6, "frame {n}");
            let count = if n < 500 {
                (n + 1) as f32 / 1000.0
            } else {
                0.0
            };
            assert!((right[n] - count).abs() < 1e-6, "frame {n}");
        }
        assert_eq!(voice.status(), VoiceStatus::Finished);
        assert_eq!(mixer.active_voices(), 0);
    }
}

fn response(azimuth: f32, elevation: f32) -> HrtfResponse {
    // A sound from the right reaches the right ear sooner and louder.
    let side = azimuth.to_radians().sin() * elevation.to_radians().cos();
    let ear = |near: f32| vec![0.5 + 0.4 * near, 0.2 * near, -0.05];
    HrtfResponse {
        azimuth,
        elevation,
        left: ear(-side),
        right: ear(side),
        left_delay: 15.0 + 15.0 * side,
        right_delay: 15.0 - 15.0 * side,
    }
}
fn set() -> HrtfSet {
    let mut responses = vec![response(0.0, 90.0), response(0.0, -90.0)];
    for elevation in [-60, -30, 0, 30, 60] {
        for azimuth in (0..360).step_by(15) {
            responses.push(response(azimuth as f32, elevation as f32));
        }
    }
    HrtfSet::new(RATE, &responses).unwrap()
}
fn hrtf(distance: SpatialModelKind) -> Arc<Hrtf> {
    Arc::new(Hrtf::new(&set(), RATE, distance).unwrap())
}
fn click(channels: u16) -> Clip {
    let mut samples = vec![0.0; 4 * channels as usize];
    samples[0] = 0.5;
    Clip::from_samples(samples, channels, RATE, "click").unwrap()
}

#[test]
fn a_measured_direction_gives_its_response() {
    let mut mixer = Mixer::new(MixerConfig::default()).unwrap();
    let distance = SpatialModelKind::Linear {
        min_distance: 0.0,
        max_distance: 4.0,
    };
    // To the right, half way out of range.
    play(&mut mixer, click(1), [2.0, 0.0, 0.0], hrtf(distance));
    let [left, right] = ears(&mixer.render(64).unwrap());
    let expected = response(90.0, 0.0);
    for (output, taps, delay) in [(left, expected.left, 30), (right, expected.right, 0)] {
        for (n, sample) in output.iter().enumerate() {
            let tap = n.checked_sub(delay).and_then(|n| taps.get(n));
            let expected = tap.copied().unwrap_or(0.0) * 0.5 * 0.5;
            assert!((sample - expected).abs() < 1e-5, "frame {n}: {sample}");
        }
    }
}

#[test]
fn directions_between_measurements_blend() {
    let at = |degrees: f32| {
        let mut mixer = Mixer::new(MixerConfig::default()).unwrap();
        let angle = degrees.to_radians();
        let position = [angle.sin(), 0.0, -angle.cos()];
        play(&mut mixer, click(1), position, hrtf(SpatialModelKind::None));
        ears(&mixer.render(64).unwrap()).map(|ear| ear.iter().sum::<f32>())
    };
    let mut last = at(0.0);
    for step in 1..=90 {
        let next = at(step as f32);
        // Smoothly towards the right ear.
        assert!((next[1] - last[1]).abs() < 0.02 && (next[0] - last[0]).abs() < 0.02);
        last = next;
    }
    assert!(last[1] > last[0] * 2.0);
}

#[test]
fn stereo_becomes_two_speakers_in_front() {
    let mut mixer = Mixer::new(MixerConfig::default()).unwrap();
    // The emitter is at the listener, so the music follows the head.
    let listener = Listener {
        position: [3.0, 1.0, 2.0],
        forward: [1.0, 0.0, 0.0],
        ..Default::default()
    };
    mixer.set_listener(listener).unwrap();
    play(
        &mut mixer,
        click(2),
        listener.position,
        hrtf(SpatialModelKind::None),
    );
    // Only the left channel clicks: it comes from 30 degrees to the left.
    let [left, right] = ears(&mixer.render(64).unwrap());
    let expected = response(-30.0, 0.0);
    let sum = |taps: &[f32]| taps.iter().sum::<f32>() * 0.5;
    assert!((left.iter().sum::<f32>() - sum(&expected.left)).abs() < 1e-3);
    assert!((right.iter().sum::<f32>() - sum(&expected.right)).abs() < 1e-3);
}

#[test]
fn moving_sounds_do_not_crackle_and_blocks_do_not_matter() {
    let tone: Vec<f32> = (0..9_600)
        .map(|n| (n as f32 * 220.0 * std::f32::consts::TAU / RATE as f32).sin() * 0.5)
        .collect();
    let render = |block: usize| {
        let mut mixer = Mixer::new(MixerConfig::default()).unwrap();
        let clip = Clip::from_samples(tone.clone(), 1, RATE, "tone").unwrap();
        let model = hrtf(SpatialModelKind::None);
        let voice = play(&mut mixer, clip, [2.0, 0.0, 0.0], model.clone());
        let mut output = Vec::new();
        for step in 0..3 {
            // Jumps to the other side.
            let spatial = SpatialConfig {
                position: [if step % 2 == 0 { 2.0 } else { -2.0 }, 0.5, 0.0],
                model: SpatialModelKind::Custom(model.clone()),
                ..Default::default()
            };
            mixer.set_voice_spatial(&voice, Some(spatial)).unwrap();
            for _ in 0..2_000 / block {
                output.extend(mixer.render(block).unwrap());
            }
        }
        output
    };
    let output = render(1_000);
    let steepest = ears(&output)
        .iter()
        .flat_map(|ear| ear.windows(2).map(|pair| (pair[1] - pair[0]).abs()))
        .fold(0.0, f32::max);
    // The tone itself moves 0.0144 a frame.
    assert!(steepest < 0.03, "{steepest}");
    for (a, b) in output.iter().zip(render(50)) {
        assert!((a - b).abs() < 1e-5);
    }
}

#[test]
fn sets_resample_and_refuse_bad_data() {
    for rate in [44_100, 96_000, 22_050] {
        let set = set().resampled(rate).unwrap();
        assert_eq!(set.sample_rate(), rate);
        // A low tone is as loud as before, in both ears.
        let level = |set: &HrtfSet, rate: u32| {
            let config = MixerConfig {
                sample_rate: rate,
                ..Default::default()
            };
            let mut mixer = Mixer::new(config).unwrap();
            let clip = Clip::from_samples(vec![0.5; 1_000], 1, rate, "steady").unwrap();
            let model = Hrtf::new(set, rate, SpatialModelKind::None).unwrap();
            play(&mut mixer, clip, [1.0, 0.0, 0.0], Arc::new(model));
            let output = mixer.render(500).unwrap();
            [output[998], output[999]]
        };
        let (before, after) = (level(&self::set(), RATE), level(&set, rate));
        for ear in 0..2 {
            assert!(
                (before[ear] - after[ear]).abs() < 0.01,
                "{before:?} {after:?}"
            );
        }
    }
    assert!(HrtfSet::new(RATE, &[]).is_err());
    assert!(HrtfSet::new(10, &[response(0.0, 0.0)]).is_err());
    let mut bad = response(0.0, 0.0);
    bad.left_delay = f32::NAN;
    assert!(HrtfSet::new(RATE, &[bad]).is_err());
    let mut long = response(0.0, 0.0);
    long.left = vec![0.0; MAX_RENDER_HISTORY + 1];
    assert!(HrtfSet::new(RATE, &[long]).is_err());
}
