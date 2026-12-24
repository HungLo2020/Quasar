//! Getting out of a seat: [`Leaving::find`] looks for a place next to it where
//! someone can stand. It works with any world that can answer the three
//! questions of [`Surroundings`], whether that is one of Rapier or your own.
//!
//! ```
//! use quasar_math::{Quat, Vec3};
//! use quasar_physics::seat::{Leaving, Surroundings};
//!
//! /// Flat ground at 0, and a wall at `wall` on the left.
//! struct Room {
//!     wall: f32,
//! }
//!
//! impl Surroundings for Room {
//!     fn clear(&self, from: Vec3, way: Vec3, far: f32) -> f32 {
//!         if way.x < 0.0 { far.min((self.wall - from.x) / way.x) } else { far }
//!     }
//!     fn ground(&self, from: Vec3, far: f32) -> Option<f32> {
//!         Some(from.y).filter(|down| *down <= far)
//!     }
//!     fn fits(&self, center: Vec3, half: Vec3, _turn: Quat) -> bool {
//!         center.x - half.x > self.wall && center.y - half.y > 0.0
//!     }
//! }
//!
//! let chair = Leaving { seat: Vec3::new(0.0, 0.9, 0.0), ..Leaving::default() };
//! assert!(chair.find(&Room { wall: -5.0 }).at.x < -1.0);
//! // The wall is in the way, so they get out on the other side.
//! assert!(chair.find(&Room { wall: -1.0 }).at.x > 1.0);
//! ```
use quasar_math::{Quat, Vec3};

/// Kept between someone and what is next to them.
const GAP: f32 = 0.05;

/// What [`Leaving`] asks about the world around the seat.
pub trait Surroundings {
    /// How far the way is clear from `from` along `way`, whose length is 1.
    /// At most `far`. Leave out who sits there, and what they can get out
    /// through, such as the body of the car that the seat is in.
    fn clear(&self, from: Vec3, way: Vec3, far: f32) -> f32;

    /// How far below `from` there is something to stand on, if it is within
    /// `far`. Leave out only who sits there.
    fn ground(&self, from: Vec3, far: f32) -> Option<f32>;

    /// Whether nothing is in a box around `center`, turned by `turn`. `half` is
    /// half its width, height and depth. Leave out only who sits there.
    fn fits(&self, center: Vec3, half: Vec3, turn: Quat) -> bool;
}

/// Someone who gets out of a seat.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Leaving {
    /// Where the seat is: where the middle of who sits there is.
    pub seat: Vec3,
    /// How the seat is turned. Its front is -Z.
    pub turn: Quat,
    /// Where they want to get out, from the seat.
    pub exit: Vec3,
    /// How wide they are, from the middle.
    pub radius: f32,
    /// How high they are, from the middle.
    pub half_height: f32,
    /// Whether they go down to the ground. Without gravity they stay as high
    /// as the exit.
    pub falls: bool,
}

impl Default for Leaving {
    fn default() -> Self {
        Self {
            seat: Vec3::ZERO,
            turn: Quat::IDENTITY,
            exit: Vec3::new(-1.8, 0.0, 0.0),
            radius: 0.4,
            half_height: 0.9,
            falls: true,
        }
    }
}

/// Where someone is after getting out.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Left {
    pub at: Vec3,
    /// They look where the seat does, and stand upright.
    pub turn: Quat,
    /// Whether they stand on something.
    pub on_ground: bool,
}

impl Leaving {
    /// Looks for a place at the exit, on the other side, behind the seat and in
    /// front of it, then closer to the seat on the same sides, and then on top
    /// of it. Never one behind a wall. If there is no room anywhere, they stay
    /// where they sat.
    pub fn find(&self, world: &impl Surroundings) -> Left {
        let ahead = self.turn * Vec3::NEG_Z;
        let turn = Quat::from_rotation_y((-ahead.x).atan2(-ahead.z));
        let Vec3 { x, y, z } = self.exit;
        let far = x.abs().max(z.abs()) * 1.5;
        let sides = [
            self.exit,
            Vec3::new(-x, y, z),
            Vec3::new(0.0, y, far),
            Vec3::new(0.0, y, -far),
        ];
        // Over what is low, such as an armrest or a step.
        let lift = self.rise(world, self.seat, self.half_height);
        let beside = |closer| {
            sides
                .iter()
                .find_map(|side| self.beside(world, turn, turn * *side, lift, closer))
        };
        beside(false)
            .or_else(|| beside(true))
            .or_else(|| self.on_top(world, turn))
            .unwrap_or(Left {
                at: self.seat,
                turn,
                on_ground: false,
            })
    }

    /// How far up from `from` they can go, at most `far`.
    fn rise(&self, world: &impl Surroundings, from: Vec3, far: f32) -> f32 {
        let clear = world.clear(from, Vec3::Y, far);
        if clear < far {
            (clear - GAP).max(0.0)
        } else {
            far
        }
    }

    fn beside(
        &self,
        world: &impl Surroundings,
        turn: Quat,
        side: Vec3,
        lift: f32,
        closer: bool,
    ) -> Option<Left> {
        let flat = Vec3::new(side.x, 0.0, side.z);
        let way = flat.normalize_or_zero();
        let mut far = flat.length();
        let from = self.seat + Vec3::Y * lift;
        let clear = world.clear(from, way, far);
        if clear < far {
            far = clear - self.radius - GAP;
            if !closer || far <= 0.0 {
                return None;
            }
        }
        let mut from = from + way * far;
        if side.y != 0.0 {
            let up = Vec3::Y * side.y.signum();
            from += up * world.clear(from, up, side.y.abs());
        }
        let ground = (self.falls)
            .then(|| world.ground(from, self.half_height * 8.0))
            .flatten();
        self.stand(world, turn, from, ground)
            .or_else(|| match ground {
                Some(_) => None,
                None => self.at(world, turn, from - Vec3::Y * lift, false),
            })
    }

    fn on_top(&self, world: &impl Surroundings, turn: Quat) -> Option<Left> {
        let rise = self.rise(world, self.seat, self.half_height * 2.0 + 1.0);
        let from = self.seat + Vec3::Y * rise;
        let ground = world.ground(from, self.half_height * 8.0);
        self.stand(world, turn, from, ground)
    }

    /// On the ground that is that far below `from`.
    fn stand(
        &self,
        world: &impl Surroundings,
        turn: Quat,
        from: Vec3,
        ground: Option<f32>,
    ) -> Option<Left> {
        let at = from + Vec3::Y * (self.half_height + GAP - ground?);
        self.at(world, turn, at, self.falls)
    }

    fn at(&self, world: &impl Surroundings, turn: Quat, at: Vec3, on_ground: bool) -> Option<Left> {
        // The ground may slope a little.
        let half = Vec3::new(self.radius, (self.half_height - 0.1).max(GAP), self.radius);
        let fits = world.fits(at + Vec3::Y * 0.1, half, turn);
        fits.then_some(Left {
            at,
            turn,
            on_ground,
        })
    }
}
