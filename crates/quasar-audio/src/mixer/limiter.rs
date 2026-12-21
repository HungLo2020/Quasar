//! Look-ahead limiter on the mixer's output.

use super::LimiterConfig;

/// Turns the whole mix down before a peak arrives, by delaying the output
/// for the length of its look-ahead.
///
/// The gain a frame needs is held (a sliding minimum) until the frame leaves
/// the delay line, then averaged over the look-ahead. Every average is made
/// of gains that are low enough for the frame it is applied to, so the
/// output cannot pass the ceiling, and the gain moves without steps.
pub(super) struct Limiter {
    channels: usize,
    ceiling: f32,
    release: f32,
    lookahead: usize,
    /// Delayed frames, interleaved, `lookahead` long.
    delay: Vec<f32>,
    /// Gains in the average, `lookahead` long, and their sum.
    smooth: Vec<f32>,
    sum: f64,
    /// Position in `delay` and `smooth`.
    cursor: usize,
    /// Rising `(frame, gain)` pairs in a ring: the front is the lowest gain
    /// that a frame in the window needs.
    lowest: Vec<(u64, f32)>,
    front: usize,
    length: usize,
    frame: u64,
    envelope: f32,
}
impl Limiter {
    pub(super) fn new(config: LimiterConfig, sample_rate: u32, channels: usize) -> Self {
        let rate = sample_rate as f32;
        let lookahead = ((config.lookahead_seconds * rate).round() as usize).max(1);
        let release = if config.release_seconds > 0.0 {
            1.0 - (-1.0 / (config.release_seconds * rate)).exp()
        } else {
            1.0
        };
        Self {
            channels,
            ceiling: config.ceiling,
            release,
            lookahead,
            delay: vec![0.0; lookahead * channels],
            smooth: vec![1.0; lookahead],
            sum: lookahead as f64,
            cursor: 0,
            lowest: vec![(0, 1.0); lookahead + 2],
            front: 0,
            length: 0,
            frame: 0,
            envelope: 1.0,
        }
    }
    pub(super) fn lookahead(&self) -> usize {
        self.lookahead
    }
    /// Replaces interleaved `frames` with the delayed, limited output.
    pub(super) fn process(&mut self, frames: &mut [f32]) {
        for frame in frames.chunks_exact_mut(self.channels) {
            let peak = frame.iter().fold(0.0f32, |peak, v| peak.max(v.abs()));
            let needed = if peak > self.ceiling {
                self.ceiling / peak
            } else {
                1.0
            };
            let target = self.lowest(needed);
            self.envelope = target.min(self.envelope + (1.0 - self.envelope) * self.release);
            self.sum += f64::from(self.envelope) - f64::from(self.smooth[self.cursor]);
            self.smooth[self.cursor] = self.envelope;
            let gain = ((self.sum / self.lookahead as f64) as f32).min(1.0);
            let start = self.cursor * self.channels;
            for (sample, delayed) in frame.iter_mut().zip(&mut self.delay[start..]) {
                let input = std::mem::replace(sample, *delayed * gain);
                *delayed = input;
            }
            self.cursor = (self.cursor + 1) % self.lookahead;
        }
    }
    /// Adds a frame's gain and returns the lowest of the last
    /// `lookahead + 1` frames.
    fn lowest(&mut self, needed: f32) -> f32 {
        let capacity = self.lowest.len();
        while self.length > 0 {
            let last = (self.front + self.length - 1) % capacity;
            if self.lowest[last].1 < needed {
                break;
            }
            self.length -= 1;
        }
        self.lowest[(self.front + self.length) % capacity] = (self.frame, needed);
        self.length += 1;
        if self.lowest[self.front].0 + (self.lookahead as u64) < self.frame {
            self.front = (self.front + 1) % capacity;
            self.length -= 1;
        }
        self.frame += 1;
        self.lowest[self.front].1
    }
}
