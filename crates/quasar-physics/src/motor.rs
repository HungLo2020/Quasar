// Motors of joints, shared by `dim2` and `dim3`, which include this file.

use super::{PhysicsWorld, rapier};
use rapier::dynamics::{GenericJoint, ImpulseJoint, ImpulseJointHandle, JointAxesMask, JointAxis};
use rapier::math::Pose;
use quasar_math::wrap_angle;

/// Moves one free axis of a joint: a hinge around [`JointAxis::AngX`], in
/// radians, or a slider along [`JointAxis::LinX`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct JointMotor {
    /// How fast it goes, a second.
    pub speed: f32,
    /// The most force or torque it has for that. It reaches its speed and holds
    /// any load up to here; more pushes it away.
    pub force: f32,
    /// Where it goes and stays, at most as fast as `speed`. Without one it goes
    /// on and on. A hinge without limits takes the short way round, and one
    /// with limits stays between them.
    ///
    /// It takes a [`JointDrive`].
    pub target: Option<f32>,
}

/// Stiff enough that only `force` limits a motor. Rapier's own motors give way
/// to a load like a damper does.
const STIFF: f32 = 1.0e9;

/// How much of a motor's shortfall [`JointDrive`] makes up for
/// in one step. All at once would answer every bump with a kick.
const LEARNING: f32 = 0.25;

/// Gives `axis` of a joint a motor, or takes it away. Set once like this it
/// creeps a little under a load, and it knows no target: see [`JointDrive`].
pub fn set_motor(joint: &mut GenericJoint, axis: JointAxis, motor: Option<JointMotor>) {
    let Some(motor) = motor.filter(|m| m.force > 0.0) else {
        joint.motor_axes.remove(JointAxesMask::from(axis));
        return;
    };
    let speed = if motor.target.is_some() { 0.0 } else { motor.speed };
    joint.set_motor_velocity(axis, speed, STIFF);
    joint.set_motor_max_force(axis, motor.force);
}

/// Keeps a joint's motor at its speed, or on its way to its target, whatever
/// it carries. Each joint has its own.
#[derive(Clone, Copy, Debug, Default)]
pub struct JointDrive {
    /// Where the joint was before the last step, and how fast it was to go.
    last: Option<(f32, f32)>,
    /// How much speed is asked on top. The solver falls a little short of what
    /// it is asked, always by the same under the same load.
    extra: f32,
}

impl JointDrive {
    /// Sets the motor for the next step: call it before each one. A motor whose
    /// bodies sleep has nothing to do, so wake one of them when the motor
    /// changes.
    pub fn step(
        &mut self,
        world: &mut PhysicsWorld,
        joint: ImpulseJointHandle,
        axis: JointAxis,
        motor: JointMotor,
    ) {
        let step = world.config().step.fixed_dt;
        let raw = world.raw_mut();
        let Some(live) = raw.impulse_joints.get_mut(joint, false) else {
            return;
        };
        let bodies = [live.body1(), live.body2()].map(|b| raw.bodies.get(b));
        let [Some(a), Some(b)] = bodies else {
            return;
        };
        if ![a, b].iter().any(|b| b.is_dynamic() && !b.is_sleeping()) {
            self.last = None;
            return;
        }
        let turns = axis as usize >= super::DIM;
        let around = |v: f32| if turns { wrap_angle(v) } else { v };
        let at = place(live, axis, a.position(), b.position());
        let most = motor.speed.abs();
        let speed = motor.target.map_or(motor.speed, |target| {
            let left = if live.data.limit_axes.contains(JointAxesMask::from(axis)) {
                let limits = &live.data.limits[axis as usize];
                // The way that lies between the limits.
                let middle = f32::midpoint(limits.min, limits.max);
                target.clamp(limits.min, limits.max) - middle - around(at - middle)
            } else {
                around(target - at)
            };
            (left / step).clamp(-most, most)
        });

        // A motor at the end of its force learns nothing: it would jump once
        // the way is free.
        let parameters = &raw.integration_parameters;
        let more = a.additional_solver_iterations().max(b.additional_solver_iterations());
        let parts = (parameters.num_solver_iterations + more) as f32;
        let impulse = live.data.motors[axis as usize].impulse.abs();
        if let Some((before, wanted)) = self.last
            && impulse * parts < motor.force * step * 0.99
        {
            let falls = raw.gravity.length() / parameters.length_unit * step;
            let missed = wanted - around(at - before) / step;
            let bound = most + falls;
            self.extra = (self.extra + missed * LEARNING).clamp(-bound, bound);
        }
        self.last = Some((at, speed));
        let motor = JointMotor {
            speed: speed + self.extra,
            target: None,
            ..motor
        };
        set_motor(&mut live.data, axis, Some(motor));
    }
}

/// How far the second body is along or around `axis` of the joint.
fn place(joint: &ImpulseJoint, axis: JointAxis, a: &Pose, b: &Pose) -> f32 {
    let from = a * joint.data.local_frame1;
    let to = b * joint.data.local_frame2;
    if (axis as usize) < super::DIM {
        let offset = from.rotation.inverse() * (to.translation - from.translation);
        super::array(offset)[axis as usize]
    } else {
        super::angle(from.rotation.inverse() * to.rotation, axis)
    }
}
