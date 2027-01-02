#![cfg(all(feature = "dim2", feature = "dim3", feature = "dynamics"))]
#[cfg(feature = "events")]
use quasar_physics::dim2::{ActiveEvents, CollisionEvent};
use quasar_physics::dim2::{PhysicsWorld as Physics2, StepConfig, WorldConfig as World2};
use quasar_physics::dim3::{PhysicsWorld as Physics3, WorldConfig as World3};
#[cfg(feature = "events")]
use quasar_physics::rapier2d::prelude::CollisionEventFlags;
use quasar_physics::rapier2d::prelude::{
    ColliderBuilder as Collider2Builder, RigidBodyBuilder as Body2Builder, Vector as Vector2,
};
use quasar_physics::rapier3d::prelude::{
    ColliderBuilder as Collider3Builder, RigidBodyBuilder as Body3Builder,
    RigidBodyHandle as Body3, Vector as Vector3,
};

#[test]
fn gravity_moves_a_ball_and_the_ground_stops_it() {
    let mut world = Physics2::new(World2::default()).unwrap();
    world.insert(
        Body2Builder::fixed(),
        Collider2Builder::cuboid(20.0, 0.5).translation(Vector2::new(0.0, -0.5)),
    );
    let (ball, _) = world.insert(
        Body2Builder::dynamic().translation(Vector2::new(0.0, 5.0)),
        Collider2Builder::ball(0.5).restitution(0.4).friction(0.8),
    );
    for _ in 0..240 {
        world.step_fixed();
    }
    let position = world.bodies[ball].translation();
    assert!(position.y.is_finite());
    assert!((0.45..0.8).contains(&position.y), "ball y={}", position.y);
    assert!(world.bodies[ball].linvel().length() < 0.2);
    assert_eq!(world.fixed_steps(), 240);
    assert!((world.simulated_seconds() - 4.0).abs() < 1e-3);
}

#[test]
fn restitution_changes_bounce_and_friction_slows_sliding() {
    fn drop_height(restitution: f32) -> f32 {
        let mut world = Physics2::new(World2::default()).unwrap();
        world.insert(
            Body2Builder::fixed(),
            Collider2Builder::cuboid(20.0, 0.5).translation(Vector2::new(0.0, -0.5)),
        );
        let (ball, _) = world.insert(
            Body2Builder::dynamic().translation(Vector2::new(0.0, 5.0)),
            Collider2Builder::ball(0.5).restitution(restitution),
        );
        for _ in 0..90 {
            world.step_fixed();
        }
        world.bodies[ball].translation().y
    }
    let bouncy = drop_height(0.9);
    let dead = drop_height(0.0);
    assert!(bouncy > dead, "bouncy={bouncy} dead={dead}");

    let mut world = Physics2::new(World2::default()).unwrap();
    world.insert(
        Body2Builder::fixed(),
        Collider2Builder::cuboid(50.0, 0.5).translation(Vector2::new(0.0, -0.5)),
    );
    let (block, _) = world.insert(
        Body2Builder::dynamic()
            .translation(Vector2::new(0.0, 0.5))
            .linvel(Vector2::new(10.0, 0.0)),
        Collider2Builder::cuboid(0.5, 0.5).friction(1.0),
    );
    for _ in 0..120 {
        world.step_fixed();
    }
    assert!(world.bodies[block].linvel().x.abs() < 8.0);
}

#[test]
fn zero_gravity_keeps_a_body_at_rest() {
    let mut world = Physics2::new(World2::new([0.0, 0.0], StepConfig::default()).unwrap()).unwrap();
    let (body, _) = world.insert(
        Body2Builder::dynamic().translation(Vector2::new(3.0, 4.0)),
        Collider2Builder::ball(0.5),
    );
    for _ in 0..120 {
        world.step_fixed();
    }
    let position = world.bodies[body].translation();
    assert!((position.x - 3.0).abs() < 1e-4);
    assert!((position.y - 4.0).abs() < 1e-4);
}

#[test]
fn another_gravity_wakes_what_it_acts_on() {
    let mut world = Physics2::new(World2::new([0.0, 0.0], StepConfig::default()).unwrap()).unwrap();
    let mut ball = |scale: f32, x: f32| {
        let body = Body2Builder::dynamic().translation(Vector2::new(x, 0.0));
        let ball = Collider2Builder::ball(0.5);
        world.insert(body.gravity_scale(scale), ball).0
    };
    let (ball, balloon) = (ball(1.0, 0.0), ball(0.0, 5.0));
    let asleep = |world: &Physics2| [ball, balloon].map(|b| world.bodies[b].is_sleeping());
    for _ in 0..120 {
        world.step_fixed();
    }
    assert_eq!(asleep(&world), [true, true]);
    world.set_gravity([0.0, 0.0]).unwrap();
    assert_eq!(asleep(&world), [true, true], "the same");
    world.set_gravity([0.0, -9.81]).unwrap();
    assert_eq!(asleep(&world), [false, true]);
}

#[test]
fn advance_is_bounded_and_reports_saturation() {
    let config = World2::new([0.0, -9.81], StepConfig::new(1.0 / 60.0, 0.25, 2).unwrap()).unwrap();
    let mut world = Physics2::new(config).unwrap();
    let report = world.advance(1.0 / 30.0).unwrap();
    assert_eq!(report.steps, 2);
    assert!(!report.saturated);
    assert!((report.simulated_seconds - 2.0 / 60.0).abs() < 1e-6);

    let report = world.advance(0.25).unwrap();
    assert_eq!(report.steps, 2);
    assert!(report.saturated);
    assert_eq!(world.fixed_steps(), 4);

    assert!(world.advance(f32::NAN).is_err());
    assert!(world.advance(-1.0).is_err());
    assert!(world.set_gravity([f32::INFINITY, 0.0]).is_err());
    assert!(StepConfig::new(0.0, 0.25, 2).is_err());
    assert!(StepConfig::new(0.5, 0.25, 2).is_err());
    assert!(StepConfig::new(1.0 / 60.0, 0.25, 0).is_err());
}

#[test]
fn collision_filtering_prevents_unwanted_contact() {
    use quasar_physics::dim2::{Group, InteractionGroups, InteractionTestMode};

    let ground_groups =
        InteractionGroups::new(Group::GROUP_1, Group::GROUP_1, InteractionTestMode::And);
    let ball_groups =
        InteractionGroups::new(Group::GROUP_2, Group::GROUP_2, InteractionTestMode::And);
    let mut world = Physics2::new(World2::default()).unwrap();
    world.insert(
        Body2Builder::fixed(),
        Collider2Builder::cuboid(20.0, 0.5)
            .translation(Vector2::new(0.0, -0.5))
            .collision_groups(ground_groups),
    );
    let (ball, _) = world.insert(
        Body2Builder::dynamic().translation(Vector2::new(0.0, 2.0)),
        Collider2Builder::ball(0.5).collision_groups(ball_groups),
    );
    for _ in 0..120 {
        world.step_fixed();
    }
    assert!(world.bodies[ball].translation().y < -2.0);

    let mut world = Physics2::new(World2::default()).unwrap();
    world.insert(
        Body2Builder::fixed(),
        Collider2Builder::cuboid(20.0, 0.5)
            .translation(Vector2::new(0.0, -0.5))
            .collision_groups(InteractionGroups::all()),
    );
    let (ball, _) = world.insert(
        Body2Builder::dynamic().translation(Vector2::new(0.0, 2.0)),
        Collider2Builder::ball(0.5).collision_groups(InteractionGroups::all()),
    );
    for _ in 0..240 {
        world.step_fixed();
    }
    assert!(world.bodies[ball].translation().y > 0.4);
}

#[cfg(feature = "events")]
#[test]
fn sensor_events_are_collected_and_drained() {
    let mut world = Physics2::new(World2::default()).unwrap();
    let sensor = world.insert_collider(
        Collider2Builder::cuboid(2.0, 0.5)
            .translation(Vector2::new(0.0, 3.0))
            .sensor(true)
            .active_events(ActiveEvents::COLLISION_EVENTS),
        None,
    );
    let (_, ball) = world.insert(
        Body2Builder::dynamic().translation(Vector2::new(0.0, 8.0)),
        Collider2Builder::ball(0.5).active_events(ActiveEvents::COLLISION_EVENTS),
    );
    let mut started = false;
    for _ in 0..120 {
        world.step_fixed();
        for event in world.drain_events().collisions {
            if let CollisionEvent::Started(left, right, flags) = event
                && ((left == sensor && right == ball) || (right == sensor && left == ball))
            {
                assert!(flags.contains(CollisionEventFlags::SENSOR));
                started = true;
            }
        }
    }
    assert!(started, "sensor started event was not emitted");
    assert!(world.drain_events().collisions.is_empty());
}

#[cfg(feature = "events")]
#[test]
fn contact_force_events_are_available() {
    let mut world = Physics2::new(World2::default()).unwrap();
    world.insert(
        Body2Builder::fixed(),
        Collider2Builder::cuboid(10.0, 0.5).translation(Vector2::new(0.0, -0.5)),
    );
    let (body, ball) = world.insert(
        Body2Builder::dynamic().translation(Vector2::new(0.0, 4.0)),
        Collider2Builder::ball(0.5)
            .active_events(ActiveEvents::CONTACT_FORCE_EVENTS)
            .contact_force_event_threshold(0.0),
    );
    let mut force_seen = false;
    for _ in 0..180 {
        world.step_fixed();
        if !world.drain_events().contact_forces.is_empty() {
            force_seen = true;
        }
    }
    assert!(force_seen);
    assert_eq!(world.colliders[ball].parent(), Some(body));
}

#[test]
fn deterministic_fixed_steps_repeat_exactly_in_2d() {
    fn simulate() -> Vec<u32> {
        let mut world = Physics2::new(World2::default()).unwrap();
        world.insert(
            Body2Builder::fixed(),
            Collider2Builder::cuboid(20.0, 0.5).translation(Vector2::new(0.0, -0.5)),
        );
        for index in 0..32 {
            world.insert(
                Body2Builder::dynamic()
                    .translation(Vector2::new(
                        (index % 8) as f32 - 4.0,
                        2.0 + index as f32 * 0.2,
                    ))
                    .linvel(Vector2::new(0.1 * index as f32, 0.0)),
                Collider2Builder::ball(0.25).restitution(0.6),
            );
        }
        for _ in 0..180 {
            world.step_fixed();
        }
        world
            .bodies
            .iter()
            .flat_map(|(_, body)| {
                let position = body.translation();
                [position.x.to_bits(), position.y.to_bits()]
            })
            .collect()
    }
    assert_eq!(simulate(), simulate());
}

#[test]
fn deterministic_fixed_steps_repeat_exactly_in_3d() {
    fn simulate() -> Vec<u32> {
        let mut world = Physics3::new(World3::default()).unwrap();
        world.insert(
            Body3Builder::fixed(),
            Collider3Builder::cuboid(20.0, 0.5, 20.0).translation(Vector3::new(0.0, -0.5, 0.0)),
        );
        for index in 0..32 {
            world.insert(
                Body3Builder::dynamic().translation(Vector3::new(
                    (index % 8) as f32 - 4.0,
                    2.0 + index as f32 * 0.2,
                    (index / 8) as f32 - 2.0,
                )),
                Collider3Builder::cuboid(0.2, 0.2, 0.2).restitution(0.3),
            );
        }
        for _ in 0..180 {
            world.step_fixed();
        }
        world
            .bodies
            .iter()
            .flat_map(|(_, body)| {
                let position = body.translation();
                [
                    position.x.to_bits(),
                    position.y.to_bits(),
                    position.z.to_bits(),
                ]
            })
            .collect()
    }
    assert_eq!(simulate(), simulate());
}

#[test]
fn removal_and_reclamation_are_explicit() {
    let mut world = Physics3::new(World3::default()).unwrap();
    let body = world.insert(
        Body3Builder::dynamic().translation(Vector3::new(0.0, 3.0, 0.0)),
        Collider3Builder::ball(0.5),
    );
    assert_eq!(world.bodies.len(), 1);
    assert!(world.remove_body(body.0).is_some());
    assert_eq!(world.bodies.len(), 0);
    assert_eq!(world.colliders.len(), 0);
    assert!(world.remove_body(body.0).is_none());
}

#[test]
fn ball_3d_rests_on_the_ground_and_raycasts_hit() {
    let mut world = Physics3::new(World3::default()).unwrap();
    let ground = world.insert(
        Body3Builder::fixed(),
        Collider3Builder::cuboid(20.0, 0.5, 20.0).translation(Vector3::new(0.0, -0.5, 0.0)),
    );
    let (ball, _) = world.insert(
        Body3Builder::dynamic().translation(Vector3::new(0.0, 6.0, 0.0)),
        Collider3Builder::ball(0.5).restitution(0.5),
    );
    for _ in 0..300 {
        world.step_fixed();
    }
    let y = world.bodies[ball].translation().y;
    assert!((0.4..1.2).contains(&y), "ball y={y}");
    let hit = world
        .raycast([5.0, 10.0, 0.0], [0.0, -1.0, 0.0], 30.0, true)
        .unwrap();
    assert_eq!(hit.collider, ground.1);
    assert!((hit.distance - 10.0).abs() < 1e-3);
    assert!(hit.normal[1] > 0.9);
}

#[test]
fn stress_many_dynamic_bodies_remain_finite() {
    let mut world = Physics2::new(World2::default()).unwrap();
    world.insert(
        Body2Builder::fixed(),
        Collider2Builder::cuboid(30.0, 0.5).translation(Vector2::new(0.0, -0.5)),
    );
    for index in 0..300 {
        world.insert(
            Body2Builder::dynamic().translation(Vector2::new(
                (index % 30) as f32 - 15.0,
                1.0 + (index / 30) as f32 * 1.2,
            )),
            Collider2Builder::ball(0.35).restitution(0.3).friction(0.4),
        );
    }
    for _ in 0..120 {
        world.step_fixed();
    }
    for (_, body) in world.bodies.iter() {
        let position = body.translation();
        assert!(position.x.is_finite() && position.y.is_finite());
        let velocity = body.linvel();
        assert!(velocity.x.is_finite() && velocity.y.is_finite());
    }
    assert_eq!(world.bodies.len(), 301);
}

#[test]
fn repeated_body_and_collider_churn_is_reclaimed() {
    let mut world = Physics3::new(World3::default()).unwrap();
    for index in 0..500 {
        let (body, collider) = world.insert(
            Body3Builder::dynamic().translation(Vector3::new(index as f32 * 0.01, 2.0, 0.0)),
            Collider3Builder::ball(0.2),
        );
        world.step_fixed();
        assert!(world.remove_body(body).is_some());
        assert!(world.bodies.get(body).is_none());
        assert!(world.colliders.get(collider).is_none());
    }
    assert_eq!(world.bodies.len(), 0);
    assert_eq!(world.colliders.len(), 0);
    assert_eq!(world.fixed_steps(), 500);
    assert!(world.quarantine().is_empty());
}

#[test]
fn non_finite_user_state_is_quarantined_not_propagated() {
    let mut world = Physics2::new(World2::default()).unwrap();
    let body = world.insert(
        Body2Builder::dynamic().translation(Vector2::new(0.0, 2.0)),
        Collider2Builder::ball(0.5),
    );
    world.bodies[body.0].set_translation(Vector2::new(f32::NAN, 2.0), true);
    world.step_fixed();
    assert!(!world.quarantine().is_empty());
    assert!(world.quarantine().bodies().contains(&body.0));
    assert!(!world.bodies[body.0].is_enabled());
    let healthy = world.insert(
        Body2Builder::dynamic().translation(Vector2::new(5.0, 2.0)),
        Collider2Builder::ball(0.5),
    );
    for _ in 0..30 {
        world.step_fixed();
    }
    let position = world.bodies[healthy.0].translation();
    assert!(position.x.is_finite() && position.y.is_finite());
}

#[test]
fn exact_fixed_step_accumulation_does_not_drift() {
    let config = World2::new([0.0, -9.81], StepConfig::new(1.0 / 60.0, 0.25, 8).unwrap()).unwrap();
    let mut world = Physics2::new(config).unwrap();
    for tick in 1..=600 {
        let report = world.advance(1.0 / 60.0).unwrap();
        assert_eq!(report.steps, 1, "tick {tick}");
        assert!(!report.saturated);
    }
    assert_eq!(world.fixed_steps(), 600);
    let before = world.fixed_steps();
    let report = world.advance(1.0 / 30.0).unwrap();
    assert_eq!(report.steps, 2);
    assert_eq!(world.fixed_steps(), before + 2);
}

/// Opens a door as thick as its frame, and says how far it turns.
#[cfg(feature = "dim2")]
fn door(beyond: f32) -> f32 {
    use quasar_physics::dim2::{PhysicsWorld, WorldConfig};
    use quasar_physics::rapier2d::prelude::*;
    let mut world = PhysicsWorld::new(WorldConfig {
        gravity: [0.0; 2],
        ..Default::default()
    })
    .unwrap();
    let frame = world.insert_body(RigidBodyBuilder::fixed());
    let leaf = world.insert_body(RigidBodyBuilder::dynamic().translation(Vector::new(2.0, 0.0)));
    world.insert_collider(ColliderBuilder::cuboid(1.0, 0.5), Some(frame));
    world.insert_collider(ColliderBuilder::cuboid(1.0, 0.5), Some(leaf));
    let joint = RevoluteJointBuilder::new()
        .local_anchor1(Vector::new(1.0, 0.0))
        .local_anchor2(Vector::new(-1.0, 0.0))
        .motor_velocity(1.0, 50.0);
    let joint = world.insert_impulse_joint(frame, leaf, joint);
    world.collide_beyond(joint, beyond);
    for _ in 0..90 {
        world.step_fixed();
    }
    world.raw().bodies[leaf].rotation().angle()
}

#[cfg(feature = "dim2")]
#[test]
fn a_door_as_thick_as_its_frame_opens() {
    let (jammed, open) = (door(0.0), door(0.75));
    assert!(jammed < 0.3 && open > 1.0, "{jammed} {open}");
}

/// Pushes a piston into a shaft as wide as it is, and says how far it gets.
#[cfg(feature = "dim2")]
fn piston(slack: f32, aside: f32, depth: f32) -> f32 {
    use quasar_physics::dim2::{PhysicsWorld, WorldConfig};
    use quasar_physics::rapier2d::prelude::*;
    let mut world = PhysicsWorld::new(WorldConfig {
        gravity: [0.0; 2],
        ..Default::default()
    })
    .unwrap();
    let shaft = world.insert_body(RigidBodyBuilder::fixed());
    let start = Vector::new(aside, 0.5);
    let piston = world.insert_body(RigidBodyBuilder::dynamic().translation(start));
    for x in [-2.0, 2.0] {
        let wall = ColliderBuilder::cuboid(0.5, 5.0).translation(Vector::new(x, -5.0));
        world.insert_collider(wall, Some(shaft));
    }
    let ground = ColliderBuilder::cuboid(3.0, 1.0).translation(Vector::new(0.0, -depth - 1.0));
    world.insert_collider(ground, Some(shaft));
    world.insert_collider(ColliderBuilder::cuboid(1.5, 0.5), Some(piston));
    let joint = PrismaticJointBuilder::new(Vector::Y)
        .local_anchor1(start)
        .motor_velocity(-2.0, 500.0);
    let joint = world.insert_impulse_joint(shaft, piston, joint);
    world.collide_slack(joint, slack);
    for _ in 0..120 {
        world.step_fixed();
    }
    0.5 - world.raw().bodies[piston].translation().y
}

#[cfg(feature = "dim2")]
#[test]
fn a_piston_as_wide_as_its_shaft_goes_in() {
    for aside in [0.0, 0.001, -0.02] {
        assert!(piston(0.0, aside, 3.0) < 0.1);
        let down = piston(0.1, aside, 3.0);
        assert!((3.05..3.15).contains(&down), "{aside}: {down}");
    }
}

/// Free bodies in a row, 2 apart.
fn row(count: usize) -> (Physics3, Vec<Body3>) {
    let mut world = Physics3::new(World3 {
        gravity: [0.0; 3],
        ..Default::default()
    })
    .unwrap();
    let bodies = (0..count)
        .map(|i| {
            let at = Vector3::new(i as f32 * 2.0, 0.0, 0.0);
            let body = world.insert_body(Body3Builder::dynamic().translation(at));
            world.insert_collider(Collider3Builder::cuboid(0.5, 0.5, 0.5), Some(body));
            body
        })
        .collect();
    (world, bodies)
}

/// What is fixed between two bodies that are 2 apart.
fn rod() -> quasar_physics::rapier3d::prelude::FixedJoint {
    quasar_physics::rapier3d::prelude::FixedJointBuilder::new()
        .local_anchor1(Vector3::new(2.0, 0.0, 0.0))
        .build()
}

#[test]
fn a_joint_waits_until_both_of_its_bodies_are_on() {
    for fixed in [false, true] {
        let (mut world, bodies) = row(3);
        let [a, b, other] = bodies[..] else {
            panic!("three bodies")
        };
        let on = |world: &mut Physics3, body: Body3, on| {
            world.raw_mut().bodies[body].set_enabled(on);
        };
        if fixed {
            use quasar_physics::rapier3d::prelude::RigidBodyType;
            world.raw_mut().bodies[a].set_body_type(RigidBodyType::Fixed, true);
        }
        on(&mut world, a, false);
        on(&mut world, b, false);
        world.raw_mut().bodies[other].set_linvel(Vector3::X, true);
        world.step_fixed();
        // Made while both are off.
        let joint = world.insert_impulse_joint(a, b, rod());
        let off = world.insert_impulse_joint(b, other, rod());
        world
            .raw_mut()
            .impulse_joints
            .get_mut(off, true)
            .unwrap()
            .data
            .set_enabled(false);
        world.step_fixed();
        world.step_fixed();
        on(&mut world, a, true);
        for _ in 0..3 {
            world.step_fixed();
        }
        assert!(
            !world
                .raw()
                .impulse_joints
                .get(joint)
                .unwrap()
                .data
                .is_enabled()
        );
        on(&mut world, b, true);
        world.step_fixed();
        assert!(
            world
                .raw()
                .impulse_joints
                .get(joint)
                .unwrap()
                .data
                .is_enabled()
        );
        // What the game switched off itself stays off.
        assert!(
            !world
                .raw()
                .impulse_joints
                .get(off)
                .unwrap()
                .data
                .is_enabled()
        );
        world.raw_mut().bodies[b].set_linvel(Vector3::Y * 3.0, true);
        for _ in 0..60 {
            world.step_fixed();
        }
        let at = [a, b].map(|body| world.raw().bodies[body].translation());
        assert!((at[0].distance(at[1]) - 2.0).abs() < 0.01, "{at:?}");
        assert_eq!(at[0].distance(Vector3::ZERO) > 0.5, !fixed, "{at:?}");
    }
}

#[test]
fn bodies_with_joints_can_be_switched_in_any_order() {
    use quasar_physics::rapier3d::prelude::RigidBodyType;
    for seed in 0..40u64 {
        let (mut world, bodies) = row(6);
        let mut state = seed * 7919 + 1;
        let mut pick = |below: usize| {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (state >> 33) as usize % below
        };
        let mut joints = Vec::new();
        for _ in 0..300 {
            for _ in 0..pick(4) {
                let (one, other) = (bodies[pick(6)], bodies[pick(6)]);
                let raw = world.raw_mut();
                match pick(6) {
                    0 | 1 => raw.bodies[one].set_enabled(false),
                    2 => raw.bodies[one].set_enabled(true),
                    3 => {
                        let kinds = [
                            RigidBodyType::Dynamic,
                            RigidBodyType::Fixed,
                            RigidBodyType::KinematicPositionBased,
                        ];
                        raw.bodies[one].set_body_type(kinds[pick(3)], true);
                    }
                    4 if one != other => {
                        joints.push(world.insert_impulse_joint(one, other, rod()));
                    }
                    _ if !joints.is_empty() => {
                        world.remove_impulse_joint(joints.swap_remove(pick(joints.len())));
                    }
                    _ => {}
                }
            }
            world.step_fixed();
            let raw = world.raw();
            for (_, joint) in raw.impulse_joints.iter() {
                let both = [joint.body1(), joint.body2()];
                let both = both.iter().all(|b| raw.bodies[*b].is_enabled());
                assert_eq!(joint.data.is_enabled(), both, "seed {seed}");
            }
        }
    }
}
