//! Bones that the game moves itself ([`MovesBone`]), clips that walk away
//! with what they move ([`RootMotion`]), and figures that go limp
//! ([`Ragdoll`]).
use crate::render::Animation;
use crate::transform::Transform;
use quasar_ecs::prelude::*;
use serde::{Deserialize, Serialize};

pub use quasar_animation::{BoneChange, BoneLimit, RagdollPart};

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

/// Lets physics move the bones of the model it is on while [`limp`](Self::limp):
/// a ragdoll. It goes on as fast as the figure and each of its bones just
/// moved. 3D only.
///
/// ```json
/// "Ragdoll": {"parts": [
///     {"bone": "hips", "radius": 0.12},
///     {"bone": "thigh.L", "radius": 0.08, "limit": {"kind": "cone", "swing": 60, "twist": 20}},
///     {"bone": "shin.L", "radius": 0.06, "limit": {"kind": "hinge", "axis": [1, 0, 0], "range": [0, 130]}}
/// ]}
/// ```
///
/// While it is limp each part is an entity with a [`Body`](crate::physics::Body)
/// (see [`Limbs`]) that rays hit and that a changed
/// [`Velocity`](crate::physics::Velocity) pushes. They take friction, bounce
/// and layers from the figure's [`Collider`](crate::physics::Collider). The
/// figure itself, or the [`Character`](crate::physics::Character) it is on,
/// bumps into nothing and is put where its body lies, so that it can get up
/// there.
///
/// In a multiplayer game every computer lets it fall by itself: the limbs may
/// lie differently, the entity is where the host has it.
#[derive(Component, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Ragdoll {
    /// Its bodies. All hang on one, usually the hips. Bones without one keep
    /// their pose on those that have.
    pub parts: Vec<RagdollPart>,
    /// Whether physics moves the bones now. The game sets it.
    pub limp: bool,
    /// What all parts together weigh, shared out by their size.
    pub mass: f32,
    /// How many seconds it takes to go over to the animation once it is not
    /// limp any more.
    pub blend: f32,
}

impl Default for Ragdoll {
    fn default() -> Self {
        Self {
            parts: Vec::new(),
            limp: false,
            mass: 70.0,
            blend: 0.4,
        }
    }
}

/// On the body of one part of a limp [`Ragdoll`]: whose it is.
#[derive(Component, Clone, Debug, PartialEq, Eq)]
#[relationship(relationship_target = Limbs)]
pub struct LimbOf {
    /// The entity with the [`Ragdoll`].
    #[relationship]
    pub figure: Entity,
    /// The bone it moves.
    pub bone: String,
}

/// The bodies of a limp [`Ragdoll`], on the entity that has it. They go when
/// it is not limp any more, or despawned.
#[derive(Component, Clone, Debug, Default, PartialEq, Eq)]
#[relationship_target(relationship = LimbOf, linked_spawn)]
pub struct Limbs(Vec<Entity>);

impl std::ops::Deref for Limbs {
    type Target = [Entity];
    fn deref(&self) -> &[Entity] {
        &self.0
    }
}

/// On what a limp [`Ragdoll`] moves along: its own body is in nobody's way.
/// Physics adds and removes it.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limp {
    /// The entity with the [`Ragdoll`].
    pub figure: Entity,
}
