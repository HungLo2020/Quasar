//! Playback rules a game ported from another audio API needs (#172): pan
//! laws, per-channel gains, unspatialized stereo, a binaural render hook,
//! resampler choice and per-pool voice caps that refuse.
use quasar_audio::*;
use std::sync::Arc;

fn mixer(pan_law: PanLaw, resampler: Resampler) -> Mixer {
    Mixer::new(MixerConfig {
        sample_rate: 48_000,
        channels: 2,
        max_voices: 16,
        command_capacity: 16,
        pan_law,
        resampler,
        ..Default::default()
    })
    .unwrap()
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-5
}

#[test]
fn pan_laws_give_their_gains() {
    assert_eq!(PanLaw::Balance.gains(0.0), [1.0, 1.0]);
    assert_eq!(PanLaw::Balance.gains(0.5), [0.5, 1.0]);
    let [l, r] = PanLaw::EqualPower.gains(0.0);
    assert!(close(l, std::f32::consts::FRAC_1_SQRT_2) && close(l, r));
    let [l, r] = PanLaw::EqualPower.gains(1.0);
    assert!(close(l, 0.0) && close(r, 1.0));
    assert_eq!(PanLaw::Linear.gains(-1.0), [1.0, 0.0]);
    assert_eq!(PanLaw::Linear.gains(0.0), [0.5, 0.5]);
    // The mixer applies the configured law.
    let mut m = mixer(PanLaw::EqualPower, Resampler::Linear);
    let clip = Clip::from_samples(vec![0.5; 4], 1, 48_000, "mono").unwrap();
    m.play(
        clip,
        PlaybackConfig {
            pan: 1.0,
            ..Default::default()
        },
    )
    .unwrap();
    let out = m.render(1).unwrap();
    assert!(close(out[0], 0.0) && close(out[1], 0.5), "{out:?}");
}

/// A model with its own pan law: hard left, quarter gain.
struct Left;
impl SpatialModel for Left {
    fn evaluate(&self, _: &Listener, _: [f32; 3]) -> SpatialGain {
        SpatialGain {
            gain: 1.0,
            pan: 0.0,
        }
    }
    fn channel_gains(&self, _: &Listener, _: [f32; 3]) -> Option<[f32; 2]> {
        Some([0.25, 0.0])
    }
}

/// A one-sample delay on the left ear only (stands in for an HRTF).
struct Delay;
impl SpatialModel for Delay {
    fn evaluate(&self, _: &Listener, _: [f32; 3]) -> SpatialGain {
        unreachable!("render replaces evaluate")
    }
    fn renders(&self) -> bool {
        true
    }
    fn render(
        &self,
        _: &Listener,
        _: [f32; 3],
        history: &[f32; RENDER_HISTORY],
        out: &mut [f32; 2],
    ) {
        *out = [history[1], history[0]];
    }
}

#[test]
fn custom_models_set_channel_gains_or_render_binaurally() {
    let mut m = mixer(PanLaw::Balance, Resampler::Linear);
    let clip = Clip::from_samples(vec![0.8; 4], 1, 48_000, "mono").unwrap();
    let spatial = |model: Arc<dyn SpatialModel>| {
        Some(SpatialConfig {
            position: [5.0, 0.0, 0.0],
            model: SpatialModelKind::Custom(model),
            ..Default::default()
        })
    };
    m.play(
        clip,
        PlaybackConfig {
            spatial: spatial(Arc::new(Left)),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(m.render(1).unwrap(), vec![0.2, 0.0]);

    let mut m = mixer(PanLaw::Balance, Resampler::Linear);
    let ramp = Clip::from_samples(vec![0.1, 0.2, 0.3, 0.4], 1, 48_000, "ramp").unwrap();
    m.play(
        ramp,
        PlaybackConfig {
            volume: 2.0,
            spatial: spatial(Arc::new(Delay)),
            ..Default::default()
        },
    )
    .unwrap();
    let out = m.render(3).unwrap();
    let expected = [0.0, 0.2, 0.2, 0.4, 0.4, 0.6];
    assert!(
        out.iter().zip(expected).all(|(a, b)| close(*a, b)),
        "{out:?}"
    );
}

#[test]
fn stereo_sources_can_stay_unspatialized() {
    let stereo = Clip::from_samples(vec![0.4, 0.2, 0.4, 0.2], 2, 48_000, "stereo").unwrap();
    let play = |mode: MultichannelMode| {
        let mut m = mixer(PanLaw::Balance, Resampler::Linear);
        m.play(
            stereo.clone(),
            PlaybackConfig {
                spatial: Some(SpatialConfig {
                    // Far to the right, halfway out of range.
                    position: [33.0, 0.0, 0.0],
                    model: SpatialModelKind::Linear {
                        min_distance: 1.0,
                        max_distance: 65.0,
                    },
                    multichannel: mode,
                    ..Default::default()
                }),
                ..Default::default()
            },
        )
        .unwrap();
        m.render(1).unwrap()
    };
    assert_eq!(play(MultichannelMode::Direct), vec![0.4, 0.2]);
    let attenuated = play(MultichannelMode::Attenuate);
    assert!(
        close(attenuated[0], 0.2) && close(attenuated[1], 0.1),
        "{attenuated:?}"
    );
    let panned = play(MultichannelMode::Spatialize);
    assert!(close(panned[0], 0.0) && close(panned[1], 0.1), "{panned:?}");
}

#[test]
fn resamplers_interpolate_differently() {
    let samples = vec![0.0, 1.0, 0.0, -1.0, 0.0, 1.0, 0.0, -1.0];
    let render = |resampler| {
        let mut m = mixer(PanLaw::Balance, resampler);
        let clip = Clip::from_samples(samples.clone(), 1, 48_000, "wave").unwrap();
        m.play(
            clip,
            PlaybackConfig {
                pitch: 0.5,
                ..Default::default()
            },
        )
        .unwrap();
        m.render(6)
            .unwrap()
            .chunks(2)
            .map(|f| f[0])
            .collect::<Vec<_>>()
    };
    let point = render(Resampler::Point);
    let linear = render(Resampler::Linear);
    let cubic = render(Resampler::Cubic);
    assert_eq!(point, [0.0, 0.0, 1.0, 1.0, 0.0, 0.0]);
    assert_eq!(linear, [0.0, 0.5, 1.0, 0.5, 0.0, -0.5]);
    // Cubic passes through the samples and overshoots between them.
    assert_eq!(cubic[0], 0.0);
    assert_eq!(cubic[2], 1.0);
    assert!(cubic[1] > 0.5 && cubic[3] > 0.5, "{cubic:?}");
}

#[test]
fn a_full_pool_refuses_new_voices_and_leaves_the_rest_to_the_game() {
    let mut m = mixer(PanLaw::Balance, Resampler::Linear);
    let pool = VoiceGroup(7);
    m.set_group_limit(pool, 2).unwrap();
    let clip = Clip::from_samples(vec![0.1; 64], 1, 48_000, "beep").unwrap();
    let config = PlaybackConfig {
        group: Some(pool),
        policy: VoicePolicy::Reject,
        ..Default::default()
    };
    let a = m.play(clip.clone(), config.clone()).unwrap();
    m.play(clip.clone(), config.clone()).unwrap();
    assert!(m.play(clip.clone(), config.clone()).is_err());
    // Other pools are unaffected.
    m.play(
        clip.clone(),
        PlaybackConfig {
            group: Some(VoiceGroup(8)),
            ..config.clone()
        },
    )
    .unwrap();
    // The game frees a slot by its own rule, then plays.
    m.stop(&a);
    m.render(1).unwrap();
    m.play(clip, config).unwrap();
}
