// What bodies are told each tick, and where they ended up.
// Part of `simulation.rs`, which includes it.

/// What a liquid does to something.
#[derive(Clone, Copy, Default)]
struct Soaked {
    /// How much of its weight it takes, and how much it slows it.
    lift: f32,
    drag: f32,
    depth: f32,
    flow: Vec3,
    lever: Vec3,
}

fn in_liquid(world: &World, e: Entity) -> Soaked {
    let floats = world.get::<quasar_components::Floats>(e);
    let liquid = world.get::<quasar_components::InLiquid>(e);
    liquid
        .zip(floats)
        .map_or_else(Soaked::default, |(liquid, floats)| {
            let (lift, drag) = liquid.forces(floats);
            Soaked {
                lift,
                drag,
                depth: liquid.depth,
                flow: liquid.flow,
                lever: liquid.lever,
            }
        })
}

impl Simulation {
    /// Hands the bodies their velocities and forces, and returns the
    /// kinematic ones that move this tick, with where from and where to.
    fn drive(
        &mut self,
        world: &mut World,
        gravity: Vec3,
        dt: f32,
    ) -> Vec<(RigidBodyHandle, Place, Place)> {
        let mut lifts = Vec::new();
        let raw = self.world.raw_mut();
        for (e, entry) in &mut self.bodies {
            if entry.character || entry.kind == BodyKind::Static {
                continue;
            }
            let Some(body) = raw.bodies.get_mut(entry.handle) else {
                continue;
            };
            let velocity = world.get::<Velocity>(*e).copied().unwrap_or_default();
            let follows = world.get::<Replica>(*e).is_some();
            if entry.kind == BodyKind::Dynamic {
                if velocity != entry.velocity
                    && velocity.linear.is_finite()
                    && velocity.angular.is_finite()
                {
                    // Rapier only keeps collisions off locked axes.
                    let free = |locked: [bool; 3]| {
                        Vec3::from_array(locked.map(|l| if l { 0.0 } else { 1.0 }))
                    };
                    let body_of = world.get::<Body>(*e).copied().unwrap_or_default();
                    let linear = velocity.linear * free(body_of.lock_move);
                    let angular = velocity.angular * free(body_of.lock_turn);
                    body.set_linvel(vector(linear), true);
                    body.set_angvel(turning(angular), true);
                    entry.velocity = velocity;
                }
                let force = world.get::<Force>(*e).copied().unwrap_or_default();
                let pushed = force != Force::default()
                    && force.push.is_finite()
                    && force.turn.is_finite();
                if entry.steady.is_some() {
                    body.reset_forces(false);
                    body.reset_torques(false);
                }
                let soaked = in_liquid(world, *e);
                let (lift, drag) = (soaked.lift, soaked.drag);
                let is_wet = lift > 0.0 || drag > 0.0;
                if !pushed && !is_wet {
                    if entry.steady.take().is_some() {
                        body.wake_up(true);
                    }
                    continue;
                }
                let force = if pushed { force } else { Force::default() };
                let mass = body.mass();
                // Slowed down, but never the other way.
                let drag = drag.min(0.5 / dt.max(1e-6));
                let falls = gravity * body.gravity_scale();
                let lifts_by = falls * -lift;
                let push = force.push + lifts_by * mass;
                let turn = force.turn + soaked.lever.cross(lifts_by * mass);

                let flow = if is_wet { soaked.flow * drag } else { Vec3::ZERO };
                let inertia = body.mass_properties().effective_world_inv_inertia;
                let now = Steady {
                    push: falls + flow + if mass > 0.0 { push / mass } else { Vec3::ZERO },
                    turn: turning_degrees(inertia * torque(turn)).map(f32::to_radians),
                    velocity: (pushed || flow != Vec3::ZERO).then_some(velocity),
                };
                // What is held still may fall asleep.
                if entry.steady.is_none_or(|before| !before.is_like(&now)) {
                    entry.steady = Some(now);
                    body.wake_up(true);
                }
                let slow = (vec3(body.linvel()) - soaked.flow) * (mass * drag);
                body.add_force(vector(push - slow), false);
                body.add_torque(torque(turn), false);
                if drag > 0.0 {
                    let spin = body.angvel() * -drag * dt;
                    body.set_angvel(body.angvel() + spin, false);
                }
                continue;
            }
            let (_, turn, at) = world
                .get::<GlobalTransform>(*e)
                .map(|g| g.0.to_scale_rotation_translation())
                .unwrap_or_default();
            let mut to = Place { at, turn };
            if !follows
                && velocity != Velocity::default()
                && velocity.linear.is_finite()
                && velocity.angular.is_finite()
            {
                to.at += vec3(vector(velocity.linear)) * dt;
                let radians = vec3_turn(turning(velocity.angular)) * dt;
                to.turn = (Quat::from_scaled_axis(radians) * to.turn).normalize();
                put(world, *e, &to);
            }
            if to != entry.place {
                lifts.push((entry.handle, entry.place, to));
                entry.place = to;
            }
        }
        lifts
    }

    fn walk(&self, world: &World, e: Entity) -> Option<Walk> {
        let character = world.get::<Character>(e)?;
        let state = world.get::<CharacterState>(e).copied().unwrap_or_default();
        let soaked = in_liquid(world, e);
        Some(Walk {
            entity: e,
            collider: self.colliders.get(&e)?.handle,
            walker: Walker {
                walk: vector(character.walk),
                drop: character.drop,
                climb: character.climb,
                swim: character.swim,
                gravity: character.gravity,
                max_slope: character.max_slope,
                step_height: character.step_height,
                mass: character.mass,
                liquid: WalkLiquid {
                    lift: soaked.lift,
                    drag: soaked.drag,
                    depth: soaked.depth,
                    flow: vector(soaked.flow),
                },
            },
            state: WalkState {
                on_ground: state.on_ground,
                climbing: state.climbing,
                rise: state.rise,
                jump: character.jump,
                carried: vector(state.carried),
                carrier: state.on.and_then(|on| Some(self.bodies.get(&on)?.handle)),
            },
            moved: Vector::ZERO,
            turned: 0.0,
            jumped: character.jump > 0.0,
        })
    }

    /// Writes where the bodies ended up back to their entities, parents
    /// first.
    fn write(&mut self, world: &mut World) {
        let mut nested = Vec::new();
        for (e, entry) in &mut self.bodies {
            let Some(body) = self.world.bodies.get(entry.handle) else {
                continue;
            };
            if entry.kind != BodyKind::Dynamic && !entry.character {
                continue;
            }
            let asleep = body.is_sleeping();
            if asleep && entry.asleep {
                continue;
            }
            entry.asleep = asleep;
            if !entry.character {
                let velocity = Velocity {
                    linear: vec3(body.linvel()),
                    angular: turning_degrees(body.angvel()),
                };
                if let Some(mut v) = world.get_mut::<Velocity>(*e) {
                    v.set_if_neq(velocity);
                }
                entry.velocity = velocity;
            }
            let mut now = place(body.position(), entry.place.at.z);
            if entry.character {
                // It never turns by itself; keep the game's rotation exactly.
                now.turn = entry.place.turn;
            }
            if now == entry.place {
                continue;
            }
            entry.place = now;
            if world.get::<ChildOf>(*e).is_some() {
                let depth = std::iter::successors(Some(*e), |e| {
                    world.get::<ChildOf>(*e).map(ChildOf::parent)
                })
                .count();
                nested.push((depth, *e, now));
            } else {
                put(world, *e, &now);
            }
        }
        nested.sort_by_key(|(depth, e, _)| (*depth, *e));
        for (_, e, now) in nested {
            put(world, e, &now);
        }
    }
}

/// A character on its way through a tick.
struct Walk {
    entity: Entity,
    collider: ColliderHandle,
    walker: Walker,
    state: WalkState,
    moved: Vector,
    turned: f32,
    jumped: bool,
}

fn vec3_turn(radians: AngVector) -> Vec3 {
    turning_degrees(radians) * (std::f32::consts::PI / 180.0)
}

/// Moves an entity to a place in the world, keeping its scale.
fn put(world: &mut World, e: Entity, to: &Place) {
    let mut at = to.at;
    let mut turn = to.turn;
    if let Some(parent) = world.get::<ChildOf>(e).map(ChildOf::parent) {
        let base = global(world, parent);
        at = base.inverse().transform_point3(at);
        turn = (base.to_scale_rotation_translation().1.inverse() * turn).normalize();
    }
    if let Some(mut t) = world.get_mut::<Transform>(e)
        && at.is_finite()
        && turn.is_finite()
        && (t.translation != at || t.rotation != turn)
    {
        t.translation = at;
        t.rotation = turn;
    }
}

/// Whether an entity, or what it is on, sits on a seat or is limp.
fn sits(world: &World, e: Entity) -> bool {
    let mut above = std::iter::successors(Some(e), |e| world.get::<ChildOf>(*e).map(ChildOf::parent));
    above.any(|e| world.get::<Sitting>(e).is_some() || world.get::<Limp>(e).is_some())
}
