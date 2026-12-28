//! Clips of one skeleton for another ([`Retarget`]).
use crate::skeleton::bone_property;
use crate::{
    AnimationError, AnimationResult, BONE_ROTATION_SUFFIX, BONE_SCALE_SUFFIX,
    BONE_TRANSLATION_SUFFIX, Clip, Interpolation, Keyframe, Skeleton, SkeletonPose, Track, Value,
};
use quasar_math::{Affine3A, Quat, Vec3};
use std::collections::BTreeMap;

/// Which bone of a skeleton does what a bone of another one does.
#[derive(Clone, Debug, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct BoneMap {
    /// The bones of the skeleton that gets the clips, each with the name of
    /// its counterpart. Bones that aren't here belong to the one with the
    /// same name, if there is one. An empty name is none.
    pub bones: BTreeMap<String, String>,
    pub moves: MovedBones,
    /// Bones that keep the way they lie in their own rest pose. The others
    /// are laid like their counterparts first, so that arms that hang down
    /// and arms that are held out end up in the same place. Good for feet
    /// whose soles would no longer be flat.
    pub keep: Vec<String>,
}

/// Which bones a retargeted clip moves, besides turning them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum MovedBones {
    /// Those that carry the whole body: down to the hips. As far as the size
    /// of the skeleton asks for.
    #[default]
    Body,
    /// All, for faces and other things that stretch. Each as far as its own
    /// length asks for.
    All,
    /// None: it walks on the spot.
    None,
}

/// Converts clips of the skeleton `from` for the skeleton `to`. The result
/// belongs to that skeleton like any other clip.
///
/// Both have to look the same way in their rest pose. How long bones are, how
/// their axes lie and what is between them can differ.
pub struct Retarget<'a> {
    from: &'a Skeleton,
    to: &'a Skeleton,
    /// The bones that get something, parents first.
    pairs: Vec<Pair>,
    /// How large `to` is next to `from`.
    size: f32,
    same: bool,
}

struct Pair {
    bone: usize,
    counterpart: usize,
    /// The counterpart of the bone it hangs on.
    above: Option<usize>,
    /// From how the counterpart is turned to how the bone is, in the space of
    /// the skeleton.
    turn: Quat,
    /// How far it moves when the counterpart moves by 1, if it does.
    moves: Option<f32>,
}

impl<'a> Retarget<'a> {
    /// Fails if a name isn't there, or if a bone hangs on another one than
    /// its counterpart does.
    pub fn new(from: &'a Skeleton, to: &'a Skeleton, map: &BoneMap) -> AnimationResult<Self> {
        let wrong = |why: String| Err(AnimationError::InvalidBoneMap(why));
        for name in map.bones.keys().chain(&map.keep) {
            if to.find(name).is_none() {
                return wrong(format!("the model has no bone called {name:?}"));
            }
        }
        let mut of: Vec<Option<usize>> = vec![None; to.len()];
        for (bone, about) in to.bones().iter().enumerate() {
            let name = map.bones.get(&about.name);
            of[bone] = from.find(name.unwrap_or(&about.name));
            if let Some(name) = name
                && !name.is_empty()
                && of[bone].is_none()
            {
                return wrong(format!(
                    "the model with the clips has no bone called {name:?}"
                ));
            }
        }
        if of.iter().all(Option::is_none) {
            return wrong("the two models have no bones with the same names".into());
        }
        let parent = |bone: usize| {
            let above = |b: &usize| to.bones()[*b].parent;
            std::iter::successors(above(&bone), above).find(|b| of[*b].is_some())
        };
        // How many bones with a counterpart hang on each.
        let mut below: Vec<Vec<usize>> = vec![Vec::new(); to.len()];
        for bone in (0..to.len()).filter(|b| of[*b].is_some()) {
            let Some(above) = parent(bone) else { continue };
            below[above].push(bone);
            let (Some(own), Some(on)) = (of[bone], of[above]) else {
                continue;
            };
            if own == on || !from.is_on(own, on) {
                let name = |s: &Skeleton, b: usize| s.bones()[b].name.clone();
                return wrong(format!(
                    "{:?} hangs on {:?}, but {:?} doesn't hang on {:?}",
                    name(to, bone),
                    name(to, above),
                    name(from, own),
                    name(from, on),
                ));
            }
        }
        let places = |s: &Skeleton| -> Vec<Vec3> {
            let places = s.places(&s.rest_pose());
            places.iter().map(|p| p.translation.into()).collect()
        };
        let (from_at, to_at) = (places(from), places(to));
        let mapped = of.iter().enumerate();
        let mapped: Vec<_> = mapped.filter_map(|(b, c)| Some((b, (*c)?))).collect();
        let span = |at: &dyn Fn(&(usize, usize)) -> Vec3| {
            let points = || mapped.iter().map(at);
            let low = points().fold(Vec3::INFINITY, Vec3::min);
            (points().fold(Vec3::NEG_INFINITY, Vec3::max) - low).length()
        };
        let share = |a: f32, b: f32| if a > 1e-6 && b > 1e-6 { a / b } else { 1.0 };
        let size = share(span(&|p| to_at[p.0]), span(&|p| from_at[p.1]));
        // Down to the first bone with several on it.
        let carries = |bone: usize| {
            let above = |b: &usize| parent(*b);
            std::iter::successors(above(&bone), above).all(|b| below[b].len() == 1)
        };
        let pairs = mapped.iter().map(|&(bone, counterpart)| {
            let mut turn = from.rest[counterpart].0.inverse();
            if let [next] = below[bone][..]
                && !map.keep.contains(&to.bones()[bone].name)
            {
                let way = |at: &[Vec3], a: usize, b: usize| (at[b] - at[a]).try_normalize();
                let own = way(&to_at, bone, next);
                let other = way(&from_at, counterpart, of[next].unwrap_or(counterpart));
                if let (Some(own), Some(other)) = (own, other) {
                    turn *= Quat::from_rotation_arc(own, other);
                }
            }
            let moves = match map.moves {
                MovedBones::None => None,
                MovedBones::Body => carries(bone).then_some(size),
                MovedBones::All => Some(match (parent(bone), carries(bone)) {
                    (Some(above), false) => share(
                        to_at[bone].distance(to_at[above]),
                        from_at[counterpart].distance(from_at[of[above].unwrap_or(counterpart)]),
                    ),
                    _ => size,
                }),
            };
            Pair {
                bone,
                counterpart,
                above: parent(bone).and_then(|b| of[b]),
                turn: turn * to.rest[bone].0,
                moves,
            }
        });
        let pairs = pairs.collect();
        let same = from.bones() == to.bones() && of.iter().enumerate().all(|(b, c)| *c == Some(b));
        Ok(Self {
            from,
            to,
            pairs,
            size,
            same: same && map.moves != MovedBones::None,
        })
    }

    /// The bones that no clip turns, as they have no counterpart.
    pub fn without_counterpart(&self) -> impl Iterator<Item = &str> {
        let mapped = |b: usize| self.pairs.iter().any(|p| p.bone == b);
        let bones = self.to.bones().iter().enumerate();
        bones
            .filter(move |(b, _)| !mapped(*b))
            .map(|(_, bone)| bone.name.as_str())
    }

    /// How large the skeleton is next to that of the clips.
    pub fn size(&self) -> f32 {
        self.size
    }

    /// The clip for the other skeleton, with the same name, length and
    /// markers. It has a key for each moment that any bone had one, and at
    /// least [`KEYS`](Self::KEYS) a second.
    pub fn clip(&self, clip: &Clip) -> AnimationResult<Clip> {
        let markers = clip.markers().to_vec();
        if self.same {
            return Clip::new(
                clip.name(),
                clip.duration(),
                clip.tracks().to_vec(),
                markers,
            );
        }
        let times = moments(clip);
        let bound = self.from.bind(clip);
        let mut turns: Vec<Vec<Keyframe>> = vec![Vec::new(); self.pairs.len()];
        let mut ways = turns.clone();
        let rest = self.from.places(&self.from.rest_pose());
        for time in times {
            let mut pose = self.from.rest_pose();
            bound.apply(time, &mut pose);
            let places = self.from.places(&pose);
            let turned = turns_of(self.from, &pose);
            let mut out = self.to.rest_pose();
            let mut now: Vec<Affine3A> = Vec::with_capacity(self.to.len());
            let mut now_turned: Vec<Quat> = Vec::with_capacity(self.to.len());
            let mut pairs = self.pairs.iter().enumerate().peekable();
            for (bone, about) in self.to.bones().iter().enumerate() {
                let above = about.parent.map_or(Affine3A::IDENTITY, |p| now[p]);
                let above_turn = about.parent.map_or(Quat::IDENTITY, |p| now_turned[p]);
                let local = &mut out.bones_mut()[bone];
                if let Some((index, pair)) = pairs.next_if(|(_, p)| p.bone == bone) {
                    let turn = turned[pair.counterpart] * pair.turn;
                    let mut turn = (above_turn.inverse() * turn).normalize();
                    // The short way from the key before it.
                    if let Some(Value::Quat(last)) = turns[index].last().map(|k| k.value)
                        && Quat::from_array(last).dot(turn) < 0.0
                    {
                        turn = -turn;
                    }
                    local.rotation = turn.to_array();
                    turns[index].push(Keyframe::new(time, Value::Quat(local.rotation)));
                    if let Some(by) = pair.moves {
                        let at = |p: &[Affine3A], b: usize| Vec3::from(p[b].translation);
                        // What the bones above did to it is done already.
                        let own = at(&rest, pair.counterpart);
                        let own = pair.above.map_or(own, |p| {
                            (places[p] * rest[p].inverse()).transform_point3(own)
                        });
                        let way = (at(&places, pair.counterpart) - own) * by;
                        let rest = Vec3::from_array(about.rest.translation);
                        let at = above.transform_point3(rest) + way;
                        let at = above.inverse().transform_point3(at);
                        if at.is_finite() {
                            local.translation = at.to_array();
                        }
                        ways[index].push(Keyframe::new(time, Value::Vec3(local.translation)));
                    }
                }
                let (translation, rotation, scale) = local.to_glam();
                now_turned.push((above_turn * rotation).normalize());
                now.push(
                    above * Affine3A::from_scale_rotation_translation(scale, rotation, translation),
                );
            }
        }
        let mut tracks = Vec::new();
        for ((pair, turns), ways) in self.pairs.iter().zip(turns).zip(ways) {
            let about = &self.to.bones()[pair.bone];
            let rest = [
                Value::Quat(about.rest.rotation),
                Value::Vec3(about.rest.translation),
            ];
            let parts = [BONE_ROTATION_SUFFIX, BONE_TRANSLATION_SUFFIX];
            for ((keys, rest), part) in [turns, ways].into_iter().zip(rest).zip(parts) {
                // A bone that nothing moves gets no track.
                if keys.iter().any(|k| !close(k.value, rest)) {
                    let name = bone_property(&about.name, part);
                    tracks.push(Track::new(name, Interpolation::Linear, keys)?);
                }
            }
        }
        if tracks.is_empty() && markers.is_empty() {
            // It holds the rest pose.
            let about = &self.to.bones()[self.pairs[0].bone];
            let name = bone_property(&about.name, BONE_SCALE_SUFFIX);
            let key = Keyframe::new(0.0, Value::Vec3(about.rest.scale));
            tracks.push(Track::new(name, Interpolation::Step, vec![key])?);
        }
        Clip::new(clip.name(), clip.duration(), tracks, markers)
    }

    /// How many keys a second a clip has at least: what is a straight line
    /// for one skeleton isn't for the other.
    pub const KEYS: f32 = 30.0;
}

/// How each bone is turned in the space of the skeleton.
fn turns_of(skeleton: &Skeleton, pose: &SkeletonPose) -> Vec<Quat> {
    let mut turns: Vec<Quat> = Vec::with_capacity(skeleton.len());
    for (bone, local) in skeleton.bones().iter().zip(pose.bones()) {
        let above = bone.parent.map_or(Quat::IDENTITY, |p| turns[p]);
        turns.push((above * Quat::from_array(local.rotation)).normalize());
    }
    turns
}

fn close(a: Value, b: Value) -> bool {
    const LEAST: f32 = 1e-5;
    match (a, b) {
        (Value::Quat(a), Value::Quat(b)) => {
            1.0 - Quat::from_array(a).dot(Quat::from_array(b)).abs() < LEAST * LEAST * 1e3
        }
        (Value::Vec3(a), Value::Vec3(b)) => {
            Vec3::from_array(a).abs_diff_eq(Vec3::from_array(b), LEAST)
        }
        _ => false,
    }
}

/// Every moment that `clip` has a key, and enough in between.
fn moments(clip: &Clip) -> Vec<f32> {
    let keys = clip.tracks().iter().flat_map(|t| t.keyframes());
    let mut times: Vec<f32> = keys.map(|k| k.time).collect();
    times.extend([0.0, clip.duration()]);
    times.sort_by(f32::total_cmp);
    times.dedup_by(|a, b| *a - *b < 1e-4);
    let mut out: Vec<f32> = Vec::with_capacity(times.len());
    for time in times {
        if let Some(last) = out.last().copied() {
            let parts = ((time - last) * Retarget::KEYS - 1e-3).ceil().max(1.0) as usize;
            out.extend((1..parts).map(|i| last + (time - last) * i as f32 / parts as f32));
        }
        out.push(time);
    }
    out
}
