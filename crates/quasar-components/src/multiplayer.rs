//! What a game with several players shares, and whose it is.
//!
//! The multiplayer plugin in `quasar-systems` acts on these. Without it, and
//! in a game that nobody joined, they are only data.

use quasar_ecs::prelude::*;
use serde::{Deserialize, Serialize};

/// Everyone in the game sees this entity and what is below it: the host has
/// it, and the others get a copy that follows.
///
/// ```json
/// {"id": "crate", "components": {"Shared": {}, "Body": {}, "Transform": {}}}
/// ```
///
/// All its components that are registered for scenes are shared.
#[derive(Component, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Shared {
    /// How near a player has to be to get it, in units. 0 is the reach that
    /// the plugin has for everything.
    pub reach: f32,
    /// Everyone gets it, wherever they are: a door that opens for all, the
    /// score.
    pub everywhere: bool,
    /// Components that the host keeps to itself, by name: what is in a
    /// chest, what a creature is up to.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub except: Vec<String>,
}

/// Someone who plays, as a number. The one whose computer runs the game is
/// [`HOST`](Self::HOST), also when they play alone.
#[derive(
    Component, Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct PlayerId(pub u32);

impl PlayerId {
    pub const HOST: Self = Self(1);
}

/// The player who steers this entity. The engine sets it on what an
/// [`EachPlayer`] makes; a game can hand over other things, such as a car,
/// by setting it.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Owner(pub PlayerId);

/// The entity's [`Owner`] plays on this computer. Set by the engine.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mine;

/// Every player gets one of these: the node of a scene that is the player.
///
/// Who plays alone has it as it is. For everyone who joins there is another
/// one, with everything below it, and it goes when they leave.
///
/// ```json
/// {"id": "player", "components": {"EachPlayer": {}, "Character": {}, "Transform": {}}}
/// ```
#[derive(Component, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[require(Shared)]
#[serde(default, deny_unknown_fields)]
pub struct EachPlayer {
    /// Those who join start this far beside the one before, to the right.
    pub apart: f32,
    /// What a player had is kept when they leave, for when a player of that
    /// name comes back.
    pub remember: bool,
}

impl Default for EachPlayer {
    fn default() -> Self {
        Self {
            apart: 1.0,
            remember: true,
        }
    }
}

/// This entity is a copy of one that another computer has: what moves and
/// changes it happens there. Set by the engine.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Replica;

/// Shows a copy as soon as its news arrive, with everything below it: for the
/// car, ship or turret that the player at this computer steers.
///
/// Copies are shown late enough that a bad connection doesn't show, which is
/// right for what others steer and feels slow in what you steer yourself. Put
/// this on the [`Replica`] when the player takes the wheel, and take it off
/// when they leave. It catches up or falls back over some ticks:
///
/// ```
/// # use quasar_components::multiplayer::LeastDelay;
/// # use quasar_ecs::prelude::*;
/// # fn take_the_wheel(mut commands: Commands, ship: Entity) {
/// commands.entity(ship).insert(LeastDelay);
/// // Later:
/// commands.entity(ship).remove::<LeastDelay>();
/// # }
/// ```
///
/// What is joined to it without being below it, such as a trailer or a ship
/// that docked, and other players who ride along need it too. Otherwise they
/// are shown where they were a moment before.
///
/// Each computer sets it for itself. It isn't sent or saved, and does nothing
/// for what isn't a copy.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LeastDelay;

/// It belongs to a player at another computer: a [`Camera`](crate::Camera)
/// here is not what this one looks through. Set by the engine on the
/// entities of others and everything below them.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Elsewhere;

/// Only the other players see the picture of this entity: the body of who
/// looks out of its eyes.
///
/// ```json
/// {"id": "body", "parent": "player", "components": {"SeenByOthers": null, "Mesh": {}, "Transform": {}}}
/// ```
///
/// It is for a [`Mesh`](crate::Mesh), [`Sprite`](crate::Sprite) or
/// [`Text`](crate::Text). Who plays alone never sees it.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SeenByOthers;
