//! Places to sit ([`Seat`]) and who sits there ([`Sitting`]).
//! `quasar-systems` keeps them together, along with physics.
use crate::transform::Transform;
use quasar_ecs::prelude::*;
use serde::{Deserialize, Serialize};

/// A place to sit: a chair, a cushion in a world of blocks, the cockpit of a
/// ship. It can stand still, or be below something that moves. The middle of
/// who sits here is where this is. See [`Sitting`].
#[derive(Component, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[require(Transform)]
#[serde(default)]
pub struct Seat {
    /// Where they get out, from the seat. If something is in the way they
    /// get out on another side, or on top.
    pub exit: [f32; 3],
}

impl Default for Seat {
    fn default() -> Self {
        Self {
            exit: [-1.8, 0.0, 0.0],
        }
    }
}

/// Sits on a [`Seat`]: insert it to get in, and remove it to get out. While
/// it is there a [`Character`](crate::physics::Character) neither walks nor
/// is in anyone's way. It goes by itself when the seat does.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sitting(pub Entity);
