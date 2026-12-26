//! What a vehicle carries and pulls: the bodies joined to its own.
//!
//! Each joint passes on what it holds, and nothing along the ways that it
//! leaves free. So a box on a fixed joint weighs as much as if it were part of
//! the vehicle, and a trailer on a hitch is pulled, but turns by itself.
use crate::rapier3d::dynamics::{
    GenericJoint, ImpulseJointHandle, JointAxesMask, JointMotor, LockedAxes, MotorModel, RigidBody,
    RigidBodyHandle,
};
use crate::rapier3d::math::{Matrix, Vector};
use crate::rapier3d::pipeline::PhysicsWorld;
use std::f32::consts::{PI, TAU};

/// What can't turn is so much harder to turn, for each unit of its mass.
const FIRM: f32 = 1e4;
/// How close to its limit a joint is at it, in units and in radians.
const AT_LIMIT: f32 = 0.01;

/// Something that moves and turns, or something that pushes and turns, seen
/// from the middle of the vehicle.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Both {
    pub linear: Vector,
    pub angular: Vector,
}

impl Both {
    fn dot(self, other: Self) -> f32 {
        self.linear.dot(other.linear) + self.angular.dot(other.angular)
    }
    fn add(&mut self, other: Self, times: f32) {
        self.linear += other.linear * times;
        self.angular += other.angular * times;
    }
}

/// How hard something is to move and to turn, seen from the middle of the
/// vehicle: moving, turning, and what one does to the other.
#[derive(Clone, Copy, Debug)]
pub(super) struct Inertia {
    pub moves: Matrix,
    pub mixed: Matrix,
    pub turns: Matrix,
}

/// `a` times the row `b`.
fn outer(a: Vector, b: Vector) -> Matrix {
    Matrix::from_cols(a * b.x, a * b.y, a * b.z)
}

/// The matrix that does what `a.cross` does.
fn cross(a: Vector) -> Matrix {
    Matrix::from_cols(a.cross(Vector::X), a.cross(Vector::Y), a.cross(Vector::Z))
}

impl Inertia {
    fn of(body: &RigidBody, origin: Vector) -> Self {
        let props = &body.mass_properties().local_mprops;
        let mass = body.mass();
        let own = Matrix::from_quat(body.position().rotation * props.principal_inertia_local_frame);
        let firm = mass * FIRM;
        let hard = |light: f32| if light > 0.0 { light.recip() } else { firm };
        let light = props.inv_principal_inertia;
        let hard = Vector::new(hard(light.x), hard(light.y), hard(light.z));
        let mut turns = own * Matrix::from_diagonal(hard) * own.transpose();
        for (axis, lock) in [
            (Vector::X, LockedAxes::ROTATION_LOCKED_X),
            (Vector::Y, LockedAxes::ROTATION_LOCKED_Y),
            (Vector::Z, LockedAxes::ROTATION_LOCKED_Z),
        ] {
            if body.locked_axes().contains(lock) {
                turns += outer(axis, axis) * firm;
            }
        }
        let away = cross(body.center_of_mass() - origin);
        Self {
            moves: Matrix::from_diagonal(Vector::splat(mass)),
            mixed: away * -mass,
            turns: turns - away * away * mass,
        }
    }

    /// The push that makes it this much faster.
    pub fn push_for(&self, faster: Both) -> Both {
        Both {
            linear: self.moves * faster.linear + self.mixed * faster.angular,
            angular: self.mixed.transpose() * faster.linear + self.turns * faster.angular,
        }
    }

    /// Adds `a` and `b` as one body, or takes one away with -1.
    fn add(&mut self, other: &Self) {
        self.moves += other.moves;
        self.mixed += other.mixed;
        self.turns += other.turns;
    }

    /// Leaves out what a way that is free takes: `push` is what it needs to go
    /// that way, which costs `cost`.
    fn free(&mut self, push: Both, cost: f32) {
        let part = push.linear / cost;
        self.moves -= outer(part, push.linear);
        self.mixed -= outer(part, push.angular);
        self.turns -= outer(push.angular / cost, push.angular);
    }

    /// How a push moves it, how a push turns it, and how a turning push turns
    /// it. A turning push moves it by the second one transposed.
    fn inverse(&self) -> Option<[Matrix; 3]> {
        let light = self.moves.inverse();
        let mixed = light * self.mixed;
        let ease = (self.turns - self.mixed.transpose() * mixed).inverse();
        let back = ease * mixed.transpose() * -1.0;
        let light = light - mixed * back;
        let all = [light, back, ease];
        all.iter().all(|m| m.is_finite()).then_some(all)
    }
}

/// A vehicle with what is joined to it, as one thing.
#[derive(Clone, Copy, Debug)]
pub(super) struct Joined {
    pub inertia: Inertia,
    /// See [`Inertia::inverse`].
    pub light: [Matrix; 3],
    /// What pulls on it in a step.
    pub weight: Both,
}

/// A body with what hangs on it, as far as it was added up.
#[derive(Clone, Copy, Debug)]
struct Carried {
    inertia: Inertia,
    weight: Both,
}

struct Part {
    body: RigidBodyHandle,
    /// What it hangs on, and by which joint.
    on: usize,
    joint: ImpulseJointHandle,
    all: Carried,
}

fn alone(world: &PhysicsWorld, body: &RigidBody, origin: Vector, h: f32) -> Carried {
    let pull = world.gravity * (body.gravity_scale() * body.mass() * h);
    Carried {
        inertia: Inertia::of(body, origin),
        weight: Both {
            linear: pull,
            angular: (body.center_of_mass() - origin).cross(pull),
        },
    }
}

impl Joined {
    /// `body` with everything that moves and is joined to it, also by way of
    /// others. `None` when nothing is.
    pub fn to(world: &PhysicsWorld, body: RigidBodyHandle, h: f32) -> Option<Self> {
        world.impulse_joints.attached_joints(body).next()?;
        let first = world.bodies.get(body)?;
        let origin = first.center_of_mass();
        let mut parts = vec![Part {
            body,
            on: 0,
            joint: ImpulseJointHandle::invalid(),
            all: alone(world, first, origin, h),
        }];
        let mut next = 0;
        while let Some(on) = parts.get(next).map(|p| p.body) {
            for (a, b, joint, _) in world.impulse_joints.attached_enabled_joints(on) {
                let other = if a == on { b } else { a };
                // Where joints make a ring, one of them is left out.
                if parts.iter().any(|p| p.body == other) {
                    continue;
                }
                let Some(joined) = world.bodies.get(other) else {
                    continue;
                };
                if joined.is_dynamic() && joined.is_enabled() && joined.mass() > 0.0 {
                    parts.push(Part {
                        body: other,
                        on: next,
                        joint,
                        all: alone(world, joined, origin, h),
                    });
                }
            }
            next += 1;
        }
        if parts.len() == 1 {
            return None;
        }
        // From the outside in, each passes on what its joint holds.
        while parts.len() > 1 {
            let mut part = parts.pop()?;
            let joint = world.impulse_joints.get(part.joint)?;
            let is_first = joint.body1() == part.body;
            let (a, b) = (
                world.bodies.get(joint.body1())?,
                world.bodies.get(joint.body2())?,
            );
            part.all
                .pass_through(&joint.data, a, b, is_first, origin, h);
            let on = &mut parts[part.on].all;
            on.inertia.add(&part.all.inertia);
            on.weight.add(part.all.weight, 1.0);
        }
        let Carried { inertia, weight } = parts.pop()?.all;
        Some(Self {
            inertia,
            light: inertia.inverse()?,
            weight,
        })
    }

    /// Where its mass is, from the middle of the vehicle.
    pub fn center(&self) -> Vector {
        let m = &self.inertia.mixed;
        let mass = (self.inertia.moves.x_axis.x
            + self.inertia.moves.y_axis.y
            + self.inertia.moves.z_axis.z)
            / 3.0;
        // `mixed` is minus the mass times `cross` of it.
        Vector::new(
            m.z_axis.y - m.y_axis.z,
            m.x_axis.z - m.z_axis.x,
            m.y_axis.x - m.x_axis.y,
        ) / (2.0 * mass)
    }

    /// How heavy it is to move that way, while it doesn't turn.
    pub fn mass(&self, way: Vector) -> f32 {
        way.dot(self.inertia.moves * way)
    }
}

impl Carried {
    /// Leaves what gets through `joint`, which joins `a` and `b`. This is `a`
    /// if it `is_first`, otherwise `b`.
    fn pass_through(
        &mut self,
        joint: &GenericJoint,
        a: &RigidBody,
        b: &RigidBody,
        is_first: bool,
        origin: Vector,
        h: f32,
    ) {
        let (from, to) = (
            *a.position() * joint.local_frame1,
            *b.position() * joint.local_frame2,
        );
        let apart = to.translation - from.translation;
        let turned = from.rotation.inverse() * to.rotation;
        let turned = [turned.x, turned.y, turned.z].map(|s| 2.0 * s.atan2(turned.w));
        for i in 0..6 {
            let axis = JointAxesMask::from_bits_truncate(1 << i);
            if joint.locked_axes.contains(axis) {
                continue;
            }
            let way = from.rotation * [Vector::X, Vector::Y, Vector::Z][i % 3];
            let (way, now) = if i < 3 {
                let way = Both {
                    linear: way,
                    ..Both::default()
                };
                (way, apart.dot(way.linear))
            } else {
                let way = Both {
                    linear: (to.translation - origin).cross(way),
                    angular: way,
                };
                (way, turned[i - 3])
            };
            let push = self.inertia.push_for(way);
            let cost = way.dot(push);
            // Nothing is left to go that way.
            if cost <= 1e-6 * a.mass().min(b.mass()) {
                continue;
            }
            let wants = way.dot(self.weight);
            let alone = !joint.coupled_axes.contains(axis);

            let [mut low, mut high] = [false; 2];
            let limits = &joint.limits[i];
            if alone && joint.limit_axes.contains(axis) {
                let over = [limits.min - now, now - limits.max];
                [low, high] = if i < 3 {
                    over.map(|over| over > -AT_LIMIT)
                } else if limits.max - limits.min < TAU {
                    // The angle doesn't count whole turns.
                    over.map(|over| (over + PI).rem_euclid(TAU) - PI)
                        .map(|over| over > -AT_LIMIT && over < 0.5)
                } else {
                    [false; 2]
                };
                if is_first {
                    [low, high] = [high, low];
                }
            }
            if (low && wants <= 0.0) || (high && wants >= 0.0) {
                continue;
            }

            let (mut holds, mut stiff) = (0.0, 0.0);
            if alone && joint.motor_axes.contains(axis) {
                let on = if is_first { b } else { a };
                let light = cost.recip() + gives(on, to.translation, way, i < 3);
                let motor = &joint.motors[i];
                // One that slips holds no more than it can, however fast.
                let most = motor.max_force * h;
                stiff = motor_stiffness(motor, light, h).min(most);
                if stiff > 0.0 {
                    holds = wants.clamp(-most, most);
                }
                if holds != wants {
                    stiff = 0.0;
                }
            }
            self.weight.add(push, (holds - wants) / cost);
            self.inertia.free(push, cost + stiff);
        }
    }
}

/// How much a push of 1 at `at`, along or around `way`, gets the body going.
fn gives(body: &RigidBody, at: Vector, way: Both, is_along: bool) -> f32 {
    let ease = body.mass_properties().effective_world_inv_inertia;
    if is_along {
        let turn = (at - body.center_of_mass()).cross(way.linear);
        body.mass().recip() + turn.dot(ease * turn)
    } else {
        way.angular.dot(ease * way.angular)
    }
}

/// How strongly a motor works against each unit of speed, in a step. `light`
/// is how easily the two bodies move apart.
fn motor_stiffness(motor: &JointMotor, light: f32, h: f32) -> f32 {
    let stiff = h * (motor.damping + h * motor.stiffness);
    match motor.model {
        MotorModel::AccelerationBased => stiff / light,
        MotorModel::ForceBased => stiff,
    }
}
