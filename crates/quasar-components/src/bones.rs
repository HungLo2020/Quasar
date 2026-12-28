//! Bones that the game moves itself ([`MovesBone`]), and clips that walk
//! away with what they move ([`RootMotion`]).
use crate::render::Animation;
use crate::transform::Transform;
use quasar_ecs::prelude::*;
use serde::{Deserialize, Serialize};

pub use quasar_animation::{BoneChange, BoneLimit};

/// Moves a bone of the model it is in, after the animation: a hand reaches
/// for a lever, a foot stands on a stair, a head looks at someone. Put it on
/// a child of the entity with the model's [`Mesh`](crate::Mesh); where the
/// child is, is the target. It is [`OnBone`](crate::OnBone) the other way
/// round.
///
/// ```json
/// {"id": "grip", "parent": "knight", "components": {
///     "MovesBone": {"bone": "hand.L", "change": {"kind": "reach"}}, "Transform": {"translation": [0.4, 1.1, 0.3]}}}
/// ```
///
/// The child can also be on something the model holds, below an
/// [`OnBone`](crate::OnBone): the second hand on a sword.
///
/// Like the pose itself this is about what is seen: physics knows nothing of
/// it. If there are several, lower `order` comes first, and each builds on
/// the ones before.
#[derive(Component, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[require(Transform)]
#[serde(default)]
pub struct MovesBone {
    /// The bone's name in the model file. Any other node of the model works too.
    pub bone: String,
    /// What happens to it.
    pub change: BoneChange,
    /// How much of that, from 0 to 1. Change it slowly to blend it in.
    pub weight: f32,
    /// When it happens, among the others of the same model.
    pub order: i32,
}

impl Default for MovesBone {
    fn default() -> Self {
        Self::new("", BoneChange::PLACE)
    }
}

impl MovesBone {
    pub fn new(bone: impl Into<String>, change: BoneChange) -> Self {
        Self {
            bone: bone.into(),
            change,
            weight: 1.0,
            order: 0,
        }
    }
}

/// Takes the way that a model's clips walk out of the pose, and moves the
/// entity by it instead. Feet then stay where they step, and the entity is
/// where its picture is.
///
/// ```json
/// "Animation": {"clip": "Walk"}, "RootMotion": {"moves": "character"}, "Character": {}
/// ```
///
/// [`AnimationLayers`](crate::AnimationLayers) don't add to it.
#[derive(Component, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[require(Animation, RootMoved)]
#[serde(default)]
pub struct RootMotion {
    /// The bone that carries the model along; empty for the first one that
    /// the clip moves.
    pub bone: String,
    /// What the movement goes to.
    pub moves: RootMoves,
    /// Also takes out how the clip goes up and down. Otherwise that is only
    /// seen.
    pub height: bool,
    /// Also takes out how it turns around the way up.
    pub turn: bool,
}

impl Default for RootMotion {
    fn default() -> Self {
        Self {
            bone: String::new(),
            moves: RootMoves::default(),
            height: false,
            turn: true,
        }
    }
}

/// What a [`RootMotion`] moves.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RootMoves {
    /// The entity itself, through everything.
    #[default]
    Transform,
    /// Sets where its [`Character`](crate::physics::Character) walks, so that
    /// walls stop it and it falls as always. Going up and down is left to the
    /// character.
    Character,
    /// Nothing: the game reads [`RootMoved`] and does something with it.
    Nothing,
}

/// How far the last tick of the clip took a model with [`RootMotion`], in the
/// model's own directions and size. Written every tick before physics.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Serialize)]
pub struct RootMoved {
    pub translation: quasar_math::Vec3,
    pub rotation: quasar_math::Quat,
}
