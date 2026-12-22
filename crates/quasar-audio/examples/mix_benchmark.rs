//! Time to mix one second of sound with many positioned voices.
//!
//! `cargo run --release -p quasar-audio --example mix_benchmark -- [--check]`
//!
//! `--check` fails when a case is far slower than it should be on any
//! machine: mixing in blocks must stay many times faster than real time.

use quasar_audio::*;
use std::{sync::Arc, time::Instant};

const RATE: u32 = 48_000;
const VOICES: usize = 28;

/// A game's own pan law.
struct Panner;
impl SpatialModel for Panner {
    fn evaluate(&self, listener: &Listener, emitter: [f32; 3]) -> SpatialGain {
        evaluate_spatial(listener, emitter, &SpatialModelKind::None, 1.0)
    }
    fn channel_gains(&self, listener: &Listener, emitter: [f32; 3]) -> Option<[f32; 2]> {
        let SpatialGain { gain, pan } = self.evaluate(listener, emitter);
        Some(PanLaw::EqualPower.gains(pan).map(|side| side * gain))
    }
}

fn noise(rate: u32, channels: u16) -> AudioResult<Clip> {
    let mut rng = quasar_core::Rng::seed_from_u64(7);
    let samples = (0..rate as usize * 2 * channels as usize)
        .map(|_| rng.next_f32() * 0.02 - 0.01)
        .collect();
    Clip::from_samples(samples, channels, rate, "noise")
}

/// One ear's 64 taps.
fn ear(rng: &mut quasar_core::Rng) -> Vec<f32> {
    (0..64)
        .map(|tap| (rng.next_f32() - 0.5) * (-tap as f32 / 8.0).exp())
        .collect()
}

/// 700 directions, about what a measured set holds, in no order.
fn responses() -> AudioResult<HrtfSet> {
    let mut rng = quasar_core::Rng::seed_from_u64(9);
    let responses: Vec<_> = (0..700)
        .map(|index| HrtfResponse {
            azimuth: index as f32 * 137.5,
            elevation: (1.0 - 2.0 * (index as f32 + 0.5) / 700.0)
                .asin()
                .to_degrees(),
            left: ear(&mut rng),
            right: ear(&mut rng),
            left_delay: (index % 30) as f32,
            right_delay: 0.0,
        })
        .collect();
    HrtfSet::new(RATE, &responses)
}

/// `rings` elevations of `azimuths` responses each.
fn rings(rings: usize, azimuths: usize) -> AudioResult<HrtfSet> {
    let mut rng = quasar_core::Rng::seed_from_u64(9);
    let set: Vec<Vec<_>> = (0..rings)
        .map(|ring| {
            (0..azimuths)
                .map(|index| HrtfResponse {
                    azimuth: index as f32 * 360.0 / azimuths as f32,
                    elevation: ring as f32 * 180.0 / (rings - 1) as f32 - 90.0,
                    left: ear(&mut rng),
                    right: ear(&mut rng),
                    left_delay: (index % 30) as f32,
                    right_delay: 0.0,
                })
                .collect()
        })
        .collect();
    HrtfSet::from_rings(RATE, &set)
}

/// Milliseconds for a second of output, the best of three. The emitters move
/// 20 times a second, as a game's do.
fn measure(
    config: &MixerConfig,
    clip: &Clip,
    pitch: f32,
    model: Option<&SpatialModelKind>,
) -> AudioResult<f64> {
    let mut best = f64::INFINITY;
    for _ in 0..3 {
        let mut mixer = Mixer::new(config.clone())?;
        let spatial = |voice: usize, step: usize| {
            model.map(|model| SpatialConfig {
                position: [voice as f32 - 14.0, step as f32 * 0.1, -4.0],
                model: model.clone(),
                ..Default::default()
            })
        };
        let voices = (0..VOICES)
            .map(|voice| {
                mixer.play(
                    clip.clone(),
                    PlaybackConfig {
                        pitch,
                        looping: LoopMode::Whole,
                        spatial: spatial(voice, 0),
                        ..Default::default()
                    },
                )
            })
            .collect::<AudioResult<Vec<_>>>()?;
        let step = RATE as usize / 20;
        let mut output = vec![0.0; step * config.channels as usize];
        let started = Instant::now();
        for index in 0..20 {
            for (voice, handle) in voices.iter().enumerate() {
                mixer.set_voice_spatial(handle, spatial(voice, index))?;
            }
            mixer.render_interleaved(step, &mut output)?;
        }
        best = best.min(started.elapsed().as_secs_f64() * 1000.0);
    }
    Ok(best)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let check = std::env::args().any(|argument| argument == "--check");
    let native = noise(RATE, 1)?;
    let slower = noise(44_100, 1)?;
    let panner = SpatialModelKind::Custom(Arc::new(Panner));
    let hrtf = |set: HrtfSet| -> AudioResult<SpatialModelKind> {
        let hrtf = Hrtf::new(&set, RATE, SpatialModelKind::None)?;
        Ok(SpatialModelKind::Custom(Arc::new(hrtf)))
    };
    let scattered = hrtf(responses()?)?;
    let small = hrtf(rings(19, 36)?)?;
    let large = hrtf(rings(72, 200)?)?;
    let cubic = MixerConfig {
        resampler: Resampler::Cubic,
        ..Default::default()
    };
    let smooth = MixerConfig {
        resampler: Resampler::Lagrange,
        gain_ramp_frames: 64,
        limiter: Some(LimiterConfig::default()),
        ..Default::default()
    };
    let surround = MixerConfig {
        channels: 8,
        ..smooth.clone()
    };
    // Limits are several times what a slow machine takes.
    let cases = [
        ("no position, pitch 1", &cubic, &native, 1.0, None, 25.0),
        (
            "own pan law, pitch 1",
            &cubic,
            &native,
            1.0,
            Some(&panner),
            25.0,
        ),
        (
            "own pan law, 44.1 kHz, pitch 0.9",
            &cubic,
            &slower,
            0.9,
            Some(&panner),
            60.0,
        ),
        (
            "the same with ramps and limiter",
            &smooth,
            &slower,
            0.9,
            Some(&panner),
            60.0,
        ),
        (
            "7.1, ramps, limiter",
            &surround,
            &slower,
            0.9,
            Some(&SpatialModelKind::None),
            80.0,
        ),
        (
            "HRTF, 64 taps, moving",
            &smooth,
            &slower,
            0.9,
            Some(&scattered),
            300.0,
        ),
        (
            "HRTF, 684 directions in rings",
            &smooth,
            &slower,
            0.9,
            Some(&small),
            300.0,
        ),
        (
            "HRTF, 14,400 directions in rings",
            &smooth,
            &slower,
            0.9,
            Some(&large),
            300.0,
        ),
    ];
    println!("{VOICES} voices, ms per second of sound at {RATE} Hz");
    let mut slow = false;
    for (name, config, clip, pitch, model, limit) in cases {
        let time = measure(config, clip, pitch, model)?;
        slow |= time > limit;
        println!("{name:<36} {time:>7.2} (limit {limit})");
    }
    if check && slow {
        return Err("mixing is slower than its limit".into());
    }
    Ok(())
}
