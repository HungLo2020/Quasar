//! A walking character in a physics world of one's own, without components.
#![cfg(all(feature = "dim3", feature = "dynamics"))]

use quasar_physics::dim3::{ONE_WAY, PhysicsWorld, WalkLiquid, WalkState, Walker};
use quasar_physics::rapier3d::prelude::*;

struct Course {
    world: PhysicsWorld,
    body: RigidBodyHandle,
    player: ColliderHandle,
    walker: Walker,
    state: WalkState,
}

/// A capsule 1.8 high and 0.8 wide, standing on a floor whose top is at 0.
fn course() -> Course {
    let mut world = PhysicsWorld::default();
    let floor = ColliderBuilder::cuboid(50.0, 0.5, 50.0).translation(Vector::new(0.0, -0.5, 0.0));
    world.insert_collider(floor, None);
    let body = RigidBodyBuilder::kinematic_position_based().translation(Vector::Y);
    let body = world.insert_body(body);
    let player = world.insert_collider(ColliderBuilder::capsule_y(0.5, 0.4), Some(body));
    Course {
        world,
        body,
        player,
        walker: Walker::default(),
        state: WalkState::default(),
    }
}

impl Course {
    fn steps(&mut self, count: u32) {
        for _ in 0..count {
            let ladder = |c: &Collider| c.user_data == 1;
            let walked = self
                .world
                .walk(self.player, &self.walker, &mut self.state, ladder);
            assert!(walked.is_some());
            self.world.step_fixed();
        }
    }

    fn wall(&mut self, half: Vector, at: Vector) -> ColliderHandle {
        let wall = ColliderBuilder::cuboid(half.x, half.y, half.z).translation(at);
        self.world.insert_collider(wall, None)
    }

    fn feet(&self) -> Vector {
        self.world.bodies[self.body].translation() - Vector::Y * 0.9
    }
}

#[test]
fn it_falls_walks_and_jumps() {
    let mut course = course();
    course.steps(30);
    assert!(course.state.on_ground);
    assert!(course.feet().y.abs() < 0.03, "{}", course.feet());

    course.walker.walk = Vector::new(3.0, 0.0, 0.0);
    course.steps(60);
    assert!((course.feet().x - 3.0).abs() < 0.05, "{}", course.feet());

    course.state.jump = 5.0;
    course.steps(1);
    assert_eq!(course.state.jump, 0.0);
    assert!(!course.state.on_ground);
    course.steps(20);
    assert!(course.feet().y > 0.8, "{}", course.feet());
    course.steps(60);
    assert!(course.state.on_ground);
}

#[test]
fn it_climbs_low_steps_and_stops_at_high_ones() {
    let mut course = course();
    course.wall(Vector::new(1.0, 0.125, 5.0), Vector::new(2.0, 0.125, 0.0));
    let wall = course.wall(Vector::new(1.0, 1.0, 5.0), Vector::new(4.0, 1.0, 0.0));
    course.steps(30);
    course.walker.walk = Vector::new(3.0, 0.0, 0.0);
    course.steps(90);
    let feet = course.feet();
    assert!((feet.y - 0.25).abs() < 0.03, "{feet}");
    assert!((2.5..2.62).contains(&feet.x), "{feet}");
    let walked = course
        .world
        .walk(course.player, &course.walker, &mut course.state, |_| false);
    assert!(walked.unwrap().touched.contains(&wall));
}

#[test]
fn it_rides_lifts() {
    let mut course = course();
    let lift = RigidBodyBuilder::kinematic_position_based().translation(Vector::new(0.0, 0.1, 0.0));
    let lift = course.world.insert_body(lift);
    let plate = ColliderBuilder::cuboid(2.0, 0.1, 2.0);
    course.world.insert_collider(plate, Some(lift));
    course.steps(30);
    for i in 1..=60 {
        let to = Vector::new(i as f32 * 0.05, 0.1, 0.0);
        course.world.raw_mut().bodies[lift].set_next_kinematic_translation(to);
        course.steps(1);
    }
    let feet = course.feet();
    assert!(
        (feet.x - 3.0).abs() < 0.1 && course.state.on_ground,
        "{feet}"
    );
}

#[test]
fn it_passes_one_way_floors_from_below_and_drops_through() {
    let mut course = course();
    let plate = ColliderBuilder::cuboid(2.0, 0.05, 2.0)
        .translation(Vector::new(0.0, 2.0, 0.0))
        .active_hooks(ONE_WAY);
    course.world.insert_collider(plate, None);
    course.steps(30);
    course.state.jump = 8.0;
    course.steps(120);
    assert!(course.state.on_ground);
    assert!((course.feet().y - 2.05).abs() < 0.03, "{}", course.feet());
    course.walker.drop = true;
    course.steps(60);
    assert!(course.feet().y < 0.1, "{}", course.feet());
}

#[test]
fn it_climbs_ladders_and_swims() {
    let mut course = course();
    let ladder = ColliderBuilder::cuboid(0.5, 3.0, 0.5)
        .translation(Vector::new(0.0, 3.0, 0.0))
        .sensor(true)
        .user_data(1);
    course.world.insert_collider(ladder, None);
    course.steps(30);
    course.walker.climb = 2.0;
    course.steps(60);
    assert!(course.state.climbing);
    assert!((course.feet().y - 2.0).abs() < 0.1, "{}", course.feet());
    course.walker.climb = 0.0;
    let hangs = course.feet().y;
    course.steps(30);
    assert!((course.feet().y - hangs).abs() < 1e-3);

    course.walker.drop = true;
    course.steps(90);
    course.walker.drop = false;
    assert!(course.state.on_ground);
    course.walker.liquid = WalkLiquid {
        lift: 1.0,
        drag: 1.0,
        depth: 1.0,
        flow: Vector::ZERO,
    };
    course.walker.swim = 1.0;
    course.steps(60);
    assert!(course.feet().y > 0.5, "{}", course.feet());
}

#[test]
fn it_needs_a_body_that_it_may_move() {
    let mut course = course();
    let loose = course.wall(Vector::ONE, Vector::new(0.0, 9.0, 0.0));
    let state = &mut WalkState::default();
    assert!(
        course
            .world
            .walk(loose, &course.walker, state, |_| false)
            .is_none()
    );
    course.world.raw_mut().bodies[course.body].set_body_type(RigidBodyType::Dynamic, true);
    let walked = course
        .world
        .walk(course.player, &course.walker, state, |_| false);
    assert!(walked.is_none());
}

/// A dynamic deck of 20 by 20 without gravity, whose top is at 10, with the
/// character on it at `at`.
fn on_deck(at: Vector) -> (Course, RigidBodyHandle) {
    let mut course = course();
    let deck = RigidBodyBuilder::dynamic()
        .translation(Vector::Y * 9.5)
        .gravity_scale(0.0);
    let deck = course.world.insert_body(deck);
    let boards = ColliderBuilder::cuboid(10.0, 0.5, 10.0);
    course.world.insert_collider(boards, Some(deck));
    let start = Pose::from_translation(at + Vector::Y * 10.95);
    let body = course.world.bodies.get_mut(course.body).unwrap();
    body.set_position(start, true);
    course.steps(20);
    assert!(course.state.on_ground);
    (course, deck)
}

#[test]
fn it_keeps_its_place_on_a_ship_that_flies_and_turns() {
    let at = Vector::new(6.0, 0.0, 0.0);
    let (mut course, deck) = on_deck(at);
    let ship = course.world.bodies.get_mut(deck).unwrap();
    ship.set_linvel(Vector::new(50.0, 2.0, 0.0), true);
    ship.set_angvel(Vector::Y * 0.5, true);
    let mut turned = 0.0;
    for _ in 0..120 {
        let walked = course
            .world
            .walk(course.player, &course.walker, &mut course.state, |_| false);
        turned += walked.unwrap().turned;
        course.world.step_fixed();
        assert!(course.state.on_ground);
    }
    let ship = *course.world.bodies[deck].position();
    assert!(ship.translation.x > 95.0, "it is held up: {ship:?}");
    let on_it = ship.inverse() * course.feet();
    assert!((on_it - at - Vector::Y * 0.5).length() < 0.1, "{on_it}");
    assert!((turned - 1.0).abs() < 0.02, "{turned}");
}

#[test]
fn it_flies_on_when_it_jumps_or_walks_off() {
    let (mut course, deck) = on_deck(Vector::ZERO);
    let ship = course.world.bodies.get_mut(deck).unwrap();
    ship.set_linvel(Vector::X * 8.0, true);
    course.steps(30);
    course.state.jump = 5.0;
    course.steps(20);
    assert!(!course.state.on_ground);
    let ship = course.world.bodies[deck].translation();
    let apart = course.feet() - ship;
    assert!(apart.x.abs() < 0.1 && apart.y > 1.0, "{apart}");
    // Without the ship it lands ahead, and there it stands still.
    course.world.remove_body(deck);
    course.steps(200);
    assert!(course.state.on_ground);
    assert_eq!(course.state.carried, Vector::ZERO);
    let landed = course.feet().x;
    assert!(landed > ship.x + 5.0, "{landed}");
    course.steps(20);
    assert_eq!(course.feet().x, landed);
}

#[test]
fn a_ladder_on_a_ship_takes_it_along() {
    let (mut course, deck) = on_deck(Vector::ZERO);
    let ladder = ColliderBuilder::cuboid(0.5, 5.0, 0.5)
        .translation(Vector::Y * 5.0)
        .sensor(true)
        .user_data(1);
    course.world.insert_collider(ladder, Some(deck));
    course.walker.climb = 1.0;
    course.steps(30);
    course.walker.climb = 0.0;
    let ship = course.world.bodies.get_mut(deck).unwrap();
    ship.set_linvel(Vector::X * 8.0, true);
    course.steps(60);
    assert!(course.state.climbing);
    let apart = course.feet() - course.world.bodies[deck].translation();
    assert!(apart.x.abs() < 0.1, "{apart}");
}

/// A floor much larger than who walks on it: they neither sink in for a
/// moment nor stumble, wherever they are and however slowly they go.
#[test]
fn a_huge_floor_is_as_flat_as_a_small_one() {
    for half in [5.0, 80.0, 1000.0] {
        for k in 0..40 {
            let mut course = course();
            let floor = ColliderBuilder::cuboid(half, 0.5, half).translation(Vector::Y * -0.5);
            let old = course
                .world
                .colliders
                .iter()
                .find(|(h, _)| *h != course.player);
            let old = old.map(|(h, _)| h).unwrap();
            course.world.remove_collider(old);
            course.world.insert_collider(floor, None);
            course.walker.step_height = 0.32;
            course.steps(20);
            let rest = course.feet().y;
            let turn = k as f32 * 0.7;
            let speed = if k % 2 == 0 { 0.03 } else { 1.5 };
            for i in 0..200 {
                let (x, z) = ((i as f32 * 0.05).sin(), (i as f32 * 0.03 + turn).cos());
                course.walker.walk = Vector::new(x, 0.0, z) * speed;
                course.steps(1);
                let y = course.feet().y;
                assert!((y - rest).abs() < 0.012, "{half} {k} {i}: {y}, not {rest}");
            }
        }
    }
}
