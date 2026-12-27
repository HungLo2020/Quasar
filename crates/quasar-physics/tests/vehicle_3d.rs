//! Vehicles in a world of the game's own, without `quasar-systems`.
#![cfg(feature = "vehicles")]
use quasar_physics::dim3::{PhysicsWorld, WorldConfig};
use quasar_physics::rapier3d::prelude::*;
use quasar_physics::vehicle3::{Controls, Drive, Setup, Vehicle, Wheel};

const H: f32 = 1.0 / 60.0;

fn world() -> PhysicsWorld {
    let mut world = PhysicsWorld::new(WorldConfig::default()).unwrap();
    assert!((world.config().step.fixed_dt - H).abs() < 1e-6);
    world.insert(
        RigidBodyBuilder::fixed().translation(Vector::new(0.0, -0.5, 0.0)),
        ColliderBuilder::cuboid(200.0, 0.5, 200.0),
    );
    world
}

fn hull(world: &mut PhysicsWorld, at: Vector) -> RigidBodyHandle {
    let hull = ColliderBuilder::cuboid(1.2, 0.35, 2.2).mass(3000.0);
    world
        .insert(RigidBodyBuilder::dynamic().translation(at), hull)
        .0
}

fn car() -> Vehicle {
    let wheel = |x: f32, z: f32| Wheel {
        at: Vector::new(x, -0.4, z),
        steers: if z < 0.0 { 30.0 } else { 0.0 },
        ..Wheel::default()
    };
    let wheels = vec![
        wheel(-1.2, -1.6),
        wheel(1.2, -1.6),
        wheel(-1.2, 1.6),
        wheel(1.2, 1.6),
    ];
    Vehicle::new(Setup::default(), wheels)
}

/// Five road wheels on each side.
fn tank() -> Vehicle {
    let wheels = (0..10).map(|i| Wheel {
        at: Vector::new(
            if i < 5 { -1.3 } else { 1.3 },
            -0.4,
            (i % 5) as f32 * 0.9 - 1.8,
        ),
        travel: 0.15,
        ..Wheel::default()
    });
    Vehicle::new(Setup::default(), wheels.collect())
}

struct Test {
    world: PhysicsWorld,
    body: RigidBodyHandle,
    vehicle: Vehicle,
}

impl Test {
    fn new(vehicle: Vehicle) -> Self {
        let mut world = world();
        let body = hull(&mut world, Vector::new(0.0, 0.8, 0.0));
        let mut test = Self {
            world,
            body,
            vehicle,
        };
        test.run(Controls::wheels(0.0, 0.0, 1.0), 60);
        test
    }
    fn run(&mut self, controls: Controls, steps: u32) {
        for _ in 0..steps {
            let filter = QueryFilter::default();
            self.vehicle
                .drive(&mut self.world, self.body, controls, filter, H);
            self.world.step_fixed();
        }
    }
    fn body(&self) -> &RigidBody {
        &self.world.bodies[self.body]
    }
    fn at(&self) -> Vector {
        self.body().translation()
    }
    /// Which way it looks, from above, in degrees to the right.
    fn heading(&self) -> f32 {
        let ahead = self.body().rotation() * Vector::NEG_Z;
        ahead.x.atan2(-ahead.z).to_degrees()
    }
    fn is_upright(&self) -> bool {
        (self.body().rotation() * Vector::Y).y > 0.95
    }
}

#[test]
fn a_body_of_the_game_drives_and_each_wheel_tells_how() {
    let mut t = Test::new(car());
    assert!((t.at().y - 0.8).abs() < 0.05, "stands: {}", t.at());
    let ground = t.world.colliders.iter().next().unwrap().0;
    t.run(Controls::wheels(1.0, 0.0, 0.0), 120);
    assert!(t.at().z < -5.0 && t.at().x.abs() < 0.1, "{}", t.at());
    assert!(t.vehicle.state.speed > 8.0);
    assert_eq!(t.vehicle.state.on_ground, 4);
    for wheel in &t.vehicle.wheels {
        let state = wheel.state;
        assert_eq!(state.ground, Some(ground));
        assert!(state.point.y.abs() < 0.01, "{}", state.point);
        let rolls = state.turning.to_radians() * wheel.radius;
        assert!((rolls - t.vehicle.state.speed).abs() < 0.5, "{rolls}");
        // It is drawn standing on the ground.
        let (at, _) = wheel.pose();
        let at = t.body().position() * at;
        assert!((at.y - wheel.radius).abs() < 0.03, "{at}");
    }
    t.run(Controls::wheels(0.4, 1.0, 0.0), 60);
    assert!(t.vehicle.wheels[0].state.steered > 1.0);
    assert_eq!(t.vehicle.wheels[2].state.steered, 0.0);
    assert!(t.heading() > 10.0, "to the right: {}", t.heading());
    t.run(Controls::wheels(0.0, 0.0, 1.0), 240);
    assert!(t.vehicle.state.speed.abs() < 0.05);
    assert!(t.body().is_sleeping());
    // Letting the brake go wakes it.
    t.run(Controls::wheels(0.0, 0.0, 0.0), 1);
    assert!(!t.body().is_sleeping());
}

#[test]
fn what_it_stands_on_is_pushed_back_and_chosen_by_the_game() {
    let mut world = world();
    // A raft that slides, which carries the car.
    let (raft, deck) = world.insert(
        RigidBodyBuilder::dynamic().translation(Vector::new(0.0, 0.25, 0.0)),
        ColliderBuilder::cuboid(3.0, 0.25, 12.0)
            .mass(3000.0)
            .friction(0.0)
            .friction_combine_rule(CoefficientCombineRule::Min),
    );
    let body = hull(&mut world, Vector::new(0.0, 1.3, 0.0));
    let mut vehicle = car();
    // The deck is slippery for the ground, so the wheels hold on by a lot.
    vehicle.wheels.iter_mut().for_each(|w| w.grip = 1000.0);
    world.colliders[deck].set_friction(0.01);
    for _ in 0..40 {
        let ahead = Controls::wheels(0.5, 0.0, 0.0);
        vehicle.drive(&mut world, body, ahead, QueryFilter::default(), H);
        world.step_fixed();
    }
    assert_eq!(vehicle.wheels[0].state.ground, Some(deck));
    let (car, under) = (world.bodies[body].linvel().z, world.bodies[raft].linvel().z);
    assert!(car < -0.5 && under > 0.5, "{car} {under}");

    // The same wheels look through the deck when the game says so.
    let not_deck = |c: ColliderHandle, _: &Collider| c != deck;
    let filter = QueryFilter::default().predicate(&not_deck);
    vehicle.drive(&mut world, body, Controls::wheels(0.0, 0.0, 0.0), filter, H);
    assert!(vehicle.wheels.iter().all(|w| w.state.ground != Some(deck)));
}

#[test]
fn tracks_drive_straight_and_turn_on_the_spot() {
    let mut t = Test::new(tank());
    t.run(Controls::tracks(1.0, 1.0, 0.0), 180);
    assert!(t.vehicle.state.speed > 12.0, "{:?}", t.vehicle.state);
    assert!(t.heading().abs() < 1.0 && t.at().x.abs() < 0.2);
    t.run(Controls::tracks(0.0, 0.0, 1.0), 180);
    assert!(t.vehicle.state.speed.abs() < 0.1);

    let before = t.at();
    t.run(Controls::tracks(0.2, -0.2 * 20.0 / 6.0, 0.0), 45);
    assert!((t.at() - before).length() < 0.5, "{} {before}", t.at());
    let turned = t.heading();
    assert!((30.0..180.0).contains(&turned), "to the right: {turned}");
    assert!(t.is_upright());
    let (left, right) = (t.vehicle.wheels[2].state, t.vehicle.wheels[7].state);
    assert!(left.turning > 100.0 && right.turning < -100.0);
    // All wheels of a track turn together, and none is steered.
    let on_left = &t.vehicle.wheels[..5];
    assert!(on_left.iter().all(|w| w.state.turning == left.turning));
    assert!(t.vehicle.wheels.iter().all(|w| w.state.steered == 0.0));
}

#[test]
fn one_track_alone_turns_it_and_both_at_0_let_it_roll() {
    let mut t = Test::new(tank());
    t.run(Controls::tracks(0.3, 0.0, 0.0), 60);
    assert!(t.heading() > 20.0, "{}", t.heading());
    let mut t = Test::new(tank());
    t.run(Controls::tracks(0.5, 0.5, 0.0), 180);
    let speed = t.vehicle.state.speed;
    assert!((speed - 10.0).abs() < 0.5, "half of its top speed: {speed}");
    t.run(Controls::tracks(0.0, 0.0, 0.0), 60);
    let rolls = t.vehicle.state.speed;
    assert!((speed - rolls - 0.6).abs() < 0.2, "{speed} {rolls}");
}

#[test]
fn a_mount_says_which_way_a_wheel_goes() {
    // The whole undercarriage is mounted sideways: ahead is to the right.
    let mut vehicle = car();
    for wheel in &mut vehicle.wheels {
        wheel.turn = Rotation::from_rotation_y(-std::f32::consts::FRAC_PI_2);
    }
    let mut t = Test::new(vehicle);
    t.run(Controls::wheels(0.5, 0.0, 0.0), 60);
    assert!(t.at().x > 1.0 && t.at().z.abs() < 0.2, "{}", t.at());
}

#[test]
fn nonsense_does_no_harm() {
    let mut vehicle = car();
    vehicle.setup.acceleration = f32::NAN;
    vehicle.setup.righting = f32::NAN;
    vehicle.wheels[0].spring = f32::INFINITY;
    vehicle.wheels[1].radius = -1.0;
    vehicle.wheels[2].turn = Rotation::from_xyzw(0.0, 0.0, 0.0, 0.0);
    let mut t = Test::new(vehicle);
    t.run(Controls::wheels(f32::NAN, 9.0, f32::NAN), 60);
    t.run(Controls::tracks(f32::NAN, 9.0, -3.0), 60);
    t.vehicle.setup = Setup::default();
    t.vehicle.wheels[0].spring = 1.0;
    assert!(t.at().is_finite());
    // A body that is gone.
    t.world.remove_body(t.body);
    let before = t.vehicle.clone();
    let (controls, filter) = (Controls::wheels(1.0, 0.0, 0.0), QueryFilter::default());
    t.vehicle.drive(&mut t.world, t.body, controls, filter, H);
    assert_eq!(t.vehicle, before);
}

/// On the moon the wheels hold less, so a bend has to be wider.
#[test]
fn it_steers_less_where_it_weighs_less() {
    let steered = |gravity: f32| {
        let mut t = Test::new(car());
        t.world.set_gravity([0.0, gravity, 0.0]).unwrap();
        t.world.bodies[t.body].set_linvel(Vector::NEG_Z * 12.0, true);
        t.run(Controls::wheels(0.0, 1.0, 0.0), 10);
        t.vehicle.wheels[0].state.steered.to_radians().tan()
    };
    let part = steered(-1.6) / steered(-9.81);
    assert!((part - 1.6 / 9.81).abs() < 0.03, "{part}");

    let turn = |gravity: f32| {
        let mut t = Test::new(tank());
        t.world.set_gravity([0.0, gravity, 0.0]).unwrap();
        t.vehicle.state.speed = 12.0;
        let controls = t.vehicle.track_controls(&t.world, t.body, 0.5, 1.0, 0.0);
        let Drive::Tracks { left, right } = controls.drive else {
            panic!("{controls:?}");
        };
        left - right
    };
    let part = turn(-1.6) / turn(-9.81);
    assert!((part - 1.6 / 9.81).abs() < 0.01, "{part}");
}

/// A car of five blocks, made with room for the steps under its hull, that
/// comes to a stair at full throttle or rolling. Eight steps of `high` go up,
/// each 1 long. Returns its speed before the stair, the least on it and the
/// one on top, if it gets there, and how far it strayed to a side.
struct Climb {
    gravity: f32,
    rate: f32,
    room: f32,
    high: f32,
    /// How fast it comes; the engine is off then.
    rolls: Option<f32>,
}

impl Climb {
    fn run(self) -> (f32, f32, Option<f32>, f32) {
        let h = 1.0 / self.rate;
        let mut config = WorldConfig::default();
        config.step.fixed_dt = h;
        let mut world = PhysicsWorld::new(config).unwrap();
        world.insert(
            RigidBodyBuilder::fixed().translation(Vector::new(0.0, -0.5, 0.0)),
            ColliderBuilder::cuboid(10.0, 0.5, 100.0),
        );
        for i in 0..20u8 {
            let half = f32::from((i + 1).min(8)) * self.high / 2.0;
            let at = Vector::new(0.0, half, -f32::from(i) - 0.5);
            world.insert(
                RigidBodyBuilder::fixed().translation(at),
                ColliderBuilder::cuboid(5.0, half, 0.5),
            );
        }
        let hull = ColliderBuilder::cuboid(0.5, 0.15, 2.5)
            .translation(Vector::Y * 0.35)
            .mass(5.0);
        let start = Vector::new(0.0, 0.5, 3.0 + self.room);
        let body = RigidBodyBuilder::dynamic()
            .translation(start)
            .gravity_scale(self.gravity)
            .linvel(Vector::NEG_Z * self.rolls.unwrap_or(0.0));
        let (body, _) = world.insert(body, hull);
        let wheels = [(-1.0, -2.0), (1.0, -2.0), (-1.0, 2.0), (1.0, 2.0)].map(|(x, z)| Wheel {
            at: Vector::new(x, 0.0, z),
            radius: 0.5,
            width: 0.5,
            travel: 0.3,
            ..Wheel::default()
        });
        let setup = Setup {
            acceleration: 14.0,
            rolling: 0.0,
            ..Setup::default()
        };
        let mut car = Vehicle::new(setup, wheels.into());
        let throttle = if self.rolls.is_some() { 0.0 } else { 1.0 };
        let (mut before, mut least, mut stray) = (0.0, f32::MAX, 0f32);
        for _ in 0..(self.rate * 8.0) as u32 {
            let controls = Controls::wheels(throttle, 0.0, 0.0);
            car.drive(&mut world, body, controls, QueryFilter::default(), h);
            world.step_fixed();
            let body = &world.bodies[body];
            let (at, speed) = (body.translation(), body.linvel().length());
            if at.z > 2.6 {
                before = speed;
                continue;
            }
            least = least.min(speed);
            stray = stray.max(at.x.abs());
            if at.z < -10.0 {
                return (before, least, Some(-body.linvel().z), stray);
            }
        }
        (before, least, None, stray)
    }
}

#[test]
fn steps_as_high_as_half_a_wheel_cost_no_speed() {
    for gravity in [1.0, 2.04, 4.0] {
        for rate in [20.0, 60.0] {
            for room in [0.0, 1.5, 3.0] {
                let (before, least, after, stray) = Climb {
                    gravity,
                    rate,
                    room,
                    high: 0.5,
                    rolls: None,
                }
                .run();
                let how = format!("{gravity} {rate} {room}: {before} {least} {after:?} {stray}");
                assert!(after.is_some_and(|after| after > before), "{how}");
                // Where all is heavy, its springs are too short for these stairs.
                let keeps = if gravity > 3.0 { 0.8 } else { 0.9 };
                assert!(least > before * keeps, "{how}");
                assert!(stray < 0.5, "{how}");
            }
        }
    }
}

/// Going up takes from its speed what the same slope would, and a wall is no
/// step.
#[test]
fn going_up_steps_is_not_free_and_walls_stop_it() {
    for rate in [20.0, 60.0] {
        let climb = |high, rolls| Climb {
            gravity: 1.0,
            rate,
            room: 1.0,
            high,
            rolls,
        };
        let (before, _, after, _) = climb(0.25, Some(10.0)).run();
        let after = after.expect("it gets up");
        // Two units up.
        let slope = (before * before - 2.0 * 9.81 * 2.0).sqrt();
        assert!((after - slope).abs() < 1.2, "{rate}: {after} {slope}");
        assert_eq!(climb(1.2, None).run().2, None, "{rate}");
    }
}

#[test]
fn it_stands_as_mounted_whatever_pulls() {
    for gravity in [0.17, 1.0, 3.0] {
        let mut test = Test::new(car());
        test.world.bodies[test.body].set_gravity_scale(gravity, true);
        test.run(Controls::wheels(0.0, 0.0, 1.0), 300);
        assert!(
            (test.at().y - 0.8).abs() < 0.02,
            "{gravity}: {}",
            test.at().y
        );
    }
}

/// A cart of blocks on four track wheels at full throttle. In front of it the
/// ground is `high` for 20 units.
struct Cart {
    rate: f32,
    gravity: f32,
    high: f32,
    /// How far it starts before the step.
    room: f32,
    /// How far its hull is above the ground.
    below: f32,
    long: f32,
    climbs: f32,
    /// Whether it rights itself in the air too, not only on its tracks.
    helped_in_air: bool,
    /// Ahead or back.
    way: f32,
}

impl Cart {
    /// How fast it goes on top, if it gets there on its tracks, and whether it
    /// gets down on the other side.
    fn run(self) -> (Option<f32>, bool) {
        let h = 1.0 / self.rate;
        let mut config = WorldConfig::default();
        config.step.fixed_dt = h;
        let mut world = PhysicsWorld::new(config).unwrap();
        world.insert(
            RigidBodyBuilder::fixed().translation(Vector::new(0.0, -0.5, 0.0)),
            ColliderBuilder::cuboid(10.0, 0.5, 100.0),
        );
        let at = Vector::new(0.0, self.high / 2.0, -10.0 * self.way);
        world.insert(
            RigidBodyBuilder::fixed().translation(at),
            ColliderBuilder::cuboid(5.0, self.high / 2.0, 10.0),
        );
        let half = self.long / 2.0;
        let hull = ColliderBuilder::cuboid(1.5, 0.5, half)
            .translation(Vector::Y * self.below)
            .mass(9.0);
        let start = Vector::new(0.0, 0.5, (half + self.room) * self.way);
        let body = RigidBodyBuilder::dynamic()
            .translation(start)
            .gravity_scale(self.gravity);
        let (body, _) = world.insert(body, hull);
        let z = half - 0.5;
        let wheels = [(-2.0, -z), (2.0, -z), (-2.0, z), (2.0, z)].map(|(x, z)| Wheel {
            at: Vector::new(x, 0.0, z),
            radius: 0.5,
            width: 1.0,
            travel: 0.3,
            ..Wheel::default()
        });
        let setup = Setup {
            acceleration: 14.0,
            reverse_speed: 20.0,
            track_climb: self.climbs,
            ..Setup::default()
        };
        let mut cart = Vehicle::new(setup, wheels.into());
        let mut top = None;
        for _ in 0..(self.rate * 12.0) as u32 {
            let controls = Controls::tracks(self.way, self.way, 0.0);
            if !self.helped_in_air {
                cart.setup.righting = if cart.state.on_ground > 0 { 0.6 } else { 0.0 };
            }
            cart.drive(&mut world, body, controls, QueryFilter::default(), h);
            world.step_fixed();
            let body = &world.bodies[body];
            let (at, up) = (body.translation(), (body.rotation() * Vector::Y).y);
            let went = -at.z * self.way;
            if top.is_none() && went > 9.0 && up > 0.5 && at.y > self.high {
                top = Some(-body.linvel().z * self.way);
            }
            if went > 45.0 {
                return (top, up > 0.95);
            }
        }
        (top, false)
    }
}

/// From standing and at speed, however long the vehicle is, with a fifth of
/// a wheel of room below its hull. It needs no help while it is in the air.
#[test]
fn tracks_climb_steps_as_high_as_their_wheels() {
    for gravity in [1.0, 2.04] {
        for rate in [20.0, 60.0] {
            for room in [0.6, 2.0, 10.0] {
                for (long, below) in [(3.0, 0.2), (3.0, 0.5), (5.0, 0.2), (9.0, 0.5)] {
                    for high in [0.5, 1.0] {
                        for (way, helped_in_air) in [(1.0, true), (-1.0, true), (1.0, false)] {
                            let how = format!("{gravity} {rate} {room} {long} {below} {high}");
                            let (top, down) = Cart {
                                rate,
                                gravity,
                                high,
                                room,
                                below,
                                long,
                                climbs: 1.0,
                                helped_in_air,
                                way,
                            }
                            .run();
                            assert!(
                                top.is_some_and(|v| v > 5.0),
                                "{how} {way} {helped_in_air}: {top:?}"
                            );
                            assert!(down, "{how} {way} {helped_in_air}");
                        }
                    }
                }
            }
        }
    }
}

#[test]
fn how_high_tracks_climb_is_the_games_choice() {
    let climb = |climbs, high| {
        Cart {
            rate: 60.0,
            gravity: 1.0,
            high,
            room: 2.0,
            below: 0.5,
            long: 5.0,
            climbs,
            helped_in_air: true,
            way: 1.0,
        }
        .run()
        .0
    };
    assert_eq!(climb(0.0, 1.0), None);
    assert_eq!(climb(1.0, 2.0), None);
}

/// The belt goes along slopes with the wheels, and only steps lift it.
#[test]
fn a_belt_changes_nothing_on_slopes() {
    let drive = |climbs| {
        let mut t = Test::new(tank());
        t.vehicle.setup.track_climb = climbs;
        for (along, turn) in [(-20.0, 0.35), (-40.0, -0.2)] {
            t.world.insert(
                RigidBodyBuilder::fixed()
                    .translation(Vector::new(0.0, 0.0, along))
                    .rotation(Vector::X * turn),
                ColliderBuilder::cuboid(10.0, 0.05, 9.0),
            );
        }
        t.run(Controls::tracks(0.4, 0.4, 0.0), 360);
        (t.at(), t.vehicle.state.speed)
    };
    let ((with, fast), (without, as_fast)) = (drive(1.0), drive(0.0));
    assert!(with.z < -30.0, "{with}");
    assert!((with - without).length() < 1.0, "{with} {without}");
    assert!((fast - as_fast).abs() < 0.5, "{fast} {as_fast}");
}

/// What is on a vehicle: a box above it, or behind it.
#[derive(Clone, Copy, Debug, PartialEq)]
enum With {
    Nothing,
    /// Part of its own body.
    Inside(f32),
    /// On a joint that lets it move along or around these axes, but no further
    /// than `limits`, driven by a motor to `target`.
    On {
        mass: f32,
        joint: JointAxesMask,
        limits: Option<[f32; 2]>,
        target: Option<f32>,
    },
}

const HEAD: Vector = Vector::new(0.0, 1.1, 0.0);

fn fixed(mass: f32) -> With {
    With::On {
        mass,
        joint: JointAxesMask::LOCKED_FIXED_AXES,
        limits: None,
        target: None,
    }
}

fn slider(mass: f32, limits: [f32; 2], target: Option<f32>) -> With {
    With::On {
        mass,
        joint: JointAxesMask::LOCKED_PRISMATIC_AXES,
        limits: Some(limits),
        target,
    }
}

/// A light car with a load, in a world of `rate` steps a second.
struct Loaded {
    world: PhysicsWorld,
    body: RigidBodyHandle,
    head: Option<RigidBodyHandle>,
    joint: Option<ImpulseJointHandle>,
    car: Vehicle,
    /// Full throttle.
    go: Controls,
    h: f32,
}

impl Loaded {
    fn new(with: With, rate: f32, speed: f32) -> Self {
        let h = 1.0 / rate;
        let mut config = WorldConfig::default();
        config.step.fixed_dt = h;
        let mut world = PhysicsWorld::new(config).unwrap();
        world.insert(
            RigidBodyBuilder::fixed().translation(Vector::new(0.0, -0.5, 0.0)),
            ColliderBuilder::cuboid(50.0, 0.5, 200.0),
        );
        let at = Vector::new(0.0, 1.0, 8.0);
        let body = |at| {
            RigidBodyBuilder::dynamic()
                .translation(at)
                .gravity_scale(2.0)
                .linvel(Vector::NEG_Z * speed)
        };
        let hull = ColliderBuilder::cuboid(1.5, 0.5, 2.5).mass(15.0);
        let hull = world.insert(body(at), hull).0;
        let cube = ColliderBuilder::cuboid(0.5, 0.5, 0.5);
        let (mut head, mut joined) = (None, None);
        match with {
            With::Nothing => {}
            With::Inside(mass) => {
                let raw = world.raw_mut();
                let cube = cube.translation(HEAD).mass(mass);
                raw.colliders
                    .insert_with_parent(cube, hull, &mut raw.bodies);
            }
            With::On {
                mass,
                joint,
                limits,
                target,
            } => {
                let on = world.insert(body(at + HEAD), cube.mass(mass)).0;
                let up = Rotation::from_rotation_arc(Vector::X, Vector::Y);
                let free = match joint {
                    JointAxesMask::LOCKED_REVOLUTE_AXES => JointAxis::AngX,
                    _ => JointAxis::LinX,
                };
                let mut joint = GenericJoint::new(joint);
                joint.set_local_frame1(Pose::from_parts(HEAD, up));
                joint.set_local_frame2(Pose::from_parts(Vector::ZERO, up));
                joint.set_contacts_enabled(false);
                if let Some(limits) = limits {
                    joint.set_limits(free, limits);
                }
                if let Some(target) = target {
                    joint.set_motor_position(JointAxis::LinX, target, 400.0, 40.0);
                }
                joined = Some(world.raw_mut().insert_impulse_joint(hull, on, joint));
                head = Some(on);
            }
        }
        let wheels = [(-1.5, -2.0), (1.5, -2.0), (-1.5, 2.0), (1.5, 2.0)];
        let wheels = wheels.map(|(x, z)| Wheel {
            at: Vector::new(x, -0.5, z),
            radius: 0.5,
            width: 0.5,
            travel: 0.6,
            ..Wheel::default()
        });
        let setup = Setup {
            acceleration: 10.0,
            top_speed: 30.0,
            ..Setup::default()
        };
        Self {
            world,
            body: hull,
            head,
            joint: joined,
            car: Vehicle::new(setup, wheels.into()),
            go: Controls::wheels(1.0, 0.0, 0.0),
            h,
        }
    }

    fn step(&mut self, controls: Controls) {
        let filter = QueryFilter::default();
        self.car
            .drive(&mut self.world, self.body, controls, filter, self.h);
        self.world.step_fixed();
    }

    fn run(&mut self, controls: Controls, seconds: f32) {
        for _ in 0..(seconds / self.h).round() as u32 {
            self.step(controls);
        }
    }

    fn body(&self) -> &RigidBody {
        &self.world.bodies[self.body]
    }

    /// Drives on for 2 seconds and says how slow it was at its slowest, and how
    /// fast it is then.
    fn slowest(&mut self, mut each: impl FnMut(&mut Self, f32)) -> (f32, f32) {
        let mut slowest = f32::MAX;
        for i in 0..(2.0 / self.h) as u32 {
            each(self, i as f32 * self.h);
            self.step(self.go);
            slowest = slowest.min(-self.body().linvel().z);
        }
        (slowest, -self.body().linvel().z)
    }

    /// Five road wheels a side, driven as two tracks.
    fn put_on_tracks(&mut self) {
        let wheels = (0..10).map(|i| Wheel {
            at: Vector::new([-1.5, 1.5][i % 2], -0.5, (i / 2) as f32 - 2.0),
            radius: 0.5,
            width: 0.5,
            travel: 0.6,
            ..Wheel::default()
        });
        self.car = Vehicle::new(self.car.setup, wheels.collect());
        self.go = Controls::tracks(1.0, 1.0, 0.0);
    }

    fn add_step(&mut self, high: f32) {
        self.world.insert(
            RigidBodyBuilder::fixed().translation(Vector::new(0.0, high / 2.0, -51.0)),
            ColliderBuilder::cuboid(10.0, high / 2.0, 50.0),
        );
    }
}

/// What is joined to it is carried and pulled as if it were part of it.
#[test]
fn a_load_on_a_joint_climbs_steps_like_one_inside() {
    for rate in [20.0, 60.0] {
        for high in [0.0, 0.3, 0.5] {
            for speed in [5.0, 7.8, 10.0] {
                let run = |with| {
                    let mut t = Loaded::new(with, rate, speed);
                    if high > 0.0 {
                        t.add_step(high);
                    }
                    t.slowest(|_, _| {})
                };
                let inside = run(With::Inside(8.0));
                for with in [
                    With::Nothing,
                    fixed(1.0),
                    fixed(8.0),
                    slider(8.0, [0.0, 0.0], None),
                    slider(8.0, [0.0, 2.0], None),
                    slider(8.0, [0.0, 2.0], Some(1.0)),
                ] {
                    let (slowest, end) = run(with);
                    let what = format!("{rate} {high} {speed} {with:?}: {slowest} {end}");
                    assert!(slowest > speed * 0.9, "{what}");
                    assert!((end - inside.1).abs() < 1.0, "{what} {inside:?}");
                }
            }
        }
    }
}

/// Its springs carry the load, however heavy, and it stands still.
#[test]
fn a_load_on_a_joint_presses_on_the_springs_no_more_than_one_inside() {
    for rate in [20.0, 60.0] {
        let run = |with| {
            let mut t = Loaded::new(with, rate, 0.0);
            t.run(Controls::wheels(0.0, 0.0, 1.0), 4.0);
            let at = t.body().translation();
            t.run(Controls::wheels(0.0, 0.0, 1.0), 1.0);
            assert_eq!(t.body().translation(), at, "it sleeps: {with:?}");
            at.y
        };
        let alone = run(With::Nothing);
        for mass in [8.0, 75.0] {
            for with in [
                With::Inside(mass),
                fixed(mass),
                slider(mass, [0.0, 2.0], None),
            ] {
                let high = run(with);
                assert!(
                    (high - alone).abs() < 0.02,
                    "{rate} {with:?}: {high} {alone}"
                );
            }
        }
        let held = run(slider(15.0, [0.0, 2.0], Some(1.0)));
        assert!((held - alone).abs() < 0.05, "{rate}: {held} {alone}");
    }
}

/// It holds while the joint moves the load, also on a step.
#[test]
fn a_load_that_moves_does_not_stop_it() {
    for rate in [20.0, 60.0] {
        let mut t = Loaded::new(slider(8.0, [0.0, 3.0], Some(0.0)), rate, 7.8);
        t.add_step(0.5);
        let mut far = 0.0_f32;
        let (slowest, end) = t.slowest(|t, now| {
            let target = if now % 1.0 < 0.5 { 2.0 } else { 0.0 };
            let joint = t.joint.unwrap();
            let joint = t.world.raw_mut().impulse_joints.get_mut(joint, true);
            let joint = &mut joint.unwrap().data;
            joint.set_motor_position(JointAxis::LinX, target, 400.0, 40.0);
            let head = t.world.bodies[t.head.unwrap()].translation();
            far = far.max((head - t.body().translation()).length());
        });
        assert!(far > 2.5, "it goes up: {far}");
        assert!(slowest > 7.0 && end > 15.0, "{rate}: {slowest} {end}");
        let up = t.body().rotation() * Vector::Y;
        assert!(up.y > 0.95, "{up}");
    }
}

/// A hitch pulls a trailer, but doesn't carry it stiffly.
#[test]
fn a_trailer_follows_round_a_bend() {
    for rate in [20.0, 60.0] {
        let mut t = Loaded::new(With::Nothing, rate, 0.0);
        for wheel in &mut t.car.wheels[..2] {
            wheel.steers = 30.0;
        }
        let trailer = t.world.insert(
            RigidBodyBuilder::dynamic()
                .translation(Vector::new(0.0, 1.0, 14.5))
                .gravity_scale(2.0),
            ColliderBuilder::cuboid(1.5, 0.5, 2.5).mass(15.0),
        );
        let hitch = SphericalJointBuilder::new()
            .local_anchor1(Vector::new(0.0, 0.0, 3.2))
            .local_anchor2(Vector::new(0.0, 0.0, -3.3));
        let raw = t.world.raw_mut();
        raw.insert_impulse_joint(t.body, trailer.0, hitch.build());
        // Its own two wheels, a little behind its middle.
        let wheels = [-1.5, 1.5].map(|x| Wheel {
            at: Vector::new(x, -0.5, 0.5),
            radius: 0.5,
            drives: false,
            ..Wheel::default()
        });
        let mut axle = Vehicle::new(Setup::default(), wheels.into());
        let mut run = |t: &mut Loaded, controls, seconds: f32| {
            for _ in 0..(seconds * rate) as u32 {
                let (free, all) = (Controls::wheels(0.0, 0.0, 0.0), QueryFilter::default());
                axle.drive(&mut t.world, trailer.0, free, all, t.h);
                t.step(controls);
            }
        };
        run(&mut t, Controls::wheels(0.0, 0.0, 0.0), 1.0);
        run(&mut t, Controls::wheels(1.0, 0.0, 0.0), 1.0);
        let speed = t.car.state.speed;
        assert!((7.0..10.5).contains(&speed), "{speed}");
        run(&mut t, Controls::wheels(0.2, 0.4, 0.0), 1.0);
        let ahead = |body: &RigidBody| body.rotation() * Vector::NEG_Z;
        let (car, behind) = (t.body(), &t.world.bodies[trailer.0]);
        let bend = ahead(car).angle_between(ahead(behind));
        assert!((0.1..1.2).contains(&bend), "{rate}: it bends by {bend}");
        for body in [car, behind] {
            assert!((body.rotation() * Vector::Y).y > 0.95);
        }
    }
}

/// A hinge held still carries like any other joint, on wheels and on tracks,
/// and what lies on its side is righted with its load.
#[test]
fn a_load_on_a_hinge_is_carried_on_wheels_and_on_tracks() {
    let hinge = |mass| With::On {
        mass,
        joint: JointAxesMask::LOCKED_REVOLUTE_AXES,
        limits: Some([0.0, 0.0]),
        target: None,
    };
    let run = |with, tracks: bool, high: f32| {
        let mut t = Loaded::new(with, 20.0, 7.8);
        if high > 0.0 {
            t.add_step(high);
        }
        if tracks {
            t.put_on_tracks();
        }
        t.slowest(|_, _| {})
    };
    for tracks in [false, true] {
        for high in [0.0, 0.5] {
            let inside = run(With::Inside(8.0), tracks, high);
            for with in [hinge(8.0), slider(8.0, [0.0, 0.0], None), fixed(8.0)] {
                let on = run(with, tracks, high);
                let what = format!("{tracks} {high} {with:?}: {on:?} {inside:?}");
                assert!(on.0 > 7.0 && (on.1 - inside.1).abs() < 0.5, "{what}");
            }
        }
    }
    // Laid on its side: how upright it is after each half second.
    let rights = |with, over: f32| {
        let mut t = Loaded::new(with, 20.0, 0.0);
        let still = Controls::wheels(0.0, 0.0, 0.0);
        t.run(still, 1.0);
        let on_side = Rotation::from_rotation_z(over);
        for body in [Some(t.body), t.head].into_iter().flatten() {
            let body = &mut t.world.raw_mut().bodies[body];
            let at = on_side * (body.translation() - Vector::Y) + Vector::Y * 2.5;
            body.set_position(Pose::from_parts(at, on_side * *body.rotation()), true);
        }
        [0; 6].map(|_| {
            t.run(still, 0.5);
            (t.body().rotation() * Vector::Y).y
        })
    };
    // One gets up, the other is too heavy at the top and falls over: then only
    // its way to there is the same.
    for (mass, over, count) in [(8.0, 1.2, 6), (30.0, 1.0, 2)] {
        let inside = rights(With::Inside(mass), over);
        for with in [hinge(mass), fixed(mass)] {
            let on = rights(with, over);
            let mut both = on.iter().zip(&inside).take(count);
            let near = both.all(|(a, b)| (a - b).abs() < 0.2);
            assert!(near, "{with:?}: {on:?} {inside:?}");
        }
    }
}

/// A car with wheels of radius 1 at full throttle, before a step as high as
/// that and 2 deep. Its hull is `clear` of the ground.
struct Edge {
    room: f32,
    clear: f32,
    high: f32,
    rate: f32,
}

impl Edge {
    /// How fast it comes to the step, how slow it gets in the second after, and
    /// how far its nose goes up in degrees.
    fn run(self) -> (f32, f32, f32) {
        let h = 1.0 / self.rate;
        let mut config = WorldConfig::default();
        config.step.fixed_dt = h;
        let mut world = PhysicsWorld::new(config).unwrap();
        for (at, high, deep) in [(0.0, 0.0, 200.0), (-1.0, self.high, 1.0)] {
            world.insert(
                RigidBodyBuilder::fixed().translation(Vector::new(0.0, high - 5.0, at)),
                ColliderBuilder::cuboid(10.0, 5.0, deep),
            );
        }
        let hub = 0.5 - self.clear;
        let start = Vector::new(0.0, 1.0 - hub, self.room + 3.0);
        let hull = ColliderBuilder::cuboid(1.5, 0.5, 2.5).mass(23.0);
        let body = RigidBodyBuilder::dynamic().translation(start);
        let (body, _) = world.insert(body.gravity_scale(2.04), hull);
        let wheels = [(-2.0, -2.0), (2.0, -2.0), (-2.0, 2.0), (2.0, 2.0)].map(|(x, z)| Wheel {
            at: Vector::new(x, hub, z),
            radius: 1.0,
            width: 0.5,
            travel: 0.6,
            ..Wheel::default()
        });
        let setup = Setup {
            acceleration: 13.3,
            top_speed: 30.0,
            ..Setup::default()
        };
        let mut car = Vehicle::new(setup, wheels.into());
        let (mut came, mut least, mut most) = (None, f32::MAX, 0.0_f32);
        let mut left = self.rate as u32;
        for i in 0..(self.rate * 10.0) as u32 {
            let controls = if i < self.rate as u32 {
                Controls::wheels(0.0, 0.0, 1.0)
            } else {
                Controls::wheels(1.0, 0.0, 0.0)
            };
            car.drive(&mut world, body, controls, QueryFilter::default(), h);
            world.step_fixed();
            let body = &world.bodies[body];
            let speed = -body.linvel().z;
            if came.is_none() && body.translation().z <= 3.0 {
                came = Some(speed);
            }
            if came.is_some() {
                least = least.min(speed);
                let nose = (body.rotation() * Vector::NEG_Z).y;
                most = most.max(nose.asin().to_degrees());
                left -= 1;
                if left == 0 {
                    break;
                }
            }
        }
        (came.expect("it comes to the step"), least, most)
    }
}

/// Wherever it is on the tick before, and it goes up about as steeply as its
/// wheels stand: 14 degrees, and what it leans back while it gets faster.
#[test]
fn a_step_as_high_as_the_radius_of_its_wheels_never_stops_it() {
    for rate in [20.0, 30.0, 60.0] {
        for clear in [0.8, 1.4] {
            for i in 0..60 {
                let room = 0.5 + i as f32 * 0.13;
                let (came, least, most) = Edge {
                    room,
                    clear,
                    high: 1.0,
                    rate,
                }
                .run();
                let how = format!("{rate} {clear} {room}: {came} {least} {most}");
                assert!(least > came * 0.95, "{how}");
                assert!((12.0..20.0).contains(&most), "{how}");
            }
        }
    }
}

/// What its wheels can't climb stops its hull.
#[test]
fn a_step_higher_than_its_wheels_climb_stops_it() {
    for rate in [20.0, 60.0] {
        for i in 0..10 {
            let room = 2.0 + i as f32 * 0.13;
            let (_, least, _) = Edge {
                room,
                clear: 0.8,
                high: 2.2,
                rate,
            }
            .run();
            assert!(least < 0.5, "{rate} {room}: {least}");
        }
    }
}

/// A light car with wheels of radius 0.5 at full throttle up 8 stairs, each
/// `high` and `deep`. Its hull is `clear` of the ground.
struct Flight {
    rate: f32,
    gravity: f32,
    room: f32,
    high: f32,
    deep: f32,
    clear: f32,
    mass: f32,
}

impl Flight {
    /// How fast it comes, how slow it gets on the stairs, how fast it is at
    /// their end, and how far its nose goes up in degrees.
    fn run(self) -> (f32, f32, f32, f32) {
        let h = 1.0 / self.rate;
        let mut config = WorldConfig::default();
        config.step.fixed_dt = h;
        let mut world = PhysicsWorld::new(config).unwrap();
        world.insert(
            RigidBodyBuilder::fixed().translation(Vector::new(0.0, -0.5, 0.0)),
            ColliderBuilder::cuboid(10.0, 0.5, 200.0),
        );
        for i in 0..8 {
            let half = (i + 1) as f32 * self.high / 2.0;
            let deep = if i == 7 { 100.0 } else { self.deep };
            let at = -(i as f32) * self.deep - deep / 2.0;
            world.insert(
                RigidBodyBuilder::fixed().translation(Vector::new(0.0, half, at)),
                ColliderBuilder::cuboid(10.0, half, deep / 2.0),
            );
        }
        let hull = ColliderBuilder::cuboid(0.5, 0.25, 2.5)
            .translation(Vector::Y * (self.clear - 0.25))
            .mass(self.mass);
        let start = Vector::new(0.0, 0.5, 2.5 + self.room);
        let body = RigidBodyBuilder::dynamic().translation(start);
        let (body, _) = world.insert(body.gravity_scale(self.gravity), hull);
        let wheels = [(-1.0, -2.0), (1.0, -2.0), (-1.0, 2.0), (1.0, 2.0)].map(|(x, z)| Wheel {
            at: Vector::new(x, 0.0, z),
            radius: 0.5,
            width: 0.5,
            travel: 0.25,
            spring: 2.01,
            damping: 0.7,
            ..Wheel::default()
        });
        let setup = Setup {
            acceleration: 13.3,
            top_speed: 30.0,
            ..Setup::default()
        };
        let mut car = Vehicle::new(setup, wheels.into());
        let (mut came, mut least, mut most) = (0.0, f32::MAX, 0.0_f32);
        for _ in 0..(self.rate * 20.0) as u32 {
            let controls = Controls::wheels(1.0, 0.0, 0.0);
            car.drive(&mut world, body, controls, QueryFilter::default(), h);
            world.step_fixed();
            let body = &world.bodies[body];
            let (at, speed) = (body.translation().z, -body.linvel().z);
            if at > 2.5 {
                came = speed;
                continue;
            }
            least = least.min(speed);
            let nose = (body.rotation() * Vector::NEG_Z).y;
            most = most.max(nose.asin().to_degrees());
            if at < -8.0 * self.deep - 3.0 {
                return (came, least, speed, most);
            }
        }
        (came, least, 0.0, most)
    }
}

/// Its hull never meets the next stair, wherever it is on the tick before,
/// as long as it is not lower than the stair.
#[test]
fn stairs_never_stop_it() {
    for (high, clear) in [(0.2, 0.25), (0.35, 0.4), (0.5, 0.5), (0.5, 0.8)] {
        for deep in [1.0_f32, 1.5, 2.5, 4.0] {
            // As steep as its wheels stand, and what it leans back.
            let slope = (high / deep).atan().to_degrees().max(7.0) + 10.0;
            for (gravity, mass) in [(1.0, 7.0), (2.04, 40.0)] {
                for rate in [20.0, 30.0, 60.0] {
                    for i in 0..8 {
                        let flight = Flight {
                            rate,
                            gravity,
                            room: 0.2 + i as f32 * 0.47,
                            high,
                            deep,
                            clear,
                            mass,
                        };
                        let how = format!("{high} {clear} {deep} {mass} {rate} {i}");
                        let (came, least, end, most) = flight.run();
                        let how = format!("{how}: {came} {least} {end} {most}");
                        assert!(least > came * 0.95 && end > came, "{how}");
                        assert!(most < slope, "{how}");
                    }
                }
            }
        }
    }
}

/// A car without a drive on stairs of `high` and `deep` that go up ahead of
/// it, or on a slope as steep.
struct Coasts {
    rate: f32,
    high: f32,
    deep: f32,
    slope: bool,
    /// How far up its middle is, along the ground.
    up: f32,
}

impl Coasts {
    /// Stands on its brakes until it sleeps, and then goes at `speed` with
    /// `brake` for so many seconds. How far it is back down after that, how
    /// fast it goes then, and how high it was at most over where it stood.
    fn run(self, brake: f32, speed: f32, seconds: f32) -> (f32, f32, f32) {
        let h = 1.0 / self.rate;
        let mut config = WorldConfig::default();
        config.step.fixed_dt = h;
        let mut world = PhysicsWorld::new(config).unwrap();
        world.insert(
            RigidBodyBuilder::fixed().translation(Vector::new(0.0, -0.5, 100.0)),
            ColliderBuilder::cuboid(10.0, 0.5, 100.0),
        );
        let lean = (self.high / self.deep).atan();
        if self.slope {
            let turn = Rotation::from_rotation_x(lean);
            let at = turn * Vector::new(0.0, -0.5, -30.0);
            world.insert(
                RigidBodyBuilder::fixed().pose(Pose::from_parts(at, turn)),
                ColliderBuilder::cuboid(10.0, 0.5, 30.0),
            );
        } else {
            for i in 0..(50.0 / self.deep) as i32 {
                let half = (i + 1) as f32 * self.high / 2.0;
                let at = Vector::new(0.0, half, -(i as f32 + 0.5) * self.deep);
                world.insert(
                    RigidBodyBuilder::fixed().translation(at),
                    ColliderBuilder::cuboid(10.0, half, self.deep / 2.0),
                );
            }
        }
        let at = Vector::new(0.0, (self.up + 0.5) * lean.tan() + 0.6, -self.up);
        let hull = ColliderBuilder::cuboid(0.9, 0.25, 2.2)
            .translation(Vector::Y * 0.75)
            .mass(20.0);
        let pose = Pose::from_parts(at, Rotation::from_rotation_x(lean));
        let (body, _) = world.insert(RigidBodyBuilder::dynamic().pose(pose), hull);
        let wheels = [(-1.0, -2.0), (1.0, -2.0), (-1.0, 2.0), (1.0, 2.0)].map(|(x, z)| Wheel {
            at: Vector::new(x, 0.0, z),
            radius: 0.5,
            width: 0.4,
            travel: 0.1,
            ..Wheel::default()
        });
        let mut car = Vehicle::new(Setup::default(), wheels.into());
        let mut go = |world: &mut PhysicsWorld, brake| {
            let controls = Controls::wheels(0.0, 0.0, brake);
            car.drive(world, body, controls, QueryFilter::default(), h);
            world.step_fixed();
            world.bodies[body].translation()
        };
        let mut from = at;
        for _ in 0..(self.rate * 5.0) as u32 {
            from = go(&mut world, 1.0);
        }
        if speed != 0.0 {
            let ahead = world.bodies[body].rotation() * Vector::NEG_Z;
            world.bodies[body].set_linvel(ahead * speed, true);
        }
        let (mut at, mut most) = (from, 0.0_f32);
        for _ in 0..(self.rate * seconds) as u32 {
            at = go(&mut world, brake);
            most = most.max(at.y - from.y);
        }
        (at.z - from.z, world.bodies[body].linvel().length(), most)
    }
}

/// A wheel on an edge is pushed along the line from there to its middle, so
/// stairs are a slope for a car that rolls freely.
#[test]
fn it_rolls_down_stairs_as_down_a_slope() {
    for rate in [20.0, 60.0, 120.0] {
        for (high, deep) in [(0.125, 0.25), (0.25, 0.5), (0.5, 1.0), (0.5, 0.75)] {
            let coasts = |slope, i| Coasts {
                rate,
                high,
                deep,
                slope,
                up: 25.0 + deep * i as f32 / 8.0,
            };
            let (far, ..) = coasts(true, 0).run(0.0, 0.0, 3.0);
            // On large steps it may stand with all its wheels on flat ground,
            // and it falls from edge to edge.
            let (least, all) = if deep < 0.3 { (far * 0.6, 8) } else { (2.5, 6) };
            let mut rolled = 0;
            for i in 0..8 {
                let how = format!("{rate} {high} {deep} {i} {far}");
                let (down, speed, _) = coasts(false, i).run(0.0, 0.0, 3.0);
                rolled += u32::from(down > least && speed > 1.0);
                assert!(down > -0.05, "{how}: {down}");
                let (down, ..) = coasts(false, i).run(1.0, 0.0, 3.0);
                assert!(down.abs() < 0.1, "{how}: {down}");
            }
            assert!(rolled >= all, "{rate} {high} {deep}: {rolled}");
        }
    }
}

/// Coasting up takes it no higher than its speed is worth.
#[test]
fn it_coasts_up_small_stairs_no_higher_than_up_a_slope() {
    for rate in [60.0, 120.0] {
        for (high, deep) in [(0.125, 0.25), (0.25, 0.5)] {
            for i in 0..8 {
                let coasts = Coasts {
                    rate,
                    high,
                    deep,
                    slope: false,
                    up: 10.0 + deep * i as f32 / 8.0,
                };
                let (_, _, most) = coasts.run(0.0, 6.0, 2.0);
                let worth = 6.0 * 6.0 / (2.0 * 9.81);
                let how = format!("{rate} {high} {deep} {i}: {most} {worth}");
                assert!(most > worth * 0.3 && most < worth * 1.3, "{how}");
            }
        }
    }
}

/// A car with a third row of wheels in the middle.
fn six() -> Vehicle {
    let mut six = car();
    for x in [-1.2, 1.2] {
        six.wheels.push(Wheel {
            at: Vector::new(x, -0.4, 0.0),
            ..Wheel::default()
        });
    }
    six
}

/// The same with tyres that give sideways.
fn soft(mut vehicle: Vehicle, slip_angle: f32) -> Vehicle {
    for w in &mut vehicle.wheels {
        w.slip_angle = slip_angle;
    }
    vehicle
}

/// Full throttle and full lock for 4 seconds: how much faster it got, and how
/// far it turned, in degrees.
fn turns(mut vehicle: Vehicle, shared_grip: f32, brake: f32) -> (f32, f32) {
    vehicle.setup.shared_grip = shared_grip;
    vehicle.setup.acceleration = 12.0;
    vehicle.setup.braking = 16.0;
    let mut test = Test::new(vehicle);
    let start = Vector::new(0.0, 0.0, -10.0);
    test.world.bodies[test.body].set_linvel(start, true);
    let mut turned = 0.0;
    let throttle = 1.0 - brake;
    for _ in 0..240 {
        let before = test.heading();
        test.run(Controls::wheels(throttle, 1.0, brake), 1);
        turned += (test.heading() - before + 540.0).rem_euclid(360.0) - 180.0;
    }
    assert!(test.is_upright());
    (test.body().linvel().length() - 10.0, turned)
}

#[test]
fn six_wheels_keep_their_drive_in_a_turn_where_grip_is_not_shared() {
    let [shared, half, apart] = [1.0, 0.5, 0.0].map(|shared| turns(six(), shared, 0.0));
    let four = turns(car(), 0.0, 0.0);
    let text = format!("{shared:?} {half:?} {apart:?}, with four {four:?}");
    // It gets about as fast as with four wheels, which all roll.
    assert!((apart.0 / four.0 - 1.0).abs() < 0.1, "{text}");
    assert!(shared.0 < apart.0 * 0.7, "{text}");
    assert!((shared.0..apart.0).contains(&half.0), "{text}");
    // And still turns.
    assert!(apart.1 > shared.1 * 0.7, "{text}");
    // Brakes work as well in a turn as straight ahead.
    let brakes = [1.0, 0.0].map(|shared| turns(six(), shared, 1.0));
    assert!(brakes[1].0 < -9.9, "{brakes:?}");
}

#[test]
fn shared_grip_changes_nothing_straight_ahead() {
    let goes = |shared_grip| {
        let mut vehicle = car();
        vehicle.setup.shared_grip = shared_grip;
        let mut test = Test::new(vehicle);
        test.run(Controls::wheels(1.0, 0.0, 0.0), 120);
        test.run(Controls::wheels(0.0, 0.0, 1.0), 30);
        test.at().z
    };
    let (shared, apart) = (goes(1.0), goes(0.0));
    assert!((shared - apart).abs() < 0.01, "{shared} {apart}");
    assert_eq!(
        goes(f32::NAN),
        apart,
        "nonsense is the nearest that makes sense"
    );
}

#[test]
fn three_rows_turn_better_with_tyres_that_give() {
    let after = |angle| turns(soft(six(), angle), 0.0, 0.0);
    let all @ [stiff, some, more] = [0.0, 3.0, 6.0].map(after);
    assert!(some.1 > stiff.1 * 1.5 && more.1 > some.1, "{all:?}");
    // It costs no speed.
    assert!(more.0 > stiff.0 * 0.9, "{all:?}");
}

#[test]
fn tyres_that_give_hold_as_well_where_it_stands() {
    let creeps = |angle| {
        let mut test = Test::new(soft(car(), angle));
        // Pulled to its side, as on a slope of 20 degrees.
        let weight = test.body().mass() * 9.81 * 20f32.to_radians().tan();
        let from = test.at();
        test.world.bodies[test.body].add_force(Vector::X * weight, true);
        test.run(Controls::wheels(0.0, 0.0, 1.0), 300);
        (test.at() - from).length()
    };
    let (stiff, gives) = (creeps(0.0), creeps(8.0));
    assert!(
        (gives - stiff).abs() < 0.005 && gives < 0.05,
        "{stiff} {gives}"
    );
}

#[test]
fn tyres_that_give_roll_askew_under_a_push_to_the_side() {
    // Half of what its grip of 1.2 holds.
    let askew = |angle: f32| {
        let mut test = Test::new(soft(car(), angle));
        test.world.bodies[test.body].set_linvel(Vector::NEG_Z * 10.0, true);
        let push = test.body().mass() * 9.81 * 0.6;
        test.world.bodies[test.body].add_force(Vector::X * push, true);
        test.run(Controls::wheels(0.2, 0.0, 0.0), 120);
        let (turn, goes) = (*test.body().rotation(), test.body().linvel());
        let own = turn.inverse() * goes;
        own.x.atan2(-own.z).to_degrees()
    };
    let stiff = askew(0.0);
    for angle in [4.0, 8.0] {
        let more = askew(angle) - stiff;
        assert!((more / angle - 0.5).abs() < 0.05, "{more} of {angle}");
    }
}

#[test]
fn load_grip_says_how_a_heavy_front_turns_it() {
    let turned = |load_grip: f32, ahead: f32| {
        let mut vehicle = soft(six(), 3.0);
        vehicle.setup.load_grip = load_grip;
        vehicle.setup.shared_grip = 0.0;
        vehicle.setup.acceleration = 12.0;
        let mut test = Test::new(vehicle);
        // A load of a third of its own weight, on the middle or ahead of it.
        let load = ColliderBuilder::cuboid(0.3, 0.1, 0.3)
            .mass(1000.0)
            .translation(Vector::NEG_Z * ahead);
        let world = test.world.raw_mut();
        world
            .colliders
            .insert_with_parent(load, test.body, &mut world.bodies);
        test.run(Controls::wheels(0.0, 0.0, 1.0), 30);
        test.world.bodies[test.body].set_linvel(Vector::NEG_Z * 10.0, true);
        let mut turned = 0.0;
        for _ in 0..240 {
            let before = test.heading();
            test.run(Controls::wheels(1.0, 1.0, 0.0), 1);
            turned += (test.heading() - before + 540.0).rem_euclid(360.0) - 180.0;
        }
        assert!(test.is_upright());
        turned
    };
    let changes = |load_grip| turned(load_grip, 1.2) / turned(load_grip, 0.0);
    // A heavy front turns it further where that holds more, and less far where
    // it holds no more than the others.
    let all @ [by_load, some, even] = [1.0, 0.6, 0.0].map(changes);
    assert!(by_load > 1.1 && even < 0.9, "{all:?}");
    assert!((some - 1.0).abs() < 0.1, "{all:?}");
}

#[test]
fn wheels_weigh_what_they_should_where_they_are() {
    let mut world = PhysicsWorld::default();
    let body = world.insert_body(RigidBodyBuilder::dynamic());
    world.insert_collider(
        ColliderBuilder::cuboid(0.9, 0.35, 1.9).mass(100.0),
        Some(body),
    );
    let wheel = |x, mass| Wheel {
        at: Vector::new(x, 0.0, -2.0),
        mass,
        ..Wheel::default()
    };
    let car = |mass| Vehicle::new(Setup::default(), vec![wheel(-3.0, mass), wheel(3.0, mass)]);
    assert_eq!(car(0.0).weight().mass(), 0.0);
    assert_eq!(car(f32::NAN).weight().mass(), 0.0);
    let mut turns = Vec::new();
    for mass in [0.0, 50.0] {
        let raw = world.raw_mut();
        let body = &mut raw.bodies[body];
        body.set_additional_mass_properties(car(mass).weight(), true);
        body.recompute_mass_properties_from_colliders(&raw.colliders);
        let own = body.mass_properties().local_mprops;
        assert!((own.mass() - (100.0 + 2.0 * mass)).abs() < 1e-2);
        assert!((own.local_com.z + 2.0 * mass / (50.0 + mass) * 1.0).abs() < 1e-3);
        let inertia = own.reconstruct_inertia_matrix();
        turns.push(inertia.y_axis.y);
    }
    // Two of 50 that are 3 away, and 1 along from the middle of it all.
    let more = turns[1] - turns[0];
    assert!((more - (900.0 + 200.0)).abs() < 10.0, "{more}");
}

/// A car that leaves a ledge nose down keeps its spin where the game wants no
/// help, and what lies on its side stays there. How far it may tip on the
/// ground has no part in it.
#[test]
fn righting_is_the_games_choice() {
    let up = |t: &Test| (t.body().rotation() * Vector::Y).y;
    let car = |tipping, righting| {
        let mut vehicle = car();
        vehicle.setup.tipping = tipping;
        vehicle.setup.righting = righting;
        Test::new(vehicle)
    };
    let still = Controls::wheels(0.0, 0.0, 0.0);
    for tipping in [0.0, 0.4, 1.0] {
        let flies = |righting| {
            let mut t = car(tipping, righting);
            let spin = Vector::new(-0.9, 0.0, 0.0);
            let body = &mut t.world.raw_mut().bodies[t.body];
            body.set_translation(Vector::new(0.0, 60.0, 0.0), true);
            body.set_linvel(Vector::new(0.0, 0.0, -18.0), true);
            body.set_angvel(spin, true);
            t.run(still, 120);
            (up(&t), (t.body().angvel() - spin).length())
        };
        let (free, helped) = (flies(0.0), flies(0.6));
        assert!(free.0 < 0.0 && free.1 < 0.1, "{tipping}: {free:?}");
        assert!(helped.0 > 0.7, "{tipping}: {helped:?}");

        let on_side = |righting| {
            let mut t = car(tipping, righting);
            let body = &mut t.world.raw_mut().bodies[t.body];
            let turn = Rotation::from_rotation_z(1.5);
            body.set_position(Pose::from_parts(Vector::new(0.0, 1.3, 0.0), turn), true);
            t.run(still, 240);
            up(&t)
        };
        let (stays, gets_up) = (on_side(0.0), on_side(0.6));
        assert!(
            stays < 0.3 && gets_up > 0.95,
            "{tipping}: {stays} {gets_up}"
        );
    }
}

/// The lean in a bend and the climb of tracks come from `tipping` alone.
#[test]
fn righting_changes_nothing_on_the_ground() {
    let drives = |mut vehicle: Vehicle, righting, controls: Controls| {
        vehicle.setup.righting = righting;
        let mut t = Test::new(vehicle);
        let step = ColliderBuilder::cuboid(200.0, 0.5, 100.0);
        let at = Vector::new(0.0, 0.0, -108.0);
        t.world
            .insert(RigidBodyBuilder::fixed().translation(at), step);
        t.run(controls, 240);
        t.at()
    };
    for (vehicle, controls) in [
        (car(), Controls::wheels(1.0, 1.0, 0.0)),
        (tank(), Controls::tracks(1.0, 1.0, 0.0)),
    ] {
        let free = drives(vehicle.clone(), 0.0, controls);
        assert_eq!(free, drives(vehicle, 0.6, controls));
    }
    // The tank did climb.
    let top = drives(tank(), 0.0, Controls::tracks(1.0, 1.0, 0.0));
    assert!(top.y > 1.2 && top.z < -10.0, "{top}");
}
