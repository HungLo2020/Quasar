//! Turrets, searchlights and other things that turn to look at something
//! ([`AimMount`]), and what they look at ([`AimAt`]).
use crate::Transform;
use quasar_ecs::prelude::*;
use quasar_math::{Shot, Vec3};
use serde::{Deserialize, Serialize};

/// Turns to look at what its [`AimAt`] names, along its -Z, with its own
/// speeds and limits: a turret, a searchlight, a crane, a camera on a wall.
///
/// It turns on what it is in: put it in a ship, and it stays on its target
/// while the ship rolls. To mount it on a wall, put it in an empty entity that
/// is turned that way. Without anything above it, it stands upright in the
/// world. `quasar-systems` sets its rotation after every tick; the rest of its
/// `Transform` is yours.
///
/// If something below it has an [`AimBarrel`], this only turns left and right
/// and the barrel goes up and down. Otherwise it does both itself.
///
/// Without an [`AimAt`] it stays as it is, and [`AimMount::step`] is yours to
/// call: for a turret that a player turns by hand.
///
/// [`AimMount::step`]: quasar_math::AimMount::step
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[require(Transform, Aimed)]
#[serde(transparent)]
pub struct AimMount(pub quasar_math::AimMount);

crate::is_like!(AimMount, quasar_math::AimMount);

/// The part of an [`AimMount`] that goes up and down, somewhere below it. A
/// mount can have several, side by side.
///
/// Targets are seen from where the first one turns.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[require(Transform)]
pub struct AimBarrel;

/// What an [`AimMount`] looks at. Insert it to begin, again for another
/// target, and remove it to stop.
///
/// It is not part of scene files or saved games, because it can name an
/// entity of this run. In multiplayer it belongs on the host's.
///
/// ```
/// use quasar_components::{AimAt, AimMount, Aimed};
/// use quasar_ecs::prelude::*;
/// use quasar_math::{Shot, Vec3};
///
/// fn shoot_at(mut commands: Commands, turret: Entity, plane: Entity) {
///     let shot = Shot {
///         speed: 80.0,
///         gravity: Vec3::new(0.0, -9.81, 0.0),
///         ..Shot::default()
///     };
///     commands.entity(turret).insert(AimAt::entity(plane).leading(shot));
/// }
///
/// fn fire(turrets: Query<(Entity, &Aimed)>) {
///     for (turret, aimed) in &turrets {
///         if aimed.on_target {
///             // Fire along the barrel.
/// #           let _ = turret;
///         }
///     }
/// }
/// # let _ = (shoot_at, fire);
/// ```
#[derive(Component, Clone, Copy, Debug, PartialEq)]
pub struct AimAt {
    /// What to look at.
    pub target: AimTarget,
    /// Looks ahead of a target that moves, and above it if the shot falls, so
    /// that this shot hits it. Shots are taken to start with the speed of
    /// what the mount is on: add it to theirs.
    pub shot: Option<Shot>,
}

/// What an [`AimAt`] looks at.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AimTarget {
    /// Where an entity is. While it is gone or in another level, the mount
    /// stays as it is.
    Entity(Entity),
    /// A point in the world.
    Point(Vec3),
    /// A direction in the world, such as the one a player looks in.
    Direction(Vec3),
}

impl AimAt {
    /// Looks at an entity.
    pub fn entity(target: Entity) -> Self {
        Self {
            target: AimTarget::Entity(target),
            shot: None,
        }
    }

    /// Looks at a point in the world.
    pub fn point(target: Vec3) -> Self {
        Self {
            target: AimTarget::Point(target),
            shot: None,
        }
    }

    /// Looks in a direction in the world.
    pub fn direction(target: Vec3) -> Self {
        Self {
            target: AimTarget::Direction(target),
            shot: None,
        }
    }

    /// Looks where this shot has to be fired.
    pub fn leading(mut self, shot: Shot) -> Self {
        self.shot = Some(shot);
        self
    }
}

/// How an [`AimMount`] is doing, written after every tick.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq)]
pub struct Aimed {
    /// It looks at its target, within its tolerance.
    pub on_target: bool,
    /// Its limits, and its shot if it leads with one, let it get there.
    pub reachable: bool,
    /// How long the shot flies, in seconds, if it leads with one that can hit.
    pub time: Option<f32>,
}
