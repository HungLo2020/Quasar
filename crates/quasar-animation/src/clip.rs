use crate::error::finite;
use crate::{AnimationError, AnimationResult, Pose, Value};
use std::ops::{Bound, RangeBounds};
use std::sync::Arc;

/// How a [`Track`] gets from one key to the next. One key can have its own
/// way, see [`Track::with_ease`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum Interpolation {
    /// The value stays until the next key.
    Step,
    /// In a straight line.
    Linear,
    /// Starts and stops gently at every key.
    Smooth,
    /// Runs through the keys in a curve, without stopping at them.
    Cubic,
}

/// How the value goes on from one key to the next one ([`Track::with_ease`]).
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "snake_case")
)]
pub enum Ease {
    /// It stays until the next key.
    Step,
    Linear,
    /// Starts and stops gently.
    Smooth,
    /// A curve from `[0, 0]` to `[1, 1]` that leaves towards the point `[x1,
    /// y1]` and arrives from `[x2, y2]`, like `cubic-bezier` in CSS. Along x
    /// is the time, from 0 to 1. A y outside of that goes past the value and
    /// comes back.
    #[cfg_attr(feature = "serde", serde(untagged))]
    Curve([f32; 4]),
}

impl Ease {
    /// How much of the way is done after `part` of the time, both from 0 to
    /// 1.
    ///
    /// ```
    /// use quasar_animation::Ease;
    /// assert_eq!(Ease::Smooth.at(0.5), 0.5);
    /// assert!(Ease::Curve([0.4, 0.0, 1.0, 1.0]).at(0.5) < 0.4);
    /// ```
    pub fn at(self, part: f32) -> f32 {
        match self {
            Self::Step => {
                if part >= 1.0 {
                    1.0
                } else {
                    0.0
                }
            }
            Self::Linear => part,
            Self::Smooth => part * part * (3.0 - 2.0 * part),
            Self::Curve([x1, y1, x2, y2]) => {
                if part <= 0.0 || part >= 1.0 {
                    return part.clamp(0.0, 1.0);
                }
                let along = |a: f32, b: f32, s: f32| {
                    let r = 1.0 - s;
                    3.0 * r * r * s * a + 3.0 * r * s * s * b + s * s * s
                };
                // x only grows, so halving always finds it.
                let (mut low, mut high) = (0.0, 1.0);
                for _ in 0..20 {
                    let middle = (low + high) / 2.0;
                    if along(x1, x2, middle) < part {
                        low = middle;
                    } else {
                        high = middle;
                    }
                }
                along(y1, y2, (low + high) / 2.0)
            }
        }
    }

    fn is_valid(self) -> bool {
        match self {
            Self::Curve(c @ [x1, _, x2, _]) => {
                let time = 0.0..=1.0;
                c.iter().all(|v| v.is_finite()) && time.contains(&x1) && time.contains(&x2)
            }
            _ => true,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Keyframe {
    pub time: f32,
    pub value: Value,
}

impl Keyframe {
    pub fn new(time: f32, value: Value) -> Self {
        Self { time, value }
    }
}

/// A named property channel.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(try_from = "TrackFile")
)]
pub struct Track {
    property: Arc<str>,
    interpolation: Interpolation,
    keyframes: Vec<Keyframe>,
    /// How each key goes on, if one has its own way; or empty.
    #[cfg_attr(feature = "serde", serde(skip_serializing_if = "Vec::is_empty"))]
    eases: Vec<Option<Ease>>,
}

/// What a file says about a [`Track`], before it is checked.
#[cfg(feature = "serde")]
#[derive(serde::Deserialize)]
struct TrackFile {
    property: String,
    interpolation: Interpolation,
    keyframes: Vec<Keyframe>,
    #[serde(default)]
    eases: Vec<Option<Ease>>,
}

#[cfg(feature = "serde")]
impl TryFrom<TrackFile> for Track {
    type Error = AnimationError;

    fn try_from(file: TrackFile) -> AnimationResult<Self> {
        let mut track = Self::new(file.property, file.interpolation, file.keyframes)?;
        for (key, ease) in file.eases.into_iter().enumerate() {
            if let Some(ease) = ease {
                track = track.with_ease(key, ease)?;
            }
        }
        Ok(track)
    }
}

impl Track {
    pub fn new(
        property: impl Into<String>,
        interpolation: Interpolation,
        keyframes: Vec<Keyframe>,
    ) -> AnimationResult<Self> {
        let property: Arc<str> = Arc::from(property.into());
        if property.is_empty() {
            return Err(AnimationError::EmptyTrack);
        }
        if keyframes.is_empty() {
            return Err(AnimationError::EmptyTrack);
        }
        let mut previous = None;
        let kind = keyframes[0].value;
        for keyframe in &keyframes {
            finite(keyframe.time)?;
            if keyframe.time < 0.0 {
                return Err(AnimationError::InvalidKeyframeOrder);
            }
            if !keyframe.value.is_finite() {
                return Err(AnimationError::NonFinite);
            }
            if !keyframe.value.same_kind(kind) {
                return Err(AnimationError::ValueTypeMismatch);
            }
            if previous.is_some_and(|time| keyframe.time <= time) {
                return Err(AnimationError::InvalidKeyframeOrder);
            }
            previous = Some(keyframe.time);
        }
        if matches!(kind, Value::Bool(_) | Value::U32(_)) && interpolation != Interpolation::Step {
            return Err(AnimationError::UnsupportedInterpolation);
        }
        Ok(Self {
            property,
            interpolation,
            keyframes,
            eases: Vec::new(),
        })
    }

    /// Lets the value go on in its own way from the key with the number
    /// `key`, counted from 0, to the next one.
    ///
    /// ```
    /// use quasar_animation::{Ease, Interpolation, Keyframe, Track, Value};
    /// let keys = [0.0, 1.0, 2.0].map(|t| Keyframe::new(t, Value::Float(t)));
    /// let track = Track::new("x", Interpolation::Linear, keys.to_vec())?;
    /// // Swings past 1 before it gets there.
    /// let track = track.with_ease(0, Ease::Curve([0.3, 0.0, 0.4, 1.6]))?;
    /// assert!(track.sample(0.8).as_f32() > Some(1.0));
    /// assert_eq!(track.sample(1.5), Value::Float(1.5));
    /// # Ok::<(), quasar_animation::AnimationError>(())
    /// ```
    pub fn with_ease(mut self, key: usize, ease: Ease) -> AnimationResult<Self> {
        let jumps = matches!(self.keyframes[0].value, Value::Bool(_) | Value::U32(_));
        if key >= self.keyframes.len() || !ease.is_valid() || (jumps && ease != Ease::Step) {
            return Err(AnimationError::UnsupportedInterpolation);
        }
        self.eases.resize(self.keyframes.len(), None);
        self.eases[key] = Some(ease);
        Ok(self)
    }

    /// The own way of a key, if it has one ([`with_ease`](Self::with_ease)).
    pub fn ease(&self, key: usize) -> Option<Ease> {
        self.eases.get(key).copied().flatten()
    }

    /// Whether values go straight from key to key, or stay.
    #[cfg(feature = "math")]
    pub(crate) fn is_plain(&self) -> bool {
        let plain = [Interpolation::Step, Interpolation::Linear];
        self.eases.is_empty() && plain.contains(&self.interpolation)
    }

    pub fn property(&self) -> &str {
        &self.property
    }

    pub fn interpolation(&self) -> Interpolation {
        self.interpolation
    }

    pub fn keyframes(&self) -> &[Keyframe] {
        &self.keyframes
    }

    pub fn sample(&self, time: f32) -> Value {
        let first = self.keyframes[0];
        let last = self.keyframes[self.keyframes.len() - 1];
        if time <= first.time {
            return first.value;
        }
        if time >= last.time {
            return last.value;
        }
        let right = self
            .keyframes
            .partition_point(|keyframe| keyframe.time <= time);
        if right < self.keyframes.len() && self.keyframes[right].time == time {
            return self.keyframes[right].value;
        }
        let left = right - 1;
        let left_key = self.keyframes[left];
        let right_key = self.keyframes[right];
        let span = right_key.time - left_key.time;
        if span <= f32::EPSILON {
            return right_key.value;
        }
        let t = (time - left_key.time) / span;
        let ease = match (self.ease(left), self.interpolation) {
            (Some(ease), _) => ease,
            (None, Interpolation::Step) => Ease::Step,
            (None, Interpolation::Linear) => Ease::Linear,
            (None, Interpolation::Smooth) => Ease::Smooth,
            (None, Interpolation::Cubic) => return self.through(left, t),
        };
        if ease == Ease::Step {
            return left_key.value;
        }
        left_key
            .value
            .mix(right_key.value, ease.at(t))
            .unwrap_or(right_key.value)
    }

    /// The value after `t` of the way from the key `left` to the next one, on
    /// a curve through the keys around them.
    fn through(&self, left: usize, t: f32) -> Value {
        let keys = &self.keyframes;
        let around = [left.saturating_sub(1), left, left + 1, left + 2];
        let [before, from, to, after] = around.map(|i| keys[i.min(keys.len() - 1)]);
        let span = to.time - from.time;
        // How fast it is at a key: as on the straight way past it.
        let slope = |a: Keyframe, b: Keyframe| span / (b.time - a.time);
        let (out, into) = (slope(before, to), slope(from, after));
        let (t2, t3) = (t * t, t * t * t);
        let [h0, h1, h2, h3] = [
            2.0 * t3 - 3.0 * t2 + 1.0,
            3.0 * t2 - 2.0 * t3,
            t3 - 2.0 * t2 + t,
            t3 - t2,
        ];
        let curve = |a: f32, b: f32, c: f32, d: f32| {
            b * h0 + c * h1 + (c - a) * out * h2 + (d - b) * into * h3
        };
        let [a, b, c, d] = [before, from, to, after].map(|k| k.value);
        match (a, b, c, d) {
            (Value::Float(a), Value::Float(b), Value::Float(c), Value::Float(d)) => {
                Value::Float(curve(a, b, c, d))
            }
            (Value::Vec2(a), Value::Vec2(b), Value::Vec2(c), Value::Vec2(d)) => {
                Value::Vec2(std::array::from_fn(|i| curve(a[i], b[i], c[i], d[i])))
            }
            (Value::Vec3(a), Value::Vec3(b), Value::Vec3(c), Value::Vec3(d)) => {
                Value::Vec3(std::array::from_fn(|i| curve(a[i], b[i], c[i], d[i])))
            }
            (Value::Vec4(a), Value::Vec4(b), Value::Vec4(c), Value::Vec4(d)) => {
                Value::Vec4(std::array::from_fn(|i| curve(a[i], b[i], c[i], d[i])))
            }
            (Value::Quat(a), Value::Quat(b), Value::Quat(c), Value::Quat(d)) => {
                // A rotation has two signs: those that are nearest go
                // together.
                let near = |q: [f32; 4], to: [f32; 4]| {
                    let same = q.iter().zip(to).map(|(q, to)| q * to).sum::<f32>() >= 0.0;
                    if same { q } else { q.map(|v| -v) }
                };
                let (a, c) = (near(a, b), near(c, b));
                let d = near(d, c);
                let sum: [f32; 4] = std::array::from_fn(|i| curve(a[i], b[i], c[i], d[i]));
                let length = sum.iter().map(|v| v * v).sum::<f32>().sqrt();
                Value::Quat(if length > 1e-6 {
                    sum.map(|v| v / length)
                } else {
                    b
                })
            }
            _ => b,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Marker {
    pub time: f32,
    pub name: String,
}

impl Marker {
    pub fn new(time: f32, name: impl Into<String>) -> Self {
        Self {
            time,
            name: name.into(),
        }
    }
}

/// The markers that are passed when a timeline moves on from the time `from`,
/// which was reached before, to `to`, in that order. `back` is whether it
/// plays backwards, and `around` whether it came past its end and started
/// over on the way.
///
/// ```
/// use quasar_animation::{Marker, passed};
/// let steps = [Marker::new(0.1, "left"), Marker::new(0.6, "right")];
/// let names = |from, to, back, around| {
///     let passed = passed(&steps, from, to, back, around);
///     passed.iter().map(|m| m.name.as_str()).collect::<Vec<_>>()
/// };
/// assert_eq!(names(0.0, 0.2, false, false), ["left"]);
/// assert_eq!(names(0.5, 0.2, false, true), ["right", "left"]);
/// assert_eq!(names(0.2, 0.5, true, true), ["left", "right"]);
/// ```
pub fn passed(markers: &[Marker], from: f32, to: f32, back: bool, around: bool) -> Vec<&Marker> {
    use Bound::{Excluded, Included, Unbounded};
    let parts = match (back, around) {
        (false, false) => [Some((Excluded(from), Included(to))), None],
        (false, true) => [
            Some((Excluded(from), Unbounded)),
            Some((Unbounded, Included(to))),
        ],
        (true, false) => [Some((Included(to), Excluded(from))), None],
        (true, true) => [
            Some((Unbounded, Excluded(from))),
            Some((Included(to), Unbounded)),
        ],
    };
    let mut out = Vec::new();
    for part in parts.into_iter().flatten() {
        let start = out.len();
        out.extend(markers.iter().filter(|m| part.contains(&m.time)));
        out[start..].sort_by(|a: &&Marker, b| a.time.total_cmp(&b.time));
        if back {
            out[start..].reverse();
        }
    }
    out
}

/// Immutable animation timeline shared by players and state definitions.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(try_from = "ClipFile")
)]
pub struct Clip {
    name: String,
    duration: f32,
    tracks: Vec<Track>,
    markers: Vec<Marker>,
}

/// What a file says about a [`Clip`], before it is checked.
#[cfg(feature = "serde")]
#[derive(serde::Deserialize)]
struct ClipFile {
    name: String,
    duration: f32,
    tracks: Vec<Track>,
    markers: Vec<Marker>,
}

#[cfg(feature = "serde")]
impl TryFrom<ClipFile> for Clip {
    type Error = AnimationError;

    fn try_from(file: ClipFile) -> AnimationResult<Self> {
        Self::new(file.name, file.duration, file.tracks, file.markers)
    }
}

impl Clip {
    pub fn new(
        name: impl Into<String>,
        duration: f32,
        mut tracks: Vec<Track>,
        mut markers: Vec<Marker>,
    ) -> AnimationResult<Self> {
        let name = name.into();
        finite(duration)?;
        if duration <= 0.0 {
            return Err(AnimationError::InvalidDuration);
        }
        if name.is_empty() {
            return Err(AnimationError::EmptyClip);
        }
        let mut properties = std::collections::BTreeSet::new();
        for track in &tracks {
            if !properties.insert(track.property.to_string()) {
                return Err(AnimationError::DuplicateProperty);
            }
            if track
                .keyframes
                .last()
                .is_some_and(|keyframe| keyframe.time > duration)
            {
                return Err(AnimationError::InvalidKeyframeOrder);
            }
        }
        for marker in &markers {
            finite(marker.time)?;
            if marker.time < 0.0 || marker.time > duration || marker.name.is_empty() {
                return Err(AnimationError::InvalidMarker);
            }
        }
        markers.sort_by(|left, right| {
            left.time
                .total_cmp(&right.time)
                .then_with(|| left.name.cmp(&right.name))
        });
        tracks.sort_by(|left, right| left.property.cmp(&right.property));
        Ok(Self {
            name,
            duration,
            tracks,
            markers,
        })
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn duration(&self) -> f32 {
        self.duration
    }

    pub fn tracks(&self) -> &[Track] {
        &self.tracks
    }

    pub fn markers(&self) -> &[Marker] {
        &self.markers
    }

    /// Samples all tracks at `time`, clamped to the clip range.
    pub fn sample(&self, time: f32) -> Pose {
        let time = time.clamp(0.0, self.duration);
        let mut pose = Pose::new();
        for track in &self.tracks {
            pose.insert_shared(track.property.clone(), track.sample(time));
        }
        pose
    }

    /// Samples into a caller-owned pose, reusing its key allocations. Stale
    /// properties from a different clip are retained; use a fresh pose when
    /// property sets differ.
    pub fn sample_into(&self, time: f32, pose: &mut Pose) {
        let time = time.clamp(0.0, self.duration);
        if pose.fill_from_tracks(&self.tracks, time) {
            return;
        }
        for track in &self.tracks {
            pose.insert_shared(track.property.clone(), track.sample(time));
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub enum LoopMode {
    #[default]
    Once,
    Loop,
    PingPong,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PlaybackEvent {
    pub clip: String,
    pub marker: String,
    pub time: f32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Playback {
    pub events: Vec<PlaybackEvent>,
    /// Number of end/start boundaries crossed this advance.
    pub wraps: u64,
    /// Full cycles whose markers were intentionally not enumerated for a very
    /// large timestep.
    pub skipped_loops: u64,
    /// Ping-pong segment expansion stopped at its safety cap.
    pub truncated: bool,
}

const PINGPONG_SEGMENT_LIMIT: usize = 1024;

/// Caller-owned playback cursor.
#[derive(Clone, Debug)]
pub struct Player {
    clip: Arc<Clip>,
    time: f32,
    speed: f32,
    loop_mode: LoopMode,
    playing: bool,
    direction: f32,
}

impl Player {
    pub fn new(clip: Arc<Clip>, loop_mode: LoopMode) -> Self {
        Self {
            clip,
            time: 0.0,
            speed: 1.0,
            loop_mode,
            playing: true,
            direction: 1.0,
        }
    }

    pub fn clip(&self) -> &Arc<Clip> {
        &self.clip
    }

    pub fn replace_clip(&mut self, clip: Arc<Clip>, loop_mode: LoopMode) {
        self.clip = clip;
        self.loop_mode = loop_mode;
        self.rewind();
    }

    pub fn time(&self) -> f32 {
        self.time
    }

    pub fn speed(&self) -> f32 {
        self.speed
    }

    pub fn set_speed(&mut self, speed: f32) -> AnimationResult<()> {
        self.speed = finite(speed)?;
        if self.time == 0.0 {
            self.direction = if self.speed < 0.0 { -1.0 } else { 1.0 };
        }
        Ok(())
    }

    pub fn loop_mode(&self) -> LoopMode {
        self.loop_mode
    }

    pub fn set_loop_mode(&mut self, loop_mode: LoopMode) {
        self.loop_mode = loop_mode;
    }

    pub fn is_playing(&self) -> bool {
        self.playing
    }

    pub fn play(&mut self) {
        self.playing = true;
    }

    pub fn pause(&mut self) {
        self.playing = false;
    }

    /// Plays from the start: the end of the clip when the speed is negative.
    pub fn reset(&mut self) {
        self.rewind();
        self.playing = true;
    }

    fn rewind(&mut self) {
        (self.time, self.direction) = if self.speed < 0.0 {
            (self.clip.duration, -1.0)
        } else {
            (0.0, 1.0)
        };
    }

    pub fn seek(&mut self, time: f32) -> AnimationResult<()> {
        finite(time)?;
        self.time = match self.loop_mode {
            LoopMode::Once => time.clamp(0.0, self.clip.duration),
            LoopMode::Loop => time.rem_euclid(self.clip.duration),
            LoopMode::PingPong => {
                let duration = self.clip.duration;
                let phase = time.rem_euclid(duration * 2.0);
                if phase <= duration {
                    phase
                } else {
                    duration * 2.0 - phase
                }
            }
        };
        Ok(())
    }

    pub fn sample(&self) -> Pose {
        self.clip.sample(self.time)
    }

    pub fn sample_into(&self, pose: &mut Pose) {
        self.clip.sample_into(self.time, pose);
    }

    /// Advances by `delta_seconds` using current speed and loop mode.
    pub fn advance(&mut self, delta_seconds: f32) -> AnimationResult<Playback> {
        finite(delta_seconds)?;
        if delta_seconds < 0.0 {
            return Err(AnimationError::InvalidDuration);
        }
        if !self.playing || self.speed == 0.0 || delta_seconds == 0.0 {
            return Ok(Playback::default());
        }
        let mut playback = Playback::default();
        match self.loop_mode {
            LoopMode::Once => self.advance_once(delta_seconds, &mut playback),
            LoopMode::Loop => self.advance_loop(delta_seconds, &mut playback),
            LoopMode::PingPong => self.advance_pingpong(delta_seconds, &mut playback),
        }
        Ok(playback)
    }

    fn advance_once(&mut self, delta_seconds: f32, playback: &mut Playback) {
        let delta = delta_seconds * self.speed;
        if delta > 0.0 {
            let next = (self.time + delta).min(self.clip.duration);
            self.collect(next, false, false, playback);
            self.time = next;
            if next >= self.clip.duration {
                self.playing = false;
            }
        } else {
            let next = (self.time + delta).max(0.0);
            self.collect(next, true, false, playback);
            self.time = next;
            if next <= 0.0 {
                self.playing = false;
            }
        }
    }

    fn advance_loop(&mut self, delta_seconds: f32, playback: &mut Playback) {
        let delta = delta_seconds * self.speed;
        let duration = self.clip.duration;
        if delta > 0.0 {
            let total = f64::from(self.time) + f64::from(delta);
            let duration_f = f64::from(duration);
            if total < duration_f {
                self.collect(total as f32, false, false, playback);
                self.time = total as f32;
            } else {
                let remaining = total - duration_f;
                let wraps_f = (remaining / duration_f).floor();
                let wraps = if wraps_f >= u64::MAX as f64 {
                    u64::MAX
                } else {
                    wraps_f as u64 + 1
                };
                let partial = (remaining % duration_f) as f32;
                self.collect(partial, false, true, playback);
                playback.wraps = wraps;
                playback.skipped_loops = wraps.saturating_sub(1);
                self.time = partial;
            }
        } else {
            let total = f64::from(self.time) + f64::from(delta);
            let duration_f = f64::from(duration);
            if total >= 0.0 {
                self.collect(total as f32, true, false, playback);
                self.time = total as f32;
            } else {
                let remaining = -total;
                let wraps_f = (remaining / duration_f).floor();
                let wraps = if wraps_f >= u64::MAX as f64 {
                    u64::MAX
                } else {
                    wraps_f as u64 + 1
                };
                let traveled = (remaining % duration_f) as f32;
                let partial = (duration - traveled).max(0.0);
                self.collect(partial, true, true, playback);
                playback.wraps = wraps;
                playback.skipped_loops = wraps.saturating_sub(1);
                self.time = partial;
            }
        }
    }

    fn advance_pingpong(&mut self, delta_seconds: f32, playback: &mut Playback) {
        let mut remaining = delta_seconds * self.speed.abs();
        let duration = self.clip.duration;
        let mut segments = 0usize;
        while remaining > f32::EPSILON && segments < PINGPONG_SEGMENT_LIMIT {
            segments += 1;
            if self.time <= 0.0 && self.direction < 0.0 {
                self.direction = 1.0;
            }
            if self.time >= duration && self.direction > 0.0 {
                self.direction = -1.0;
            }
            let forward = self.direction > 0.0;
            if forward {
                let available = (duration - self.time).max(0.0);
                let step = remaining.min(available);
                self.collect(self.time + step, false, false, playback);
                self.time += step;
                remaining -= step;
                if self.time >= duration {
                    self.time = duration;
                    self.direction = -1.0;
                    playback.wraps += 1;
                }
            } else {
                let step = remaining.min(self.time);
                self.collect(self.time - step, true, false, playback);
                self.time -= step;
                remaining -= step;
                if self.time <= 0.0 {
                    self.time = 0.0;
                    self.direction = 1.0;
                    playback.wraps += 1;
                }
            }
        }
        if remaining > f32::EPSILON {
            playback.truncated = true;
        }
    }

    /// Adds the markers that are passed on the way to `to`.
    fn collect(&self, to: f32, back: bool, around: bool, playback: &mut Playback) {
        let passed = passed(&self.clip.markers, self.time, to, back, around);
        playback.events.extend(passed.iter().map(|m| PlaybackEvent {
            clip: self.clip.name.clone(),
            marker: m.name.clone(),
            time: m.time,
        }));
    }
}
