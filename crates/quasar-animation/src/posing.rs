//! Changing a pose after the animation: bones that go to a place, look at
//! something or reach for it.
use crate::{Bone, Skeleton, SkeletonPose, Transform};
use quasar_math::{Affine3A, Quat, Vec3};
use std::collections::BTreeMap;

/// How a joint can be bent, from how it is in the rest pose.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "snake_case", tag = "kind")
)]
pub enum BoneLimit {
    /// Any way by up to `swing` degrees, and around its own length by up to
    /// `twist` degrees either way: shoulders, hips, necks.
    Cone { swing: f32, twist: f32 },
    /// Only around `axis`, from the first to the second angle of `range`, in
    /// degrees: knees and elbows. The axis has the directions of the model in
    /// its rest pose.
    Hinge { axis: [f32; 3], range: [f32; 2] },
}

/// What a [`BoneStep`] does with its bone. All directions are those of the
/// skeleton's space, which for a glTF model is the model's: Y is up and Z is
/// where it looks. They hold for any bone, however its own axes lie.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "snake_case", tag = "kind")
)]
pub enum BoneChange {
    /// Puts the bone at the target, turned like the target.
    Place {
        /// Whether it goes there.
        #[cfg_attr(feature = "serde", serde(default = "yes"))]
        position: bool,
        /// Whether it turns that way.
        #[cfg_attr(feature = "serde", serde(default = "yes"))]
        rotation: bool,
    },
    /// Moves, turns and scales the bone by the target, on top of the
    /// animation. [`BoneStep::on`] doesn't matter.
    Add,
    /// Turns the bone to look at the target.
    Look {
        /// Where the bone looks in the rest pose.
        #[cfg_attr(feature = "serde", serde(default = "ahead"))]
        forward: [f32; 3],
        /// The furthest it turns away from the animation, in degrees.
        #[cfg_attr(feature = "serde", serde(default = "quarter"))]
        limit: f32,
    },
    /// Bends the bones above it so that the bone gets to the target: inverse
    /// kinematics. If the target is too far away they are straight and point
    /// at it.
    Reach {
        /// How many bones bend: 2 for a hand (lower and upper arm) or a foot.
        #[cfg_attr(feature = "serde", serde(default = "two"))]
        bones: u32,
        /// Where the elbow or knee points; zero leaves it to the animation.
        #[cfg_attr(feature = "serde", serde(default))]
        bend: [f32; 3],
        /// Whether the bone also turns like the target.
        #[cfg_attr(feature = "serde", serde(default))]
        rotation: bool,
        /// How far joints on the way can bend, by the name of their bone.
        #[cfg_attr(feature = "serde", serde(default))]
        limits: BTreeMap<String, BoneLimit>,
    },
    /// Keeps the joint within a limit. Needs no target.
    Limit { limit: BoneLimit },
}

#[cfg(feature = "serde")]
fn yes() -> bool {
    true
}
#[cfg(feature = "serde")]
fn ahead() -> [f32; 3] {
    [0.0, 0.0, 1.0]
}
#[cfg(feature = "serde")]
fn quarter() -> f32 {
    90.0
}
#[cfg(feature = "serde")]
fn two() -> u32 {
    2
}

impl Default for BoneChange {
    fn default() -> Self {
        Self::PLACE
    }
}

impl BoneChange {
    /// Puts the bone at the target and turns it like the target.
    pub const PLACE: Self = Self::Place {
        position: true,
        rotation: true,
    };

    /// Turns the bone's front to the target, at most 90 degrees.
    pub const LOOK: Self = Self::Look {
        forward: [0.0, 0.0, 1.0],
        limit: 90.0,
    };

    /// Bends an arm or leg so that the hand or foot gets to the target.
    pub const REACH: Self = Self::Reach {
        bones: 2,
        bend: [0.0; 3],
        rotation: false,
        limits: BTreeMap::new(),
    };
}

/// One change to a pose, for [`Skeleton::change`].
#[derive(Clone, Debug, PartialEq)]
pub struct BoneStep {
    /// Its index in the [`Skeleton`].
    pub bone: usize,
    pub change: BoneChange,
    /// The target, in the skeleton's space.
    pub target: Transform,
    /// Counts the target from this bone instead, where the steps before leave
    /// it, but not in its size: a hand on a sword that the other hand holds.
    pub on: Option<usize>,
    /// How much of it is done, 0 to 1.
    pub weight: f32,
}

impl BoneStep {
    pub fn new(bone: usize, change: BoneChange, target: Transform) -> Self {
        Self {
            bone,
            change,
            target,
            on: None,
            weight: 1.0,
        }
    }
}

/// For each bone: how it is turned in the rest pose, and the way it is long
/// (to the first bone on it) in its own directions.
pub(crate) fn rest(bones: &[Bone]) -> Vec<(Quat, Vec3)> {
    let mut out: Vec<(Quat, Vec3)> = Vec::with_capacity(bones.len());
    for (index, bone) in bones.iter().enumerate() {
        let above = bone.parent.map_or(Quat::IDENTITY, |p| out[p].0);
        let turn = above * Quat::from_array(bone.rest.rotation).normalize();
        let next = bones[index..].iter().find(|b| b.parent == Some(index));
        let along = next.map_or(Vec3::Y, |b| Vec3::from_array(b.rest.translation));
        out.push((turn, along.normalize_or(Vec3::Y)));
    }
    out
}

impl Skeleton {
    /// Where every bone is in the skeleton's space: that of the bones without
    /// a parent.
    pub fn places(&self, pose: &SkeletonPose) -> Vec<Affine3A> {
        let mut places: Vec<Affine3A> = Vec::with_capacity(self.len());
        for (bone, local) in self.bones().iter().zip(pose.bones()) {
            let local = affine(local);
            places.push(bone.parent.map_or(local, |p| places[p] * local));
        }
        places
    }

    /// Changes `pose` step by step, each on top of the ones before it: after
    /// clips are blended, and before the skin is drawn. Steps with a bone
    /// that the skeleton lacks, or a weight of 0, do nothing.
    ///
    /// ```
    /// use quasar_animation::{Bone, BoneChange, BoneStep, Skeleton, Transform};
    ///
    /// // An arm along X: two bones of length 1, and the hand.
    /// let at = |x| Transform { translation: [x, 0.0, 0.0], ..Transform::default() };
    /// let arm = Skeleton::new(vec![
    ///     Bone::new("upper", None, at(0.0))?,
    ///     Bone::new("lower", Some(0), at(1.0))?,
    ///     Bone::new("hand", Some(1), at(1.0))?,
    /// ])?;
    /// let mut pose = arm.rest_pose();
    /// let cup = Transform { translation: [1.0, 1.0, 0.0], ..Transform::default() };
    /// arm.change(&mut pose, &[BoneStep::new(2, BoneChange::REACH, cup)]);
    /// let hand = arm.places(&pose)[2].translation;
    /// assert!((hand.x - 1.0).abs() < 1e-3 && (hand.y - 1.0).abs() < 1e-3);
    /// # Ok::<(), quasar_animation::AnimationError>(())
    /// ```
    pub fn change(&self, pose: &mut SkeletonPose, steps: &[BoneStep]) {
        let len = self.len();
        let mut steps = steps
            .iter()
            .filter(|s| s.bone < len && s.on.is_none_or(|b| b < len) && s.weight > 0.0)
            .peekable();
        if steps.peek().is_none() || pose.bones.len() != len {
            return;
        }
        let mut posing = Posing {
            skeleton: self,
            pose,
            places: vec![Affine3A::IDENTITY; len],
            turns: vec![Quat::IDENTITY; len],
        };
        posing.refresh(0);
        for step in steps {
            posing.step(step);
        }
    }
}

fn affine(local: &Transform) -> Affine3A {
    let (translation, rotation, scale) = local.to_glam();
    Affine3A::from_scale_rotation_translation(scale, rotation, translation)
}

/// Part of the turn `by`.
fn part(by: Quat, weight: f32) -> Quat {
    Quat::IDENTITY.slerp(by, weight)
}

/// The part of `turn` that is around `axis`.
fn twist(turn: Quat, axis: Vec3) -> Quat {
    let along = axis * turn.xyz().dot(axis);
    let twist = Quat::from_xyzw(along.x, along.y, along.z, turn.w);
    match twist.length_squared() > 1e-12 {
        true => twist.normalize(),
        false => Quat::IDENTITY,
    }
}

/// The angle of `turn` around `axis`, from -π to π.
fn angle_around(turn: Quat, axis: Vec3) -> f32 {
    let angle = 2.0 * turn.xyz().dot(axis).atan2(turn.w);
    quasar_math::wrap_angle(angle)
}

/// Turns with `turn`, but no further than `most` radians.
fn at_most(turn: Quat, most: f32) -> Quat {
    let turn = if turn.w < 0.0 { -turn } else { turn };
    let angle = turn.to_axis_angle().1;
    if angle <= most {
        turn
    } else {
        part(turn, most / angle)
    }
}

/// The turn that brings the direction `from` to `to`, and what is beside it
/// (`side`) as close as it goes to `to_side`.
fn turn_plane(from: Vec3, side: Vec3, to: Vec3, to_side: Vec3) -> Quat {
    let basis = |along: Vec3, side: Vec3| {
        let along = along.normalize_or_zero();
        let up = along.cross(side).normalize_or_zero();
        (up != Vec3::ZERO)
            .then(|| Quat::from_mat3(&quasar_math::Mat3::from_cols(along, up.cross(along), up)))
    };
    match (basis(from, side), basis(to, to_side)) {
        (Some(a), Some(b)) => (b * a.inverse()).normalize(),
        _ => arc(from, to),
    }
}

fn arc(from: Vec3, to: Vec3) -> Quat {
    let (from, to) = (from.normalize_or_zero(), to.normalize_or_zero());
    if from == Vec3::ZERO || to == Vec3::ZERO {
        return Quat::IDENTITY;
    }
    Quat::from_rotation_arc(from, to)
}

/// The part of `v` that is square to `axis`, unless hardly anything is left.
fn beside(v: Vec3, axis: Vec3) -> Option<Vec3> {
    let rest = v - axis * v.dot(axis);
    (rest.length_squared() > 1e-6 * v.length_squared().max(1e-12)).then(|| rest.normalize())
}

struct Posing<'a> {
    skeleton: &'a Skeleton,
    pose: &'a mut SkeletonPose,
    /// Each bone in the skeleton's space.
    places: Vec<Affine3A>,
    /// How it is turned there, without what scales do.
    turns: Vec<Quat>,
}

impl Posing<'_> {
    fn parent(&self, bone: usize) -> Option<usize> {
        self.skeleton.bones()[bone].parent
    }

    fn put(&mut self, bone: usize) {
        let local = self.pose.bones[bone];
        let (place, turn) = (affine(&local), Quat::from_array(local.rotation));
        (self.places[bone], self.turns[bone]) = match self.parent(bone) {
            Some(p) => (self.places[p] * place, self.turns[p] * turn),
            None => (place, turn),
        };
    }

    /// Finds the places again, from the bone `first` on.
    fn refresh(&mut self, first: usize) {
        for bone in first..self.places.len() {
            self.put(bone);
        }
    }

    fn at(&self, bone: usize) -> Vec3 {
        self.places[bone].translation.into()
    }

    fn above(&self, bone: usize) -> Quat {
        self.parent(bone).map_or(Quat::IDENTITY, |p| self.turns[p])
    }

    /// Turns a bone around its own place to be like `turn` in the skeleton's
    /// space. What is on it is not found again.
    fn set_turn(&mut self, bone: usize, turn: Quat) {
        let local = self.above(bone).inverse() * turn;
        self.pose.bones[bone].rotation = local.normalize().to_array();
        self.put(bone);
    }

    fn set_place(&mut self, bone: usize, place: Vec3) {
        let above = self.parent(bone).map(|p| self.places[p]);
        let above = above.unwrap_or(Affine3A::IDENTITY);
        // A bone of no size has no inside to put things in.
        let local = above.inverse().transform_point3(place);
        if local.is_finite() {
            self.pose.bones[bone].translation = local.to_array();
        }
        self.put(bone);
    }

    fn step(&mut self, step: &BoneStep) {
        let bone = step.bone;
        let weight = step.weight.min(1.0);
        let (to, turn, scale) = step.target.to_glam();
        let (to, turn) = match step.on {
            Some(on) => (
                self.at(on) + self.turns[on] * to,
                self.turns[on] * turn.normalize(),
            ),
            None => (to, turn.normalize()),
        };
        if !to.is_finite() || !turn.is_finite() {
            return;
        }
        let mut first = bone;
        match &step.change {
            BoneChange::Place { position, rotation } => {
                if *position {
                    self.set_place(bone, self.at(bone).lerp(to, weight));
                }
                if *rotation {
                    self.set_turn(bone, self.turns[bone].slerp(turn, weight));
                }
            }
            BoneChange::Add => {
                // An offset, not a place: it counts from nowhere.
                let (by, turn, _) = step.target.to_glam();
                self.set_place(bone, self.at(bone) + by * weight);
                self.set_turn(bone, part(turn.normalize(), weight) * self.turns[bone]);
                let bone = &mut self.pose.bones[bone];
                let scale = Vec3::ONE.lerp(scale, weight);
                bone.scale = (Vec3::from_array(bone.scale) * scale).to_array();
            }
            BoneChange::Look { forward, limit } => {
                let front = self.skeleton.rest[bone].0.inverse() * Vec3::from_array(*forward);
                let front = (self.turns[bone] * front).normalize_or_zero();
                let by = face(front, (to - self.at(bone)).normalize_or_zero());
                let by = at_most(by, limit.max(0.0).to_radians());
                self.set_turn(bone, part(by, weight) * self.turns[bone]);
            }
            BoneChange::Reach {
                bones,
                bend,
                rotation,
                limits,
            } => {
                let up = |b: &usize| self.parent(*b);
                let above = std::iter::successors(self.parent(bone), up);
                let mut chain: Vec<usize> = above.take(*bones as usize).collect();
                chain.reverse();
                let Some(top) = chain.first().copied() else {
                    return;
                };
                chain.push(bone);
                let before: Vec<Quat> = chain.iter().map(|b| self.local_turn(*b)).collect();
                let bend = Vec3::from_array(*bend);
                if limits.is_empty() && chain.len() == 3 {
                    self.reach_with_two([chain[0], chain[1], chain[2]], to, bend);
                } else {
                    self.reach_with_many(&chain, to, bend, limits);
                }
                if *rotation {
                    self.set_turn(bone, turn);
                }
                if weight < 1.0 {
                    for (b, before) in chain.iter().zip(before) {
                        let after = self.local_turn(*b);
                        self.pose.bones[*b].rotation = before.slerp(after, weight).to_array();
                    }
                }
                first = top;
            }
            BoneChange::Limit { limit } => {
                let now = self.local_turn(bone);
                let limited = self.limited(bone, limit);
                self.pose.bones[bone].rotation = now.slerp(limited, weight).to_array();
            }
        }
        self.refresh(first);
    }

    fn local_turn(&self, bone: usize) -> Quat {
        Quat::from_array(self.pose.bones[bone].rotation).normalize()
    }

    /// The bone's own rotation, brought within `limit`.
    fn limited(&self, bone: usize, limit: &BoneLimit) -> Quat {
        let rest = Quat::from_array(self.skeleton.bones()[bone].rest.rotation).normalize();
        let bent = rest.inverse() * self.local_turn(bone);
        let (turn, along) = self.skeleton.rest[bone];
        rest * match limit {
            BoneLimit::Cone { swing, twist: most } => {
                let around = twist(bent, along);
                let swung = bent * around.inverse();
                at_most(swung, swing.max(0.0).to_radians())
                    * at_most(around, most.max(0.0).to_radians())
            }
            BoneLimit::Hinge { axis, range } => {
                let axis = turn.inverse() * Vec3::from_array(*axis);
                let axis = axis.normalize_or(Vec3::X);
                let [least, most] = range.map(f32::to_radians);
                let angle = angle_around(bent, axis).max(least).min(most);
                Quat::from_axis_angle(axis, angle)
            }
        }
    }

    /// An arm: the elbow's place follows from the lengths.
    fn reach_with_two(&mut self, [top, middle, end]: [usize; 3], to: Vec3, bend: Vec3) {
        let (a, b, c) = (self.at(top), self.at(middle), self.at(end));
        let (upper, lower) = (a.distance(b), b.distance(c));
        if upper < 1e-6 || lower < 1e-6 {
            return;
        }
        let way = (to - a).normalize_or((c - a).normalize_or(Vec3::NEG_Y));
        // Not quite straight, and not quite folded, so that it never flips.
        let longest = (upper + lower) * 0.9999;
        let shortest = (upper - lower).abs() * 1.0001 + 1e-6;
        let far = a.distance(to).min(longest).max(shortest.min(longest));
        let bent_now = beside(b - a, (c - a).normalize_or_zero());
        let elbow_way = beside(bend, way)
            .or_else(|| {
                let turned = arc(c - a, way) * bent_now?;
                beside(turned, way)
            })
            .or_else(|| beside(Vec3::Z, way))
            .unwrap_or_else(|| way.any_orthonormal_vector());
        let along = (upper * upper - lower * lower + far * far) / (2.0 * far);
        let out = (upper * upper - along * along).max(0.0).sqrt();
        let elbow = a + way * along + elbow_way * out;
        let end_at = a + way * far;
        // Turned with the plane it bends in, so that the elbow keeps its front.
        let side = bent_now.unwrap_or(Vec3::ZERO);
        let by = turn_plane(b - a, side, elbow - a, elbow_way);
        self.set_turn(top, by * self.turns[top]);
        self.put(middle);
        self.put(end);
        let now = self.at(end) - self.at(middle);
        let by = arc(now, end_at - elbow);
        self.set_turn(middle, by * self.turns[middle]);
        self.put(end);
    }

    /// Longer chains, and joints with limits: turns one joint after the other
    /// towards the target, until the end is there.
    fn reach_with_many(
        &mut self,
        chain: &[usize],
        to: Vec3,
        bend: Vec3,
        limits: &BTreeMap<String, BoneLimit>,
    ) {
        const ROUNDS: usize = 64;
        let (joints, end) = (&chain[..chain.len() - 1], chain[chain.len() - 1]);
        let top = joints[0];
        let limit_of = |bone: &usize| limits.get(&self.skeleton.bones()[*bone].name).copied();
        let limits: Vec<Option<BoneLimit>> = joints.iter().map(limit_of).collect();
        let length: f32 = chain
            .windows(2)
            .map(|w| self.at(w[0]).distance(self.at(w[1])))
            .sum();
        if length < 1e-6 {
            return;
        }
        let start = self.at(top);
        let away = to - start;
        let to = start + away.clamp_length_max(length * 0.9999);
        let near_enough = length * 1e-4;
        if away.length() > length * 0.9999 && limits.iter().all(Option::is_none) {
            for pair in chain.windows(2) {
                self.put(pair[0]);
                self.put(pair[1]);
                let by = arc(self.at(pair[1]) - self.at(pair[0]), away);
                self.set_turn(pair[0], by * self.turns[pair[0]]);
            }
            return;
        }
        self.unbend(chain, to, bend, length);
        for _ in 0..ROUNDS {
            for (i, joint) in joints.iter().enumerate().rev() {
                let at = self.at(*joint);
                let by = arc(self.at(end) - at, to - at);
                self.set_turn(*joint, by * self.turns[*joint]);
                if let Some(limit) = &limits[i] {
                    self.pose.bones[*joint].rotation = self.limited(*joint, limit).to_array();
                }
                for bone in &chain[i..] {
                    self.put(*bone);
                }
            }
            if self.at(end).distance(to) < near_enough {
                break;
            }
        }
        // Where it bends to, by turning it all around the line to its end.
        let way = (self.at(end) - start).normalize_or_zero();
        let middle = joints.iter().map(|b| self.at(*b)).sum::<Vec3>() / joints.len() as f32;
        if limits.iter().all(Option::is_none)
            && let (Some(is), Some(should)) = (beside(middle - start, way), beside(bend, way))
        {
            let angle = is.cross(should).dot(way).atan2(is.dot(should));
            let by = Quat::from_axis_angle(way, angle);
            self.set_turn(top, by * self.turns[top]);
            for bone in &chain[1..] {
                self.put(*bone);
            }
        }
    }

    /// A chain that points straight at a target closer than its end can't
    /// tell which way to bend. Bends it a little.
    fn unbend(&mut self, chain: &[usize], to: Vec3, bend: Vec3, length: f32) {
        let start = self.at(chain[0]);
        let end = self.at(chain[chain.len() - 1]);
        let way = (end - start).normalize_or_zero();
        let straight = chain.iter().all(|b| {
            beside(self.at(*b) - start, way).is_none_or(|_| {
                let off = self.at(*b) - start;
                (off - way * off.dot(way)).length() < length * 1e-3
            })
        });
        if !straight || chain.len() < 3 || start.distance(to) > length * 0.999 {
            return;
        }
        let side = beside(bend, way)
            .or_else(|| beside(Vec3::Z, way))
            .unwrap_or_else(|| way.any_orthonormal_vector());
        let axis = way.cross(side);
        let joints = chain.len() - 1;
        for (i, bone) in chain[..joints].iter().enumerate() {
            let angle = if i == 0 {
                0.4
            } else {
                -0.8 / (joints - 1) as f32
            };
            self.put(*bone);
            self.set_turn(
                *bone,
                Quat::from_axis_angle(axis, angle) * self.turns[*bone],
            );
        }
        self.put(chain[joints]);
    }
}

/// Turns the direction `from` to `to`: first around the way up and then up or
/// down, as a head does, so that it doesn't tilt to its side.
fn face(from: Vec3, to: Vec3) -> Quat {
    let (Some(a), Some(b)) = (beside(from, Vec3::Y), beside(to, Vec3::Y)) else {
        return arc(from, to);
    };
    let angle = a.cross(b).y.atan2(a.dot(b));
    let around = Quat::from_rotation_y(angle);
    arc(around * from, to) * around
}
