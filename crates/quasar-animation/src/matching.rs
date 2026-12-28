//! Motion matching: choosing the moment of some clips that fits best to what
//! a figure does now and to where it should go.
use crate::{
    AnimationError, AnimationResult, Marker, Parameters, RootMotion, Skeleton, SkeletonClip, passed,
};
use quasar_math::{Affine3A, Vec3};
use std::ops::Range;

/// How moments of clips are chosen, instead of mixing clips like a
/// [`Blend`](crate::Blend): a few times a second, the figure goes on at the
/// moment where it is posed most like now and that then goes most like it
/// should. The better the clips cover how it can move, the better it looks:
/// starting, stopping and turning too, not only walking on.
///
/// [`MotionIndex`] finds the moments, and [`Matched`] plays them.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct MotionMatching {
    /// The clips it chooses from. Their bones carry the figure along, see
    /// [`RootMotion`].
    pub clips: Vec<String>,
    /// The bones that must not jump, mostly the feet.
    pub bones: Vec<String>,
    /// The parameter that says how fast to go to the figure's right, in units
    /// a second.
    pub right: String,
    /// The parameter that says how fast to go ahead.
    pub ahead: String,
    /// The parameter that says how far to turn to the left, in degrees.
    pub turn: String,
    /// How many seconds ahead it compares where a clip goes with where the
    /// figure should.
    pub looks: Vec<f32>,
    /// How much it counts to go where it should. More obeys sooner, less looks
    /// smoother.
    pub obeys: f32,
    /// In how many seconds the figure should be half as far from how it should
    /// go.
    pub reacts: f32,
    /// Seconds from one search to the next.
    pub every: f32,
    /// Seconds it takes to fade over to another moment.
    pub fade: f32,
}

impl Default for MotionMatching {
    fn default() -> Self {
        Self {
            clips: Vec::new(),
            bones: Vec::new(),
            right: "right".into(),
            ahead: "ahead".into(),
            turn: "turn".into(),
            looks: vec![0.2, 0.4, 0.6],
            obeys: 1.0,
            reacts: 0.15,
            every: 0.1,
            fade: 0.2,
        }
    }
}

impl MotionMatching {
    /// Chooses from `clips`, and keeps `bones` from jumping.
    pub fn new(
        clips: impl IntoIterator<Item = impl Into<String>>,
        bones: impl IntoIterator<Item = impl Into<String>>,
    ) -> Self {
        Self {
            clips: clips.into_iter().map(Into::into).collect(),
            bones: bones.into_iter().map(Into::into).collect(),
            ..Self::default()
        }
    }

    /// The first thing that can't work in it.
    pub fn problem(&self) -> Option<String> {
        if self.clips.is_empty() {
            return Some("motion matching has no clips to choose from".into());
        }
        let positive = |v: &f32| v.is_finite() && *v > 0.0;
        if self.looks.is_empty() || !self.looks.iter().all(positive) {
            return Some("motion matching has to look some seconds ahead".into());
        }
        let times = [self.obeys, self.reacts, self.every, self.fade];
        let fine = times.iter().all(|v| v.is_finite() && *v >= 0.0);
        (!fine).then(|| "a number of motion matching can't be less than 0".into())
    }

    /// Where the figure should go, as `parameters` say it.
    pub fn wanted(&self, parameters: &Parameters) -> WantedMotion {
        WantedMotion {
            velocity: Vec3::new(
                -parameters.number(&self.right),
                0.0,
                parameters.number(&self.ahead),
            ),
            turn: parameters.number(&self.turn).to_radians(),
        }
    }
}

/// How a figure should go on.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WantedMotion {
    /// How fast, in units a second and in the figure's space: +Z is ahead and
    /// +X to its left.
    pub velocity: Vec3,
    /// How far it should turn to the left, in radians.
    pub turn: f32,
}

/// A clip in a [`MotionIndex`].
#[derive(Clone, Debug)]
struct Taken {
    name: String,
    length: f32,
    /// Ends like it starts, so it can go on from there.
    loops: bool,
    /// Its rows.
    rows: Range<usize>,
}

impl Taken {
    /// The time in it `by` seconds after `time`, how often it started over on
    /// the way, and what is left after an end where it stops.
    fn after(&self, time: f32, by: f32) -> (f32, i32, f32) {
        let to = time + by;
        if self.loops {
            let at = to.rem_euclid(self.length);
            return (at, ((to - at) / self.length).round() as i32, 0.0);
        }
        let at = to.clamp(0.0, self.length);
        (at, 0, to - at)
    }
}

/// Every moment of the clips of a [`MotionMatching`]: how the figure is posed
/// and moves, and where it goes from there.
///
/// ```
/// use quasar_animation::{
///     Bone, Clip, Interpolation, Keyframe, MotionIndex, MotionMatching, RootMotion, Skeleton,
///     Track, Transform, Value, WantedMotion,
/// };
/// use quasar_math::Vec3;
///
/// let skeleton = Skeleton::new(vec![Bone::new("hips", None, Transform::default())?])?;
/// let going = |name: &str, speed: f32| {
///     let key = |time: f32| Keyframe::new(time, Value::Vec3([0.0, 0.0, speed * time]));
///     let track = Track::new("bone.hips.translation", Interpolation::Linear, vec![key(0.0), key(2.0)])?;
///     Ok(skeleton.bind(&Clip::new(name, 2.0, vec![track], vec![])?))
/// };
/// let (walk, run) = (going("walk", 1.5)?, going("run", 5.0)?);
/// let how = MotionMatching::new(["walk", "run"], ["hips"]);
/// let index = MotionIndex::new(&skeleton, &[&walk, &run], RootMotion::new(0), &how)?;
/// let wanted = WantedMotion { velocity: Vec3::Z * 4.0, turn: 0.0 };
/// let (clip, _time) = index.find(wanted, None).unwrap();
/// assert_eq!(clip, "run");
/// # Ok::<(), quasar_animation::AnimationError>(())
/// ```
#[derive(Clone, Debug)]
pub struct MotionIndex {
    how: MotionMatching,
    clips: Vec<Taken>,
    /// Numbers in a row: a place and a speed for each bone, how fast the
    /// figure goes, and where it is and looks at each time ahead.
    width: usize,
    rows: Vec<f32>,
    /// What each number was multiplied by to compare it.
    scales: Vec<f32>,
    /// Rows that are looked at together, or not at all.
    blocks: Vec<Range<usize>>,
    /// The least and the most of each number in each block.
    bounds: Vec<f32>,
}

/// Moments a second.
const RATE: f32 = 30.0;
/// Rows in a block.
const BLOCK: usize = 16;
/// A search doesn't go to moments this close to now, in seconds.
const NEAR: f32 = 0.25;
/// How much better another moment has to be than to go on, or it would jump
/// between two that are as good.
const WORTH: f32 = 0.2;

impl MotionIndex {
    /// Looks at all moments of `clips`, which are those that `how` names.
    /// `motion` says what carries the figure along; clips without that bone
    /// stay in place.
    pub fn new(
        skeleton: &Skeleton,
        clips: &[&SkeletonClip],
        motion: RootMotion,
        how: &MotionMatching,
    ) -> AnimationResult<Self> {
        let wrong = |why: String| Err(AnimationError::InvalidMatching(why));
        if let Some(why) = how.problem() {
            return wrong(why);
        }
        if motion.bone >= skeleton.len() {
            return Err(AnimationError::InvalidSkeleton);
        }
        let mut bones = Vec::with_capacity(how.bones.len());
        for name in &how.bones {
            match skeleton.find(name) {
                Some(bone) => bones.push(bone),
                None => return wrong(format!("there is no bone called {name:?}")),
            }
        }
        let mut index = Self {
            how: how.clone(),
            clips: Vec::with_capacity(clips.len()),
            width: bones.len() * 6 + 2 + how.looks.len() * 4,
            rows: Vec::new(),
            scales: Vec::new(),
            blocks: Vec::new(),
            bounds: Vec::new(),
        };
        for clip in clips.iter().filter(|c| c.duration() > 0.0) {
            index.take(skeleton, clip, motion, &bones);
        }
        if index.blocks.is_empty() {
            return wrong("motion matching has no clips to choose from".into());
        }
        index.scale(bones.len());
        index.bound();
        Ok(index)
    }

    fn take(
        &mut self,
        skeleton: &Skeleton,
        clip: &SkeletonClip,
        motion: RootMotion,
        bones: &[usize],
    ) {
        let ground = |time: f32| motion.ground(skeleton, clip, time);
        let first = self.rows.len() / self.width;
        let mut taken = Taken {
            name: clip.name().to_owned(),
            length: clip.duration(),
            loops: loops(skeleton, clip, motion),
            rows: first..first,
        };
        let count = match taken.loops {
            true => (taken.length * RATE).round().max(1.0) as usize,
            false => (taken.length * RATE) as usize + 1,
        };
        for i in 0..count {
            let time = i as f32 / RATE;
            let back = ground(time).inverse();
            // Where the figure is some time later, seen from now.
            let later = |by: f32| {
                let (at, rounds, over) = taken.after(time, by);
                let mut place = back * ground(at);
                if rounds != 0 {
                    place = motion.way(skeleton, clip, time, at, rounds);
                }
                (at, place, over)
            };
            let step = 1.0 / RATE;
            // Fast enough at the ends of a clip that stops there.
            let (from, before, over_before) = later(-step);
            let (to, after, over_after) = later(step);
            let took = (2.0 * step + over_before - over_after).max(1e-3);
            for bone in bones {
                let at = |time: f32| {
                    let local = ground(time).inverse() * clip.place(skeleton, *bone, time);
                    Vec3::from(local.translation)
                };
                let speed = after.transform_point3(at(to)) - before.transform_point3(at(from));
                self.rows.extend(at(time).to_array());
                self.rows.extend((speed / took).to_array());
            }
            let speed = Vec3::from(after.translation - before.translation) / took;
            self.rows.extend([speed.x, speed.z]);
            for ahead in &self.how.looks {
                let (at, mut place, over) = later(*ahead);
                if over > 0.0 {
                    // As fast as it was at the end.
                    let at_end = motion.way(skeleton, clip, (at - step).max(0.0), at, 0);
                    let speed = at_end.translation / step.min(at).max(1e-3);
                    place *= Affine3A::from_translation((speed * over).into());
                }
                let looks = place.transform_vector3(Vec3::Z);
                let on = place.translation;
                self.rows.extend([on.x, on.z, looks.x, looks.z]);
            }
        }
        taken.rows = first..first + count;
        // What is left at the end has to be worth going there.
        let left = self.how.every + self.how.fade;
        let last = match taken.loops {
            true => taken.rows.end,
            false => first + ((taken.length - left).max(0.0) * RATE) as usize + 1,
        };
        for start in (first..last.min(taken.rows.end)).step_by(BLOCK) {
            let end = (start + BLOCK).min(last).min(taken.rows.end);
            self.blocks.push(start..end);
        }
        self.clips.push(taken);
    }

    /// Makes numbers that mean different things count alike: each kind by how
    /// much it differs between all moments.
    fn scale(&mut self, bones: usize) {
        let (width, obeys) = (self.width, self.how.obeys);
        let mut kinds: Vec<(Range<usize>, f32)> = Vec::new();
        for bone in 0..bones {
            let at = bone * 6;
            kinds.extend([(at..at + 3, 0.75), (at + 3..at + 6, 1.0)]);
        }
        kinds.push((bones * 6..bones * 6 + 2, 1.0));
        for ahead in 0..self.how.looks.len() {
            let at = bones * 6 + 2 + ahead * 4;
            kinds.extend([(at..at + 2, obeys), (at + 2..at + 4, 1.5 * obeys)]);
        }
        self.scales = vec![0.0; width];
        let count = (self.rows.len() / width) as f64;
        for (columns, counts) in kinds {
            let differs = |column: usize| {
                let all = || {
                    let column = self.rows.iter().skip(column).step_by(width);
                    column.map(|v| f64::from(*v))
                };
                let mean = all().sum::<f64>() / count;
                all().map(|v| (v - mean).powi(2)).sum::<f64>() / count
            };
            let spread = columns.clone().map(differs).sum::<f64>() / columns.len() as f64;
            let spread = spread.sqrt() as f32;
            // What never changes can't be chosen.
            if spread > 1e-4 {
                self.scales[columns].fill(counts / spread);
            }
        }
        for row in self.rows.chunks_exact_mut(width) {
            for (value, scale) in row.iter_mut().zip(&self.scales) {
                *value *= scale;
            }
        }
    }

    fn bound(&mut self) {
        for block in &self.blocks {
            let (mut least, mut most) = (
                vec![f32::INFINITY; self.width],
                vec![f32::NEG_INFINITY; self.width],
            );
            for row in block.clone() {
                for (i, v) in self.row(row).iter().enumerate() {
                    least[i] = least[i].min(*v);
                    most[i] = most[i].max(*v);
                }
            }
            self.bounds.extend(least);
            self.bounds.extend(most);
        }
    }

    fn row(&self, row: usize) -> &[f32] {
        &self.rows[row * self.width..][..self.width]
    }

    /// What it was made with.
    pub fn how(&self) -> &MotionMatching {
        &self.how
    }

    /// How many moments it knows.
    pub fn len(&self) -> usize {
        self.rows.len() / self.width
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// How much memory it takes.
    pub fn bytes(&self) -> usize {
        let numbers = self.rows.len() + self.scales.len() + self.bounds.len();
        numbers * size_of::<f32>() + self.blocks.len() * size_of::<Range<usize>>()
    }

    /// The clip and the time in it that fit best to `wanted`, for a figure
    /// that is `now` in one of the clips. None if nothing fits better than to
    /// go on.
    pub fn find(&self, wanted: WantedMotion, now: Option<(&str, f32)>) -> Option<(&str, f32)> {
        self.search(wanted, now, true)
    }

    /// `stays` is false for a clip that is over.
    fn search(
        &self,
        wanted: WantedMotion,
        now: Option<(&str, f32)>,
        stays: bool,
    ) -> Option<(&str, f32)> {
        let row = now.and_then(|(clip, time)| {
            let clip = self.clips.iter().find(|c| c.name == clip)?;
            let into = (time * RATE).round().max(0.0) as usize;
            let into = match clip.loops {
                true => into % clip.rows.len(),
                false => into.min(clip.rows.len() - 1),
            };
            Some((clip.rows.start + into, clip))
        });
        let query = self.query(wanted, row.as_ref().map(|r| r.0));
        // Without a pose to go on from, only where it goes counts.
        let from = match row {
            Some(_) => 0,
            None => self.width - self.how.looks.len() * 4,
        };
        let far = |values: &[f32]| apart(&values[from..], &query[from..]);
        let mut best = None;
        let mut least = f32::INFINITY;
        let mut close = 0..0;
        if let Some((row, clip)) = &row {
            let near = (NEAR * RATE) as usize;
            close = row.saturating_sub(near).max(clip.rows.start)..row + near + 1;
            if stays {
                least = far(self.row(*row));
                least -= WORTH;
            }
        }
        for (block, bounds) in (self.blocks.iter()).zip(self.bounds.chunks_exact(2 * self.width)) {
            let (low, high) = bounds.split_at(self.width);
            if outside(&low[from..], &high[from..], &query[from..]) >= least {
                continue;
            }
            for row in block.clone() {
                let off = far(self.row(row));
                if off < least && !close.contains(&row) {
                    (least, best) = (off, Some(row));
                }
            }
        }
        let row = best?;
        let clip = self.clips.iter().find(|c| c.rows.contains(&row))?;
        Some((&clip.name, (row - clip.rows.start) as f32 / RATE))
    }

    /// The row that would be just right: posed like `row`, and going where it
    /// should.
    fn query(&self, wanted: WantedMotion, row: Option<usize>) -> Vec<f32> {
        let mut query = match row {
            Some(row) => self.row(row).to_vec(),
            None => vec![0.0; self.width],
        };
        let way = self.width - self.how.looks.len() * 4;
        let speed = |i: usize| match self.scales[way - 2 + i] {
            scale if scale > 0.0 && row.is_some() => query[way - 2 + i] / scale,
            _ if row.is_some() => 0.0,
            _ => [wanted.velocity.x, wanted.velocity.z][i],
        };
        let now = Vec3::new(speed(0), 0.0, speed(1));
        let decay = std::f32::consts::LN_2 / self.how.reacts.max(1e-3);
        for (i, ahead) in self.how.looks.iter().enumerate() {
            let left = (-decay * ahead).exp();
            let at = wanted.velocity * *ahead + (now - wanted.velocity) * ((1.0 - left) / decay);
            let (x, z) = (wanted.turn * (1.0 - left)).sin_cos();
            for (j, value) in [at.x, at.z, x, z].into_iter().enumerate() {
                let to = way + i * 4 + j;
                query[to] = value * self.scales[to];
            }
        }
        query
    }
}

/// Numbers that are added up at once: this many a sum of floats can be split
/// into without a processor that is newer than others.
const LANES: usize = 4;

/// Adds up what `term` makes of each index. In lanes, or the compiler would
/// have to add one after the other.
#[inline(always)]
fn sum(count: usize, term: impl Fn(usize) -> f32) -> f32 {
    let mut lanes = [0.0; LANES];
    let whole = count - count % LANES;
    for start in (0..whole).step_by(LANES) {
        for (lane, sum) in lanes.iter_mut().enumerate() {
            *sum += term(start + lane);
        }
    }
    lanes.iter().sum::<f32>() + (whole..count).map(term).sum::<f32>()
}

/// How far `a` and `b` are apart, squared.
fn apart(a: &[f32], b: &[f32]) -> f32 {
    let b = &b[..a.len()];
    sum(a.len(), |i| (a[i] - b[i]) * (a[i] - b[i]))
}

/// How far `at` is from the box from `low` to `high`, squared.
fn outside(low: &[f32], high: &[f32], at: &[f32]) -> f32 {
    let (high, at) = (&high[..low.len()], &at[..low.len()]);
    // Without `max`, which has to care for what isn't a number.
    let more = |a: f32, b: f32| if a > b { a } else { b };
    sum(low.len(), |i| {
        let off = more(more(low[i] - at[i], at[i] - high[i]), 0.0);
        off * off
    })
}

/// Whether `clip` ends in the pose that it starts in.
fn loops(skeleton: &Skeleton, clip: &SkeletonClip, motion: RootMotion) -> bool {
    /// How far each bone may be turned, in radians, and how far it may be off,
    /// next to how large the skeleton is.
    const ALIKE: f32 = 0.06;
    let places = (0..skeleton.len()).map(|bone| skeleton.rest_place(bone).length());
    let near = places.fold(0.0, f32::max) * ALIKE / 2.0;
    let pose = |time: f32| {
        let mut pose = skeleton.rest_pose();
        clip.apply(time, &mut pose);
        motion.stay(skeleton, clip, time, &mut pose);
        pose
    };
    let (start, end) = (pose(0.0), pose(clip.duration()));
    let mut both = start.bones().iter().zip(end.bones());
    both.all(|(a, b)| {
        let ((at, a, _), (to, b, _)) = (a.to_glam(), b.to_glam());
        a.normalize().angle_between(b.normalize()) < ALIKE && at.distance(to) <= near
    })
}

/// What motion matching plays: a moment that goes on, and those before it
/// that fade out.
#[derive(Clone, Debug, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct Matched {
    /// The last one is where it is now.
    parts: Vec<MatchedPart>,
    /// Seconds since the last search.
    since: f32,
}

/// A clip that a [`Matched`] plays.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct MatchedPart {
    clip: String,
    length: f32,
    time: f32,
    /// How far it has faded in over those before it, 0 to 1.
    grown: f32,
    loops: bool,
    /// The time before the last step, and how often it started over since.
    from: f32,
    rounds: i32,
    /// How much the last step added to `grown`.
    grew: f32,
}

impl MatchedPart {
    pub fn clip(&self) -> &str {
        &self.clip
    }

    /// How long the clip is in seconds.
    pub fn length(&self) -> f32 {
        self.length
    }

    /// The time in the clip now.
    pub fn time(&self) -> f32 {
        self.time
    }

    /// The time in it before the last step.
    pub fn from(&self) -> f32 {
        self.from
    }

    /// How often it started over in the last step.
    pub fn rounds(&self) -> i32 {
        self.rounds
    }
}

impl Matched {
    /// Moves on by `seconds`, and goes to a better moment of `index` when it
    /// is time to look for one.
    pub fn advance(&mut self, seconds: f32, index: &MotionIndex, wanted: WantedMotion) {
        let how = index.how();
        // What was covered after the last step isn't seen from now on.
        if let Some(whole) = self.parts.iter().rposition(|p| p.grown >= 1.0) {
            self.parts.drain(..whole);
        }
        let seconds = seconds.max(0.0);
        self.since += seconds;
        let now = self.parts.last();
        // Goes on elsewhere before a clip ends.
        let ends = now.is_some_and(|p| !p.loops && p.time + seconds + how.fade >= p.length);
        if now.is_none() || ends || self.since >= how.every {
            self.since = 0.0;
            let at = now.map(|p| (p.clip.as_str(), p.time));
            let found = index.search(wanted, at, !ends);
            let found = found.and_then(|(clip, time)| {
                let clip = index.clips.iter().find(|c| c.name == clip)?;
                Some((clip, time))
            });
            if let Some((clip, time)) = found {
                self.parts.push(MatchedPart {
                    clip: clip.name.clone(),
                    length: clip.length,
                    time,
                    grown: if self.parts.is_empty() { 1.0 } else { 0.0 },
                    loops: clip.loops,
                    from: time,
                    rounds: 0,
                    grew: 0.0,
                });
            }
        }
        self.go_on(seconds, how.fade);
    }

    /// Moves on by `seconds` without looking for anything better, to fade
    /// out.
    pub fn go_on(&mut self, seconds: f32, fade: f32) {
        for part in &mut self.parts {
            let to = part.time + seconds;
            part.from = part.time;
            part.time = match part.loops {
                true => to.rem_euclid(part.length),
                false => to.clamp(0.0, part.length),
            };
            part.rounds = match part.loops {
                true => ((to - part.time) / part.length).round() as i32,
                false => 0,
            };
            let before = part.grown;
            part.grown = (before + seconds / fade.max(1e-3)).min(1.0);
            part.grew = part.grown - before;
        }
    }

    /// Stands still in this step.
    pub fn rest(&mut self) {
        for part in &mut self.parts {
            (part.from, part.rounds, part.grew) = (part.time, 0, 0.0);
        }
    }

    pub fn is_empty(&self) -> bool {
        self.parts.is_empty()
    }

    /// Forgets everything.
    pub fn clear(&mut self) {
        self.parts.clear();
    }

    /// The clips that play and how much of the pose each is; all together are
    /// 1. Blend them in this order.
    pub fn parts(&self) -> impl Iterator<Item = (&MatchedPart, f32)> {
        let eased = |t: f32| t * t * (3.0 - 2.0 * t);
        self.parts.iter().enumerate().map(move |(i, part)| {
            let own = if i == 0 { 1.0 } else { eased(part.grown) };
            let over = self.parts[i + 1..].iter();
            let left: f32 = over.map(|p| 1.0 - eased(p.grown)).product();
            (part, own * left)
        })
    }

    /// Where it is now.
    pub fn now(&self) -> Option<&MatchedPart> {
        self.parts.last()
    }

    /// The `markers` of the clip where it is that the last step came past.
    pub fn passed<'a>(&self, markers: &'a [Marker]) -> Vec<&'a Marker> {
        let Some(part) = self.parts.last() else {
            return Vec::new();
        };
        passed(markers, part.from, part.time, false, part.rounds != 0)
    }

    /// Goes back by a part of the last step, from 0 (it stays) to 1, to draw
    /// it smoothly between two ticks.
    pub fn go_back(&mut self, share: f32) {
        for part in &mut self.parts {
            let way = part.time - part.from + part.rounds as f32 * part.length;
            let time = part.time - way * share;
            part.time = match part.rounds {
                0 => time,
                _ => time.rem_euclid(part.length),
            };
            part.grown -= part.grew * share;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Bone, Clip, Interpolation, Keyframe, Track, Transform, Value};

    /// Numbers from 0 to 1 that are the same in every run.
    fn number(state: &mut u32) -> f32 {
        *state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (*state >> 8) as f32 / (1 << 24) as f32
    }

    /// Clips of someone who wanders around and moves a foot about.
    fn wandering() -> (Skeleton, Vec<SkeletonClip>) {
        let foot = Transform {
            translation: [0.1, 0.0, 0.0],
            ..Transform::default()
        };
        let bones = vec![
            Bone::new("root", None, Transform::default()).unwrap(),
            Bone::new("foot", Some(0), foot).unwrap(),
        ];
        let skeleton = Skeleton::new(bones).unwrap();
        let mut state = 7;
        let clips = (0..3).map(|i| {
            let (mut at, mut angle) = ([0.0f32; 3], 0.0f32);
            let mut keys = [Vec::new(), Vec::new(), Vec::new()];
            for half in 0..=40 {
                let time = half as f32 * 0.5;
                let turned = [0.0, (angle / 2.0).sin(), 0.0, (angle / 2.0).cos()];
                keys[0].push(Keyframe::new(time, Value::Vec3(at)));
                keys[1].push(Keyframe::new(time, Value::Quat(turned)));
                let step = [0.1, number(&mut state) * 0.3, number(&mut state) - 0.5];
                keys[2].push(Keyframe::new(time, Value::Vec3(step)));
                let speed = number(&mut state) * 2.0;
                at = [
                    at[0] + angle.sin() * speed,
                    0.0,
                    at[2] + angle.cos() * speed,
                ];
                angle += number(&mut state) * 2.0 - 1.0;
            }
            let named = ["root.translation", "root.rotation", "foot.translation"];
            let tracks = named.iter().zip(keys).map(|(name, keys)| {
                Track::new(format!("bone.{name}"), Interpolation::Linear, keys).unwrap()
            });
            let clip = Clip::new(format!("take{i}"), 20.0, tracks.collect(), vec![]);
            skeleton.bind(&clip.unwrap())
        });
        let clips = clips.collect();
        (skeleton, clips)
    }

    fn index() -> MotionIndex {
        let (skeleton, clips) = wandering();
        let clips: Vec<_> = clips.iter().collect();
        let how = MotionMatching::new(["take0", "take1", "take2"], ["foot"]);
        MotionIndex::new(&skeleton, &clips, RootMotion::new(0), &how).unwrap()
    }

    #[test]
    fn leaving_out_blocks_finds_the_same() {
        let index = index();
        assert_eq!(index.len(), 3 * 601);
        let mut state = 99;
        for round in 0..200 {
            let mut any = |most: f32| (number(&mut state) * 2.0 - 1.0) * most;
            let wanted = WantedMotion {
                velocity: Vec3::new(any(3.0), 0.0, any(3.0)),
                turn: any(3.0),
            };
            let (take, time) = (round % 3, 10.0 + any(9.0));
            let now = taken(&index, take, time);
            let query = index.query(wanted, now);
            let from = if now.is_some() { 0 } else { index.width - 12 };
            let far = |row: usize| apart(&index.row(row)[from..], &query[from..]);
            let near = (NEAR * RATE) as usize;
            let rows = index.blocks.iter().flat_map(Clone::clone);
            let rows = rows.filter(|r| now.is_none_or(|now| r.abs_diff(now) > near));
            let best = rows.min_by(|a, b| far(*a).total_cmp(&far(*b))).unwrap();
            let best = Some(best).filter(|b| now.is_none_or(|now| far(*b) < far(now) - WORTH));
            let name = format!("take{take}");
            let now = now.map(|_| (name.as_str(), time));
            let found = index.find(wanted, now);
            let found = found.map(|(clip, time)| {
                let clip = clip[4..].parse::<usize>().unwrap();
                clip * 601 + (time * RATE).round() as usize
            });
            assert_eq!(found, best, "{wanted:?} from {now:?}");
        }
    }

    /// Every fourth time without a pose.
    fn taken(index: &MotionIndex, take: usize, time: f32) -> Option<usize> {
        let row = index.clips[take].rows.start + (time * RATE).round() as usize;
        (row % 4 != 0).then_some(row)
    }

    #[test]
    fn a_figure_goes_where_it_should_and_never_runs_out() {
        let index = index();
        let play = || {
            let mut matched = Matched::default();
            let mut seen: Vec<(String, f32, f32)> = Vec::new();
            for tick in 0..600 {
                let wanted = WantedMotion {
                    velocity: Vec3::Z * if tick < 300 { 0.2 } else { 3.5 },
                    turn: 0.0,
                };
                matched.advance(1.0 / 30.0, &index, wanted);
                let sum: f32 = matched.parts().map(|(_, weight)| weight).sum();
                assert!((sum - 1.0).abs() < 1e-5, "{sum}");
                let now = matched.now().unwrap();
                assert!(now.time() < now.length(), "it is over");
                assert!((now.time() - now.from() - 1.0 / 30.0).abs() < 1e-4);
                // Between two ticks nothing jumps either.
                let mut before = matched.clone();
                before.go_back(1.0);
                if let Some((clip, time, grown)) = seen.last() {
                    let mut parts = before.parts.iter();
                    let same = |p: &MatchedPart| p.clip == *clip && (p.time - time).abs() < 1e-4;
                    assert!(parts.any(|p| same(p) && (p.grown - grown).abs() < 1e-4));
                }
                seen.push((now.clip().to_owned(), now.time(), now.grown));
            }
            seen
        };
        let seen = play();
        assert_eq!(seen, play(), "the same every time");
        // How fast it goes in the last seconds of each half.
        let speed = |ticks: std::ops::Range<usize>| {
            let count = ticks.len() as f32;
            let sum: f32 = seen[ticks]
                .iter()
                .map(|(clip, time, _)| {
                    let clip = index.clips.iter().find(|c| c.name == *clip).unwrap();
                    let row = clip.rows.start + (time * RATE).round() as usize;
                    let at = index.width - 13;
                    index.row(row.min(clip.rows.end - 1))[at] / index.scales[at]
                })
                .sum();
            sum / count
        };
        let (slow, fast) = (speed(150..300), speed(450..600));
        assert!(slow < 1.0 && fast > 2.0, "{slow} {fast}");
    }

    #[test]
    fn what_cannot_work_is_said() {
        let (skeleton, clips) = wandering();
        let clips: Vec<_> = clips.iter().collect();
        let why = |clips: &[&SkeletonClip], how: MotionMatching| {
            let made = MotionIndex::new(&skeleton, clips, RootMotion::new(0), &how);
            made.err().map(|e| e.to_string()).unwrap_or_default()
        };
        let how = MotionMatching::new(["take0"], ["hoof"]);
        assert_eq!(why(&clips, how), "there is no bone called \"hoof\"");
        let how = MotionMatching::new(["take0"], ["foot"]);
        assert!(why(&[], how.clone()).contains("no clips"));
        let looks = Vec::new();
        assert!(why(&clips, MotionMatching { looks, ..how }).contains("ahead"));
    }
}
