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

/// What the ears hear of a click from a direction, without distance: the
/// left, then the right.
fn heard(set: &HrtfSet, azimuth: f32, elevation: f32) -> [Vec<f32>; 2] {
    let (turn, across) = azimuth.to_radians().sin_cos();
    let (up, level) = elevation.to_radians().sin_cos();
    let mut mixer = Mixer::new(MixerConfig::default()).unwrap();
    let model = Hrtf::new(set, RATE, SpatialModelKind::None).unwrap();
    let position = [turn * level, up, -across * level];
    play(&mut mixer, click(1), position, Arc::new(model));
    ears(&mixer.render(64).unwrap())
}

/// A ring of `count` responses whose single tap tells them apart: the left
/// ear's is `base` plus the index, the right ear's twice that, in hundredths.
fn ring(elevation: f32, start: f32, count: usize, base: f32) -> Vec<HrtfResponse> {
    (0..count)
        .map(|index| {
            let level = (base + index as f32) / 100.0;
            HrtfResponse {
                azimuth: start + index as f32 * 360.0 / count as f32,
                elevation,
                left: vec![level],
                right: vec![2.0 * level],
                left_delay: 8.0,
                right_delay: 0.0,
            }
        })
        .collect()
}

#[test]
fn rings_blend_along_elevation_and_azimuth() {
    // Rings in no order, of different sizes, one starting off the front.
    let mut rings = vec![
        ring(40.0, 0.0, 4, 30.0),
        ring(-20.0, 10.0, 8, 10.0),
        ring(90.0, 0.0, 1, 50.0),
    ];
    rings[0].rotate_left(1);
    let set = HrtfSet::from_rings(RATE, &rings).unwrap();
    assert_eq!(set.directions(), 13);
    let expect = |azimuth: f32, elevation: f32, level: f32| {
        let [left, right] = heard(&set, azimuth, elevation);
        // The click is 0.5 loud.
        assert!(
            (left[8] - level / 200.0).abs() < 1e-5 && (right[0] - level / 100.0).abs() < 1e-5,
            "{azimuth}, {elevation}: {} {}, not {level}",
            left[8] * 200.0,
            right[0] * 100.0
        );
    };
    // Measured directions.
    expect(100.0, -20.0, 12.0);
    expect(270.0, 40.0, 33.0);
    expect(0.0, 90.0, 50.0);
    // A quarter of the way along a ring, and past its last response.
    expect(66.25, -20.0, 11.25);
    expect(315.0, 40.0, (33.0 + 30.0) / 2.0);
    // Between rings: 10 is a third of the way from -20 to 40 (times 1.5).
    let low = 12.0;
    let high = 31.0 + 10.0 / 90.0;
    expect(100.0, 10.0, (low + high) / 2.0);
    expect(180.0, 65.0, (32.0 + 50.0) / 2.0);
    // Below the lowest ring, that ring counts.
    expect(100.0, -70.0, 12.0);
    // Resampling keeps the rings: the same blend, spread over more taps.
    let double = set.resampled(2 * RATE).unwrap();
    assert_eq!(double.directions(), 13);
}

#[test]
fn rings_and_scattered_sets_agree_on_measured_directions() {
    let mut rings = vec![vec![response(0.0, 90.0)], vec![response(0.0, -90.0)]];
    for elevation in [-60, -30, 0, 30, 60] {
        let at = |azimuth: i32| response(azimuth as f32, elevation as f32);
        rings.push((0..360).step_by(15).map(at).collect());
    }
    let rings = HrtfSet::from_rings(RATE, &rings).unwrap();
    let scattered = set();
    for (azimuth, elevation) in [(0.0, 0.0), (75.0, 30.0), (345.0, -60.0), (0.0, 90.0)] {
        let pair = [&rings, &scattered].map(|set| heard(set, azimuth, elevation).concat());
        for (a, b) in pair[0].iter().zip(&pair[1]) {
            assert!((a - b).abs() < 1e-3, "{azimuth}, {elevation}: {a} {b}");
        }
    }
}

#[test]
fn rings_must_be_rings() {
    let good = ring(0.0, 0.0, 56, 1.0);
    // Azimuths rounded to whole degrees, one of them to 360.
    let mut rounded = good.clone();
    for response in &mut rounded {
        response.azimuth = response.azimuth.round();
    }
    rounded[0].azimuth = 360.0;
    assert!(HrtfSet::from_rings(RATE, &[rounded]).is_ok());
    let refused = |rings: &[Vec<HrtfResponse>]| {
        let error = HrtfSet::from_rings(RATE, rings).unwrap_err();
        assert!(matches!(error, AudioError::InvalidArgument(_)), "{error}");
    };
    refused(&[]);
    refused(&[vec![]]);
    refused(&[good.clone(), good.clone()]);
    refused(&[good[..40].to_vec()]);
    refused(&[ring(91.0, 0.0, 4, 1.0)]);
    let mut mixed = good.clone();
    mixed[3].elevation = 5.0;
    refused(&[mixed]);
    let mut lost = good;
    lost[7].azimuth = f32::NAN;
    refused(&[lost]);
}
