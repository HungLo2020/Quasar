//! Wheels: springs that carry a [`Vehicle`], and what holds it to the
//! ground, in every step of the simulation.
use super::global;
use quasar_components::InLevel;
use quasar_components::vehicle::{Vehicle, VehicleState, Wheel, WheelState};
use quasar_components::{Transform, multiplayer::Replica};
use quasar_ecs::prelude::*;
use quasar_math::{Quat, Vec3};
use quasar_physics::rapier3d::dynamics::{RigidBody, RigidBodyHandle};
use quasar_physics::rapier3d::geometry::{ColliderHandle, Ray};
use quasar_physics::rapier3d::pipeline::{PhysicsWorld as Raw, QueryFilter, QueryFilterFlags};
use std::collections::BTreeMap;
use std::f32::consts::TAU;

/// The springs are set for this pull, which is that of the earth.
const PULL: f32 = 9.81;
/// How fast steering turns the wheels, in degrees a second.
const STEERING: f32 = 160.0;
/// It may lean so far before it is righted, in radians.
const LEANS: f32 = 0.6;
/// Rounds in which the wheels agree on who holds what.
const ROUNDS: usize = 6;

/// What drives in this tick.
#[derive(Default)]
pub(super) struct Vehicles {
    all: BTreeMap<Entity, Car>,
}

struct Car {
    handle: RigidBodyHandle,
    vehicle: Vehicle,
    state: VehicleState,
    wheels: Vec<Turning>,
    /// Its brakes were let go or pulled since the last tick.
    is_new: bool,
}

/// A wheel, and all that is known of it.
struct Turning {
    entity: Entity,
    wheel: Wheel,
    state: WheelState,
    /// Where it was put, from the body, and how its parent is turned there.
    at: Vec3,
    turn: Quat,
}

/// A wheel that stands on something, in one step.
struct Contact {
    wheel: usize,
    on: Option<RigidBodyHandle>,
    point: Vec3,
    /// Where it pushes the car, from the centre of mass.
    arm: Vec3,
    normal: Vec3,
    ahead: Vec3,
    side: Vec3,
    /// How fast the ground moves.
    ground: Vec3,
    /// How much it can hold.
    hold: f32,
    lift: f32,
    /// What the engine, the brakes and the ground's grip did so far.
    engine: f32,
    brake: f32,
    most_brake: f32,
    across: f32,
    slip: f32,
}

/// How a car moves, while a step is worked out.
struct Moving {
    linear: Vec3,
    angular: Vec3,
    lightness: f32,
    /// What a push that turns does to the turning.
    ease: [Vec3; 3],
}

impl Moving {
    fn of(body: &RigidBody) -> Self {
        let ease = body.mass_properties().effective_world_inv_inertia;
        Self {
            linear: body.linvel(),
            angular: body.angvel(),
            lightness: 1.0 / body.mass(),
            ease: [Vec3::X, Vec3::Y, Vec3::Z].map(|axis| ease * axis),
        }
    }

    fn turned(&self, by: Vec3) -> Vec3 {
        self.ease[0] * by.x + self.ease[1] * by.y + self.ease[2] * by.z
    }

    fn at(&self, arm: Vec3) -> Vec3 {
        self.linear + self.angular.cross(arm)
    }

    /// How much faster a push of 1 makes it there.
    fn gives(&self, arm: Vec3, way: Vec3) -> f32 {
        let turn = self.turned(arm.cross(way)).cross(arm);
        self.lightness + way.dot(turn)
    }

    fn push(&mut self, arm: Vec3, push: Vec3) {
        self.linear += push * self.lightness;
        self.angular += self.turned(arm.cross(push));
    }
}

/// How much of the weight each wheel carries when it stands level: together
/// all of it, without tipping.
fn shares(wheels: &[Vec3], center: Vec3) -> Vec<f32> {
    let even = 1.0 / wheels.len().max(1) as f32;
    // The most even one of a + b x + c z.
    let mut sums = [[0.0_f64; 4]; 3];
    for at in wheels {
        let row = [1.0, f64::from(at.x - center.x), f64::from(at.z - center.z)];
        for i in 0..3 {
            for j in 0..3 {
                sums[i][j] += row[i] * row[j];
            }
        }
    }
    let size = sums[1][1].max(sums[2][2]).max(1e-6);
    // One after another they can't carry across; that has to come from
    // elsewhere.
    sums[1][1] += size * 1e-6;
    sums[2][2] += size * 1e-6;
    sums[0][3] = 1.0;
    for i in 0..3 {
        for j in 0..3 {
            if i != j {
                let part = sums[j][i] / sums[i][i];
                let own = sums[i];
                for (to, own) in sums[j].iter_mut().zip(own) {
                    *to -= part * own;
                }
            }
        }
    }
    let [a, b, c] = [0, 1, 2].map(|i| sums[i][3] / sums[i][i]);
    let all: Vec<f32> = wheels
        .iter()
        .map(|at| (a + b * f64::from(at.x - center.x) + c * f64::from(at.z - center.z)) as f32)
        .collect();
    if all.iter().all(|s| s.is_finite() && *s > even * 0.02) {
        all
    } else {
        // The weight is not between the wheels.
        vec![even; wheels.len()]
    }
}

fn at_least(value: f32, least: f32) -> f32 {
    if value.is_finite() {
        value.max(least)
    } else {
        least
    }
}

/// The most that steering makes sense for: as sharp a bend as the wheels
/// can hold at this speed.
fn sharpest(speed: f32, length: f32, grip: f32) -> f32 {
    let bend = length * grip * PULL * 1.3 / (speed * speed).max(1e-3);
    bend.atan().to_degrees()
}

impl Vehicles {
    /// Looks what drives in this level.
    pub fn follow(
        &mut self,
        world: &mut World,
        level: InLevel,
        body: impl Fn(Entity) -> Option<RigidBodyHandle>,
    ) {
        let before = std::mem::take(&mut self.all);
        let mut found = world.query_filtered::<(Entity, &InLevel, &Vehicle), Without<Replica>>();
        let found: Vec<_> = found
            .iter(world)
            .filter(|(_, l, _)| **l == level)
            .map(|(e, _, v)| (e, *v))
            .collect();
        for (entity, vehicle) in found {
            let Some(handle) = body(entity) else {
                continue;
            };
            let base = global(world, entity);
            let (scale, turn, middle) = base.to_scale_rotation_translation();
            let scale = scale.abs().max_element();
            let mut wheels = Vec::new();
            let mut stack = vec![entity];
            while let Some(parent) = stack.pop() {
                let below = world.get::<Children>(parent);
                let below: Vec<Entity> = below.map(|c| c.iter().collect()).unwrap_or_default();
                for e in below.iter().rev() {
                    if world.get::<Vehicle>(*e).is_none() {
                        stack.push(*e);
                    }
                }
                for entity in below {
                    let (Some(wheel), Some(now)) =
                        (world.get::<Wheel>(entity), world.get::<Transform>(entity))
                    else {
                        continue;
                    };
                    let mut state = world.get::<WheelState>(entity).copied().unwrap_or_default();
                    let rest = *state.rest.get_or_insert(*now);
                    let above = global(world, parent);
                    let at = above.transform_point3(rest.translation) - middle;
                    let above = above.to_scale_rotation_translation().1;
                    let radius = at_least(wheel.radius * scale, 0.01);
                    let width = at_least(wheel.width * scale, 0.01);
                    let wheel = Wheel {
                        radius,
                        width,
                        travel: at_least(wheel.travel * scale, 0.001),
                        spring: at_least(wheel.spring, 0.1).min(20.0),
                        damping: at_least(wheel.damping, 0.0).min(4.0),
                        grip: at_least(wheel.grip, 0.0),
                        steers: if wheel.steers.is_finite() {
                            wheel.steers.clamp(-89.0, 89.0)
                        } else {
                            0.0
                        },
                        ..*wheel
                    };
                    wheels.push(Turning {
                        entity,
                        wheel,
                        state,
                        at: turn.inverse() * at,
                        turn: turn.inverse() * above,
                    });
                }
            }
            wheels.sort_by_key(|w| w.entity);
            let finite = |v: f32, least: f32, most: f32| {
                if v.is_finite() {
                    v.clamp(least, most)
                } else {
                    0.0
                }
            };
            let vehicle = Vehicle {
                throttle: finite(vehicle.throttle, -1.0, 1.0),
                steer: finite(vehicle.steer, -1.0, 1.0),
                brake: finite(vehicle.brake, 0.0, 1.0),
                acceleration: at_least(vehicle.acceleration, 0.0),
                top_speed: at_least(vehicle.top_speed, 0.0),
                reverse_speed: at_least(vehicle.reverse_speed, 0.0),
                braking: at_least(vehicle.braking, 0.0),
                rolling: at_least(vehicle.rolling, 0.0),
                tipping: finite(vehicle.tipping, 0.0, 1.0),
            };
            let car = Car {
                handle,
                vehicle,
                state: VehicleState::default(),
                wheels,
                is_new: before
                    .get(&entity)
                    .is_none_or(|b| b.vehicle.brake != vehicle.brake),
            };
            self.all.insert(entity, car);
        }
    }

    /// How far the wheels of `entity` reach out of its middle.
    pub fn reach(&self, entity: Entity) -> f32 {
        let wheels = self.all.get(&entity).map_or(&[][..], |c| &c.wheels);
        let reach = wheels
            .iter()
            .map(|w| w.at.length() + w.wheel.radius + w.wheel.travel * 2.0 + w.wheel.width);
        reach.fold(0.0, f32::max)
    }

    /// Pushes everything that drives, just before a step of `h` seconds.
    pub fn step(&mut self, raw: &mut Raw, gravity: Vec3, h: f32) {
        for car in self.all.values_mut() {
            car.step(raw, gravity, h);
        }
    }

    /// Writes how it went, and where the wheels are.
    pub fn write(&mut self, world: &mut World) {
        for (entity, car) in &self.all {
            if let Some(mut state) = world.get_mut::<VehicleState>(*entity) {
                state.set_if_neq(car.state);
            }
            for w in &car.wheels {
                let rest = w.state.rest.unwrap_or_default();
                let inside = w.turn.inverse();
                let scale = global(world, *entity).to_scale_rotation_translation().0;
                let up = w.state.up / scale.abs().max_element().max(1e-6);
                let steered = Quat::from_rotation_y(-w.state.steered.to_radians());
                let rolled = Quat::from_rotation_x(-w.state.rolled.to_radians());
                let now = Transform {
                    translation: rest.translation + inside * Vec3::Y * up,
                    rotation: (inside * steered * rolled * w.turn * rest.rotation).normalize(),
                    ..rest
                };
                if let Some(mut transform) = world.get_mut::<Transform>(w.entity) {
                    transform.set_if_neq(now);
                }
                if let Some(mut state) = world.get_mut::<WheelState>(w.entity) {
                    state.set_if_neq(w.state);
                }
            }
        }
    }
}

impl Car {
    /// It sleeps where it stands.
    fn rest(&mut self) {
        for w in &mut self.wheels {
            w.state.turning = 0.0;
            w.state.slip = 0.0;
        }
        let on_ground = self.wheels.iter().filter(|w| w.state.ground.is_some());
        self.state = VehicleState {
            speed: 0.0,
            on_ground: on_ground.count() as u32,
        };
    }

    fn step(&mut self, raw: &mut Raw, gravity: Vec3, h: f32) {
        let Some(body) = raw.bodies.get(self.handle) else {
            return;
        };
        if !body.is_dynamic() || !body.is_enabled() || self.wheels.is_empty() || body.mass() <= 0.0
        {
            return;
        }
        let place = *body.position();
        let (turn, middle) = (place.rotation, body.center_of_mass());
        let (up, mass) = (turn * Vec3::Y, body.mass());
        let pull = gravity * body.gravity_scale();
        let v = self.vehicle;
        let forward = turn * Vec3::NEG_Z;
        let speed = body.linvel().dot(forward);

        // Steering.
        let ends = |w: &Turning| w.at.z;
        let front = self.wheels.iter().map(ends).fold(f32::MAX, f32::min);
        let back = self.wheels.iter().map(ends).fold(f32::MIN, f32::max);
        let grip = self.wheels.iter().map(|w| w.wheel.grip).fold(0.0, f32::max);
        let most = sharpest(speed, (back - front).max(0.1), grip);
        for w in &mut self.wheels {
            let to = v.steer * w.wheel.steers;
            let to = to.clamp(-most, most);
            let by = STEERING * h;
            w.state.steered += (to - w.state.steered).clamp(-by, by);
        }

        // Parked, one look at each wheel's place is enough.
        let rests = body.is_sleeping() && v.throttle == 0.0 && !self.is_new;
        if rests
            && self
                .wheels
                .iter()
                .all(|w| is_there(raw, self.handle, w, up))
        {
            self.rest();
            return;
        }
        // Standing on the ground.
        let found: Vec<_> = self
            .wheels
            .iter()
            .map(|w| find_ground(raw, self.handle, w, place.translation, turn))
            .collect();
        if body.is_sleeping() {
            let same = |(w, found): (&Turning, &Option<Ground>)| match found {
                Some(g) => w.state.ground.is_some() && (g.up - w.state.up).abs() < 0.01,
                None => w.state.ground.is_none(),
            };
            let still = self.wheels.iter().zip(&found).all(same);
            if still && rests {
                for (w, found) in self.wheels.iter_mut().zip(&found) {
                    if let Some(g) = found {
                        w.state.point = g.point;
                    }
                }
                self.rest();
                return;
            }
        }

        let mut now = Moving::of(body);
        now.linear += pull * h;
        let places: Vec<Vec3> = self.wheels.iter().map(|w| w.at).collect();
        let shares = shares(&places, turn.inverse() * (middle - place.translation));
        let mut contacts = Vec::new();
        for (i, (w, found)) in self.wheels.iter_mut().zip(found).enumerate() {
            let Some(g) = found else {
                w.state.ground = None;
                w.state.slip = 0.0;
                // It hangs down, though not at once.
                let down = (w.state.up + w.wheel.travel) * (1.0 - (-12.0 * h).exp());
                w.state.up -= down;
                continue;
            };
            w.state.ground = g.entity;
            w.state.point = g.point;
            w.state.up = g.up;
            let on = raw.colliders.get(g.collider);
            let parent = on.and_then(|c| c.parent());
            let under = parent.and_then(|b| raw.bodies.get(b));
            let ground = under.map_or(Vec3::ZERO, |b| b.velocity_at_point(g.point));
            // A slippery ground holds less.
            let friction = on.map_or(1.0, |c| (c.friction() / 0.5).clamp(0.0, 2.0));
            let arm = g.point - middle;

            // The spring: worked out for the end of the step, so that it
            // never swings up, however stiff.
            let own = mass * shares[i];
            let swing = TAU * w.wheel.spring;
            let (mut k, c) = (own * swing * swing, 2.0 * w.wheel.damping * own * swing);
            let mut push = own * PULL;
            let deep = g.up - w.wheel.travel * 0.7;
            if deep > 0.0 {
                // The end of the spring is much harder.
                push += k * 8.0 * deep;
                push += k * g.up;
                k *= 9.0;
            } else {
                push += k * g.up;
            }
            let closing = -(now.at(arm) - ground).dot(g.normal);
            let force = (push + (k * h + c) * closing) / (1.0 + (h * c + h * h * k) / own);
            let lift = force.max(0.0) * h;

            let axis = turn * Quat::from_rotation_y(-w.state.steered.to_radians()) * Vec3::X;
            let ahead = g.normal.cross(axis).normalize_or(forward);
            // `cross` of up and right points ahead.
            let side = ahead.cross(g.normal);
            contacts.push(Contact {
                wheel: i,
                on: under.filter(|b| b.is_dynamic()).and(parent),
                point: g.point,
                arm,
                normal: g.normal,
                ahead,
                side,
                ground,
                hold: w.wheel.grip * friction * lift,
                lift,
                engine: 0.0,
                brake: 0.0,
                most_brake: 0.0,
                across: 0.0,
                slip: 0.0,
            });
        }
        for c in &mut contacts {
            now.push(c.arm, c.normal * c.lift);
            // Grip works on it higher up than where the wheels touch, or it
            // tips over like a toy.
            let high = -c.arm.dot(up) * (1.0 - v.tipping);
            c.arm += up * high;
        }

        // The engine and the brakes.
        let against = v.throttle * speed < 0.0 && speed.abs() > 0.5;
        let top = if v.throttle < 0.0 {
            v.reverse_speed
        } else {
            v.top_speed
        };
        let left = (1.0 - (speed.abs() / top.max(1e-3)).powi(3)).max(0.0);
        let engine = if against {
            0.0
        } else {
            v.throttle * v.acceleration * left * mass * h
        };
        let drives = |c: &&mut Contact| self.wheels[c.wheel].wheel.drives;
        // One wheel alone doesn't get it all.
        let all = self.wheels.iter().filter(|w| w.wheel.drives).count();
        let driving = contacts.iter_mut().filter(drives).count();
        let driving = driving.max(all.div_ceil(2)).max(1) as f32;
        for c in contacts.iter_mut().filter(drives) {
            c.engine = engine / driving;
        }
        let held = if against { v.throttle.abs() } else { 0.0 };
        let held = held.max(v.brake) * v.braking * mass * h;
        let brakes = |c: &&mut Contact| self.wheels[c.wheel].wheel.brakes;
        let braking = contacts.iter_mut().filter(brakes).count().max(1) as f32;
        for c in contacts.iter_mut().filter(brakes) {
            c.most_brake = held / braking;
        }
        let standing = contacts.len().max(1) as f32;
        for c in &mut contacts {
            c.most_brake += v.rolling * mass * h / standing;
            now.push(c.arm, c.ahead * c.engine);
        }

        // What the ground holds.
        for _ in 0..ROUNDS {
            for c in &mut contacts {
                let off = now.at(c.arm) - c.ground;
                let (old_brake, old_across) = (c.brake, c.across);
                let brake = c.brake - off.dot(c.ahead) / now.gives(c.arm, c.ahead);
                c.brake = brake.clamp(-c.most_brake, c.most_brake);
                c.across -= off.dot(c.side) / now.gives(c.arm, c.side);
                let along = c.engine + c.brake;
                let wanted = along.hypot(c.across);
                c.slip = if c.hold > 0.0 { wanted / c.hold } else { 0.0 };
                if wanted > c.hold {
                    let part = c.hold / wanted;
                    c.brake = along * part - c.engine;
                    c.across *= part;
                }
                let push = c.ahead * (c.brake - old_brake) + c.side * (c.across - old_across);
                now.push(c.arm, push);
            }
        }
        // Far over, something rights it, more the less it may tip.
        let level = -pull.normalize_or_zero();
        let over = up.dot(level).clamp(-1.0, 1.0).acos() - LEANS;
        if level != Vec3::ZERO && over > 0.0 {
            // On its back, over its side.
            let axis = up.cross(level).normalize_or(forward);
            let rights = (over * 25.0).min(12.0) - now.angular.dot(axis) * 3.0;
            now.angular += axis * (rights * (1.0 - v.tipping) * h);
        }
        now.linear -= pull * h;
        if now.linear.is_finite() && now.angular.is_finite() {
            let wake = v.throttle != 0.0 || self.is_new;
            if let Some(body) = raw.bodies.get_mut(self.handle) {
                body.set_linvel(now.linear, wake);
                body.set_angvel(now.angular, wake);
                if wake || body.is_sleeping() {
                    body.wake_up(true);
                }
            }
        }
        for c in &contacts {
            // What it stands on is pushed back.
            if let Some(under) = c.on.and_then(|b| raw.bodies.get_mut(b)) {
                let push = c.normal * c.lift + c.ahead * (c.engine + c.brake) + c.side * c.across;
                under.apply_impulse_at_point(-push, c.point, true);
            }
        }

        // Turning.
        for c in &contacts {
            let w = &mut self.wheels[c.wheel];
            let speed = (now.at(c.point - middle) - c.ground).dot(c.ahead);
            w.state.turning = (speed / w.wheel.radius).to_degrees();
            w.state.slip = c.slip;
        }
        for w in &mut self.wheels {
            if w.state.ground.is_none() {
                let radius = w.wheel.radius;
                let (to, by) = if v.brake > 0.0 && w.wheel.brakes {
                    (0.0, v.brake * v.braking)
                } else if w.wheel.drives && v.throttle != 0.0 {
                    (v.throttle * top, v.throttle.abs() * v.acceleration)
                } else {
                    (0.0, v.rolling)
                };
                let (to, by) = (to / radius, by * h * 2.0 / radius);
                let (to, by) = (to.to_degrees(), by.to_degrees());
                w.state.turning += (to - w.state.turning).clamp(-by, by);
            }
            w.state.rolled = (w.state.rolled + w.state.turning * h) % 360.0;
        }
        self.state = VehicleState {
            speed: now.linear.dot(forward),
            on_ground: contacts.len() as u32,
        };
    }
}

/// What is under a wheel.
struct Ground {
    collider: ColliderHandle,
    entity: Option<Entity>,
    point: Vec3,
    normal: Vec3,
    /// How far the wheel is pushed up by it.
    up: f32,
}

/// What a wheel of `own` stands on: what the car itself collides with.
fn solid(raw: &Raw, own: RigidBodyHandle) -> QueryFilter<'_> {
    QueryFilter {
        flags: QueryFilterFlags::EXCLUDE_SENSORS,
        exclude_rigid_body: Some(own),
        groups: raw.bodies.get(own).and_then(|b| {
            let first = b.colliders().first()?;
            Some(raw.colliders.get(*first)?.collision_groups())
        }),
        ..QueryFilter::default()
    }
}

/// Whether the ground is still where the wheel stood on it.
fn is_there(raw: &Raw, own: RigidBodyHandle, w: &Turning, up: Vec3) -> bool {
    const ROOM: f32 = 0.02;
    let ray = Ray::new(w.state.point + up * ROOM, -up);
    let queries = raw.query_pipeline_with_filter(solid(raw, own));
    w.state.ground.is_some()
        && queries
            .cast_ray(&ray, ROOM * 2.0, true)
            .is_some_and(|h| h.1 > 0.0)
}

fn find_ground(
    raw: &Raw,
    own: RigidBodyHandle,
    w: &Turning,
    middle: Vec3,
    turn: Quat,
) -> Option<Ground> {
    let up = turn * Vec3::Y;
    let steer = Quat::from_rotation_y(-w.state.steered.to_radians());
    let travel = w.wheel.travel;
    let top = middle + turn * w.at + up * travel;
    let queries = raw.query_pipeline_with_filter(solid(raw, own));
    let entity = |handle: ColliderHandle| {
        let collider = raw.colliders.get(handle)?;
        let body = collider.parent().and_then(|b| raw.bodies.get(b));
        super::three::entity(body.map_or(collider.user_data, |b| b.user_data))
            .or_else(|| super::three::entity(collider.user_data))
    };
    // Rays down from its middle along its round side say how high it has to
    // be to stand on what is there: casting its whole shape is far less exact.
    let (right, ahead) = (turn * steer * Vec3::X, turn * steer * Vec3::NEG_Z);
    let radius = w.wheel.radius;
    let mut best: Option<Ground> = None;
    for (along, across) in FEELERS {
        let along = along * radius;
        let under = (radius * radius - along * along).sqrt();
        let from = top + ahead * along + right * (across * w.wheel.width);
        let ray = Ray::new(from, -up);
        let Some((collider, hit)) =
            queries.cast_ray_and_get_normal(&ray, travel * 2.0 + under, true)
        else {
            continue;
        };
        let high = travel - (hit.time_of_impact - under);
        // It is stuck in what is right there, and what is steep is no ground.
        if hit.time_of_impact <= 0.0
            || hit.normal.dot(up) < 0.35
            || best.as_ref().is_some_and(|b| b.up >= high)
        {
            continue;
        }
        // On an edge it is pushed by how it is round, elsewhere by how the
        // ground lies.
        let round = (up * under - ahead * along) / radius;
        let normal = if round.dot(hit.normal) > 0.9 {
            hit.normal
        } else {
            (round + up).normalize_or(up)
        };
        best = Some(Ground {
            collider,
            entity: entity(collider),
            point: from - up * hit.time_of_impact - right * (across * w.wheel.width),
            normal,
            up: high,
        });
    }
    best.map(|b| Ground {
        up: b.up.min(travel),
        ..b
    })
}

/// Where the rays of a wheel are: ahead of its middle in radii, and to the
/// side in widths.
const FEELERS: [(f32, f32); 9] = [
    (0.0, 0.0),
    (0.26, 0.4),
    (-0.26, -0.4),
    (0.5, 0.0),
    (-0.5, 0.0),
    (0.71, -0.4),
    (-0.71, 0.4),
    (0.87, 0.0),
    (-0.87, 0.0),
];
