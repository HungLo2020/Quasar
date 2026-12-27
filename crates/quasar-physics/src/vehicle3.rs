//! Vehicles on wheels or tracks, for games that keep their own bodies.
//!
//! [`Vehicle::drive`] works out one step: it finds the ground under each
//! wheel, and pushes a rigid body with the springs, the engine, the brakes and
//! the grip of the wheels. Call it for each vehicle just before each step of
//! the world. The body is the game's own. `quasar-systems` moves its `Vehicle`
//! component with the same code.
//!
//! ```
//! use quasar_physics::dim3::{PhysicsWorld, WorldConfig};
//! use quasar_physics::rapier3d::prelude::*;
//! use quasar_physics::vehicle3::{Controls, Setup, Vehicle, Wheel};
//!
//! let mut world = PhysicsWorld::new(WorldConfig::default())?;
//! world.insert(RigidBodyBuilder::fixed(), ColliderBuilder::cuboid(100.0, 0.5, 100.0));
//! let (truck, _) = world.insert(
//!     RigidBodyBuilder::dynamic().translation(Vector::new(0.0, 1.5, 0.0)),
//!     ColliderBuilder::cuboid(0.9, 0.35, 1.9).mass(1400.0),
//! );
//! let wheels: Vec<Wheel> = [(-1.0, -1.4), (1.0, -1.4), (-1.0, 1.4), (1.0, 1.4)]
//!     .map(|(x, z)| Wheel {
//!         at: Vector::new(x, -0.4, z),
//!         steers: if z < 0.0 { 30.0 } else { 0.0 },
//!         ..Wheel::default()
//!     })
//!     .into();
//! let mut vehicle = Vehicle::new(Setup::default(), wheels);
//! let ahead = Controls::wheels(1.0, 0.0, 0.0);
//! let h = world.config().step.fixed_dt;
//! for _ in 0..120 {
//!     vehicle.drive(&mut world, truck, ahead, QueryFilter::default(), h);
//!     world.step_fixed();
//! }
//! assert!(vehicle.state.speed > 5.0);
//! assert!(vehicle.wheels[0].state.ground.is_some());
//! # Ok::<(), quasar_physics::PhysicsError>(())
//! ```
use crate::rapier3d::dynamics::{MassProperties, RigidBody, RigidBodyHandle};
use crate::rapier3d::geometry::{ColliderHandle, Ray};
use crate::rapier3d::math::{Matrix, Pose, Rotation, Vector};
use crate::rapier3d::pipeline::{PhysicsWorld, QueryFilter, QueryFilterFlags};
use std::f32::consts::TAU;

mod joined;
use joined::{Both, Joined};

/// How strongly the earth pulls.
const PULL: f32 = 9.81;
/// How level it has to be, as a cosine, for its wheels to feel straight down.
const UPRIGHT: f32 = 0.7;
/// The steepest that an edge takes a wheel up.
const STEEPEST: f32 = 2.0;
/// How fast steering turns the wheels, in degrees a second.
const STEERING: f32 = 160.0;
/// It may lean so far before it is righted, in radians.
const LEANS: f32 = 0.6;
/// Rounds in which the wheels agree on who holds what.
const ROUNDS: usize = 6;
/// The part of its hold on the ground that a track can pull with.
const TRACK_PULL: f32 = 0.95;
/// How much more a belt pulls up than ahead on a step that it meets. The body
/// may touch the front of the step, and is dragged up along it.
const BELT_PULLS_UP: f32 = 2.0;

/// What a vehicle can do. Values that make no sense are taken as the nearest
/// that do.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Setup {
    /// How much faster the engine makes it each second, at full throttle
    /// from standing.
    pub acceleration: f32,
    /// The engine gets it no faster than this, in units a second.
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
    /// rows of wheels need less than 1 to keep their drive in a turn, as some
    /// of their wheels always slide, and some
    /// [`slip_angle`](Wheel::slip_angle) to turn well. Tracks have
    /// [`track_side_grip`](Self::track_side_grip).
    pub shared_grip: f32,
    /// How much the load on a wheel counts for how well it holds: at 1 in
    /// proportion, so that the heavier end holds more, and at 0 not at all, so
    /// that all wheels on the ground hold the same. Real tyres are a little
    /// below 1. With less, it matters less for the turns of a vehicle with
    /// more than two rows of wheels where its load is.
    pub load_grip: f32,
    /// How well tracks hold the ground sideways, of how well they hold it
    /// ahead. Tracks slide sideways to turn: with less they turn more easily.
    pub track_side_grip: f32,
    /// How high a step tracks climb, in heights of their wheels. The belt goes
    /// straight from wheel to wheel. From the first and the last it goes up at
    /// 45 degrees as high as this, so it feels a step as far ahead as the step
    /// is high. With 0 there is no belt, and tracks climb like wheels.
    pub track_climb: f32,
}

impl Default for Setup {
    fn default() -> Self {
        Self {
            acceleration: 8.0,
            top_speed: 20.0,
            reverse_speed: 6.0,
            braking: 12.0,
            rolling: 0.6,
            tipping: 0.4,
            righting: 0.6,
            shared_grip: 1.0,
            load_grip: 1.0,
            track_side_grip: 0.4,
            track_climb: 1.0,
        }
    }
}

impl Setup {
    fn sound(self) -> Self {
        Self {
            acceleration: at_least(self.acceleration, 0.0),
            top_speed: at_least(self.top_speed, 0.0),
            reverse_speed: at_least(self.reverse_speed, 0.0),
            braking: at_least(self.braking, 0.0),
            rolling: at_least(self.rolling, 0.0),
            tipping: within(self.tipping, 0.0, 1.0),
            righting: within(self.righting, 0.0, 1.0),
            shared_grip: within(self.shared_grip, 0.0, 1.0),
            load_grip: within(self.load_grip, 0.0, 1.0),
            track_side_grip: within(self.track_side_grip, 0.05, 1.0),
            track_climb: within(self.track_climb, 0.0, 4.0),
        }
    }

    /// The most it goes the way of this throttle.
    fn top(self, throttle: f32) -> f32 {
        if throttle < 0.0 {
            self.reverse_speed
        } else {
            self.top_speed
        }
    }
}

/// What the engine does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Drive {
    /// It turns the wheels that [drive](Wheel::drives), and the wheels that
    /// [steer](Wheel::steers) are turned.
    Wheels {
        /// From -1 (back) to 1 (ahead). Against the way it rolls it brakes
        /// first.
        throttle: f32,
        /// From -1 (left) to 1 (right). At speed it steers less far, no
        /// further than the wheels can hold.
        steer: f32,
    },
    /// The wheels of each side are in one track, and turn together. The track
    /// is turned at this part of [`Setup::top_speed`], from -1 (back) to 1
    /// (ahead). Opposite ways it turns on the spot. While one side is driven,
    /// the other is held to its own speed, also to 0; with both at 0 it rolls
    /// on. `drives`, `steers` and `brakes` of the wheels do nothing.
    Tracks { left: f32, right: f32 },
}

/// What the driver does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Controls {
    pub drive: Drive,
    /// From 0 to 1.
    pub brake: f32,
}

impl Controls {
    pub fn wheels(throttle: f32, steer: f32, brake: f32) -> Self {
        Self {
            drive: Drive::Wheels { throttle, steer },
            brake,
        }
    }
    pub fn tracks(left: f32, right: f32, brake: f32) -> Self {
        Self {
            drive: Drive::Tracks { left, right },
            brake,
        }
    }

    fn sound(self) -> Self {
        let part = |v| within(v, -1.0, 1.0);
        Self {
            drive: match self.drive {
                Drive::Wheels { throttle, steer } => Drive::Wheels {
                    throttle: part(throttle),
                    steer: part(steer),
                },
                Drive::Tracks { left, right } => Drive::Tracks {
                    left: part(left),
                    right: part(right),
                },
            },
            brake: within(self.brake, 0.0, 1.0),
        }
    }

    fn drives(self) -> bool {
        match self.drive {
            Drive::Wheels { throttle, .. } => throttle != 0.0,
            Drive::Tracks { left, right } => left != 0.0 || right != 0.0,
        }
    }
}

/// A wheel, seen from its body.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Wheel {
    /// Where its middle is when the vehicle just stands there, from the
    /// origin of the body: the springs are set so that it does.
    pub at: Vector,
    /// How it is mounted: its spring goes along +Y, it turns around X, and
    /// rolls ahead to -Z.
    pub turn: Rotation,
    pub radius: f32,
    pub width: f32,
    /// What it weighs, for [`Vehicle::weight`]. 0 is nothing: then what is
    /// above it carries all the weight.
    pub mass: f32,
    /// How far it can go up, and down, from [`at`](Self::at).
    pub travel: f32,
    /// How stiff its spring is: how often it would swing in a second.
    pub spring: f32,
    /// How soon it stops swinging: 1 at once, 0 never.
    pub damping: f32,
    /// How well it holds the ground. 0.3 is ice, 1 a road, 2 a race car.
    /// The friction of the ground counts too; this is for 0.5, the usual one.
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
    /// How its last step went. Leave it alone from step to step.
    pub state: WheelState,
}

impl Default for Wheel {
    fn default() -> Self {
        Self {
            at: Vector::ZERO,
            turn: Rotation::IDENTITY,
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
            state: WheelState::default(),
        }
    }
}

impl Wheel {
    /// Where to draw it, from its body: its middle, and how it is turned.
    pub fn pose(&self) -> (Vector, Rotation) {
        let steered = Rotation::from_rotation_y(-self.state.steered.to_radians());
        let rolled = Rotation::from_rotation_x(-self.state.rolled.to_radians());
        (
            self.at + self.turn * Vector::Y * self.state.up,
            self.turn * steered * rolled,
        )
    }

    fn sound(self) -> Self {
        Self {
            turn: if self.turn.is_finite() && self.turn.length_squared() > 1e-6 {
                self.turn.normalize()
            } else {
                Rotation::IDENTITY
            },
            radius: at_least(self.radius, 0.01),
            width: at_least(self.width, 0.01),
            mass: at_least(self.mass, 0.0),
            travel: at_least(self.travel, 0.001),
            spring: at_least(self.spring, 0.1).min(20.0),
            damping: at_least(self.damping, 0.0).min(4.0),
            grip: at_least(self.grip, 0.0),
            slip_angle: within(self.slip_angle, 0.0, 45.0),
            steers: within(self.steers, -89.0, 89.0),
            ..self
        }
    }
}

/// How the last step of a [`Wheel`] went.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WheelState {
    /// What it stands on, and where it touches that, in the world.
    pub ground: Option<ColliderHandle>,
    pub point: Vector,
    /// How far its spring is pressed in from where it was mounted, or let out
    /// when negative.
    pub up: f32,
    /// How fast it turns, in degrees a second.
    pub turning: f32,
    /// How much it slides: 0 it holds the ground, 1 and more it doesn't.
    pub slip: f32,
    /// How far it is turned by steering, and how far it rolled, in degrees.
    pub steered: f32,
    pub rolled: f32,
    /// Where its middle was, in the world, while it stood on something, and
    /// how steeply edges lately took it up for each unit it went.
    pub middle: Option<Vector>,
    pub climb: f32,
}

impl WheelState {
    /// Lets it turn freely towards rolling at speed `to`.
    fn spin(&mut self, radius: f32, to: f32, by: f32) {
        let (to, by) = ((to / radius).to_degrees(), (by / radius).to_degrees());
        self.turning += (to - self.turning).clamp(-by, by);
    }
}

/// How the last step of a [`Vehicle`] went.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct VehicleState {
    /// How fast it goes ahead, or back when negative.
    pub speed: f32,
    /// How many of its wheels stand on something.
    pub on_ground: u32,
    /// The brake of that step: letting it go wakes a vehicle that sleeps.
    pub brake: Option<f32>,
    /// How much faster it went, and turned, only to be lifted over an edge that
    /// its springs were too short for. The next step takes that off again.
    pub lifted: Vector,
    pub tilted: Vector,
}

/// A vehicle: what it can do, its wheels, and how it goes. The rigid body is
/// the game's.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Vehicle {
    pub setup: Setup,
    pub wheels: Vec<Wheel>,
    pub state: VehicleState,
}

/// A wheel that stands on something, in one step.
struct Contact {
    wheel: usize,
    on: Option<RigidBodyHandle>,
    point: Vector,
    /// Where it pushes the car, from the centre of mass.
    arm: Vector,
    normal: Vector,
    ahead: Vector,
    side: Vector,
    /// Which way the engine and the brakes push: ahead, or along the belt where
    /// that goes up a step.
    along: Vector,
    /// How fast the ground moves.
    ground: Vector,
    /// How steeply edges take it up, see [`climb`].
    climb: f32,
    /// How steeply the edge it stands on pushes it back, see [`Ground::leans`].
    leans: f32,
    /// The part of that with which a track lifts the car.
    carries: f32,
    /// How strongly its spring pushes now, how much more for each unit a
    /// second that it is pressed in, and the weight on it in a step.
    rests: f32,
    stiff: f32,
    weight: f32,
    /// How fast its spring can be pressed in before it is at its end, and how
    /// fast it has to go up with what it stands on.
    room: f32,
    rise: f32,
    /// What its spring does in the step.
    lift: f32,
    /// How much it can hold: at first of what lifts it.
    hold: f32,
    /// What the engine, the brakes and the ground's grip did so far.
    engine: f32,
    brake: f32,
    most_brake: f32,
    /// How fast its track is to go over the ground, and how much of its hold
    /// it has sideways, if it is in one.
    run: f32,
    aside: Option<f32>,
    across: f32,
    /// How fast it slides sideways for each push that way, see
    /// [`Wheel::slip_angle`].
    gives: f32,
    slip: f32,
}

impl Contact {
    /// How its spring pushes when it lifts by `lift`. Edges push back by what
    /// lifting the weight over them costs, and no more, unless it rolls freely.
    fn press(&self, lift: f32) -> Vector {
        self.normal * lift - self.ahead * (self.climb * lift.min(self.weight) + self.leans * lift)
    }
}

/// How a car moves, while a step is worked out, with what is joined to it.
struct Moving {
    linear: Vector,
    angular: Vector,
    /// What a push does to moving and to turning, and what a push that turns
    /// does to turning. What that does to moving is `turns` transposed.
    light: Matrix,
    turns: Matrix,
    moves: Matrix,
    ease: Matrix,
}

impl Moving {
    fn of(body: &RigidBody, joined: Option<&Joined>) -> Self {
        let [light, turns, ease] = joined.map_or_else(
            || {
                let ease = body.mass_properties().effective_world_inv_inertia;
                let ease = [Vector::X, Vector::Y, Vector::Z].map(|axis| ease * axis);
                [
                    Matrix::from_diagonal(Vector::splat(1.0 / body.mass())),
                    Matrix::ZERO,
                    Matrix::from_cols(ease[0], ease[1], ease[2]),
                ]
            },
            |j| j.light,
        );
        Self {
            linear: body.linvel(),
            angular: body.angvel(),
            light,
            turns,
            moves: turns.transpose(),
            ease,
        }
    }

    /// How much faster it gets by a push, and by one that turns.
    fn faster(&self, push: Vector, turn: Vector) -> Both {
        Both {
            linear: self.light * push + self.moves * turn,
            angular: self.turns * push + self.ease * turn,
        }
    }

    fn at(&self, arm: Vector) -> Vector {
        self.linear + self.angular.cross(arm)
    }

    /// How much faster a push of 1 makes it there.
    fn gives(&self, arm: Vector, way: Vector) -> f32 {
        let by = self.faster(way, arm.cross(way));
        way.dot(by.linear + by.angular.cross(arm))
    }

    fn push(&mut self, arm: Vector, push: Vector) {
        let by = self.faster(push, arm.cross(push));
        self.linear += by.linear;
        self.angular += by.angular;
    }
}

/// How much of the weight each wheel carries when it stands level: together
/// all of it, without tipping.
fn shares(wheels: &[Vector], center: Vector) -> Vec<f32> {
    let even = 1.0 / wheels.len().max(1) as f32;
    // The most even one of a + b x + c z.
    let mut sums = [[0.0_f64; 4]; 3];
    for at in wheels {
        let row = [1.0, f64::from(at.x - center.x), f64::from(at.z - center.z)];
        for i in 0..3 {
            for j in 0..3 {
                sums[i][j] += row[i] * row[j];
            }
        }
    }
    let size = sums[1][1].max(sums[2][2]).max(1e-6);
    // One after another they can't carry across; that has to come from
    // elsewhere.
    sums[1][1] += size * 1e-6;
    sums[2][2] += size * 1e-6;
    sums[0][3] = 1.0;
    for i in 0..3 {
        for j in 0..3 {
            if i != j {
                let part = sums[j][i] / sums[i][i];
                let own = sums[i];
                for (to, own) in sums[j].iter_mut().zip(own) {
                    *to -= part * own;
                }
            }
        }
    }
    let [a, b, c] = [0, 1, 2].map(|i| sums[i][3] / sums[i][i]);
    let all: Vec<f32> = wheels
        .iter()
        .map(|at| (a + b * f64::from(at.x - center.x) + c * f64::from(at.z - center.z)) as f32)
        .collect();
    if all.iter().all(|s| s.is_finite() && *s > even * 0.02) {
        all
    } else {
        // The weight is not between the wheels.
        vec![even; wheels.len()]
    }
}

fn at_least(value: f32, least: f32) -> f32 {
    if value.is_finite() {
        value.max(least)
    } else {
        least
    }
}

fn within(value: f32, least: f32, most: f32) -> f32 {
    if value.is_finite() {
        value.clamp(least, most)
    } else {
        0.0_f32.clamp(least, most)
    }
}

/// The most that steering makes sense for: as sharp a bend as the wheels
/// can hold at this speed when `load` presses them down.
fn sharpest(speed: f32, length: f32, grip: f32, load: f32) -> f32 {
    let bend = length * grip * load * 1.3 / (speed * speed).max(1e-3);
    bend.atan().to_degrees()
}

/// How strongly a body is pulled onto its wheels, for each unit of its mass.
fn load(world: &PhysicsWorld, body: &RigidBody) -> f32 {
    let down = body.position().rotation * Vector::NEG_Y;
    // Something is left where nothing pulls, so that it can still be steered.
    (world.gravity * body.gravity_scale()).dot(down).max(0.1)
}

/// The tracks of a vehicle, left and right, in one step.
#[derive(Clone, Copy, Default)]
struct Track {
    /// How fast it is to go, and how much faster it gets in the step.
    target: f32,
    by: f32,
}

impl Vehicle {
    pub fn new(setup: Setup, wheels: Vec<Wheel>) -> Self {
        Self {
            setup,
            wheels,
            state: VehicleState::default(),
        }
    }

    /// What its wheels weigh, each as a cylinder where it is mounted. Give it
    /// to the body, once and when a [`Wheel::mass`] changed, with
    /// [`set_additional_mass_properties`](RigidBody::set_additional_mass_properties).
    pub fn weight(&self) -> MassProperties {
        let wheels = self.wheels.iter().map(|w| w.sound());
        let wheels = wheels.filter(|w| w.mass > 0.0).map(|w| {
            let mut weight = MassProperties::from_cylinder(1.0, w.width * 0.5, w.radius);
            weight.set_mass(w.mass, true);
            // Rapier's cylinders stand upright.
            let lies = w.turn * Rotation::from_rotation_z(std::f32::consts::FRAC_PI_2);
            weight.transform_by(&Pose::from_parts(w.at, lies))
        });
        wheels.fold(MassProperties::default(), |sum, one| sum + one)
    }

    /// What to do with tracks to drive `body` like a vehicle on wheels:
    /// `throttle` and `steer` as in [`Drive::Wheels`]. It slows down for a
    /// bend, and bends no sharper than the tracks can hold at this speed.
    pub fn track_controls(
        &self,
        world: &PhysicsWorld,
        body: RigidBodyHandle,
        throttle: f32,
        steer: f32,
        brake: f32,
    ) -> Controls {
        let setup = self.setup.sound();
        let (throttle, steer) = (within(throttle, -1.0, 1.0), within(steer, -1.0, 1.0));
        let sides = self.wheels.iter().map(|w| w.at.x);
        let (left, right) = sides.fold((f32::MAX, f32::MIN), |(l, r), x| (l.min(x), r.max(x)));
        let grip = self.wheels.iter().map(|w| w.grip).fold(0.0, f32::max);
        let load = world.bodies.get(body).map_or(PULL, |b| load(world, b));
        let hold = grip * setup.track_side_grip * load;
        let sharpest = hold * (right - left).max(0.1) * 0.5 / self.state.speed.abs().max(1e-3);
        // In speeds, so that it turns on the spot though it goes back slower.
        let (top, reverse) = (setup.top_speed.max(1e-3), setup.reverse_speed.max(1e-3));
        let part = |speed: f32| speed / if speed < 0.0 { reverse } else { top };
        let turn = steer * reverse.min(top).min(sharpest);
        let ahead = throttle * if throttle < 0.0 { reverse } else { top };
        let ahead = ahead.clamp(turn.abs() - reverse, top - turn.abs());
        Controls::tracks(part(ahead + turn), part(ahead - turn), brake)
    }

    /// Pushes `body` by what its wheels do in a step of `h` seconds, and
    /// pushes back on what they stand on. Call it before the world makes that
    /// step.
    ///
    /// `filter` says what the wheels can stand on. They never stand on `body`
    /// itself or on sensors; for others of its own that it should pass over,
    /// give a predicate. Without `groups` they stand on what the first
    /// collider of the body collides with. The wheels find colliders where the
    /// last step of the world, or `CollisionWorld::update`, left them.
    ///
    /// Bodies joined to `body` with impulse joints are carried and pulled as
    /// part of it, as far as the joints hold them.
    ///
    /// Does nothing when `body` is gone, disabled or not dynamic.
    pub fn drive(
        &mut self,
        world: &mut PhysicsWorld,
        body: RigidBodyHandle,
        controls: Controls,
        filter: QueryFilter<'_>,
        h: f32,
    ) {
        let handle = body;
        let gravity = world.gravity;
        let Some(body) = world.bodies.get(handle) else {
            return;
        };
        if !body.is_dynamic() || !body.is_enabled() || self.wheels.is_empty() || body.mass() <= 0.0
        {
            return;
        }
        let controls = controls.sound();
        let setup = self.setup.sound();
        // Its brakes were let go or pulled since the last step.
        let is_new = self.state.brake != Some(controls.brake);
        let filter = QueryFilter {
            flags: filter.flags | QueryFilterFlags::EXCLUDE_SENSORS,
            exclude_rigid_body: Some(handle),
            groups: filter.groups.or_else(|| {
                let first = body.colliders().first()?;
                Some(world.colliders.get(*first)?.collision_groups())
            }),
            ..filter
        };
        // What the wheels are is only read; how they go is written.
        let wheels: Vec<Wheel> = self.wheels.iter().map(|w| w.sound()).collect();

        let place = *body.position();
        let turn = place.rotation;
        let sides = wheels.iter().map(|w| w.at.x);
        let (left, right) = sides.fold((f32::MAX, f32::MIN), |(l, r), x| (l.min(x), r.max(x)));
        let step = Step {
            body: handle,
            h,
            at: place.translation,
            turn,
            middle: body.center_of_mass(),
            up: turn * Vector::Y,
            forward: turn * Vector::NEG_Z,
            pull: gravity * body.gravity_scale(),
            speed: body.linvel().dot(turn * Vector::NEG_Z),
            between: (left + right) * 0.5,
        };
        self.steer(&wheels, controls, &step, load(world, body));

        // Parked, one look at each wheel's place is enough.
        let rests = body.is_sleeping() && !controls.drives() && !is_new;
        if rests
            && self
                .wheels
                .iter()
                .all(|w| is_there(world, filter, w, step.turn * w.turn * Vector::Y))
        {
            self.rest();
            return;
        }
        // Standing on the ground.
        let on_tracks = matches!(controls.drive, Drive::Tracks { .. });
        let belts = on_tracks && setup.track_climb > 0.0;
        let joined = Joined::to(world, handle, h);
        let load = Load::of(body, joined.as_ref(), &step);
        let moves = self.without_lift(body.linvel(), body.angvel(), load.center);
        let found: Vec<_> = wheels
            .iter()
            .zip(&self.wheels)
            .map(|(w, own)| {
                let belt = belts.then(|| Belt::of(w, &wheels, setup.track_climb, &step));
                find_ground(world, filter, w, own.state.steered, belt, &step, &moves)
            })
            .collect();
        if body.is_sleeping() {
            let same = |(w, found): (&Wheel, &Option<Ground>)| match found {
                Some(g) => w.state.ground.is_some() && (g.up - w.state.up).abs() < 0.01,
                None => w.state.ground.is_none(),
            };
            let still = self.wheels.iter().zip(&found).all(same);
            if still && rests {
                for (w, found) in self.wheels.iter_mut().zip(&found) {
                    if let Some(g) = found {
                        w.state.point = g.point;
                    }
                }
                self.rest();
                return;
            }
        }

        let mut now = Moving::of(body, joined.as_ref());
        let before = Both {
            linear: now.linear,
            angular: now.angular,
        };
        // The world lets it fall by this in the step.
        let falls = joined.map_or(
            Both {
                linear: step.pull * h,
                ..Both::default()
            },
            |j| now.faster(j.weight.linear, j.weight.angular),
        );
        (now.linear, now.angular) = (moves.linear, moves.angular);
        now.linear += falls.linear;
        now.angular += falls.angular;
        let mut contacts = self.stand(world, &wheels, found, &step, &load, controls);
        press(&mut contacts, &mut now, h);
        let pressed = contacts.iter().filter(|c| c.lift > 0.0);
        let even = pressed.clone().map(|c| c.lift).sum::<f32>() / pressed.count().max(1) as f32;
        for c in &mut contacts {
            c.hold *= if setup.load_grip < 1.0 && c.lift > 0.0 {
                even * (c.lift / even).powf(setup.load_grip)
            } else {
                c.lift
            };
            if c.hold > 0.0 && !on_tracks {
                let rolls = (now.at(c.arm) - c.ground).dot(c.ahead).abs();
                let askew = wheels[c.wheel].slip_angle.to_radians().tan();
                c.gives = rolls * askew / c.hold;
            }
            // Grip works on it higher up than where the wheels touch, or it
            // tips over like a toy.
            let high = (load.center - c.arm).dot(step.up) * (1.0 - setup.tipping);
            c.arm += step.up * high;
        }

        let mut tracks = [Track::default(); 2];
        match controls.drive {
            Drive::Wheels { throttle, .. } => {
                let (brake, heavy) = (controls.brake, load.ahead * h);
                self.engine(&wheels, throttle, brake, step.speed, heavy, &mut contacts);
            }
            Drive::Tracks { .. } => {
                tracks = run_tracks(
                    &setup,
                    &wheels,
                    controls,
                    &now,
                    &step,
                    load.ahead,
                    &mut contacts,
                );
            }
        }
        for c in &contacts {
            now.push(c.arm, c.along * c.engine);
        }
        hold(&mut contacts, &mut now, setup.shared_grip);
        set_upright(&mut now, &step, setup.righting, load.center);
        let lift = lift(&contacts, &now);
        now.linear += lift.linear;
        now.angular += lift.angular;
        now.linear -= falls.linear;
        now.angular -= falls.angular;
        // The wheels push only the vehicle. The joints pass that on.
        let own = joined.map_or(
            Both {
                linear: now.linear,
                angular: now.angular,
            },
            |j| {
                let push = j.inertia.push_for(Both {
                    linear: now.linear - before.linear,
                    angular: now.angular - before.angular,
                });
                let ease = body.mass_properties().effective_world_inv_inertia;
                Both {
                    linear: before.linear + push.linear / body.mass(),
                    angular: before.angular + ease * push.angular,
                }
            },
        );
        push(world, handle, &contacts, own, controls.drives() || is_new);
        self.turn_wheels(&wheels, controls, &contacts, &tracks, &now, &step);
        self.state = VehicleState {
            speed: now.linear.dot(step.forward),
            on_ground: contacts.len() as u32,
            brake: Some(controls.brake),
            lifted: lift.linear + lift.angular.cross(load.center),
            tilted: lift.angular,
        };
    }

    /// How it moves without what only lifted it in the last step, as far as
    /// that is still there.
    fn without_lift(&self, linear: Vector, angular: Vector, center: Vector) -> Both {
        let without = |goes: Vector, by: Vector| {
            let way = by.normalize_or_zero();
            goes - way * goes.dot(way).clamp(0.0, by.length())
        };
        let slower = without(angular, self.state.tilted);
        let goes = without(linear + angular.cross(center), self.state.lifted);
        Both {
            linear: goes - slower.cross(center),
            angular: slower,
        }
    }

    /// Turns the wheels that steer, as far as makes sense at this speed.
    fn steer(&mut self, wheels: &[Wheel], controls: Controls, step: &Step, load: f32) {
        let (mut front, mut back) = (f32::MAX, f32::MIN);
        for w in wheels {
            (front, back) = (front.min(w.at.z), back.max(w.at.z));
        }
        let grip = wheels.iter().map(|w| w.grip).fold(0.0, f32::max);
        let most = sharpest(step.speed, (back - front).max(0.1), grip, load);
        for (w, own) in wheels.iter().zip(&mut self.wheels) {
            let to = match controls.drive {
                Drive::Wheels { steer, .. } => steer * w.steers,
                Drive::Tracks { .. } => 0.0,
            };
            let to = to.clamp(-most, most);
            let by = STEERING * step.h;
            own.state.steered += (to - own.state.steered).clamp(-by, by);
        }
    }

    /// What each wheel does where it stands on the ground it `found`: how
    /// strongly its spring pushes, and which way it rolls.
    fn stand(
        &mut self,
        world: &PhysicsWorld,
        wheels: &[Wheel],
        found: Vec<Option<Ground>>,
        step: &Step,
        load: &Load,
        controls: Controls,
    ) -> Vec<Contact> {
        let on_tracks = matches!(controls.drive, Drive::Tracks { .. });
        // How freely it rolls. A track lies over edges, and holds.
        let free = match controls.drive {
            Drive::Wheels { throttle, .. } => (1.0 - throttle.abs() * 5.0).max(0.0),
            Drive::Tracks { .. } => 0.0,
        };
        let places: Vec<Vector> = wheels.iter().map(|w| w.at).collect();
        let shares = shares(
            &places,
            step.turn.inverse() * (step.middle + load.weighs - step.at),
        );
        let mut contacts = Vec::new();
        let mut low = None;
        for (i, (w, found)) in wheels.iter().zip(found).enumerate() {
            let state = &mut self.wheels[i].state;
            let Some(g) = found else {
                state.ground = None;
                state.slip = 0.0;
                state.middle = None;
                state.climb = 0.0;
                // It hangs down, though not at once.
                let down = (state.up + w.travel) * quasar_math::damp_factor(12.0, step.h);
                state.up -= down;
                continue;
            };
            state.ground = Some(g.collider);
            state.point = g.point;
            state.up = g.up;
            let on = world.colliders.get(g.collider);
            let parent = on.and_then(|c| c.parent());
            let under = parent.and_then(|b| world.bodies.get(b));
            let ground = under.map_or(Vector::ZERO, |b| b.velocity_at_point(g.point));
            // A slippery ground holds less.
            let friction = on.map_or(1.0, |c| (c.friction() / 0.5).clamp(0.0, 2.0));
            let arm = g.point - g.shift - step.middle;
            let steered = Rotation::from_rotation_y(-state.steered.to_radians());
            let axis = step.turn * w.turn * steered * Vector::X;
            let ahead = g.normal.cross(axis).normalize_or(step.forward);
            // `cross` of up and right points ahead.
            let side = ahead.cross(g.normal);
            // How far an edge took the wheel up in this step.
            let edge = state.middle.map_or(0.0, |last| {
                (g.middle - last - ground * step.h).dot(g.normal)
            });
            // The springs take as much of it as there is room below the hull,
            // or that would meet the next stair. The rest takes the vehicle
            // along, unless it lies on its side. Tracks get up by their belt.
            let is_upright = step.up.dot(-step.pull.normalize_or_zero()) > UPRIGHT;
            let rise = if on_tracks || !is_upright || edge < w.radius * 0.01 {
                g.rise
            } else {
                let low = *low.get_or_insert_with(|| underside(world, step.body));
                let room = low - (w.at.y - w.radius) - g.edge.max(edge);
                let soft = room.clamp(0.0, w.travel);
                g.rise.max((g.up + g.rise - soft).min(edge))
            };
            state.climb = climb(state, &g, ahead, ground * step.h, w.radius);
            state.middle = Some(g.middle);
            // Slow, or on its way down, one that rolls freely goes where the
            // edge pushes it. Up steps and fast, that would throw it back.
            let speed = g.shift.length() / step.h;
            let slow = (-speed * speed / (step.pull.length() * w.radius).max(1e-3)).exp();
            let down = g.sinks / speed.max(1e-3);
            let pushed = free * slow.max((down * 4.0).clamp(0.0, 1.0));

            // The spring carries its part of the weight where it was mounted.
            let own = load.up * shares[i];
            let weight = load.weight * shares[i];
            let swing = TAU * w.spring;
            let (k, c) = (own * swing * swing, 2.0 * w.damping * own * swing);
            let is_belt = g.belt.is_some();
            contacts.push(Contact {
                wheel: i,
                on: under.filter(|b| b.is_dynamic()).and(parent),
                point: g.point - g.shift,
                arm,
                ahead,
                side,
                along: (ahead + g.normal * g.belt.unwrap_or(0.0)).normalize_or(ahead),
                ground,
                hold: w.grip * friction,
                normal: g.normal,
                climb: state.climb * (1.0 - pushed),
                leans: g.leans.clamp(-STEEPEST, STEEPEST) * pushed,
                carries: if on_tracks { state.climb } else { 0.0 },
                rests: weight + k * g.up,
                stiff: k * step.h + c,
                // A belt gives way more.
                room: if is_belt {
                    f32::MAX
                } else {
                    (w.travel - g.up) / step.h
                },
                rise: if is_belt { 0.0 } else { rise / step.h },
                weight: weight * step.h,
                lift: 0.0,
                engine: 0.0,
                brake: 0.0,
                most_brake: 0.0,
                run: 0.0,
                aside: None,
                across: 0.0,
                gives: 0.0,
                slip: 0.0,
            });
        }
        contacts
    }

    /// Turns the wheels by how the ground passed under them, or as the engine
    /// does where they are off it.
    fn turn_wheels(
        &mut self,
        wheels: &[Wheel],
        controls: Controls,
        contacts: &[Contact],
        tracks: &[Track; 2],
        now: &Moving,
        step: &Step,
    ) {
        let setup = self.setup.sound();
        let goes = |c: &Contact| (now.at(c.point - step.middle) - c.ground).dot(c.along);
        for c in contacts {
            self.wheels[c.wheel].state.slip = c.slip;
        }
        match controls.drive {
            Drive::Wheels { throttle, .. } => {
                for c in contacts {
                    let radius = wheels[c.wheel].radius;
                    self.wheels[c.wheel].state.turning = (goes(c) / radius).to_degrees();
                }
                for (w, own) in wheels.iter().zip(&mut self.wheels) {
                    if own.state.ground.is_some() {
                        continue;
                    }
                    let (to, by) = if controls.brake > 0.0 && w.brakes {
                        (0.0, controls.brake * setup.braking)
                    } else if w.drives && throttle != 0.0 {
                        (
                            throttle * setup.top(throttle),
                            throttle.abs() * setup.acceleration,
                        )
                    } else {
                        (0.0, setup.rolling)
                    };
                    own.state.spin(w.radius, to, by * step.h * 2.0);
                }
            }
            Drive::Tracks { .. } => {
                for (side, track) in tracks.iter().enumerate() {
                    let on = contacts
                        .iter()
                        .filter(|c| step.side_of(&wheels[c.wheel]) == side);
                    let (mut all, mut count, mut slips) = (0.0, 0.0, false);
                    for c in on {
                        all += goes(c);
                        count += 1.0;
                        // Sideways alone it always slides in a turn.
                        slips |= c.brake.abs() >= c.hold * TRACK_PULL * 0.99;
                    }
                    for i in (0..wheels.len()).filter(|i| step.side_of(&wheels[*i]) == side) {
                        let (radius, state) = (wheels[i].radius, &mut self.wheels[i].state);
                        if count > 0.0 && !slips {
                            state.turning = (all / count / radius).to_degrees();
                        } else {
                            state.spin(radius, track.target, track.by * 2.0);
                        }
                    }
                }
            }
        }
        for w in &mut self.wheels {
            w.state.rolled = (w.state.rolled + w.state.turning * step.h) % 360.0;
        }
    }

    /// Shares the engine and the brakes out to the wheels on the ground. A
    /// push of `heavy` makes it 1 unit a second faster, each second.
    fn engine(
        &self,
        wheels: &[Wheel],
        throttle: f32,
        brake: f32,
        speed: f32,
        heavy: f32,
        contacts: &mut [Contact],
    ) {
        let setup = self.setup.sound();
        let against = throttle * speed < 0.0 && speed.abs() > 0.5;
        let left = (1.0 - (speed.abs() / setup.top(throttle).max(1e-3)).powi(3)).max(0.0);
        let engine = if against {
            0.0
        } else {
            throttle * setup.acceleration * left * heavy
        };
        let drives = |c: &&mut Contact| wheels[c.wheel].drives;
        // One wheel alone doesn't get it all.
        let all = wheels.iter().filter(|w| w.drives).count();
        let driving = contacts.iter_mut().filter(drives).count();
        let driving = driving.max(all.div_ceil(2)).max(1) as f32;
        for c in contacts.iter_mut().filter(drives) {
            c.engine = engine / driving;
        }
        let held = if against { throttle.abs() } else { 0.0 };
        let held = held.max(brake) * setup.braking * heavy;
        let brakes = |c: &&mut Contact| wheels[c.wheel].brakes;
        let braking = contacts.iter_mut().filter(brakes).count().max(1) as f32;
        for c in contacts.iter_mut().filter(brakes) {
            c.most_brake = held / braking;
        }
        let standing = contacts.len().max(1) as f32;
        for c in contacts {
            c.most_brake += setup.rolling * heavy / standing;
        }
    }

    /// It sleeps where it stands.
    fn rest(&mut self) {
        for w in &mut self.wheels {
            w.state.turning = 0.0;
            w.state.slip = 0.0;
        }
        let on_ground = self.wheels.iter().filter(|w| w.state.ground.is_some());
        self.state.speed = 0.0;
        self.state.lifted = Vector::ZERO;
        self.state.tilted = Vector::ZERO;
        self.state.on_ground = on_ground.count() as u32;
    }
}

/// What one track is to do: the speed it is turned at, and how quickly it
/// gets there. It goes over the ground at `goes`.
fn track(setup: &Setup, controls: Controls, part: f32, goes: f32) -> Track {
    let target = part * setup.top(part);
    let by = if controls.brake > 0.0 {
        return Track {
            target: 0.0,
            by: (controls.brake * setup.braking).max(setup.rolling),
        };
    } else if !controls.drives() {
        setup.rolling
    } else if (target - goes) * goes < 0.0 {
        setup.braking.max(setup.acceleration)
    } else {
        setup.acceleration
    };
    Track { target, by }
}

/// How heavy a vehicle is, with what is joined to it.
struct Load {
    /// Its mass to move ahead and up. They differ where a joint lets a part of
    /// the load go one way and not the other.
    ahead: f32,
    up: f32,
    /// How strongly it presses on its wheels.
    weight: f32,
    /// Where it presses, and where its mass is, both from the middle of its own
    /// body.
    weighs: Vector,
    center: Vector,
}

impl Load {
    fn of(body: &RigidBody, joined: Option<&Joined>, step: &Step) -> Self {
        let Some(joined) = joined else {
            return Self {
                ahead: body.mass(),
                up: body.mass(),
                weight: body.mass() * step.pull.length(),
                weighs: Vector::ZERO,
                center: Vector::ZERO,
            };
        };
        let Both { linear, angular } = joined.weight;
        Self {
            ahead: joined.mass(step.forward),
            up: joined.mass(step.up),
            weight: linear.dot(step.pull.normalize_or_zero()).max(0.0) / step.h,
            weighs: linear.cross(angular) / linear.length_squared().max(f32::MIN_POSITIVE),
            center: joined.center(),
        }
    }
}

/// The body of a vehicle at the start of a step of `h` seconds.
struct Step {
    body: RigidBodyHandle,
    h: f32,
    at: Vector,
    turn: Rotation,
    /// Where its weight is.
    middle: Vector,
    up: Vector,
    forward: Vector,
    pull: Vector,
    /// How fast it goes forward.
    speed: f32,
    /// What is between its left and right wheels, on its own X axis.
    between: f32,
}

impl Step {
    /// The track that a wheel is part of: 0 is left, 1 is right.
    fn side_of(&self, wheel: &Wheel) -> usize {
        usize::from(wheel.at.x > self.between)
    }
}

/// Shares what the tracks do out to their wheels on the ground.
fn run_tracks(
    setup: &Setup,
    wheels: &[Wheel],
    controls: Controls,
    now: &Moving,
    step: &Step,
    mass: f32,
    contacts: &mut [Contact],
) -> [Track; 2] {
    let mut tracks = [Track::default(); 2];
    let Drive::Tracks { left, right } = controls.drive else {
        return tracks;
    };
    for (side, part) in [left, right].into_iter().enumerate() {
        let on: Vec<usize> = (0..contacts.len())
            .filter(|i| step.side_of(&wheels[contacts[*i].wheel]) == side)
            .collect();
        let goes = |i: &usize| {
            let c: &Contact = &contacts[*i];
            (now.at(c.arm) - c.ground).dot(c.along)
        };
        let goes = on.iter().map(goes).sum::<f32>() / on.len().max(1) as f32;
        let track = track(setup, controls, part, goes);
        tracks[side] = Track {
            by: track.by * step.h,
            ..track
        };
        // What is in the air can't pull its part, so that it doesn't rear up.
        let all = (wheels.iter().filter(|w| step.side_of(w) == side).count()).max(1);
        for i in &on {
            let c = &mut contacts[*i];
            c.run = track.target;
            c.most_brake = track.by * step.h * mass * 0.5 / all as f32;
            c.aside = Some(setup.track_side_grip);
        }
    }
    tracks
}

/// Pushes by the springs. Each is worked out for the end of the step, with
/// what the others do, so that they never swing up, however stiff.
fn press(contacts: &mut [Contact], now: &mut Moving, h: f32) {
    for _ in 0..ROUNDS {
        for c in &mut *contacts {
            let goes = now.at(c.arm) - c.ground;
            let closing = goes.dot(c.ahead) * (c.carries + c.leans) - goes.dot(c.normal);
            let wanted = (c.rests + c.stiff * closing) * h;
            let more = (wanted - c.lift) / (1.0 + c.stiff * h * now.gives(c.arm, c.normal));
            let mut lift = (c.lift + more).max(0.0);
            // The end of the spring stops it.
            let stops = -goes.dot(c.normal) - c.room;
            lift = lift.max(c.lift + stops / now.gives(c.arm, c.normal));
            now.push(c.arm, c.press(lift) - c.press(c.lift));
            c.lift = lift;
        }
    }
}

/// How much faster it has to go in this step to get over what is higher than
/// its springs give way.
fn lift(contacts: &[Contact], now: &Moving) -> Both {
    let mut goes = Moving { ..*now };
    if contacts.iter().all(|c| c.rise <= 0.0) {
        return Both::default();
    }
    // The other wheels stay where they are for that, and don't dip.
    let mut lifts: Vec<_> = contacts
        .iter()
        .map(|c| {
            (
                c.rise.max((now.at(c.arm) - c.ground).dot(c.normal)),
                0.0_f32,
            )
        })
        .collect();
    for _ in 0..ROUNDS {
        for (c, (rise, lift)) in contacts.iter().zip(&mut lifts) {
            let off = *rise - (goes.at(c.arm) - c.ground).dot(c.normal);
            let to = (*lift + off / goes.gives(c.arm, c.normal)).max(0.0);
            goes.push(c.arm, c.normal * (to - *lift));
            *lift = to;
        }
    }
    Both {
        linear: goes.linear - now.linear,
        angular: goes.angular - now.angular,
    }
}

/// Pushes by what the ground holds, ahead and to the side: out of one grip
/// where `shared` is 1, and with all of it for each at 0.
fn hold(contacts: &mut [Contact], now: &mut Moving, shared: f32) {
    for _ in 0..ROUNDS {
        for c in &mut *contacts {
            let off = now.at(c.arm) - c.ground;
            let (old_brake, old_across) = (c.brake, c.across);
            let brake = c.brake - (off.dot(c.along) - c.run) / now.gives(c.arm, c.along);
            c.brake = brake.clamp(-c.most_brake, c.most_brake);
            let slides = off.dot(c.side) + c.gives * c.across;
            c.across -= slides / (now.gives(c.arm, c.side) + c.gives);
            if let Some(aside) = c.aside {
                // The engine drags a track around by force: only what it
                // leaves holds it sideways.
                c.brake = c.brake.clamp(-c.hold * TRACK_PULL, c.hold * TRACK_PULL);
                let most = aside * (c.hold * c.hold - c.brake * c.brake).max(0.0).sqrt();
                c.across = c.across.clamp(-most, most);
                let used = c.brake.abs().max(c.across.abs() / aside);
                c.slip = if c.hold > 0.0 { used / c.hold } else { 0.0 };
            } else {
                let along = c.engine + c.brake;
                let both = along.hypot(c.across);
                let wanted = both * shared + along.abs().max(c.across.abs()) * (1.0 - shared);
                c.slip = if c.hold > 0.0 { wanted / c.hold } else { 0.0 };
                if both > c.hold {
                    let held = |push: f32| {
                        let alone = push.clamp(-c.hold, c.hold);
                        push * (c.hold / both) * shared + alone * (1.0 - shared)
                    };
                    let (along, across) = (held(along), held(c.across));
                    c.brake = along - c.engine;
                    c.across = across;
                }
            }
            let push = c.along * (c.brake - old_brake) + c.side * (c.across - old_across);
            now.push(c.arm, push);
        }
    }
}

/// Rights what leans far over, as strongly as `righting` says. It turns around
/// `center`, that of the vehicle and its load.
fn set_upright(now: &mut Moving, step: &Step, righting: f32, center: Vector) {
    let level = -step.pull.normalize_or_zero();
    let over = step.up.dot(level).clamp(-1.0, 1.0).acos() - LEANS;
    if level != Vector::ZERO && over > 0.0 {
        // On its back, over its side.
        let axis = step.up.cross(level).normalize_or(step.forward);
        let turns = (over * 25.0).min(12.0) - now.angular.dot(axis) * 3.0;
        let turn = axis * (turns * righting * step.h);
        now.angular += turn;
        now.linear -= turn.cross(center);
    }
}

/// Gives the body its new speed, and pushes back on what it stands on.
fn push(
    world: &mut PhysicsWorld,
    body: RigidBodyHandle,
    contacts: &[Contact],
    now: Both,
    wake: bool,
) {
    if now.linear.is_finite()
        && now.angular.is_finite()
        && let Some(body) = world.bodies.get_mut(body)
    {
        body.set_linvel(now.linear, wake);
        body.set_angvel(now.angular, wake);
        if wake || body.is_sleeping() {
            body.wake_up(true);
        }
    }
    for c in contacts {
        // What it stands on is pushed back.
        if let Some(under) = c.on.and_then(|b| world.bodies.get_mut(b)) {
            let push = c.press(c.lift) + c.along * (c.engine + c.brake) + c.side * c.across;
            under.apply_impulse_at_point(-push, c.point, true);
        }
    }
}

/// What is under a wheel, or under the belt around it.
#[derive(Clone)]
struct Ground {
    collider: ColliderHandle,
    point: Vector,
    normal: Vector,
    /// How far the wheel is pushed up by it, and where its middle would be if
    /// it could go up as far as it needs to.
    up: f32,
    /// How much further than its spring gives way.
    rise: f32,
    /// How high this is over the lowest ground below the wheel.
    edge: f32,
    /// How far the way from an edge to the middle of the wheel leans back, for
    /// each unit up. A round wheel is pushed that way. Negative for an edge
    /// behind its middle, and 0 where this is no edge.
    leans: f32,
    middle: Vector,
    /// How far the step takes the wheel to get there.
    shift: Vector,
    /// How fast it comes down on the ground.
    sinks: f32,
    /// How steeply a belt pulls up, along the way ahead, if it is the belt
    /// that touches this.
    belt: Option<f32>,
}

impl Ground {
    fn within(self, travel: f32) -> Self {
        Self {
            up: self.up.min(travel),
            rise: (self.up - travel).max(0.0),
            ..self
        }
    }
}

/// The part of a belt that one wheel carries.
struct Belt {
    /// Ahead and back: from this wheel to the next one in the body, if there is
    /// one.
    next: [Option<Vector>; 2],
    /// How high it goes up from the first and the last wheel.
    climb: f32,
}

impl Belt {
    /// `climb` is in heights of the wheel.
    fn of(wheel: &Wheel, wheels: &[Wheel], climb: f32, step: &Step) -> Self {
        let side = step.side_of(wheel);
        let ways = wheels
            .iter()
            .filter(|w| step.side_of(w) == side)
            .map(|w| w.at - wheel.at);
        let nearest = |way: f32| {
            ways.clone()
                .filter(|to| to.z * way > 0.0)
                .min_by(|a, b| a.z.abs().total_cmp(&b.z.abs()))
        };
        Self {
            next: [nearest(-1.0), nearest(1.0)],
            climb: climb * wheel.radius * 2.0,
        }
    }
}

/// How steeply edges take a wheel up: how far it went up from the ground it
/// stands on, for each unit it went ahead, over about its own size.
///
/// A wheel that rolls onto a step goes up at once, but pushes the vehicle back
/// only by what lifting it costs. That is the same however fast it comes, so
/// it is counted by the way it went, and not by how it hits the edge.
fn climb(state: &WheelState, g: &Ground, ahead: Vector, carried: Vector, radius: f32) -> f32 {
    let Some(last) = state.middle else {
        return 0.0;
    };
    let went = g.middle - last - carried;
    let (up, along) = (went.dot(g.normal), went.dot(ahead));
    let part = 1.0 - (-along.abs() / (radius * 2.0)).exp();
    // Too little to tell, or it was put somewhere else.
    if part < 1e-4 || along.abs() > radius * 8.0 {
        return state.climb;
    }
    state.climb + ((up / along).clamp(-STEEPEST, STEEPEST) - state.climb) * part
}

/// How low the hull goes, on the vehicle's own Y axis.
fn underside(world: &PhysicsWorld, body: RigidBodyHandle) -> f32 {
    let colliders = world.bodies.get(body).map_or(&[][..], |b| b.colliders());
    let hulls = colliders.iter().filter_map(|c| world.colliders.get(*c));
    hulls
        .filter(|c| !c.is_sensor() && c.is_enabled())
        .filter_map(|c| Some(c.shape().compute_aabb(c.position_wrt_parent()?).mins.y))
        .fold(f32::MAX, f32::min)
}

/// Whether the ground is still where the wheel stood on it.
fn is_there(world: &PhysicsWorld, filter: QueryFilter<'_>, w: &Wheel, up: Vector) -> bool {
    const ROOM: f32 = 0.02;
    let ray = Ray::new(w.state.point + up * ROOM, -up);
    let queries = world.query_pipeline_with_filter(filter);
    w.state.ground.is_some()
        && queries
            .cast_ray(&ray, ROOM * 2.0, true)
            .is_some_and(|h| h.1 > 0.0)
}

fn find_ground(
    world: &PhysicsWorld,
    filter: QueryFilter<'_>,
    w: &Wheel,
    steered: f32,
    belt: Option<Belt>,
    step: &Step,
    moves: &Both,
) -> Option<Ground> {
    let mount = step.turn * w.turn;
    let up = mount * Vector::Y;
    let steer = Rotation::from_rotation_y(-steered.to_radians());
    let travel = w.travel;
    let top = step.at + step.turn * w.at + up * travel;
    let queries = world.query_pipeline_with_filter(filter);
    // Rays down from its middle along its round side say how high it has to
    // be to stand on what is there: casting its whole shape is far less exact.
    // They go straight down, not the way it leans: on its way up a stair it
    // would take the front of each step for a slope.
    let level = -step.pull.normalize_or_zero();
    let level = if level.dot(up) > UPRIGHT { level } else { up };
    let right = mount * steer * Vector::X;
    let ahead = level.cross(right).normalize_or(step.forward);
    let radius = w.radius;
    // What is below `from`, for a part whose underside is `under` below the
    // middle of the wheel there.
    let cast = |from: Vector, across: f32, under: f32| {
        let ray = Ray::new(from, -level);
        let (collider, hit) = queries.cast_ray_and_get_normal(&ray, travel * 3.0 + under, true)?;
        // What is steep is no ground, and it is stuck in what is right there.
        let slope = hit.normal.dot(up);
        if hit.time_of_impact <= 0.0 || slope < 0.35 {
            return None;
        }
        // Straight down is further than along its spring where it leans.
        let down = (hit.time_of_impact - under) * hit.normal.dot(level) / slope;
        Some(Ground {
            collider,
            point: from - level * hit.time_of_impact - right * (across * w.width),
            normal: hit.normal,
            up: travel - down,
            middle: top - up * down,
            shift: Vector::ZERO,
            sinks: 0.0,
            rise: 0.0,
            edge: 0.0,
            leans: 0.0,
            belt: None,
        })
    };
    // It stands on what is where the step takes it along the ground, so that
    // an edge there lifts it before the vehicle's body gets to it.
    let on = cast(top, 0.0, radius);
    let normal = on.as_ref().map_or(level, |g| g.normal);
    let under = on.and_then(|g| world.bodies.get(world.colliders.get(g.collider)?.parent()?));
    let ground = under.map_or(Vector::ZERO, |b| b.velocity_at_point(top));
    let goes = moves.linear + moves.angular.cross(top - step.middle) - ground;
    let sinks = -goes.dot(normal);
    let shift = (goes + normal * sinks) * step.h;
    let top = top + shift;
    let cast = |from: Vector, across: f32, under: f32| {
        cast(from, across, under).map(|g| Ground {
            shift,
            sinks,
            middle: g.middle + shift,
            ..g
        })
    };
    let feel = |along: f32, across: f32| {
        let along = along * radius;
        let under = (radius * radius - along * along).sqrt();
        let from = top + ahead * along + right * (across * w.width);
        cast(from, across, under)
    };
    let height = |g: &Option<Ground>| g.as_ref().map_or(-travel, |g| g.up.max(-travel));
    let found = FEELERS.map(|(along, across)| feel(along, across));
    let near = found[0].as_ref().filter(|g| g.up >= -travel);
    let below = near.map_or(level, |g| g.normal);
    let mut best: Option<Ground> = None;
    for g in found.iter().flatten().filter(|g| g.up >= -travel) {
        if g.up > height(&best) || best.is_none() {
            best = Some(g.clone());
        }
    }
    // There is an edge between two of them where the ground of the outer one
    // ends above that of the inner one. It looks for where exactly, if the
    // wheel could stand on it.
    let mut edge_at = None;
    let under = |along: f32| radius * (1.0 - along * along).sqrt();
    for outer in 1..FEELERS.len() {
        let inner = outer.saturating_sub(2);
        let ((mut on, across), mut off) = (FEELERS[outer], FEELERS[inner].0);
        let Some(mut there) = found[outer].clone() else {
            continue;
        };
        let ends = found[inner]
            .as_ref()
            .map_or(f32::MAX, |low| (there.point - low.point).dot(there.normal));
        let most = there.up + under(off) - under(on);
        if ends < radius * 0.1 || most <= height(&best) {
            continue;
        }
        for _ in 0..4 {
            let middle = (on + off) * 0.5;
            match feel(middle, across) {
                Some(g) if g.up > there.up => (on, there) = (middle, g),
                _ => off = middle,
            }
        }
        if there.up >= height(&best) {
            (best, edge_at) = (Some(there), Some(on));
        }
    }
    if let Some(best) = &mut best {
        let over = |g: &Ground| (best.point - g.point).dot(best.normal);
        best.edge = found.iter().flatten().map(over).fold(0.0, f32::max);
        if let Some(on) = edge_at {
            // The way from there to its middle, over the ground there.
            let from = level * under(on) - ahead * (on * radius);
            let along = ahead - best.normal * ahead.dot(best.normal);
            best.leans = -from.dot(along.normalize_or_zero()) / from.dot(best.normal).max(1e-3);
        }
    }
    let Some(belt) = belt.filter(|_| level.dot(up) > UPRIGHT) else {
        return best.map(|b| b.within(travel));
    };
    // The wheel stands on what the belt only just touches.
    let wheel = best.as_ref().map_or(-travel, |b| b.up) + radius * 0.1;
    let mut take = |from: Vector, under: f32, slant: f32| {
        if let Some(g) = cast(from, 0.0, under)
            && g.up > wheel
            && best.as_ref().is_none_or(|b| g.up > b.up)
        {
            best = Some(Ground {
                belt: Some(slant),
                ..g
            });
        }
    };
    let falls = ahead.dot(below) / level.dot(below).max(0.35);
    for (next, way) in belt.next.into_iter().zip([1.0, -1.0]) {
        if let Some(next) = next {
            // Straight to the next wheel, which has the other half.
            let next = step.turn * next;
            let half = next.length() / 2.0;
            let under = radius / level.dot(up);
            let count = (half / (radius * 0.37)).ceil() as i32;
            for i in 1..=count {
                take(top + next * (0.5 * i as f32 / count as f32), under, 0.0);
            }
        } else {
            // It lies along the ground below the wheel, as far as the wheel
            // reaches, and goes up from there.
            let reach = radius + belt.climb;
            let count = (reach / (radius * 0.37)).ceil() as i32;
            for i in 1..=count {
                let along = way * reach * i as f32 / count as f32;
                let rises = (along.abs() - radius).max(0.0) - falls * along;
                take(
                    top + ahead * along + level * rises,
                    radius,
                    way * BELT_PULLS_UP,
                );
            }
        }
    }
    best.map(|b| b.within(travel))
}

/// Where the rays of a wheel are: ahead of its middle in radii, and to the
/// side in widths. Each is two after the next one towards the middle.
const FEELERS: [(f32, f32); 9] = [
    (0.0, 0.0),
    (0.26, 0.4),
    (-0.26, -0.4),
    (0.5, 0.0),
    (-0.5, 0.0),
    (0.71, -0.4),
    (-0.71, 0.4),
    (0.98, 0.0),
    (-0.98, 0.0),
];
