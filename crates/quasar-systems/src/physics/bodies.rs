// What the bodies of entities are made from.
// Part of `simulation.rs`, which includes it.

impl Simulation {
    /// Makes or updates an entity's body. Returns whether it is new.
    fn place_body(&mut self, world: &World, e: Entity, character: bool) -> bool {
        let Some(global) = world.get::<GlobalTransform>(e) else {
            return false;
        };
        let (_, turn, at) = global.0.to_scale_rotation_translation();
        let now = Place { at, turn };
        if !at.is_finite() || !turn.is_finite() {
            return false;
        }
        let body = world.get::<Body>(e).copied().unwrap_or(Body {
            kind: BodyKind::Static,
            ..Body::default()
        });
        let follows = world.get::<Replica>(e).is_some();
        let character = character && !follows;
        let kind = if character || follows && body.kind == BodyKind::Dynamic {
            BodyKind::Kinematic
        } else {
            body.kind
        };
        let rapier_kind = match kind {
            BodyKind::Dynamic => RigidBodyType::Dynamic,
            BodyKind::Kinematic => RigidBodyType::KinematicPositionBased,
            BodyKind::Static => RigidBodyType::Fixed,
        };
        let mut new = false;
        let entry = self.bodies.entry(e).or_insert_with(|| {
            new = true;
            let handle = self.world.insert_body(
                RigidBodyBuilder::new(rapier_kind)
                    .pose(pose(now))
                    .user_data(u128::from(e.to_bits())),
            );
            BodyEntry {
                handle,
                place: now,
                velocity: Velocity::default(),
                kind,
                character,
                asleep: false,
                forced: false,
                steady: None,
                lift: 0.0,
                mass: 0.0,
            }
        });
        let Some(target) = self.world.raw_mut().bodies.get_mut(entry.handle) else {
            return new;
        };
        if entry.kind != kind {
            entry.kind = kind;
            entry.velocity = Velocity::default();
            target.set_body_type(rapier_kind, true);
        }
        entry.character = character;
        apply(target, &body);
        // Lifts are moved by `drive`, so that they push what is in the way.
        let jumped = !entry.place.near(&now) && (kind != BodyKind::Kinematic || character);
        if jumped {
            target.set_position(pose(now), true);
            entry.place = now;
        } else if kind == BodyKind::Dynamic {
            // Rounding, or only its place in 2D's drawing order.
            entry.place.at.z = if DIM == 2 { now.at.z } else { entry.place.at.z };
        }
        new
    }

    /// Shares a body's mass out over its colliders by size, and over its
    /// blocks and wheels by what they weigh.
    fn weigh(&mut self, world: &World, e: Entity) {
        let mass = mass_of(world, e);
        let Some(entry) = self.bodies.get_mut(&e) else {
            return;
        };
        entry.mass = mass;
        let raw = self.world.raw_mut();
        let Some(body) = raw.bodies.get(entry.handle) else {
            return;
        };
        let parts: Vec<(ColliderHandle, f32)> = body
            .colliders()
            .iter()
            .filter_map(|h| Some((*h, raw.colliders.get(*h)?)))
            // Blocks are weighed one by one.
            .filter(|(h, c)| {
                let own = entity(c.user_data);
                !own.is_some_and(|e| self.blocks.contains(e) && !is_own(&self.colliders, e, *h))
            })
            .map(|(h, c)| (h, if c.is_sensor() { 0.0 } else { c.volume() }))
            .collect();
        let wheels: Option<MassProperties> = self.vehicles.weight(e);
        let blocks = self.blocks.mass(e) + wheels.map_or(0.0, |w| w.mass());
        let total: f32 = blocks + parts.iter().map(|(_, v)| v).sum::<f32>();
        let mut weight = blocks;
        for (handle, volume) in parts {
            let Some(collider) = raw.colliders.get_mut(handle) else {
                continue;
            };
            let density = entity(collider.user_data)
                .and_then(|e| self.colliders.get(&e))
                .map_or(1.0, |c| c.source.collider.density.max(0.0));
            if collider.is_sensor() {
                collider.set_density(0.0);
            } else if mass > 0.0 && total > 0.0 {
                collider.set_mass(mass * volume / total);
            } else {
                collider.set_density(density);
                weight += density * volume;
            }
        }
        // Nothing with weight at all would neither fall nor be pushed.
        let extra = if mass > 0.0 && total <= 0.0 {
            mass
        } else if mass <= 0.0 && weight <= 0.0 {
            1.0
        } else {
            0.0
        };
        let share = if mass > 0.0 && total > 0.0 { mass / total } else { 1.0 };
        if let Some(body) = raw.bodies.get_mut(entry.handle)
            && !self.blocks.weigh(e, share, extra, wheels, body, &raw.colliders)
        {
            if let Some(mut wheels) = wheels {
                wheels.set_mass(wheels.mass() * share, true);
                body.set_additional_mass_properties(wheels, true);
            } else {
                body.set_additional_mass(extra, true);
            }
        }
    }
}

/// The weight a body was given, or 0.
fn mass_of(world: &World, e: Entity) -> f32 {
    world.get::<Body>(e).map_or(0.0, |b| b.mass.max(0.0))
}

/// Sets a body's own settings.
fn apply(target: &mut RigidBody, body: &Body) {
    if target.gravity_scale() != body.gravity {
        target.set_gravity_scale(body.gravity, true);
    }
    target.set_linear_damping(body.drag.max(0.0));
    target.set_angular_damping(body.turn_drag.max(0.0));
    let axes = locked(body);
    if target.locked_axes() != axes {
        target.set_locked_axes(axes, true);
    }
    target.enable_ccd(body.fast);
    target.set_additional_solver_iterations(usize::from(body.joint_steps));
}
