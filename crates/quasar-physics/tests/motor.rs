//! Motors of joints hold their loads.
#![cfg(all(feature = "dim2", feature = "dim3", feature = "dynamics"))]

/// The same tests in both dimensions.
macro_rules! motors {
    ($dim:ident, $rapier:ident, $hinge:expr, $slider:expr, $cuboid:expr, $at:expr, $turn:expr) => {
        mod $dim {
            use quasar_physics::$dim::{JointDrive, JointMotor, PhysicsWorld};
            use quasar_physics::$rapier::prelude::*;

            const STEP: f32 = 1.0 / 20.0;

            fn world() -> PhysicsWorld {
                let mut world = PhysicsWorld::default();
                let step = quasar_physics::StepConfig {
                    fixed_dt: STEP,
                    ..world.config().step
                };
                world.set_step_config(step).unwrap();
                world
            }

            /// Hinges in a row that stick out sideways, each with an arm 5 long.
            fn arm(
                world: &mut PhysicsWorld,
                parts: usize,
            ) -> Vec<(RigidBodyHandle, ImpulseJointHandle)> {
                let mut above = world.raw_mut().insert_body(RigidBodyBuilder::fixed());
                let mut made = Vec::new();
                for part in 0..parts {
                    let body = RigidBodyBuilder::dynamic()
                        .translation($at(2.5 + 5.0 * part as f32, 0.0))
                        .additional_solver_iterations(8);
                    let (body, _) = world.insert(body, $cuboid(2.5, 0.5));
                    let from = if part == 0 { 0.0 } else { 2.5 };
                    let mut joint: GenericJoint = $hinge;
                    joint.set_contacts_enabled(false);
                    joint.set_local_anchor1($at(from, 0.0));
                    joint.set_local_anchor2($at(-2.5, 0.0));
                    let joint = world.raw_mut().insert_impulse_joint(above, body, joint);
                    made.push((body, joint));
                    above = body;
                }
                made
            }

            fn run(
                world: &mut PhysicsWorld,
                joints: &mut [(ImpulseJointHandle, JointAxis, JointMotor, JointDrive)],
                steps: usize,
            ) {
                for _ in 0..steps {
                    for (joint, axis, motor, drive) in joints.iter_mut() {
                        drive.step(world, *joint, *axis, *motor);
                    }
                    world.step_fixed();
                }
            }

            fn angle(world: &PhysicsWorld, body: RigidBodyHandle) -> f32 {
                $turn(world.bodies[body].rotation()).to_degrees()
            }

            #[test]
            fn force_decides_what_a_motor_holds() {
                // It takes 2.5 * 9.81 for each unit of mass, and it weighs 5
                // (10 in 3D, where it is 1 deep and 1 high).
                for (force, holds) in [(1000.0, true), (30.0, false)] {
                    let mut world = world();
                    let made = arm(&mut world, 1);
                    let still = JointMotor {
                        force,
                        ..JointMotor::default()
                    };
                    run(
                        &mut world,
                        &mut [(made[0].1, JointAxis::AngX, still, JointDrive::default())],
                        60,
                    );
                    let angle = angle(&world, made[0].0);
                    assert_eq!(angle.abs() < 0.5, holds, "{force}: {angle}");
                }
            }

            #[test]
            fn an_arm_goes_to_its_targets_at_its_speed_and_stays() {
                let mut world = world();
                let made = arm(&mut world, 2);
                let motor = |speed: f32, target: f32| JointMotor {
                    speed: speed.to_radians(),
                    force: 1.0e5,
                    target: Some(target.to_radians()),
                };
                let ax = JointAxis::AngX;
                let mut joints = [
                    (made[0].1, ax, motor(30.0, 45.0), JointDrive::default()),
                    (made[1].1, ax, motor(60.0, -30.0), JointDrive::default()),
                ];
                run(&mut world, &mut joints, 20);
                let after = angle(&world, made[0].0);
                assert!(
                    (after - 30.0).abs() < 1.5,
                    "a second at 30 degrees: {after}"
                );
                let mut highest: f32 = 0.0;
                for _ in 0..100 {
                    run(&mut world, &mut joints, 1);
                    highest = highest.max(angle(&world, made[0].0));
                }
                let (inner, outer) = (angle(&world, made[0].0), angle(&world, made[1].0));
                assert!((inner - 45.0).abs() < 0.5, "{inner}");
                assert!((outer - 15.0).abs() < 0.5, "{outer}");
                assert!(highest < 46.0, "{highest}");
            }

            #[test]
            fn limits_decide_the_way_round() {
                for (limits, way) in [(None, -1.0), (Some([0.0f32, 270.0]), 1.0)] {
                    let mut world = world();
                    let made = arm(&mut world, 1);
                    let joint = &mut world
                        .raw_mut()
                        .impulse_joints
                        .get_mut(made[0].1, true)
                        .unwrap()
                        .data;
                    if let Some(limits) = limits {
                        joint.set_limits(JointAxis::AngX, limits.map(f32::to_radians));
                    }
                    let motor = JointMotor {
                        speed: 2.0,
                        force: 1.0e5,
                        target: Some(260f32.to_radians()),
                    };
                    let mut joints = [(made[0].1, JointAxis::AngX, motor, JointDrive::default())];
                    run(&mut world, &mut joints, 10);
                    let first = angle(&world, made[0].0);
                    assert!(first * way > 30.0, "{limits:?}: {first}");
                    run(&mut world, &mut joints, 60);
                    let last = angle(&world, made[0].0);
                    assert!((last + 100.0).abs() < 1.0, "{limits:?}: {last}");
                }
            }

            #[test]
            fn a_lift_carries_its_load() {
                let mut world = world();
                let ground = world.raw_mut().insert_body(RigidBodyBuilder::fixed());
                // The load weighs 25 times as much as the lift, which takes the
                // solver a few more rounds.
                let lift = RigidBodyBuilder::dynamic().additional_solver_iterations(8);
                let (lift, _) = world.insert(lift, $cuboid(2.0, 0.2));
                let load = RigidBodyBuilder::dynamic().translation($at(0.0, 0.8));
                let (load, _) = world.insert(load, $cuboid(0.5, 0.5).density(20.0));
                let joint: GenericJoint = $slider;
                let joint = world.raw_mut().insert_impulse_joint(ground, lift, joint);
                let motor = JointMotor {
                    speed: 2.0,
                    force: 1.0e5,
                    target: Some(3.0),
                };
                run(
                    &mut world,
                    &mut [(joint, JointAxis::LinX, motor, JointDrive::default())],
                    60,
                );
                let at = world.bodies[lift].translation().y;
                assert!((at - 3.0).abs() < 0.03, "{at}");
                let load = world.bodies[load].translation().y;
                assert!((load - 3.7).abs() < 0.05, "{load}");
            }
        }
    };
}

motors!(
    dim2,
    rapier2d,
    RevoluteJointBuilder::new().build().into(),
    PrismaticJointBuilder::new(Vector::Y).build().into(),
    ColliderBuilder::cuboid,
    Vector::new,
    |r: &Rotation| r.angle()
);
motors!(
    dim3,
    rapier3d,
    RevoluteJointBuilder::new(Vector::Z).build().into(),
    PrismaticJointBuilder::new(Vector::Y).build().into(),
    |x, y| ColliderBuilder::cuboid(x, y, 0.5),
    |x, y| Vector::new(x, y, 0.0),
    |r: &Rotation| quasar_math::wrap_angle(2.0 * r.z.atan2(r.w))
);
