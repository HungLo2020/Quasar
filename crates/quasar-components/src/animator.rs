//! Choosing an entity's [`Animation`](crate::Animation) by rules.
pub use quasar_animation::{Compare, Condition, ParameterValue, Parameters, Transition};

use crate::render::Animation;
use quasar_ecs::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Chooses which clip the [`Animation`] beside it plays: states, and rules
/// that lead from one to another. The game only says what is going on.
///
/// The rules are those of `quasar_animation::StateMachine`. The first
/// transition whose condition holds is taken, and the next one not before
/// the clip has faded over.
///
/// ```
/// use quasar_components::animator::{Animator, AnimatorClip, Compare, Condition, Transition};
///
/// let faster = |compare| Condition::Float {
///     parameter: "speed".into(),
///     compare,
///     value: 0.1,
/// };
/// let mut animator = Animator::new("idle")
///     .with_state("idle", AnimatorClip::new("Survey"))
///     .with_state("run", AnimatorClip::new("Run"))
///     .with_state("jump", AnimatorClip::once("Jump"))
///     .with_transition("idle", "run", 0.2, faster(Compare::Greater))
///     .with_transition("run", "idle", 0.2, faster(Compare::LessOrEqual))
///     .with_transition("", "jump", 0.1, Condition::Trigger("jump".into()))
///     .with_transition("jump", "idle", 0.2, Condition::StateTimeGreater(0.8));
/// // In a system, each tick:
/// animator.set("speed", 3.0);
/// animator.trigger("jump");
/// ```
#[derive(Component, Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[require(Animation, AnimatorState)]
#[serde(default)]
pub struct Animator {
    /// The state it starts in; empty for the first by name.
    pub start: String,
    /// What plays in each state.
    pub states: BTreeMap<String, AnimatorClip>,
    /// The ways from one state to another. Earlier ones come first.
    pub transitions: Vec<Transition>,
    /// What the conditions ask for.
    pub parameters: Parameters,
}

/// What plays in a state of an [`Animator`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AnimatorClip {
    /// The clip's name in the model or sheet file.
    pub clip: String,
    /// How fast it plays; 2 is twice as fast.
    pub speed: f32,
    /// Start over at the end, instead of holding the last pose.
    pub looping: bool,
}

impl Default for AnimatorClip {
    fn default() -> Self {
        Self {
            clip: String::new(),
            speed: 1.0,
            looping: true,
        }
    }
}

impl AnimatorClip {
    /// Plays `clip` over and over.
    pub fn new(clip: impl Into<String>) -> Self {
        Self {
            clip: clip.into(),
            ..Self::default()
        }
    }

    /// Plays `clip` once and holds its last pose.
    pub fn once(clip: impl Into<String>) -> Self {
        Self {
            looping: false,
            ..Self::new(clip)
        }
    }
}

impl Animator {
    /// Rules that start in the state `start`.
    pub fn new(start: impl Into<String>) -> Self {
        Self {
            start: start.into(),
            ..Self::default()
        }
    }

    pub fn with_state(mut self, name: impl Into<String>, clip: AnimatorClip) -> Self {
        self.states.insert(name.into(), clip);
        self
    }

    /// Goes from the state `from` to `to` when `condition` holds, and fades
    /// over in `duration` seconds. An empty `from` is any state.
    pub fn with_transition(
        mut self,
        from: &str,
        to: &str,
        duration: f32,
        condition: Condition,
    ) -> Self {
        self.transitions.push(Transition {
            from: (!from.is_empty()).then(|| from.to_owned()),
            to: to.to_owned(),
            duration,
            condition,
        });
        self
    }

    /// Tells the conditions a number, or whether something is so.
    pub fn set(&mut self, parameter: &str, value: impl Into<ParameterValue>) {
        self.parameters.set(parameter, value);
    }

    /// Something happened. It counts until a transition uses it.
    pub fn trigger(&mut self, parameter: &str) {
        self.parameters.trigger(parameter);
    }

    /// The first thing that can't work in these rules.
    pub fn problem(&self) -> Option<String> {
        let unknown = |name: &str| !self.states.contains_key(name);
        if !self.start.is_empty() && unknown(&self.start) {
            return Some(format!("there is no state {:?} to start in", self.start));
        }
        self.transitions.iter().find_map(|t| {
            let ends = [Some(&t.to), t.from.as_ref()];
            let missing = ends.into_iter().flatten().find(|name| unknown(name));
            if let Some(name) = missing {
                return Some(format!("a transition names the unknown state {name:?}"));
            }
            (!t.condition.is_valid())
                .then(|| format!("the condition of the transition to {:?} can't be met", t.to))
        })
    }
}

/// Where an [`Animator`] is. Written every tick.
#[derive(Component, Clone, Debug, Default, PartialEq)]
pub struct AnimatorState {
    /// The state it is in; empty before the first tick.
    pub state: String,
    /// Seconds in it.
    pub time: f32,
    /// Seconds the state fades in.
    fade: f32,
}

impl AnimatorState {
    /// Moves on by `seconds`. Gives what plays from now on, and how many
    /// seconds it fades in, when the state changes.
    pub fn advance<'a>(
        &mut self,
        animator: &'a mut Animator,
        seconds: f32,
    ) -> Option<(&'a AnimatorClip, f32)> {
        self.time += seconds;
        let (state, fade) = if !animator.states.contains_key(&self.state) {
            let first = animator.states.keys().next();
            let start = Some(&animator.start).filter(|s| animator.states.contains_key(*s));
            (start.or(first)?.clone(), 0.0)
        } else if self.time < self.fade {
            return None;
        } else {
            let (transitions, parameters) = (&animator.transitions, &mut animator.parameters);
            let next = parameters.choose(transitions, &self.state, self.time)?;
            if !animator.states.contains_key(&next.to) {
                return None;
            }
            parameters.used(next);
            (next.to.clone(), next.duration.max(0.0))
        };
        *self = Self {
            state,
            time: 0.0,
            fade,
        };
        animator.states.get(&self.state).map(|clip| (clip, fade))
    }
}
