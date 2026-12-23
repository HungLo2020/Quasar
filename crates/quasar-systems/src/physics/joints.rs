// What ties bodies together.
// Part of `simulation.rs`, which includes it.

impl Simulation {
    /// What a joint on `e` ties it to.
    fn above(&self, world: &World, e: Entity) -> Option<Entity> {
        std::iter::successors(world.get::<ChildOf>(e).map(ChildOf::parent), |e| {
            world.get::<ChildOf>(*e).map(ChildOf::parent)
        })
        .find(|e| self.bodies.contains_key(e) || self.colliders.contains_key(e))
    }

    /// Makes or updates an entity's joint.
    fn place_joint(&mut self, world: &World, e: Entity) {
        let old = self.joints.remove(&e);
        let Some(joint) = world.get::<Joint>(e).copied() else {
            if let Some(old) = old {
                self.world.remove_impulse_joint(old.handle);
            }
            return;
        };
        let above = self.above(world, e).and_then(|e| self.bodies.get(&e));
        let Some(child) = self.bodies.get(&e) else {
            if let Some(old) = old {
                self.world.remove_impulse_joint(old.handle);
            }
            return;
        };
        let parent = match above {
            Some(parent) => parent.handle,
            None => match self.anchor {
                Some(anchor) => anchor,
                None => {
                    let anchor = self.world.raw_mut().insert_body(RigidBodyBuilder::fixed());
                    self.anchor = Some(anchor);
                    anchor
                }
            },
        };
        let raw = self.world.raw_mut();
        if let Some(old) = old {
            let fits = old.child == child.handle
                && old.parent == parent
                && same_ties(&old.joint, &joint)
                && raw.impulse_joints.contains(old.handle);
            if fits {
                if old.joint != joint
                    && let Some(live) = raw.impulse_joints.get_mut(old.handle, true) {
                    adjust(&mut live.data, &joint);
                }
                self.joints.insert(e, JointEntry { joint, ..old });
                return;
            }
            raw.remove_impulse_joint(old.handle);
        }
        let (Some(a), Some(b)) = (raw.bodies.get(parent), raw.bodies.get(child.handle)) else {
            return;
        };
        let scale = global(world, e).to_scale_rotation_translation().0;
        let anchor = vector(Vec3::from_array(joint.anchor) * scale);
        // The child in the parent's space, as they are now.
        let relative = a.position().inverse() * *b.position();
        let mut made: GenericJoint = match joint.joint {
            JointKind::Rope { length } => RopeJointBuilder::new(length.max(0.0)).build().into(),
            JointKind::Spring {
                length,
                stiffness,
                damping,
            } => SpringJointBuilder::new(length.max(0.0), stiffness.max(0.0), damping.max(0.0))
                .build()
                .into(),
            JointKind::Fixed => GenericJoint::new(JointAxesMask::LOCKED_FIXED_AXES),
            JointKind::Hinge { .. } => GenericJoint::new(JointAxesMask::LOCKED_REVOLUTE_AXES),
            JointKind::Slider { .. } => GenericJoint::new(JointAxesMask::LOCKED_PRISMATIC_AXES),
            JointKind::Ball => GenericJoint::new(BALL),
        };
        match joint.joint {
            JointKind::Rope { .. } | JointKind::Spring { .. } => {
                let at = vector(Vec3::from_array(joint.parent_anchor));
                let at = match (above, parent) {
                    (Some(_), _) => at,
                    // From the spot it is at.
                    (None, _) => relative.translation + at,
                };
                made.set_local_anchor1(at);
                made.set_local_anchor2(anchor);
            }
            kind => {
                let turn = match kind {
                    JointKind::Hinge { axis, .. } if DIM == 3 => along(axis),
                    JointKind::Slider { axis, .. } => along(axis),
                    _ => along([1.0, 0.0, 0.0]),
                };
                let frame = Pose::from_parts(anchor, turn);
                made.set_local_frame1(relative * frame);
                made.set_local_frame2(frame);
            }
        }
        adjust(&mut made, &joint);
        let handle = raw.insert_impulse_joint(parent, child.handle, made);
        self.joints.insert(
            e,
            JointEntry {
                handle,
                joint,
                child: child.handle,
                parent,
            },
        );
    }
}

/// Whether two joints are tied alike, so that one can become the other
/// without losing its angle.
fn same_ties(a: &Joint, b: &Joint) -> bool {
    let kind = match (a.joint, b.joint) {
        (JointKind::Hinge { axis: a, .. }, JointKind::Hinge { axis: b, .. })
        | (JointKind::Slider { axis: a, .. }, JointKind::Slider { axis: b, .. }) => a == b,
        (a, b) => a == b,
    };
    kind && a.anchor == b.anchor && a.parent_anchor == b.parent_anchor
}

/// Sets what can change while a joint holds: limits and motor.
fn adjust(joint: &mut GenericJoint, from: &Joint) {
    joint.set_contacts_enabled(from.collide);
    let (axis, limits, speed) = match from.joint {
        JointKind::Hinge { limits, .. } => (
            JointAxis::AngX,
            limits.map(f32::to_radians),
            from.motor_speed.to_radians(),
        ),
        JointKind::Slider { limits, .. } => (JointAxis::LinX, limits, from.motor_speed),
        _ => return,
    };
    let bit = JointAxesMask::from(axis);
    joint.limit_axes.remove(bit);
    joint.motor_axes.remove(bit);
    if limits[0] < limits[1] {
        joint.set_limits(axis, limits);
    }
    if from.motor_force > 0.0 {
        joint.set_motor_velocity(axis, speed, 100.0);
        joint.set_motor_max_force(axis, from.motor_force);
    }
}
