//! What finds its own way.
use crate::Transform;
use quasar_ecs::prelude::*;
use quasar_math::Vec3;
use serde::{Deserialize, Serialize};

/// Where an [`Agent`] wants to be.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum AgentTarget {
    /// Nowhere: the game may move it.
    #[default]
    None,
    /// A place in the world.
    Place { at: [f32; 3] },
    /// Wherever the entity with this `Name` is.
    Entity { name: String },
}

/// Walks to its target by itself: around walls, over steps and past other
/// agents. What stands in its way are the scene's
/// [`Collider`](crate::physics::Collider)s and solid tiles, as they are at
/// that moment.
///
/// With a [`Character`](crate::physics::Character) or a moving
/// [`Body`](crate::physics::Body) physics moves it; without either it is
/// moved along its path directly.
///
/// In 3D it walks on what is under it. In 2D it goes anywhere in X and Y,
/// as in a game seen from above or for something that flies. A 2D agent that
/// falls, with a [`Character`](crate::physics::Character) and gravity, lives
/// in a world seen from the side: it walks, [`jump`](Self::jump)s, lets
/// itself fall and [`climb`](Self::climb)s, and only plans jumps that it can
/// make.
///
/// ```
/// use quasar_components::navigation::{Agent, AgentState, AgentStatus};
/// use quasar_ecs::prelude::*;
/// use quasar_math::Vec3;
/// /// Walks back and forth.
/// fn patrol(mut guards: Query<(&mut Agent, &AgentState)>) {
///     for (mut guard, state) in &mut guards {
///         if state.status == AgentStatus::Arrived {
///             let goal = if state.goal.x > 0.0 { -8.0 } else { 8.0 };
///             guard.go_to(Vec3::new(goal, 0.0, 0.0));
///         }
///     }
/// }
/// # let _ = patrol;
/// ```
#[derive(Component, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[require(Transform, AgentState)]
#[serde(default)]
pub struct Agent {
    pub target: AgentTarget,
    /// World units a second.
    pub speed: f32,
    /// How much room it needs to each side.
    pub radius: f32,
    /// How much room it needs above the ground. Not used in 2D seen from
    /// above.
    pub height: f32,
    /// The highest step it can walk up. Not used in 2D seen from above.
    pub step_height: f32,
    /// The steepest slope it can walk on, in degrees. Not used in 2D.
    pub max_slope: f32,
    /// The deepest [`Water`](crate::Water) it walks into, in world units. One
    /// that is in deeper water gets out of it. Only used in 3D.
    pub max_depth: f32,
    /// How fast it takes off when it jumps, in world units a second; 0 never
    /// jumps. Only used in 2D seen from the side, like the next two.
    pub jump: f32,
    /// The deepest it lets itself fall; 0 stays on its ledge.
    pub max_drop: f32,
    /// How fast it climbs ladders; 0 leaves them alone.
    pub climb: f32,
    /// It has arrived when this near its target.
    pub stop_distance: f32,
    /// Go around other agents.
    pub avoid: bool,
    /// Who gives way when agents meet: those with less of it do, by as much as
    /// they have less. From 0.01 to 100.
    pub priority: f32,
    /// The [`kind`](NavLink::kind)s of links it can take. It takes those
    /// without a kind anyway.
    pub links: Vec<String>,
}

impl Default for Agent {
    fn default() -> Self {
        Self {
            target: AgentTarget::None,
            speed: 3.0,
            radius: 0.4,
            height: 1.8,
            step_height: 0.3,
            max_slope: 45.0,
            max_depth: 1.0,
            jump: 0.0,
            max_drop: 10.0,
            climb: 0.0,
            stop_distance: 0.5,
            avoid: true,
            priority: 1.0,
            links: Vec::new(),
        }
    }
}

impl Agent {
    /// Sends it to a place.
    pub fn go_to(&mut self, place: impl Into<Vec3>) {
        let at = place.into().to_array();
        self.target = AgentTarget::Place { at };
    }

    /// Sends it after the entity with this `Name`.
    pub fn follow(&mut self, name: impl Into<String>) {
        self.target = AgentTarget::Entity { name: name.into() };
    }

    /// The numbers of its level got smaller by `by`.
    pub(crate) fn shift(&mut self, by: Vec3) {
        if let AgentTarget::Place { at } = &mut self.target {
            *at = (Vec3::from_array(*at) - by).to_array();
        }
    }

    /// Makes it stand still.
    pub fn stop(&mut self) {
        self.target = AgentTarget::None;
    }
}

/// What an [`Agent`] is doing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentStatus {
    /// It has no target, or no entity has the target's name.
    #[default]
    Idle,
    /// It is looking for a way to a new target.
    Searching,
    Moving,
    Arrived,
    /// There is no way to its target. It goes as near as it can get.
    Unreachable,
}

/// How an [`Agent`] is doing, updated every tick.
#[derive(Component, Clone, Debug, Default, PartialEq, Serialize)]
pub struct AgentState {
    pub status: AgentStatus,
    /// Where it is going.
    pub goal: Vec3,
    /// The corners of the way that is left, the next one first.
    pub path: Vec<Vec3>,
    /// How fast it wants to go, in world units a second.
    pub velocity: Vec3,
    /// The link it is on.
    pub crossing: Option<LinkCrossing>,
}

impl AgentState {
    pub(crate) fn shift(&mut self, by: Vec3) {
        self.goal -= by;
        if let Some(on) = &mut self.crossing {
            on.from -= by;
            on.to -= by;
        }
        self.path.iter_mut().for_each(|p| *p -= by);
    }
}

/// A way that [`Agent`]s would not find by themselves, from here to another
/// place: over a gap, down from a ledge, up a ladder, through a door or a
/// portal. It works in 2D and 3D.
///
/// An agent that takes it walks straight to the other end, which is enough for a
/// ledge to step off. For everything else set [`waits`](Self::waits): then it
/// stops at the start, [`LinkReached`] tells the game, and the game jumps,
/// climbs or opens the door as it likes.
///
/// Both ends have to be on the ground, where the agent fits. Agents too large for
/// one of them don't take it.
///
/// ```
/// use quasar_components::navigation::{LinkReached, NavLink};
/// use quasar_components::Transform;
/// use quasar_ecs::prelude::*;
/// use quasar_math::Vec3;
/// let ledge = NavLink { both_ways: false, ..NavLink::to([0.0, -2.0, 1.5]) };
/// let portal = NavLink { cost: 0.0, waits: true, ..NavLink::to([80.0, 0.0, 0.0]) };
/// /// Agents in a portal are at its other end at once.
/// fn step_through(on: On<LinkReached>, mut places: Query<&mut Transform>) {
///     if let Ok(mut place) = places.get_mut(on.agent) {
///         place.translation += on.to - on.from;
///     }
/// }
/// # let mut world = World::new();
/// # world.add_observer(step_through);
/// # world.spawn((ledge, Transform::IDENTITY));
/// # world.spawn((portal, Transform::IDENTITY));
/// ```
#[derive(Component, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[require(Transform)]
#[serde(default)]
pub struct NavLink {
    /// Its other end, seen from the entity, so it moves and turns with it.
    pub to: [f32; 3],
    /// Whether it can also be taken from there to here.
    pub both_ways: bool,
    /// How many times its length it counts as. One with 10 is only taken when
    /// there is nothing much better, and 0 suits a portal.
    pub cost: f32,
    /// Only agents that have this among their [`links`](Agent::links) take it,
    /// such as `"jump"`. Empty is for everyone.
    pub kind: String,
    /// Agents stop at its start until the game has moved them to the other end,
    /// or lets them walk on with `Navigation::cross`.
    pub waits: bool,
    /// Switch it off for a locked door. Agents on their way to it look for
    /// another way, and those who are already on it go on.
    pub enabled: bool,
}

impl Default for NavLink {
    fn default() -> Self {
        Self {
            to: [2.0, 0.0, 0.0],
            both_ways: true,
            cost: 1.0,
            kind: String::new(),
            waits: false,
            enabled: true,
        }
    }
}

impl NavLink {
    /// One to another place, as seen from the entity.
    pub fn to(place: impl Into<Vec3>) -> Self {
        Self {
            to: place.into().to_array(),
            ..Self::default()
        }
    }
}

/// An [`Agent`] on its way over a [`NavLink`].
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct LinkCrossing {
    /// The entity with the link.
    pub link: Entity,
    /// Where it got on, on the ground.
    pub from: Vec3,
    /// Where it gets off.
    pub to: Vec3,
    /// It stands there and waits for the game.
    pub waits: bool,
}

/// An [`Agent`] is at the start of a [`NavLink`] that it is going to take (an
/// [`Event`] for observers). [`LinkLeft`] follows.
#[derive(Event, Clone, Copy, Debug, PartialEq)]
pub struct LinkReached {
    pub agent: Entity,
    /// The entity with the link.
    pub link: Entity,
    /// Where the agent is, on the ground.
    pub from: Vec3,
    /// Where it wants to get.
    pub to: Vec3,
}

/// An [`Agent`] is not on a [`NavLink`] any more (an [`Event`] for observers).
/// It is not sent for one that was despawned.
#[derive(Event, Clone, Copy, Debug, PartialEq)]
pub struct LinkLeft {
    pub agent: Entity,
    /// The entity with the link.
    pub link: Entity,
    /// Whether it got to the other end. It may also have been stopped, sent
    /// elsewhere, or something was in its way.
    pub crossed: bool,
}
