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
