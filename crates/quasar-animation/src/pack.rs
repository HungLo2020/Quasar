//! Clips that take less memory ([`Skeleton::pack`]).
use crate::skeleton::{BoneTrack, Moment, Part};
use crate::{Clip, Interpolation, Keyframe, Skeleton, SkeletonClip, Track, Value};
use quasar_math::Affine3A;
use std::sync::Arc;

/// The keys of a [`BoneTrack`], in 8 bytes each.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PackedKeys {
    /// Which of the clip's times each key is at.
    times: Box<[u16]>,
    values: Box<[[u16; 3]]>,
    /// The least of the values and how far they go, for each axis; nothing
    /// for rotations.
    room: [[f32; 3]; 2],
    step: bool,
    turns: bool,
}

const MOST: f32 = u16::MAX as f32;
/// The three smaller parts of a quaternion are never above this.
const SMALLER: f32 = std::f32::consts::FRAC_1_SQRT_2;
/// 15 bits, and one that helps to say which part was left out.
const TURN_MOST: f32 = 32767.0;

fn pack_turn(q: [f32; 4]) -> [u16; 3] {
    let largest = (0..4).fold(
        0,
        |best, i| if q[i].abs() > q[best].abs() { i } else { best },
    );
    let sign = if q[largest] < 0.0 { -1.0 } else { 1.0 };
    let mut out = [0; 3];
    for (i, out) in out.iter_mut().enumerate() {
        let part = q[(largest + 1 + i) % 4] * sign;
        let part = (part / SMALLER * 0.5 + 0.5).clamp(0.0, 1.0);
        *out = (part * TURN_MOST).round() as u16;
    }
    out[0] |= ((largest & 1) as u16) << 15;
    out[1] |= ((largest >> 1) as u16) << 15;
    out
}

fn unpack_turn(packed: [u16; 3]) -> [f32; 4] {
    let largest = usize::from(packed[0] >> 15) | usize::from(packed[1] >> 15) << 1;
    let mut q = [0.0; 4];
    let mut rest = 1.0;
    for (i, packed) in packed.into_iter().enumerate() {
        let part = (f32::from(packed & 0x7fff) / TURN_MOST * 2.0 - 1.0) * SMALLER;
        q[(largest + 1 + i) % 4] = part;
        rest -= part * part;
    }
    q[largest] = rest.max(0.0).sqrt();
    q
}

impl PackedKeys {
    pub(crate) fn sample(&self, moment: Moment<'_>) -> Value {
        let after = self
            .times
            .partition_point(|t| usize::from(*t) <= moment.index);
        let Some(before) = after.checked_sub(1) else {
            return self.value(0);
        };
        if after == self.times.len() || self.step {
            return self.value(before);
        }
        let [from, to] = [before, after].map(|i| moment.times[usize::from(self.times[i])]);
        let part = (moment.time - from) / (to - from);
        let (from, to) = (self.value(before), self.value(after));
        from.lerp(to, part).unwrap_or(to)
    }

    fn value(&self, index: usize) -> Value {
        let packed = self.values[index];
        if self.turns {
            return Value::Quat(unpack_turn(packed));
        }
        let [low, size] = self.room;
        let part = |i: usize| low[i] + size[i] * (f32::from(packed[i]) / MOST);
        Value::Vec3(std::array::from_fn(part))
    }

    /// The keys of `track` that are needed to stay within `error`: a length,
    /// or an angle in radians. Nothing if that can't be done.
    fn new(times: &[f32], track: &Track, error: f32) -> Option<Self> {
        let keys = track.keyframes();
        let step = track.interpolation() == Interpolation::Step;
        if track.interpolation() == Interpolation::Smooth && keys.len() > 1 {
            return None;
        }
        let mut room = [[0.0; 3]; 2];
        let turns = matches!(keys[0].value, Value::Quat(_));
        if !turns {
            let values = || keys.iter().filter_map(|k| k.value.as_vec3());
            let low: [f32; 3] =
                std::array::from_fn(|i| values().fold(f32::INFINITY, |l, v| l.min(v[i])));
            let high = |i| values().fold(f32::NEG_INFINITY, |h: f32, v| h.max(v[i]));
            room = [low, std::array::from_fn(|i| high(i) - low[i])];
        }
        let pack = |value: Value| match value {
            Value::Quat(q) => {
                let length = q.iter().map(|v| v * v).sum::<f32>().sqrt();
                pack_turn(q.map(|v| v / length))
            }
            Value::Vec3(v) => std::array::from_fn(|i| match room[1][i] {
                size if size > 0.0 => ((v[i] - room[0][i]) / size * MOST).round() as u16,
                _ => 0,
            }),
            _ => [0; 3],
        };
        // First all of them, to look at them as they will be.
        let mut out = Self {
            times: keys
                .iter()
                .map(|k| times.partition_point(|t| *t < k.time) as u16)
                .collect(),
            values: keys.iter().map(|k| pack(k.value)).collect(),
            room,
            step,
            turns,
        };
        let kept = needed(keys, step, error, |i| out.value(i))?;
        out.times = kept.iter().map(|i| out.times[*i]).collect();
        out.values = kept.iter().map(|i| out.values[*i]).collect();
        Some(out)
    }

    fn bytes(&self) -> usize {
        self.times.len() * 2 + self.values.len() * 6
    }
}

/// Which `keys` are needed to be within `error` of all of them, when each is
/// stored as `value`. Nothing if one alone is further off.
fn needed(
    keys: &[Keyframe],
    step: bool,
    error: f32,
    value: impl Fn(usize) -> Value,
) -> Option<Vec<usize>> {
    let near = |value: Value, key: usize| apart(value, keys[key].value) <= error;
    // One that never changes needs one key.
    if (0..keys.len()).all(|i| near(value(0), i)) {
        return Some(vec![0]);
    }
    if !(0..keys.len()).all(|i| near(value(i), i)) {
        return None;
    }
    // Whether the keys between two are where those two say.
    let straight = |from: usize, to: usize| {
        let (first, last) = (value(from), value(to));
        let (start, end) = (keys[from].time, keys[to].time);
        (from + 1..to).all(|i| {
            let part = (keys[i].time - start) / (end - start);
            let value = if step {
                Some(first)
            } else {
                first.lerp(last, part)
            };
            value.is_some_and(|value| near(value, i))
        })
    };
    let mut kept = vec![0];
    while let Some(&from) = kept.last().filter(|from| **from + 1 < keys.len()) {
        // Twice as far each time, then back to the furthest that is good.
        let (mut good, mut bad) = (from + 1, keys.len());
        let mut jump = 2;
        while from + jump < keys.len() {
            if !straight(from, from + jump) {
                bad = from + jump;
                break;
            }
            good = from + jump;
            jump *= 2;
        }
        while bad - good > 1 {
            let middle = usize::midpoint(good, bad);
            if straight(from, middle) {
                good = middle;
            } else {
                bad = middle;
            }
        }
        kept.push(good);
    }
    Some(kept)
}

/// `track` with fewer keys, where [`PackedKeys`] are not exact enough.
fn thinned(track: &Track, error: f32) -> Option<Track> {
    if track.interpolation() == Interpolation::Smooth {
        return None;
    }
    let keys = track.keyframes();
    let step = track.interpolation() == Interpolation::Step;
    let kept = needed(keys, step, error, |i| keys[i].value)?;
    let kept = kept.into_iter().map(|i| keys[i]).collect();
    Track::new(track.property(), track.interpolation(), kept).ok()
}

/// How far two values are from each other: a length, or an angle.
fn apart(a: Value, b: Value) -> f32 {
    match (a, b) {
        (Value::Vec3(a), Value::Vec3(b)) => {
            let way = (0..3).map(|i| (a[i] - b[i]).powi(2));
            way.sum::<f32>().sqrt()
        }
        (Value::Quat(a), Value::Quat(b)) => {
            // The turn between them. Its first three parts say small angles
            // exactly, its last one doesn't.
            let [ax, ay, az, aw] = a.map(f64::from);
            let [bx, by, bz, bw] = b.map(f64::from);
            let x = aw * bx - ax * bw - ay * bz + az * by;
            let y = aw * by + ax * bz - ay * bw - az * bx;
            let z = aw * bz - ax * by + ay * bx - az * bw;
            let w = aw * bw + ax * bx + ay * by + az * bz;
            (2.0 * (x * x + y * y + z * z).sqrt().atan2(w.abs())) as f32
        }
        _ => f32::INFINITY,
    }
}

/// How large a skeleton is, and what an error in a bone does.
struct Lengths {
    size: f32,
    /// How far the furthest thing on each bone is from it.
    reach: Vec<f32>,
    /// How much larger things are at the parent of each bone than there.
    above: Vec<f32>,
}

/// How far the skin goes on around a bone, as a share of the size.
const SKIN: f32 = 0.05;

impl Lengths {
    fn of(skeleton: &Skeleton) -> Self {
        let bones = skeleton.bones();
        let largest = |v: [f32; 3]| v.iter().fold(0.0f32, |most, v| most.max(v.abs()));
        let mut above = Vec::with_capacity(bones.len());
        let mut own: Vec<f32> = Vec::with_capacity(bones.len());
        for bone in bones {
            let parent = bone.parent.map_or(1.0, |p| own[p]);
            above.push(parent);
            own.push(parent * largest(bone.rest.scale));
        }
        let mut reach = vec![0.0f32; bones.len()];
        let mut size = 0.0f32;
        for (i, bone) in bones.iter().enumerate().rev() {
            let way = bone.rest.translation.iter().map(|v| v * v).sum::<f32>();
            let whole = reach[i] + way.sqrt() * above[i];
            match bone.parent {
                Some(parent) => reach[parent] = reach[parent].max(whole),
                None => size = size.max(reach[i]),
            }
        }
        let size = if size > 0.0 { size } else { 1.0 };
        for reach in &mut reach {
            *reach = reach.max(size * SKIN);
        }
        Self { size, reach, above }
    }
}

impl Skeleton {
    /// How far off a bone may be by default, as a share of the skeleton's
    /// size: a millimetre for a person.
    pub const PACKED_ERROR: f32 = 0.0005;

    /// Like [`bind`](Self::bind), but smaller: keys that the others already
    /// say are left out, and most of the rest take a third of the room.
    ///
    /// At no key of the clip is a bone further than `error` from where
    /// [`bind`](Self::bind) has it, as a share of the size of the skeleton.
    /// That counts for the end of a whole chain of bones. With an `error` of
    /// 0 everything stays as it is.
    ///
    /// ```
    /// use quasar_animation::{Bone, Clip, Interpolation, Keyframe, Skeleton, Track, Transform, Value};
    ///
    /// let skeleton = Skeleton::new(vec![Bone::new("lid", None, Transform::default())?])?;
    /// // Recorded 30 times a second, but it goes in a straight line.
    /// let keys = (0..=60).map(|i| i as f32 / 30.0);
    /// let keys = keys.map(|t| Keyframe::new(t, Value::Vec3([0.0, t, 0.0]))).collect();
    /// let track = Track::new("bone.lid.translation", Interpolation::Linear, keys)?;
    /// let clip = Clip::new("lift", 2.0, vec![track], vec![])?;
    /// assert_eq!(skeleton.bind(&clip).keys(), 61);
    /// assert_eq!(skeleton.pack(&clip, Skeleton::PACKED_ERROR).keys(), 2);
    /// # Ok::<(), quasar_animation::AnimationError>(())
    /// ```
    pub fn pack(&self, clip: &Clip, error: f32) -> SkeletonClip {
        let exact = self.bind(clip);
        if error.is_nan() || error <= 0.0 {
            return exact;
        }
        let keys = exact.tracks.iter().filter_map(BoneTrack::exact);
        let keys = keys.flat_map(Track::keyframes);
        let mut times: Vec<f32> = keys.map(|k| k.time).collect();
        times.sort_by(f32::total_cmp);
        times.dedup();
        if times.len() > usize::from(u16::MAX) {
            return exact;
        }
        let lengths = Lengths::of(self);
        let most = error * lengths.size;
        let places: Vec<_> = times
            .iter()
            .map(|time| {
                let mut pose = self.rest_pose();
                exact.apply(*time, &mut pose);
                self.places(&pose)
            })
            .collect();
        // How the errors of a chain add up can't be known before. Start with
        // what is often right, and take less until it is good.
        let mut share = most * 0.25;
        for _ in 0..8 {
            let packed = self.packed_to(&exact, &times, &lengths, share);
            let mut furthest = 0.0f32;
            for (time, places) in times.iter().zip(&places) {
                let mut pose = self.rest_pose();
                packed.apply(*time, &mut pose);
                let now = self.places(&pose);
                for ((a, b), scale) in now.iter().zip(places).zip(&lengths.above) {
                    furthest = furthest.max(off(a, b, lengths.size * SKIN / scale.max(1e-9)));
                }
                if furthest > most * 4.0 {
                    break;
                }
            }
            if furthest <= most {
                return packed;
            }
            share *= (most / furthest * 0.8).clamp(0.1, 0.7);
        }
        exact
    }

    /// Packs every track, each to be no more than `share` off by itself.
    fn packed_to(
        &self,
        exact: &SkeletonClip,
        times: &[f32],
        lengths: &Lengths,
        share: f32,
    ) -> SkeletonClip {
        let mut out = exact.clone();
        for track in &mut out.tracks {
            let bone = track.bone;
            let error = match track.part {
                Part::Translation => share / lengths.above[bone].max(1e-9),
                Part::Rotation | Part::Scale => share / lengths.reach[bone],
            };
            track.pack(|track| PackedKeys::new(times, track, error));
            track.thin(|track| thinned(track, error));
        }
        // Only the times that are still used.
        let mut used = vec![false; times.len()];
        let packed = out.tracks.iter().filter_map(BoneTrack::packed);
        for index in packed.flat_map(|p| p.times.iter()) {
            used[usize::from(*index)] = true;
        }
        let mut new = Vec::with_capacity(times.len());
        let mut left = Vec::new();
        for (time, used) in times.iter().zip(used) {
            new.push(left.len() as u16);
            if used {
                left.push(*time);
            }
        }
        for track in &mut out.tracks {
            if let Some(packed) = track.packed_mut() {
                for index in &mut packed.times {
                    *index = new[usize::from(*index)];
                }
            }
        }
        out.times = Arc::from(left);
        out
    }
}

/// How far what is at a bone, and up to `skin` around it, is from where it
/// should be.
fn off(a: &Affine3A, b: &Affine3A, skin: f32) -> f32 {
    let turned = a.matrix3 - b.matrix3;
    let turned = [turned.x_axis, turned.y_axis, turned.z_axis];
    let turned = turned.iter().fold(0.0f32, |most, v| most.max(v.length()));
    a.translation.distance(b.translation) + turned * skin
}

impl SkeletonClip {
    /// How much memory its keys take.
    pub fn bytes(&self) -> usize {
        let each = |track: &BoneTrack| match track.packed() {
            Some(packed) => packed.bytes(),
            None => track.exact().map_or(0, |t| size_of_val(t.keyframes())),
        };
        let tracks = size_of_val(&self.tracks[..]);
        size_of_val(&self.times[..]) + tracks + self.tracks.iter().map(each).sum::<usize>()
    }

    /// How many keys it has.
    pub fn keys(&self) -> usize {
        let each = |track: &BoneTrack| match track.packed() {
            Some(packed) => packed.times.len(),
            None => track.exact().map_or(0, |t| t.keyframes().len()),
        };
        self.tracks.iter().map(each).sum()
    }
}
