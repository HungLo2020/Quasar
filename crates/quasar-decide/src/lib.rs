//! What a computer-controlled character does next.
//!
//! * [`Tree`]: a behaviour tree. It is made of [`Node`]s, which are plain data,
//!   and says which action runs and what may interrupt it.
//! * [`score`]: how good each of several choices is, from facts and curves, and
//!   which of them to take. A tree uses it in [`Node::Utility`].
//!
//! The actions and the facts are types of the game. The library never looks into
//! them: it asks a [`Mind`] to do or to measure them.
//!
//! ```
//! use quasar_decide::{Memory, Mind, Outcome, Step, Tree};
//! use serde::Deserialize;
//!
//! #[derive(Deserialize)]
//! enum Do { Chase, GoHome }
//! #[derive(Deserialize)]
//! enum Fact { Distance }
//!
//! // Chases who comes nearer than 5 m, and goes home when they are gone.
//! let dog = Tree::<Do, Fact>::new(serde_json::from_str(r#"
//!     {"kind": "selector", "of": [
//!         {"kind": "when", "if": [{"fact": "Distance", "below": 5}],
//!          "then": {"kind": "do", "action": "Chase"}},
//!         {"kind": "do", "action": "GoHome"}]}
//! "#)?)?;
//!
//! struct Dog { at: f32, cat: f32 }
//! impl Mind<Do, Fact> for Dog {
//!     fn act(&mut self, action: &Do, step: Step) -> Outcome {
//!         let to = match action { Do::Chase => self.cat, Do::GoHome => 0.0 };
//!         self.at += (to - self.at).clamp(-step.delta, step.delta);
//!         if self.at == to { Outcome::Done } else { Outcome::Running }
//!     }
//!     fn measure(&mut self, fact: &Fact) -> f32 {
//!         match fact { Fact::Distance => (self.cat - self.at).abs() }
//!     }
//! }
//!
//! let mut mind = Dog { at: 0.0, cat: 4.0 };
//! let mut memory = Memory::default(); // one for each dog; the tree is shared
//! dog.tick(&mut memory, &mut mind, 1.0);
//! assert_eq!(mind.at, 1.0);
//! mind.cat = 20.0;
//! dog.tick(&mut memory, &mut mind, 1.0);
//! assert_eq!(mind.at, 0.0);
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
#![forbid(unsafe_code)]

mod node;
pub mod score;
mod tree;

pub use node::{Check, Choice, Node, Problem};
pub use tree::{Memory, NodeInfo, Status, Tree};

/// How an action or a part of a tree stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Outcome {
    /// It goes on in the next tick.
    Running,
    /// It did what it is for.
    Done,
    /// It can't.
    Failed,
}

/// True is [`Done`](Outcome::Done), false is [`Failed`](Outcome::Failed).
impl From<bool> for Outcome {
    fn from(done: bool) -> Self {
        if done { Self::Done } else { Self::Failed }
    }
}

/// An action that needs one tick and can't fail.
impl From<()> for Outcome {
    fn from((): ()) -> Self {
        Self::Done
    }
}

/// What an action is told in each tick.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Step {
    /// This is its first tick.
    pub is_new: bool,
    /// Seconds since that.
    pub seconds: f32,
    /// Seconds since the last tick of the tree.
    pub delta: f32,
}

/// Who a tree decides for: does the actions `A` and knows the facts `F`.
pub trait Mind<A, F> {
    /// Does a tick of `action`. It is called again in the next tick as long as
    /// it returns [`Outcome::Running`].
    fn act(&mut self, action: &A, step: Step) -> Outcome;

    /// Something else takes over from an action that was running. Not called
    /// for one that ended by itself.
    fn stop(&mut self, _action: &A) {}

    /// What `fact` is now. Facts that are true or false are 1 and 0.
    fn measure(&mut self, fact: &F) -> f32;

    /// A number from 0 up to 1, for [`Pick::Weighted`](score::Pick::Weighted).
    /// Take it from the random numbers of the game, so that it can be played
    /// again.
    fn chance(&mut self) -> f32 {
        0.0
    }
}
