//! Clips that walk away: what they move the whole model by.
use crate::skeleton::Moment;
use crate::{Skeleton, SkeletonClip, SkeletonPose, Transform};
use quasar_math::{Affine3A, Quat, Vec3};

/// Takes the movement of a whole model out of its clips, so that the game can
/// move what the model belongs to instead.
///
/// ```
/// use quasar_animation::{
///     Bone, Clip, Interpolation, Keyframe, RootMotion, Skeleton, Track, Transform, Value,
/// };
///
/// let skeleton = Skeleton::new(vec![Bone::new("hips", None, Transform::default())?])?;
/// // Two units forward in a second.
/// let keys = vec![
///     Keyframe::new(0.0, Value::Vec3([0.0; 3])),
///     Keyframe::new(1.0, Value::Vec3([0.0, 0.0, 2.0])),
/// ];
/// let track = Track::new("bone.hips.translation", Interpolation::Linear, keys)?;
/// let walk = skeleton.bind(&Clip::new("walk", 1.0, vec![track], vec![])?);
///
/// let motion = RootMotion::new(RootMotion::find_bone(&skeleton, &walk).unwrap());
/// // From 0.75 seconds over the end to 0.25.
/// let moved = motion.moved(&skeleton, &walk, 0.75, 0.25, 1);
/// assert_eq!(moved.translation, [0.0, 0.0, 1.0]);
/// // And the pose stays where it is.
/// let mut pose = skeleton.rest_pose();
/// walk.apply(0.75, &mut pose);
/// motion.stay(&skeleton, &walk, 0.75, &mut pose);
/// assert_eq!(pose.bones()[0].translation, [0.0; 3]);
/// # Ok::<(), quasar_animation::AnimationError>(())
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RootMotion {
    /// The bone that carries the model along.
    pub bone: usize,
    /// Also takes out how it goes up and down. Otherwise that stays in the
    /// pose, for a game with gravity.
    pub height: bool,
    /// Takes out how it turns around the way up.
    pub turn: bool,
}

impl RootMotion {
    /// The way along the ground, and turns.
    pub fn new(bone: usize) -> Self {
        Self {
            bone,
            height: false,
            turn: true,
        }
    }

    /// The bone nearest the top of the model that `clip` moves along.
    pub fn find_bone(skeleton: &Skeleton, clip: &SkeletonClip) -> Option<usize> {
        let moves = |bone: &usize| {
            let at = |time| clip.place(skeleton, *bone, time).translation;
            const LOOKS: usize = 8;
            let start = at(0.0);
            let times = (1..=LOOKS).map(|i| clip.duration() * i as f32 / LOOKS as f32);
            times.into_iter().any(|t| at(t).distance(start) > 1e-4)
        };
        // Bones come after their parents.
        clip.bones().find(moves)
    }

    /// How far the model got from the time `from` to `to`, as it stood at
    /// `from`. `rounds` is how often the clip started over in between; less
    /// than 0 backwards.
    pub fn moved(
        &self,
        skeleton: &Skeleton,
        clip: &SkeletonClip,
        from: f32,
        to: f32,
        rounds: i32,
    ) -> Transform {
        let moved = self.way(skeleton, clip, from, to, rounds);
        let (_, turn, by) = moved.to_scale_rotation_translation();
        Transform {
            translation: by.to_array(),
            rotation: turn.normalize().to_array(),
            ..Transform::default()
        }
    }

    /// [`moved`](Self::moved), for more to be done with it.
    pub(crate) fn way(
        &self,
        skeleton: &Skeleton,
        clip: &SkeletonClip,
        from: f32,
        to: f32,
        rounds: i32,
    ) -> Affine3A {
        let ground = |time| self.ground(skeleton, clip, time);
        let mut moved = ground(from).inverse();
        if rounds != 0 {
            let (start, end) = (ground(0.0), ground(clip.duration()));
            let (leave, enter) = match rounds > 0 {
                true => (end, start.inverse()),
                false => (start, end.inverse()),
            };
            moved = moved * leave * enter;
            // More than that in one step is a jump in time.
            for _ in 1..rounds.unsigned_abs().min(64) {
                moved = moved
                    * enter.inverse()
                    * match rounds > 0 {
                        true => start.inverse() * end,
                        false => end.inverse() * start,
                    }
                    * enter;
            }
        }
        moved * ground(to)
    }

    /// Puts the model back where it is without any clip, in the `pose` that
    /// `clip` has at `time`.
    pub fn stay(
        &self,
        skeleton: &Skeleton,
        clip: &SkeletonClip,
        time: f32,
        pose: &mut SkeletonPose,
    ) {
        let back = self.ground(skeleton, clip, time).inverse();
        let above = match skeleton.bones()[self.bone].parent {
            Some(parent) => clip.place(skeleton, parent, time),
            None => Affine3A::IDENTITY,
        };
        let local = &mut pose.bones[self.bone];
        let (translation, rotation, scale) = local.to_glam();
        let own = Affine3A::from_rotation_translation(rotation, translation);
        let (_, rotation, translation) =
            (above.inverse() * back * above * own).to_scale_rotation_translation();
        if translation.is_finite() && rotation.is_finite() {
            *local = Transform::from_glam(translation, rotation.normalize(), scale);
        }
    }

    /// Where on the ground the clip has the model, from where it is without
    /// any clip.
    pub(crate) fn ground(&self, skeleton: &Skeleton, clip: &SkeletonClip, time: f32) -> Affine3A {
        let place = clip.place(skeleton, self.bone, time);
        let mut turn = Quat::IDENTITY;
        if self.turn {
            let (_, now, _) = place.to_scale_rotation_translation();
            let by = now * skeleton.rest[self.bone].0.inverse();
            // What is around the way up of it.
            let around = Quat::from_xyzw(0.0, by.y, 0.0, by.w);
            if around.length_squared() > 1e-12 {
                turn = around.normalize();
            }
        }
        let mut at = Vec3::from(place.translation) - turn * skeleton.rest_place(self.bone);
        if !self.height {
            at.y = 0.0;
        }
        Affine3A::from_rotation_translation(turn, at)
    }
}

impl Skeleton {
    /// Where `bone` is without any clip, in the skeleton's space.
    pub(crate) fn rest_place(&self, bone: usize) -> Vec3 {
        let above = |b: &usize| self.bones()[*b].parent;
        std::iter::successors(Some(bone), above).fold(Vec3::ZERO, |at, bone| {
            let (translation, rotation, scale) = self.bones()[bone].rest.to_glam();
            translation + rotation * (scale * at)
        })
    }
}

impl SkeletonClip {
    /// Where `bone` is at `time`, in the skeleton's space.
    pub(crate) fn place(&self, skeleton: &Skeleton, bone: usize, time: f32) -> Affine3A {
        let mut place = Affine3A::IDENTITY;
        let moment = Moment::new(&self.times, time);
        let above = |b: &usize| skeleton.bones()[*b].parent;
        for bone in std::iter::successors(Some(bone), above) {
            let mut local = skeleton.bones()[bone].rest;
            let first = self.tracks.partition_point(|t| t.bone < bone);
            for track in self.tracks[first..].iter().take_while(|t| t.bone == bone) {
                track.apply(moment, &mut local);
            }
            let (translation, rotation, scale) = local.to_glam();
            place = Affine3A::from_scale_rotation_translation(scale, rotation, translation) * place;
        }
        place
    }
}
