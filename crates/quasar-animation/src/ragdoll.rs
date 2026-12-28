//! Limp figures: which bodies a skeleton needs so that a physics engine can
//! move it, and the pose they are in.
use crate::posing::rest;
use crate::{
    AnimationError, AnimationResult, BoneChange, BoneLimit, BoneStep, Skeleton, SkeletonPose,
    Transform,
};
use quasar_math::{Quat, Vec3};

/// One body of a limp figure: a capsule along a bone. What other bones do not
/// have a part of their own (fingers, a jaw) keep their pose on it.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Serialize, serde::Deserialize),
    serde(default)
)]
pub struct RagdollPart {
    pub bone: String,
    /// How thick the part is, in the model's units.
    pub radius: f32,
    /// How long it is without its round ends; 0 goes to the next bone, or is
    /// a ball if there is none.
    pub length: f32,
    /// How it bends on the part above it. The topmost one has none.
    pub limit: BoneLimit,
}

impl Default for RagdollPart {
    fn default() -> Self {
        Self {
            bone: String::new(),
            radius: 0.07,
            length: 0.0,
            limit: BoneLimit::Cone {
                swing: 45.0,
                twist: 20.0,
            },
        }
    }
}

impl RagdollPart {
    pub fn new(bone: impl Into<String>, radius: f32, limit: BoneLimit) -> Self {
        Self {
            bone: bone.into(),
            radius,
            limit,
            ..Self::default()
        }
    }
}

/// A body of a [`Ragdoll`]. Its place is where its bone's joint is, and its
/// own Y goes along the bone.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RagdollBody {
    /// The bone's index in the skeleton.
    pub bone: usize,
    /// The body it is tied to, at its own place; none for the topmost one.
    pub parent: Option<usize>,
    pub radius: f32,
    /// The capsule goes this far along Y, from the body's place on, with
    /// round ends beyond.
    pub length: f32,
    /// How it is turned on its parent when its joint is at 0.
    pub rest: Quat,
    /// How far it bends from there. The axis of a hinge is the body's own.
    pub limit: BoneLimit,
    /// Turns the body's directions into the bone's.
    turn: Quat,
}

impl RagdollBody {
    /// How much room it takes: what its weight should follow.
    pub fn volume(&self) -> f32 {
        let r = self.radius;
        std::f32::consts::PI * r * r * (self.length + r * 4.0 / 3.0)
    }

    /// The middle of it, from its place, in its own directions.
    pub fn middle(&self) -> Vec3 {
        Vec3::Y * (self.length / 2.0)
    }
}

/// The bodies of a limp figure. Nothing here knows a physics engine: make a
/// body for each of [`bodies`](Self::bodies) at its [`place`](Self::places),
/// tie it to its parent, and turn where they end up into a pose with
/// [`steps`](Self::steps).
///
/// ```
/// use quasar_animation::{
///     Bone, BoneLimit, Ragdoll, RagdollPart, Skeleton, Transform,
/// };
///
/// let at = |y| Transform { translation: [0.0, y, 0.0], ..Transform::default() };
/// let post = Skeleton::new(vec![
///     Bone::new("lower", None, at(0.0))?,
///     Bone::new("upper", Some(0), at(1.0))?,
///     Bone::new("top", Some(1), at(0.5))?,
/// ])?;
/// let limit = BoneLimit::Cone { swing: 40.0, twist: 10.0 };
/// let parts = ["lower", "upper"].map(|bone| RagdollPart::new(bone, 0.1, limit));
/// let ragdoll = Ragdoll::new(&post, &parts)?;
/// assert_eq!(ragdoll.bodies()[1].parent, Some(0));
/// assert_eq!(ragdoll.bodies()[1].length, 0.5);
///
/// // Here a physics engine would move them.
/// let places = ragdoll.places(&post, &post.rest_pose());
/// let mut pose = post.rest_pose();
/// post.change(&mut pose, &ragdoll.steps(&places, 1.0));
/// # Ok::<(), quasar_animation::AnimationError>(())
/// ```
#[derive(Clone, Debug, PartialEq)]
pub struct Ragdoll {
    bodies: Vec<RagdollBody>,
}

fn invalid(why: String) -> AnimationError {
    AnimationError::InvalidRagdoll(why)
}

impl Ragdoll {
    /// Fails if a part names a bone that the skeleton lacks, or if they do not
    /// all hang on one.
    pub fn new(skeleton: &Skeleton, parts: &[RagdollPart]) -> AnimationResult<Self> {
        let mut found = Vec::with_capacity(parts.len());
        for part in parts {
            let bone = (skeleton.bones().iter()).position(|b| b.name == part.bone);
            let missing = || invalid(format!("there is no bone called {:?}", part.bone));
            found.push((bone.ok_or_else(missing)?, part));
        }
        Self::with_bones(skeleton, &found)
    }

    /// The same, for who finds the bones in another way than by their names.
    pub fn with_bones(
        skeleton: &Skeleton,
        parts: &[(usize, &RagdollPart)],
    ) -> AnimationResult<Self> {
        let bones = skeleton.bones();
        let mut parts = parts.to_vec();
        // Parents come first in a skeleton, so here too.
        parts.sort_by_key(|(bone, _)| *bone);
        if parts.last().is_none_or(|(bone, _)| *bone >= bones.len()) {
            return Err(invalid("it needs parts, for bones of the skeleton".into()));
        }
        if let Some(twice) = parts.windows(2).find(|p| p[0].0 == p[1].0) {
            return Err(invalid(format!("{:?} has two parts", twice[0].1.bone)));
        }
        let sizes = |p: &RagdollPart| p.radius > 0.0 && p.length >= 0.0;
        if let Some((_, part)) = parts.iter().find(|(_, p)| !sizes(p)) {
            return Err(invalid(format!("{:?} has no size", part.bone)));
        }
        let turns = rest(bones);
        let places = skeleton.places(&skeleton.rest_pose());
        let at = |bone: usize| Vec3::from(places[bone].translation);
        let above = |bone: usize| {
            let up = |b: &usize| bones[*b].parent;
            let mut all = std::iter::successors(up(&bone), up);
            all.find_map(|b| parts.iter().position(|(bone, _)| *bone == b))
        };
        let mut bodies: Vec<RagdollBody> = Vec::with_capacity(parts.len());
        for (index, (bone, part)) in parts.iter().enumerate() {
            let parent = above(*bone);
            if parent.is_none() && index > 0 {
                let why = format!("{:?} hangs on none of the others", part.bone);
                return Err(invalid(why));
            }
            // To the only part on it, or to the first bone.
            let mut on_it = parts.iter().filter(|(b, _)| above(*b) == Some(index));
            let next = match (on_it.next(), on_it.next()) {
                (Some((next, _)), None) => Some(*next),
                _ => bones.iter().position(|b| b.parent == Some(*bone)),
            };
            let way = next.map_or(Vec3::ZERO, |next| at(next) - at(*bone));
            // A head goes on as the neck does.
            let from = bones[*bone]
                .parent
                .map_or(Vec3::ZERO, |p| at(*bone) - at(p));
            let along = way.normalize_or(from.normalize_or(Vec3::Y));
            let turn = turns[*bone].0;
            // In the bone's own directions.
            let along = turn.inverse() * along;
            let turn = Quat::from_rotation_arc(Vec3::Y, along);
            let body_turn = |index: usize, turn: Quat| turns[parts[index].0].0 * turn;
            let now = body_turn(index, turn);
            bodies.push(RagdollBody {
                bone: *bone,
                parent,
                radius: part.radius,
                length: match part.length > 0.0 {
                    true => part.length,
                    false => way.length(),
                },
                rest: parent.map_or(now, |p| body_turn(p, bodies[p].turn).inverse() * now),
                limit: match part.limit {
                    BoneLimit::Hinge { axis, range } => BoneLimit::Hinge {
                        axis: (now.inverse() * Vec3::from_array(axis).normalize_or(Vec3::X))
                            .to_array(),
                        range,
                    },
                    cone => cone,
                },
                turn,
            });
        }
        Ok(Self { bodies })
    }

    /// Those that others hang on come first.
    pub fn bodies(&self) -> &[RagdollBody] {
        &self.bodies
    }

    /// Where each body is in `pose`, in the skeleton's space. Their size is 1
    /// whatever that of the bones.
    pub fn places(&self, skeleton: &Skeleton, pose: &SkeletonPose) -> Vec<Transform> {
        let places = skeleton.places(pose);
        let place = |body: &RagdollBody| {
            let (_, turn, at) = places[body.bone].to_scale_rotation_translation();
            Transform::from_glam(at, (turn * body.turn).normalize(), Vec3::ONE)
        };
        self.bodies.iter().map(place).collect()
    }

    /// Turns the bones to be like bodies at `places`, for
    /// [`Skeleton::change`]. Only the topmost one is also moved: the others
    /// stay in their joints, also when the bodies are pulled apart.
    pub fn steps(&self, places: &[Transform], weight: f32) -> Vec<BoneStep> {
        let step = |(body, place): (&RagdollBody, &Transform)| {
            let (at, turn, _) = place.to_glam();
            let target = Transform::from_glam(at, turn * body.turn.inverse(), Vec3::ONE);
            let change = BoneChange::Place {
                position: body.parent.is_none(),
                rotation: true,
            };
            BoneStep {
                weight,
                ..BoneStep::new(body.bone, change, target)
            }
        };
        self.bodies.iter().zip(places).map(step).collect()
    }
}
