//! Things with wheels ([`Vehicle`], [`Wheel`]) and a camera that keeps up with
//! what moves ([`ChaseCamera`]). `quasar-systems` moves them, along with 3D
//! physics.
use crate::physics::Body;
use crate::transform::Transform;
use quasar_ecs::prelude::*;
use quasar_math::{Quat, Vec3};
use serde::{Deserialize, Serialize};

/// Something that drives on [`Wheel`]s, which are nodes below it. Forward is
/// -Z. It needs a [`Collider`](crate::physics::Collider), here or below, and
/// is a dynamic [`Body`].
///
/// The game sets `throttle`, `steer` and `brake`; [`VehicleState`], added
/// along with this, tells how fast it goes.
///
/// ```
/// use quasar_components::vehicle::{Vehicle, VehicleState};
/// use quasar_ecs::prelude::*;
/// # #[derive(Resource)] struct Controls { ahead: f32, right: f32, brake: bool }
/// fn drive(controls: Res<Controls>, mut rovers: Query<&mut Vehicle>) {
///     for mut rover in &mut rovers {
///         rover.throttle = controls.ahead;
///         rover.steer = controls.right;
///         rover.brake = if controls.brake { 1.0 } else { 0.0 };
///     }
/// }
/// # let _ = drive;
/// ```
#[derive(Component, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[require(Transform, Body, VehicleState)]
#[serde(default)]
pub struct Vehicle {
    /// From -1 (back) to 1 (ahead). Against the way it rolls it brakes
    /// first. Stays until changed.
    pub throttle: f32,
    /// From -1 (left) to 1 (right). Stays until changed.
    pub steer: f32,
    /// From 0 to 1. Stays until changed; 1 holds it on a slope.
    pub brake: f32,
    /// How much faster the engine makes it each second, at full throttle
    /// from standing.
    pub acceleration: f32,
    /// The engine gets it no faster than this, in world units a second.
    pub top_speed: f32,
    /// The same going back.
    pub reverse_speed: f32,
    /// How much slower the brakes make it each second.
    pub braking: f32,
    /// How much slower it gets each second by just rolling.
    pub rolling: f32,
    /// How easily it tips over: 1 as in life. With less it leans less in a
    /// bend and as it brakes or speeds up; 0 the least.
    pub tipping: f32,
    /// How strongly it turns itself back up when it leans far over, on its
    /// side as well as in the air: 0 not at all, as in life, 1 the most.
    pub righting: f32,
    /// Whether a wheel holds ahead and to the side with one grip: 1 as in
    /// life, where one that slides sideways has little left to drive or brake
    /// with. At 0 it has all its grip for each. Vehicles with more than two
    /// rows of wheels need less than 1 to keep their drive in a turn, and
    /// some [`slip_angle`](Wheel::slip_angle) to turn well. Does
    /// nothing for `tracks`.
    pub shared_grip: f32,
    /// How much the load on a wheel counts for how well it holds: at 1 in
    /// proportion, so that the heavier end holds more, and at 0 not at all, so
    /// that all wheels on the ground hold the same. Real tyres are a little
    /// below 1. With less, it matters less for the turns of a vehicle with
    /// more than two rows of wheels where its load is.
    pub load_grip: f32,
    /// It runs on tracks, like a tank: all wheels on a side turn together,
    /// and it steers by turning the two sides at different speeds, on the
    /// spot too. `drives`, `steers` and `brakes` of its wheels do nothing.
    pub tracks: bool,
    /// How well tracks hold the ground sideways, of how well they hold it
    /// ahead. They slide sideways to turn: with less they turn more easily.
    pub track_side_grip: f32,
    /// How high a step its tracks climb, in heights of their wheels. The belt
    /// feels a step as far ahead as it is high. With 0 they climb as well as
    /// wheels alone.
    pub track_climb: f32,
}

impl Default for Vehicle {
    fn default() -> Self {
        Self {
            throttle: 0.0,
            steer: 0.0,
            brake: 0.0,
            acceleration: 8.0,
            top_speed: 20.0,
            reverse_speed: 6.0,
            braking: 12.0,
            rolling: 0.6,
            tipping: 0.4,
            righting: 0.6,
            shared_grip: 1.0,
            load_grip: 1.0,
            tracks: false,
            track_side_grip: 0.4,
            track_climb: 1.0,
        }
    }
}

/// How a [`Vehicle`]'s last tick went.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq)]
pub struct VehicleState {
    /// How fast it goes ahead, or back when negative.
    pub speed: f32,
    /// How many of its wheels stand on something.
    pub on_ground: u32,
}

/// A wheel of the closest [`Vehicle`] above it, turning around its X axis.
/// Put it where it is when the vehicle just stands there: the springs are
/// set so that it does. Physics moves it from there. Have no collider on it.
#[derive(Component, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[require(Transform, WheelState)]
#[serde(default)]
pub struct Wheel {
    pub radius: f32,
    pub width: f32,
    /// What it weighs. That counts in the weight of the vehicle where the
    /// wheel was put: wheels far out make it slower to turn, and heavy ones
    /// low down harder to tip over. With a [`Body::mass`](crate::physics::Body::mass)
    /// it is the wheel's share of that. 0, the default, is nothing.
    pub mass: f32,
    /// How far it can go up, and down, from where it was put.
    pub travel: f32,
    /// How stiff its spring is: how often it would swing in a second.
    pub spring: f32,
    /// How soon it stops swinging: 1 at once, 0 never.
    pub damping: f32,
    /// How well it holds the ground. 0.3 is ice, 1 a road, 2 a race car.
    pub grip: f32,
    /// How far askew it rolls, in degrees, before it holds sideways with all
    /// its grip. Real tyres need 3 to 10. With 0 it holds at once, like a
    /// rail: then more than two rows of wheels hold each other back in a
    /// turn. It holds a vehicle that stands just as well.
    pub slip_angle: f32,
    /// Whether the engine turns it.
    pub drives: bool,
    /// How far steering turns it, in degrees. Negative turns it the other
    /// way, for wheels at the back.
    pub steers: f32,
    /// Whether the brakes hold it.
    pub brakes: bool,
}

impl Default for Wheel {
    fn default() -> Self {
        Self {
            radius: 0.4,
            width: 0.25,
            mass: 0.0,
            travel: 0.25,
            spring: 1.6,
            damping: 0.5,
            grip: 1.2,
            slip_angle: 0.0,
            drives: true,
            steers: 0.0,
            brakes: true,
        }
    }
}

/// How a [`Wheel`]'s last tick went: for its sound, and the dust and tracks
/// it leaves.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq)]
pub struct WheelState {
    /// What it stands on, and where it touches that, in the world.
    pub ground: Option<Entity>,
    pub point: Vec3,
    /// How far it is up from where it was put, or down when negative.
    pub up: f32,
    /// How fast it turns, in degrees a second.
    pub turning: f32,
    /// How much it slides: 0 it holds the ground, 1 and more it doesn't.
    pub slip: f32,
    /// How far it is turned by steering, and how far it rolled, in degrees.
    pub steered: f32,
    pub rolled: f32,
    /// Where it was put.
    pub rest: Option<Transform>,
}

/// Makes a [`Camera`](crate::Camera) somewhere below a [`Vehicle`], or
/// anything else that moves, stay behind it and look at it, without the
/// shaking. It keeps out of walls and the ground.
///
/// For a view that the player turns, as in most games with a character seen
/// from outside, set [`turn`](Self::turn):
///
/// ```
/// # use quasar_components::ChaseCamera;
/// # let (mouse_x, mouse_y) = (3.0, -1.0);
/// let mut camera = ChaseCamera { turn: Some(0.0), distance: 4.0, ..Default::default() };
/// camera.look_around(mouse_x * -0.15, mouse_y * -0.15);
/// ```
#[derive(Component, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[require(Transform)]
#[serde(default)]
pub struct ChaseCamera {
    pub distance: f32,
    /// How far above it is. Not used with a `turn`.
    pub height: f32,
    /// How far above its middle it looks.
    pub look_up: f32,
    /// How quickly it comes after: higher is stiffer.
    pub speed: f32,
    /// Look this way instead of where the thing faces, in degrees: 0 is
    /// along -Z, and more is to the left.
    pub turn: Option<f32>,
    /// How far up it looks, in degrees; below 0 it looks down from above.
    /// Only used with a `turn`.
    pub tilt: f32,
    /// How far to the right of the thing it is, to look over a shoulder.
    pub side: f32,
}

impl ChaseCamera {
    /// Turns the view by so many degrees to the left and up.
    pub fn look_around(&mut self, left: f32, up: f32) {
        let turn = self.turn.unwrap_or(0.0) + left;
        self.turn = Some((turn + 180.0).rem_euclid(360.0) - 180.0);
        self.tilt = (self.tilt + up).clamp(-85.0, 85.0);
    }

    /// Where it wants to be, from the place it looks at, and how it is
    /// turned. `behind` is the direction behind the thing.
    pub fn view(&self, behind: Vec3) -> (Vec3, Quat) {
        let (way, turn) = match self.turn {
            Some(turn) => {
                let turn = Quat::from_rotation_y(turn.to_radians())
                    * Quat::from_rotation_x(self.tilt.to_radians());
                (turn * Vec3::Z * self.distance, turn)
            }
            None => {
                let way = behind * self.distance + Vec3::Y * (self.height - self.look_up);
                let flat = Vec3::new(way.x, 0.0, way.z).length();
                let turn = Quat::from_rotation_y(way.x.atan2(way.z))
                    * Quat::from_rotation_x(-way.y.atan2(flat));
                (way, turn)
            }
        };
        (way + turn * Vec3::X * self.side, turn)
    }
}

impl Default for ChaseCamera {
    fn default() -> Self {
        Self {
            distance: 7.0,
            height: 2.8,
            look_up: 1.0,
            speed: 5.0,
            turn: None,
            tilt: 0.0,
            side: 0.0,
        }
    }
}
