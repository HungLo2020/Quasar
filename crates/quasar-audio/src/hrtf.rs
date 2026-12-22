//! Head-related transfer functions: sound that comes from a direction on
//! headphones.

use crate::decode::{MAX_SAMPLE_RATE, MIN_SAMPLE_RATE};
use crate::error::{AudioError, AudioResult};
use crate::layout::local_direction;
use crate::spatial::{
    self, Listener, MAX_RENDER_HISTORY, RenderInput, SpatialGain, SpatialModel, SpatialModelKind,
    dot,
};
use std::{any::Any, fmt, sync::Arc};

/// Frames over which a voice cross-fades to the responses of a new
/// direction.
const FADE_FRAMES: usize = 128;
/// Measured directions blended into one.
const NEIGHBOURS: usize = 4;
/// Half the width, in samples, of the kernel that resamples responses.
const KERNEL: usize = 8;

/// What each ear hears of a click from one direction.
#[derive(Debug, Clone, PartialEq)]
pub struct HrtfResponse {
    /// Degrees clockwise from the front: 90 is to the right.
    pub azimuth: f32,
    /// Degrees above the ears' height: 90 is straight up.
    pub elevation: f32,
    /// Left ear's impulse response, without its delay.
    pub left: Vec<f32>,
    /// Right ear's impulse response, without its delay.
    pub right: Vec<f32>,
    /// Samples before the left response begins.
    pub left_delay: f32,
    /// Samples before the right response begins.
    pub right_delay: f32,
}

/// A measured set of [`HrtfResponse`]s, which a game loads from data.
///
/// Most measured sets are rings: [`from_rings`](Self::from_rings) blends
/// along elevation and azimuth, and takes as long for a large set as for a
/// small one. [`new`](Self::new) takes directions spread over the sphere in
/// any way, and blends the nearest four. Either way delays are blended
/// separately from responses.
#[derive(Clone)]
pub struct HrtfSet {
    inner: Arc<Responses>,
}
struct Responses {
    sample_rate: u32,
    taps: usize,
    longest_delay: usize,
    /// Unit vectors: right, up, front.
    directions: Vec<[f32; 3]>,
    /// For each direction, the left then the right response.
    coefficients: Vec<f32>,
    delays: Vec<[f32; 2]>,
    /// By rising elevation; empty for a set without rings.
    rings: Vec<Ring>,
}
/// Responses at one elevation, evenly spaced clockwise.
#[derive(Clone, Copy)]
struct Ring {
    elevation: f32,
    /// Azimuth of the first response.
    start: f32,
    /// Index of the first response in the set.
    first: usize,
    count: usize,
}
impl Ring {
    /// The two responses around `azimuth`, and how far it is from the first
    /// to the second.
    fn around(&self, azimuth: f32) -> ([usize; 2], f32) {
        let turn = (azimuth - self.start).rem_euclid(360.0) / 360.0;
        let position = turn * self.count as f32;
        let index = position as usize;
        let at = |index: usize| self.first + index % self.count;
        ([at(index), at(index + 1)], position - index as f32)
    }
}
impl fmt::Debug for HrtfSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HrtfSet")
            .field("sample_rate", &self.inner.sample_rate)
            .field("directions", &self.inner.directions.len())
            .field("taps", &self.inner.taps)
            .finish()
    }
}
impl HrtfSet {
    /// Makes a set from responses measured at `sample_rate`. They need not
    /// be equally long; a response and its delay together can take
    /// [`MAX_RENDER_HISTORY`] samples.
    pub fn new(sample_rate: u32, responses: &[HrtfResponse]) -> AudioResult<Self> {
        Self::build(sample_rate, responses.iter(), Vec::new())
    }

    /// Makes a set from responses measured in rings: each ring holds one
    /// elevation, at azimuths evenly spaced all the way around. This is how
    /// most sets are laid out (KEMAR, SADIE, OpenAL Soft's `.mhr`).
    ///
    /// A direction blends the two rings above and below it, and the two
    /// nearest azimuths of each. Beyond the highest and lowest rings, those
    /// rings count. The time this takes does not depend on the number of
    /// azimuths.
    ///
    /// Rings and their responses can come in any order, start at any azimuth
    /// and hold different numbers of responses; straight up and down need
    /// only one. Azimuths may be off by a degree (or a quarter of the spacing,
    /// if that is less), as in sets that round them. Lengths and delays are as
    /// in [`new`](Self::new).
    pub fn from_rings<R: AsRef<[HrtfResponse]>>(
        sample_rate: u32,
        rings: &[R],
    ) -> AudioResult<Self> {
        let invalid = |message: String| Err(AudioError::InvalidArgument(message));
        let mut sorted: Vec<Vec<&HrtfResponse>> = Vec::with_capacity(rings.len());
        for ring in rings {
            let ring: Vec<_> = ring.as_ref().iter().collect();
            let Some(elevation) = ring.first().map(|response| response.elevation) else {
                return invalid("an HRTF ring needs at least one response".into());
            };
            if !(-90.0..=90.0).contains(&elevation)
                || !ring.iter().all(|response| response.azimuth.is_finite())
            {
                return invalid(format!(
                    "HRTF ring at {elevation} degrees: elevations go from -90 to 90, azimuths must be finite"
                ));
            }
            if ring.iter().any(|response| response.elevation != elevation) {
                return invalid(format!(
                    "HRTF ring at {elevation} degrees holds other elevations"
                ));
            }
            sorted.push(ring);
        }
        sorted.sort_by(|a, b| a[0].elevation.total_cmp(&b[0].elevation));
        let mut layout: Vec<Ring> = Vec::with_capacity(sorted.len());
        let mut first = 0;
        for ring in &mut sorted {
            let elevation = ring[0].elevation;
            if layout
                .last()
                .is_some_and(|last| last.elevation == elevation)
            {
                return invalid(format!("two HRTF rings at {elevation} degrees"));
            }
            // Clockwise from the ring's own first response, so that one
            // rounded to just under 360 does not end up last.
            let start = ring[0].azimuth;
            let spacing = 360.0 / ring.len() as f32;
            let slack = (spacing / 4.0).min(1.0);
            let after =
                |response: &HrtfResponse| (response.azimuth - start + slack).rem_euclid(360.0);
            ring.sort_by(|a, b| after(a).total_cmp(&after(b)));
            for (index, response) in ring.iter().enumerate() {
                if (after(response) - slack - index as f32 * spacing).abs() > slack {
                    return invalid(format!(
                        "HRTF ring at {elevation} degrees: its {} azimuths are not evenly spaced",
                        ring.len()
                    ));
                }
            }
            layout.push(Ring {
                elevation,
                start,
                first,
                count: ring.len(),
            });
            first += ring.len();
        }
        Self::build(sample_rate, sorted.into_iter().flatten(), layout)
    }

    fn build<'a>(
        sample_rate: u32,
        responses: impl Iterator<Item = &'a HrtfResponse> + Clone,
        rings: Vec<Ring>,
    ) -> AudioResult<Self> {
        if !(MIN_SAMPLE_RATE..=MAX_SAMPLE_RATE).contains(&sample_rate) {
            return Err(AudioError::InvalidArgument(format!(
                "HRTF sample rate {sample_rate} is outside {MIN_SAMPLE_RATE}..={MAX_SAMPLE_RATE}"
            )));
        }
        let taps = responses
            .clone()
            .map(|response| response.left.len().max(response.right.len()))
            .max()
            .unwrap_or(0);
        if taps == 0 {
            return Err(AudioError::InvalidArgument(
                "an HRTF set needs at least one response".into(),
            ));
        }
        let count = responses.clone().count();
        let mut directions = Vec::with_capacity(count);
        let mut coefficients = Vec::with_capacity(count * taps * 2);
        let mut delays = Vec::with_capacity(count);
        for response in responses {
            let samples = response.left.iter().chain(&response.right);
            if !response.azimuth.is_finite()
                || !response.elevation.is_finite()
                || !samples.into_iter().all(|sample| sample.is_finite())
            {
                return Err(AudioError::InvalidArgument(
                    "HRTF directions and responses must be finite".into(),
                ));
            }
            let delay = [response.left_delay, response.right_delay];
            if !delay
                .iter()
                .all(|delay| (0.0..=MAX_RENDER_HISTORY as f32).contains(delay))
            {
                return Err(AudioError::InvalidArgument(
                    "HRTF delays must be positive and finite".into(),
                ));
            }
            let (turn, across) = response.azimuth.to_radians().sin_cos();
            let (up, level) = response.elevation.to_radians().sin_cos();
            directions.push([turn * level, up, across * level]);
            for ear in [&response.left, &response.right] {
                coefficients.extend_from_slice(ear);
                coefficients.resize(coefficients.len() + taps - ear.len(), 0.0);
            }
            delays.push(delay);
        }
        Self::from_parts(sample_rate, taps, directions, coefficients, delays, rings)
    }

    fn from_parts(
        sample_rate: u32,
        taps: usize,
        directions: Vec<[f32; 3]>,
        coefficients: Vec<f32>,
        delays: Vec<[f32; 2]>,
        rings: Vec<Ring>,
    ) -> AudioResult<Self> {
        let longest_delay = delays
            .iter()
            .flatten()
            .fold(0.0f32, |longest, delay| longest.max(*delay))
            .round() as usize;
        if taps + longest_delay > MAX_RENDER_HISTORY {
            return Err(AudioError::Unsupported(format!(
                "HRTF responses and delays take {} samples; at most {MAX_RENDER_HISTORY}",
                taps + longest_delay
            )));
        }
        Ok(Self {
            inner: Arc::new(Responses {
                sample_rate,
                taps,
                longest_delay,
                directions,
                coefficients,
                delays,
                rings,
            }),
        })
    }

    /// The rate the responses are at.
    pub fn sample_rate(&self) -> u32 {
        self.inner.sample_rate
    }
    /// Measured directions.
    pub fn directions(&self) -> usize {
        self.inner.directions.len()
    }

    /// The set at another sample rate. The responses start up to eight
    /// samples later, in both ears alike.
    pub fn resampled(&self, sample_rate: u32) -> AudioResult<Self> {
        let old = &*self.inner;
        if sample_rate == old.sample_rate {
            return Ok(self.clone());
        }
        if !(MIN_SAMPLE_RATE..=MAX_SAMPLE_RATE).contains(&sample_rate) {
            return Err(AudioError::InvalidArgument(format!(
                "HRTF sample rate {sample_rate} is outside {MIN_SAMPLE_RATE}..={MAX_SAMPLE_RATE}"
            )));
        }
        let step = f64::from(old.sample_rate) / f64::from(sample_rate);
        // Lower rates cannot hold the highest frequencies: filter them out.
        let cutoff = step.recip().min(1.0);
        let reach = KERNEL as f64 / cutoff;
        let taps = ((old.taps as f64 + 2.0 * reach) / step).ceil() as usize;
        let mut coefficients = Vec::with_capacity(old.coefficients.len() / old.taps * taps);
        for response in old.coefficients.chunks_exact(old.taps) {
            for index in 0..taps {
                let position = index as f64 * step - reach;
                let first = (position - reach).ceil().max(0.0) as usize;
                let last = (position + reach).floor();
                let mut sum = 0.0;
                if last >= 0.0 {
                    let last = (last as usize).min(old.taps - 1);
                    for (offset, value) in response.iter().enumerate().take(last + 1).skip(first) {
                        let x = position - offset as f64;
                        sum += f64::from(*value) * windowed_sinc(x, cutoff, reach);
                    }
                }
                // Fewer or more samples per second must add up to as much.
                coefficients.push((sum * step) as f32);
            }
        }
        let delays = old
            .delays
            .iter()
            .map(|delay| delay.map(|delay| (f64::from(delay) / step) as f32))
            .collect();
        Self::from_parts(
            sample_rate,
            taps,
            old.directions.clone(),
            coefficients,
            delays,
            old.rings.clone(),
        )
    }
}

fn windowed_sinc(x: f64, cutoff: f64, reach: f64) -> f64 {
    let window = 0.5 + 0.5 * (std::f64::consts::PI * x / reach).cos();
    let angle = std::f64::consts::PI * x * cutoff;
    let sinc = if angle.abs() < 1e-9 {
        1.0
    } else {
        angle.sin() / angle
    };
    cutoff * sinc * window
}

/// Plays voices as if from their direction, for a listener with headphones.
///
/// Give it to the voices as their [`SpatialModelKind::Custom`] model on a
/// stereo output. A mono source comes from the emitter's direction. A stereo
/// source becomes two sounds, 30 degrees to either side of it; put the
/// emitter at the listener for music that stays in front of the listener's
/// face, with [`MultichannelMode::Spatialize`]. Moving sounds cross-fade
/// between directions.
///
/// One `Arc<Hrtf>` serves every voice.
///
/// [`MultichannelMode::Spatialize`]: crate::MultichannelMode::Spatialize
///
/// ```
/// use quasar_audio::*;
/// use std::sync::Arc;
///
/// // A real set has hundreds of directions, loaded from the game's data.
/// let set = HrtfSet::new(48_000, &[HrtfResponse {
///     azimuth: 0.0,
///     elevation: 0.0,
///     left: vec![0.9, 0.1],
///     right: vec![0.9, 0.1],
///     left_delay: 0.0,
///     right_delay: 0.0,
/// }])?;
/// let distance = SpatialModelKind::Linear { min_distance: 1.0, max_distance: 16.0 };
/// let mixer = Mixer::new(MixerConfig::default())?;
/// let hrtf = Arc::new(Hrtf::new(&set, mixer.sample_rate(), distance)?);
/// let playback = PlaybackConfig {
///     spatial: Some(SpatialConfig {
///         position: [4.0, 0.0, -2.0],
///         model: SpatialModelKind::Custom(hrtf),
///         ..Default::default()
///     }),
///     ..Default::default()
/// };
/// # let _ = playback;
/// # Ok::<(), AudioError>(())
/// ```
#[derive(Debug, Clone)]
pub struct Hrtf {
    set: HrtfSet,
    distance: SpatialModelKind,
}
impl Hrtf {
    /// Uses `set` in a mixer that runs at `sample_rate`, resampling it if
    /// need be. `distance` gives the volume: a built-in model, or a game's
    /// own through its [`SpatialModel::evaluate`].
    pub fn new(set: &HrtfSet, sample_rate: u32, distance: SpatialModelKind) -> AudioResult<Self> {
        Ok(Self {
            set: set.resampled(sample_rate)?,
            distance,
        })
    }
}

/// Which responses a voice wants: a direction, and a gain for its distance.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Aim {
    direction: [f32; 3],
    gain: f32,
}
/// The responses for one [`Aim`].
struct Filter {
    aim: Option<Aim>,
    ears: [Vec<f32>; 2],
    delays: [usize; 2],
}
impl Filter {
    fn new(taps: usize) -> Self {
        Self {
            aim: None,
            ears: [vec![0.0; taps], vec![0.0; taps]],
            delays: [0; 2],
        }
    }
    fn is_silent(&self) -> bool {
        self.aim.is_none_or(|aim| aim.gain == 0.0)
    }
    /// Adds one ear's response to `input` (history first) to `out`, which
    /// belongs to the samples from `start` on.
    fn add(&self, ear: usize, input: &[f32], start: usize, out: &mut [f32]) {
        if self.is_silent() {
            return;
        }
        let start = start - self.delays[ear];
        let frames = out.len();
        // Four taps at a time, over the whole block, vectorises well.
        let (fours, rest) = self.ears[ear].as_chunks::<4>();
        for (index, [a, b, c, d]) in fours.iter().enumerate() {
            let last = start - index * 4;
            let recent = &input[last - 3..last + frames];
            for (out, x) in out.iter_mut().zip(recent.windows(4)) {
                *out += a * x[3] + b * x[2] + c * x[1] + d * x[0];
            }
        }
        for (index, tap) in rest.iter().enumerate() {
            let last = start - fours.len() * 4 - index;
            for (out, x) in out.iter_mut().zip(&input[last..last + frames]) {
                *out += tap * x;
            }
        }
    }
}
/// The filters of one source channel.
struct Channel {
    current: Filter,
    previous: Filter,
    /// Frames of the cross-fade from `previous` still to play.
    fade: usize,
}
struct VoiceState {
    channels: [Channel; 2],
    from: [f32; FADE_FRAMES],
    to: [f32; FADE_FRAMES],
}

impl Responses {
    /// The nearest responses and their weights, which fall to zero at the
    /// fifth nearest direction, so that they change smoothly as others take
    /// over.
    fn nearest(&self, wanted: [f32; 3]) -> [(f32, usize); NEIGHBOURS] {
        let mut nearest = [(f32::INFINITY, 0usize); NEIGHBOURS + 1];
        for (index, direction) in self.directions.iter().enumerate() {
            let distance = 2.0 - 2.0 * dot(*direction, wanted);
            if distance < nearest[NEIGHBOURS].0 {
                nearest[NEIGHBOURS] = (distance, index);
                let mut slot = NEIGHBOURS;
                while slot > 0 && nearest[slot].0 < nearest[slot - 1].0 {
                    nearest.swap(slot, slot - 1);
                    slot -= 1;
                }
            }
        }
        for (distance, _) in &mut nearest {
            *distance = distance.max(0.0).sqrt();
        }
        let reach = if nearest[NEIGHBOURS].0.is_finite() {
            nearest[NEIGHBOURS].0
        } else {
            2.0
        } * 1.001;
        let mut weights = [0.0f32; NEIGHBOURS];
        for (weight, (distance, _)) in weights.iter_mut().zip(nearest) {
            if distance.is_finite() {
                let distance = distance.max(1e-4);
                *weight = ((reach - distance).max(0.0) / (reach * distance)).powi(2);
            }
        }
        let total: f32 = weights.iter().sum();
        if total <= 0.0 {
            weights = [1.0, 0.0, 0.0, 0.0];
        } else {
            weights = weights.map(|weight| weight / total);
        }
        std::array::from_fn(|slot| (weights[slot], nearest[slot].1))
    }
    /// The responses around a direction in a set of rings, and their
    /// bilinear weights.
    fn around(&self, [right, up, front]: [f32; 3]) -> [(f32, usize); NEIGHBOURS] {
        let azimuth = right.atan2(front).to_degrees();
        let elevation = up.atan2(right.hypot(front)).to_degrees();
        let above = self
            .rings
            .partition_point(|ring| ring.elevation <= elevation);
        let low = self.rings[above.saturating_sub(1)];
        let high = self.rings[above.min(self.rings.len() - 1)];
        let rise = if high.elevation > low.elevation {
            (elevation - low.elevation) / (high.elevation - low.elevation)
        } else {
            0.0
        };
        let ([a, b], across_low) = low.around(azimuth);
        let ([c, d], across_high) = high.around(azimuth);
        [
            ((1.0 - rise) * (1.0 - across_low), a),
            ((1.0 - rise) * across_low, b),
            (rise * (1.0 - across_high), c),
            (rise * across_high, d),
        ]
    }
    /// Fills `filter` with the responses for `aim`.
    fn blend(&self, aim: Aim, filter: &mut Filter) {
        let blended = if self.rings.is_empty() {
            self.nearest(aim.direction)
        } else {
            self.around(aim.direction)
        };
        let mut delays = [0.0f32; 2];
        for ear in &mut filter.ears {
            ear.fill(0.0);
        }
        for (weight, index) in blended {
            if weight == 0.0 {
                continue;
            }
            for (ear, filter) in filter.ears.iter_mut().enumerate() {
                let start = (index * 2 + ear) * self.taps;
                let response = &self.coefficients[start..start + self.taps];
                for (out, value) in filter.iter_mut().zip(response) {
                    *out += weight * aim.gain * value;
                }
                delays[ear] += weight * self.delays[index][ear];
            }
        }
        filter.delays = delays.map(|delay| (delay.round() as usize).min(self.longest_delay));
        filter.aim = Some(aim);
    }
}

impl SpatialModel for Hrtf {
    fn evaluate(&self, listener: &Listener, emitter: [f32; 3]) -> SpatialGain {
        spatial::evaluate(listener, emitter, &self.distance, 1.0)
    }
    fn renders_blocks(&self) -> bool {
        true
    }
    fn history(&self) -> usize {
        self.set.inner.taps + self.set.inner.longest_delay
    }
    fn voice_state(&self) -> Box<dyn Any + Send> {
        let filter = || Filter::new(self.set.inner.taps);
        let channel = || Channel {
            current: filter(),
            previous: filter(),
            fade: 0,
        };
        Box::new(VoiceState {
            channels: [channel(), channel()],
            from: [0.0; FADE_FRAMES],
            to: [0.0; FADE_FRAMES],
        })
    }
    fn render_block(
        &self,
        input: &RenderInput<'_>,
        state: &mut (dyn Any + Send),
        left: &mut [f32],
        right: &mut [f32],
    ) {
        let Some(state) = state.downcast_mut::<VoiceState>() else {
            return;
        };
        let gain = self.evaluate(input.listener, input.emitter).gain;
        let mut direction = local_direction(input.listener, input.emitter);
        if direction == [0.0; 3] {
            direction = [0.0, 0.0, 1.0];
        }
        let turns: &[f32] = if input.channels.len() == 2 {
            &[-30.0, 30.0]
        } else {
            &[0.0]
        };
        let frames = left.len();
        let mut ears = [left, right];
        for ((samples, turn), channel) in input.channels.iter().zip(turns).zip(&mut state.channels)
        {
            let aim = Aim {
                direction: turned(direction, *turn),
                gain,
            };
            let mut done = 0;
            while done < frames {
                if channel.current.aim.is_none() {
                    self.set.inner.blend(aim, &mut channel.current);
                } else if channel.fade == 0 && channel.current.aim != Some(aim) {
                    std::mem::swap(&mut channel.current, &mut channel.previous);
                    self.set.inner.blend(aim, &mut channel.current);
                    channel.fade = FADE_FRAMES;
                }
                let start = input.history + done;
                if channel.fade == 0 {
                    for (ear, out) in ears.iter_mut().enumerate() {
                        channel.current.add(ear, samples, start, &mut out[done..]);
                    }
                    break;
                }
                let count = channel.fade.min(frames - done);
                let faded = FADE_FRAMES - channel.fade;
                for (ear, out) in ears.iter_mut().enumerate() {
                    let (from, to) = (&mut state.from[..count], &mut state.to[..count]);
                    from.fill(0.0);
                    to.fill(0.0);
                    channel.previous.add(ear, samples, start, from);
                    channel.current.add(ear, samples, start, to);
                    let out = &mut out[done..done + count];
                    for (i, (out, (from, to))) in
                        out.iter_mut().zip(from.iter().zip(to.iter())).enumerate()
                    {
                        let t = (faded + i + 1) as f32 / FADE_FRAMES as f32;
                        *out += from + (to - from) * t;
                    }
                }
                channel.fade -= count;
                done += count;
            }
        }
    }
}

/// `direction` (right, up, front) turned clockwise by `degrees`.
fn turned([right, up, front]: [f32; 3], degrees: f32) -> [f32; 3] {
    let (sin, cos) = degrees.to_radians().sin_cos();
    [right * cos + front * sin, up, front * cos - right * sin]
}
