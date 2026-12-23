//! Wheels: what makes a [`Vehicle`] drive, with
//! [`quasar_physics::vehicle3`], in every step of the simulation.
use super::global;
use quasar_components::InLevel;
use quasar_components::vehicle::{Vehicle, VehicleState, Wheel, WheelState};
use quasar_components::{Transform, multiplayer::Replica};
use quasar_ecs::prelude::*;
use quasar_math::{Quat, Vec3};
use quasar_physics::dim3::Moved;
use quasar_physics::rapier3d::dynamics::RigidBodyHandle;
use quasar_physics::rapier3d::geometry::ColliderHandle;
use quasar_physics::rapier3d::pipeline::{PhysicsWorld as Raw, QueryFilter};
use quasar_physics::vehicle3::{self, Controls, Setup};
use std::collections::BTreeMap;

/// What drives in this tick.
#[derive(Default)]
pub(super) struct Vehicles {
    all: BTreeMap<Entity, Car>,
}

struct Car {
    handle: RigidBodyHandle,
    vehicle: Vehicle,
    drives: vehicle3::Vehicle,
    /// Of each wheel of `drives`.
    nodes: Vec<Node>,
}

/// The node of a wheel.
struct Node {
    entity: Entity,
    /// Where it was put, and how its parent is turned there, from the body.
    rest: Transform,
    turn: Quat,
    /// What it stands on.
    ground: Option<Entity>,
}

/// The most that the two tracks go faster and slower than their middle: as
/// sharp a bend as they can hold at this speed.
fn sharpest(drives: &vehicle3::Vehicle) -> f32 {
    let sides = drives.wheels.iter().map(|w| w.at.x);
    let (left, right) = sides.fold((f32::MAX, f32::MIN), |(l, r), x| (l.min(x), r.max(x)));
    let grip = drives.wheels.iter().map(|w| w.grip).fold(0.0, f32::max);
    let hold = grip * drives.setup.track_side_grip * 9.81;
    hold * (right - left).max(0.1) * 0.5 / drives.state.speed.abs().max(1e-3)
}

fn controls(vehicle: &Vehicle, drives: &vehicle3::Vehicle) -> Controls {
    let (throttle, steer, brake) = (vehicle.throttle, vehicle.steer, vehicle.brake);
    if !vehicle.tracks {
        return Controls::wheels(throttle, steer, brake);
    }
    // In speeds, so that it turns on the spot though it goes back slower.
    let (top, reverse) = (vehicle.top_speed.max(1e-3), vehicle.reverse_speed.max(1e-3));
    let part = |speed: f32| speed / if speed < 0.0 { reverse } else { top };
    let steer = if steer.is_finite() { steer } else { 0.0 };
    let turn = steer.clamp(-1.0, 1.0) * reverse.min(top).min(sharpest(drives));
    let ahead = throttle.clamp(-1.0, 1.0);
    let ahead = ahead * if ahead < 0.0 { reverse } else { top };
    let ahead = ahead.clamp(turn.abs() - reverse, top - turn.abs());
    Controls::tracks(part(ahead + turn), part(ahead - turn), brake)
}

impl Vehicles {
    /// Hands over `entity`, which went to another level.
    pub fn hand_over(&mut self, to: &mut Self, entity: Entity, moved: &Moved) {
        if let Some(mut car) = self.all.remove(&entity)
            && let Some(handle) = moved.body(car.handle)
        {
            car.handle = handle;
            to.all.insert(entity, car);
        }
    }

    /// Looks what drives in this level.
    pub fn follow(
        &mut self,
        world: &mut World,
        level: InLevel,
        body: impl Fn(Entity) -> Option<RigidBodyHandle>,
    ) {
        let mut before = std::mem::take(&mut self.all);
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
            let known = before
                .remove(&entity)
                .filter(|car| car.handle == handle)
                .unwrap_or_else(|| Car {
                    handle,
                    vehicle,
                    drives: vehicle3::Vehicle::default(),
                    nodes: Vec::new(),
                });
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
                    let state = world.get::<WheelState>(entity).copied().unwrap_or_default();
                    let rest = state.rest.unwrap_or(*now);
                    let above = global(world, parent);
                    let at = above.transform_point3(rest.translation) - middle;
                    let above = above.to_scale_rotation_translation().1;
                    let last = known.nodes.iter().position(|n| n.entity == entity);
                    let last = last.map(|i| known.drives.wheels[i].state);
                    let drives = vehicle3::Wheel {
                        at: turn.inverse() * at,
                        turn: Quat::IDENTITY,
                        radius: wheel.radius * scale,
                        width: wheel.width * scale,
                        travel: wheel.travel * scale,
                        spring: wheel.spring,
                        damping: wheel.damping,
                        grip: wheel.grip,
                        drives: wheel.drives,
                        steers: wheel.steers,
                        brakes: wheel.brakes,
                        state: vehicle3::WheelState {
                            ground: last.and_then(|l| l.ground),
                            point: state.point,
                            up: state.up,
                            turning: state.turning,
                            slip: state.slip,
                            steered: state.steered,
                            rolled: state.rolled,
                        },
                    };
                    let node = Node {
                        entity,
                        rest,
                        turn: turn.inverse() * above,
                        ground: state.ground,
                    };
                    wheels.push((node, drives));
                }
            }
            wheels.sort_by_key(|(node, _)| node.entity);
            let (nodes, wheels) = wheels.into_iter().unzip();
            let setup = Setup {
                acceleration: vehicle.acceleration,
                top_speed: vehicle.top_speed,
                reverse_speed: vehicle.reverse_speed,
                braking: vehicle.braking,
                rolling: vehicle.rolling,
                tipping: vehicle.tipping,
                track_side_grip: vehicle.track_side_grip,
            };
            let car = Car {
                handle,
                vehicle,
                drives: vehicle3::Vehicle {
                    setup,
                    wheels,
                    state: known.drives.state,
                },
                nodes,
            };
            self.all.insert(entity, car);
        }
    }

    /// How far the wheels of `entity` reach out of its middle.
    pub fn reach(&self, entity: Entity) -> f32 {
        let wheels = self.all.get(&entity).map_or(&[][..], |c| &c.drives.wheels);
        let reach = wheels
            .iter()
            .map(|w| w.at.length() + w.radius + w.travel * 2.0 + w.width);
        reach.fold(0.0, f32::max)
    }

    /// Pushes everything that drives, just before a step of `h` seconds.
    pub fn step(&mut self, raw: &mut Raw, h: f32) {
        for car in self.all.values_mut() {
            let controls = controls(&car.vehicle, &car.drives);
            let filter = QueryFilter::default();
            car.drives.drive(raw, car.handle, controls, filter, h);
        }
        for car in self.all.values_mut() {
            for (node, wheel) in car.nodes.iter_mut().zip(&car.drives.wheels) {
                node.ground = wheel.state.ground.and_then(|c| owner(raw, c));
            }
        }
    }

    /// Writes how it went, and where the wheels are.
    pub fn write(&mut self, world: &mut World) {
        for (entity, car) in &self.all {
            if let Some(mut state) = world.get_mut::<VehicleState>(*entity) {
                state.set_if_neq(VehicleState {
                    speed: car.drives.state.speed,
                    on_ground: car.drives.state.on_ground,
                });
            }
            let scale = global(world, *entity).to_scale_rotation_translation().0;
            let scale = scale.abs().max_element().max(1e-6);
            for (node, wheel) in car.nodes.iter().zip(&car.drives.wheels) {
                let (rest, state) = (node.rest, wheel.state);
                let inside = node.turn.inverse();
                let up = state.up / scale;
                let steered = Quat::from_rotation_y(-state.steered.to_radians());
                let rolled = Quat::from_rotation_x(-state.rolled.to_radians());
                let turned = inside * steered * rolled * node.turn * rest.rotation;
                let now = Transform {
                    translation: rest.translation + inside * Vec3::Y * up,
                    rotation: turned.normalize(),
                    ..rest
                };
                if let Some(mut transform) = world.get_mut::<Transform>(node.entity) {
                    transform.set_if_neq(now);
                }
                if let Some(mut of) = world.get_mut::<WheelState>(node.entity) {
                    of.set_if_neq(WheelState {
                        ground: node.ground,
                        point: state.point,
                        up: state.up,
                        turning: state.turning,
                        slip: state.slip,
                        steered: state.steered,
                        rolled: state.rolled,
                        rest: Some(rest),
                    });
                }
            }
        }
    }
}

/// The entity that a collider is of.
fn owner(raw: &Raw, collider: ColliderHandle) -> Option<Entity> {
    let collider = raw.colliders.get(collider)?;
    let body = collider.parent().and_then(|b| raw.bodies.get(b));
    super::three::entity(body.map_or(collider.user_data, |b| b.user_data))
        .or_else(|| super::three::entity(collider.user_data))
}
