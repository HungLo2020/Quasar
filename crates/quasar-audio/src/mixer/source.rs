//! Reads a voice's source into a block: loops, resampling, streams and
//! generators.

use super::{Clip, LoopMode, ProceduralSource, Resampler, StreamReader, finite_or_zero};

/// What [`fill`] wrote.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) struct Filled {
    /// Frames written.
    pub(super) frames: usize,
    /// The source has ended after them.
    pub(super) finished: bool,
    /// Frames of silence or repeated samples because a stream was late.
    pub(super) underruns: u64,
}

/// The two channels of a block. A mono source writes only the first.
pub(super) type Block<'a> = [&'a mut [f32]; 2];

fn step(source_rate: u32, mixer_rate: u32, multiplier: f64) -> f64 {
    f64::from(source_rate) / f64::from(mixer_rate) * multiplier
}

/// How a clip or stream voice reads its source.
#[derive(Clone, Copy)]
pub(super) struct Reading {
    pub(super) resampler: Resampler,
    pub(super) looping: LoopMode,
    pub(super) sample_rate: u32,
    /// Pitch times speed.
    pub(super) multiplier: f64,
}

pub(super) fn clip(
    clip: &Clip,
    reading: Reading,
    position: &mut f64,
    wrapped: &mut bool,
    out: &mut Block<'_>,
) -> Filled {
    let frames = clip.frames();
    let channels = clip.channels() as usize;
    let samples = clip.samples();
    let count = out[0].len();
    let mut filled = Filled::default();
    if frames == 0 {
        filled.finished = true;
        return filled;
    }
    let step = step(clip.sample_rate(), reading.sample_rate, reading.multiplier);
    let (back, ahead) = reading.resampler.reach();
    let looping = reading.looping;
    while filled.frames < count {
        match looping {
            LoopMode::Region(region) if *position >= region.end as f64 => {
                let span = region.span() as f64;
                *position = region.start as f64 + (*position - region.end as f64).rem_euclid(span);
                *wrapped = true;
            }
            LoopMode::Whole if *position >= frames as f64 => *position %= frames as f64,
            LoopMode::None if *position >= frames as f64 => {
                filled.finished = true;
                return filled;
            }
            _ => {}
        }
        let (start, end) = match looping {
            LoopMode::Region(region) if *wrapped => (region.start, region.end),
            LoopMode::Region(region) => (0, region.end),
            _ => (0, frames),
        };
        let index = *position as u64;
        let run = if index >= start + back && index + ahead < end {
            // Every sample the interpolation needs is a plain neighbour.
            interpolate_run(
                samples,
                channels,
                channels,
                0,
                (end - ahead) as f64,
                step,
                reading.resampler,
                position,
                out,
                filled.frames,
            )
        } else {
            let next = |i: u64| match looping {
                LoopMode::None => (i + 1).min(frames - 1),
                LoopMode::Whole => (i + 1) % frames,
                LoopMode::Region(region) if i + 1 >= region.end => region.start,
                LoopMode::Region(_) => i + 1,
            };
            let previous = match looping {
                LoopMode::Whole if index == 0 => frames - 1,
                LoopMode::Region(region) if index == region.start && *wrapped => region.end - 1,
                _ => index.saturating_sub(1),
            };
            let after = next(index);
            let taps = [previous, index, after, next(after)];
            let fraction = (*position - index as f64) as f32;
            for (channel, out) in out.iter_mut().enumerate().take(channels) {
                let taps = taps.map(|frame| clip.sample_at(frame, channel));
                out[filled.frames] = reading.resampler.interpolate(taps, fraction);
            }
            *position += step;
            1
        };
        filled.frames += run;
        if matches!(looping, LoopMode::None) && *position >= frames as f64 {
            filled.finished = true;
            return filled;
        }
    }
    filled
}

pub(super) fn stream(
    reader: &mut StreamReader,
    reading: Reading,
    position: &mut f64,
    out: &mut Block<'_>,
) -> Filled {
    let step = step(
        reader.sample_rate(),
        reading.sample_rate,
        reading.multiplier,
    );
    let channels = reader.channels() as usize;
    let count = out[0].len();
    let (back, ahead) = reading.resampler.reach();
    let mut filled = Filled::default();
    while filled.frames < count {
        let index = *position as u64;
        let wanted = ((count - filled.frames) as f64 * step).ceil() as u64;
        let window = reader.window(index, index + wanted + ahead + 1);
        let available = window.base + window.frames.len() as u64;
        if index >= available {
            if window.done {
                filled.finished = true;
                return filled;
            }
            // Nothing decoded yet: this frame is silent and the stream waits.
            for out in out.iter_mut() {
                out[filled.frames] = 0.0;
            }
            filled.underruns += 1;
            filled.frames += 1;
            continue;
        }
        if index >= window.base + back && index + ahead < available {
            filled.frames += interpolate_run(
                window.frames.as_flattened(),
                2,
                channels,
                window.base,
                (available - ahead) as f64,
                step,
                reading.resampler,
                position,
                out,
                filled.frames,
            );
            continue;
        }
        // The first frame, the last ones, or the edge of what is decoded:
        // the end sample stands in for its missing neighbours.
        let last = window.frames.len() - 1;
        let at = (index - window.base) as usize;
        let taps = [at.saturating_sub(1), at, at + 1, at + 2].map(|i| window.frames[i.min(last)]);
        if !window.done && index + ahead >= available {
            filled.underruns += 1;
        }
        let fraction = (*position - index as f64) as f32;
        for (channel, out) in out.iter_mut().enumerate().take(channels) {
            let taps = taps.map(|frame| frame[channel]);
            out[filled.frames] = reading.resampler.interpolate(taps, fraction);
        }
        *position += step;
        filled.frames += 1;
    }
    for out in out.iter_mut().take(channels) {
        for sample in out.iter_mut() {
            *sample = finite_or_zero(*sample);
        }
    }
    filled
}

pub(super) fn procedural(
    generator: &mut dyn ProceduralSource,
    position: &mut f64,
    out: &mut Block<'_>,
) -> Filled {
    let channels = (generator.channels() as usize).clamp(1, 2);
    let mut filled = Filled::default();
    for index in 0..out[0].len() {
        let mut frame = [0.0f32; 2];
        if !generator.next_frame(&mut frame[..channels]) {
            filled.finished = true;
            break;
        }
        for (out, value) in out.iter_mut().zip(frame).take(channels) {
            out[index] = finite_or_zero(value).clamp(-1.0, 1.0);
        }
        *position += 1.0;
        filled.frames += 1;
    }
    filled
}

/// Interpolates frames whose neighbours all exist, until `position` reaches
/// `limit` or the block is full. Returns the frames written, at least one.
#[allow(clippy::too_many_arguments)]
fn interpolate_run(
    samples: &[f32],
    stride: usize,
    channels: usize,
    base: u64,
    limit: f64,
    step: f64,
    resampler: Resampler,
    position: &mut f64,
    out: &mut Block<'_>,
    offset: usize,
) -> usize {
    let room = ((limit - *position) / step) as usize;
    let count = room.clamp(1, out[0].len() - offset);
    let mut end = *position;
    for (channel, out) in out.iter_mut().enumerate().take(channels) {
        let out = &mut out[offset..offset + count];
        let run = Run {
            samples,
            stride,
            channel,
            base,
            position: *position,
            step,
        };
        end = match resampler {
            // At the source's own rate every method gives the source.
            _ if step == 1.0 && position.fract() == 0.0 => {
                let first = (*position as u64 - base) as usize * stride + channel;
                for (out, sample) in out.iter_mut().zip(samples[first..].iter().step_by(stride)) {
                    *out = *sample;
                }
                *position + count as f64
            }
            Resampler::Point => run.fill(out, |[a], _| a, 0),
            Resampler::Linear => run.fill(out, |[a, b], t| lerp(a, b, t), 0),
            Resampler::Cubic => run.fill(out, |[a, b, c, d], t| cubic(a, b, c, d, t), 1),
            Resampler::Lagrange => run.fill(out, |[a, b, c, d], t| lagrange(a, b, c, d, t), 1),
        };
    }
    *position = end;
    count
}

struct Run<'a> {
    samples: &'a [f32],
    stride: usize,
    channel: usize,
    base: u64,
    position: f64,
    step: f64,
}
impl Run<'_> {
    /// Fills `out` from `N` samples each, the first `back` before the
    /// position, and returns the position after it.
    #[inline(always)]
    fn fill<const N: usize>(
        self,
        out: &mut [f32],
        interpolate: impl Fn([f32; N], f32) -> f32,
        back: usize,
    ) -> f64 {
        let mut position = self.position;
        let base = self.base as usize + back;
        for out in out {
            let index = position as usize;
            let fraction = (position - index as f64) as f32;
            let first = (index - base) * self.stride + self.channel;
            let taps = &self.samples[first..first + (N - 1) * self.stride + 1];
            *out = interpolate(std::array::from_fn(|i| taps[i * self.stride]), fraction);
            position += self.step;
        }
        position
    }
}

impl Resampler {
    /// Source frames needed before and after the one at the position.
    fn reach(self) -> (u64, u64) {
        match self {
            Self::Point => (0, 0),
            Self::Linear => (0, 1),
            Self::Cubic | Self::Lagrange => (1, 2),
        }
    }
    /// The value `t` of the way from `b` to `c`.
    fn interpolate(self, [a, b, c, d]: [f32; 4], t: f32) -> f32 {
        match self {
            Self::Point => b,
            Self::Linear => lerp(b, c, t),
            Self::Cubic => cubic(a, b, c, d, t),
            Self::Lagrange => lagrange(a, b, c, d, t),
        }
    }
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}
/// Catmull-Rom through four samples, `t` between `b` and `c`.
fn cubic(a: f32, b: f32, c: f32, d: f32, t: f32) -> f32 {
    let t2 = t * t;
    let t3 = t2 * t;
    0.5 * ((2.0 * b)
        + (-a + c) * t
        + (2.0 * a - 5.0 * b + 4.0 * c - d) * t2
        + (-a + 3.0 * b - 3.0 * c + d) * t3)
}
/// The cubic polynomial through four samples, `t` between `b` and `c`.
fn lagrange(a: f32, b: f32, c: f32, d: f32, t: f32) -> f32 {
    let t2 = t * t;
    let t3 = t2 * t;
    a * (t2 * 0.5 - t * (1.0 / 3.0) - t3 * (1.0 / 6.0))
        + b * (1.0 - t * 0.5 - t2 + t3 * 0.5)
        + c * (t + t2 * 0.5 - t3 * 0.5)
        + d * (t3 * (1.0 / 6.0) - t * (1.0 / 6.0))
}
