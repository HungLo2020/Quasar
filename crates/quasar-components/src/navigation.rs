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
    /// It is looking for a way and has none yet.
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
}

impl AgentState {
    pub(crate) fn shift(&mut self, by: Vec3) {
        self.goal -= by;
        self.path.iter_mut().for_each(|p| *p -= by);
    }
}
