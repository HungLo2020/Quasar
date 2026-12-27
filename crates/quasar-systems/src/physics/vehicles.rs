//! Wheels: what makes a [`Vehicle`] drive, with
//! [`quasar_physics::vehicle3`], in every step of the simulation.
use super::global;
use quasar_components::InLevel;
use quasar_components::vehicle::{Vehicle, VehicleState, Wheel, WheelState};
use quasar_components::{Transform, multiplayer::Replica};
use quasar_ecs::prelude::*;
use quasar_math::{Quat, Vec3};
use quasar_physics::dim3::Moved;
use quasar_physics::rapier3d::dynamics::{MassProperties, RigidBodyHandle};
use quasar_physics::rapier3d::geometry::ColliderHandle;
use quasar_physics::rapier3d::pipeline::{PhysicsWorld as Raw, QueryFilter};
use quasar_physics::vehicle3::{self, Controls, Setup};
use quasar_reflect::TypeRegistry;
use quasar_runtime::App;
use std::collections::BTreeMap;

pub(super) fn add(app: &mut App) {
    app.world_mut()
        .get_resource_or_init::<TypeRegistry>()
        .register_component::<Vehicle>()
        .with_default::<Vehicle>()
        .register_component::<Wheel>()
        .with_default::<Wheel>();
}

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
    /// What its body was last told that its wheels weigh, and where.
    weighed: Vec<(f32, Vec3)>,
    weight: Option<MassProperties>,
}

impl Car {
    /// Looks what the wheels weigh. Returns whether that changed.
    fn weigh(&mut self) -> bool {
        let wheels = self.drives.wheels.iter().filter(|w| w.mass > 0.0);
        let weighs: Vec<_> = wheels.map(|w| (w.mass, w.at)).collect();
        // Where they are is only as exact as where the vehicle is.
        let same = |((a, at), (b, was)): (&(f32, Vec3), &(f32, Vec3))| {
            a == b && at.abs_diff_eq(*was, 0.01)
        };
        if weighs.len() == self.weighed.len() && weighs.iter().zip(&self.weighed).all(same) {
            return false;
        }
        self.weight = (!weighs.is_empty()).then(|| self.drives.weight());
        self.weighed = weighs;
        true
    }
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

    /// Looks what drives in this level. Returns whose wheels weigh something
    /// else now.
    pub fn follow(
        &mut self,
        world: &mut World,
        level: InLevel,
        body: impl Fn(Entity) -> Option<RigidBodyHandle>,
    ) -> Vec<Entity> {
        let mut weigh = Vec::new();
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
                    weighed: Vec::new(),
                    weight: None,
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
                        mass: wheel.mass,
                        travel: wheel.travel * scale,
                        spring: wheel.spring,
                        damping: wheel.damping,
                        grip: wheel.grip,
                        slip_angle: wheel.slip_angle,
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
                            middle: last.and_then(|l| l.middle),
                            climb: last.map_or(0.0, |l| l.climb),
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
                righting: vehicle.righting,
                shared_grip: vehicle.shared_grip,
                load_grip: vehicle.load_grip,
                track_side_grip: vehicle.track_side_grip,
                track_climb: vehicle.track_climb,
            };
            let mut car = Car {
                handle,
                vehicle,
                drives: vehicle3::Vehicle {
                    setup,
                    wheels,
                    state: known.drives.state,
                },
                nodes,
                weighed: known.weighed,
                weight: known.weight,
            };
            if car.weigh() {
                weigh.push(entity);
            }
            self.all.insert(entity, car);
        }
        // Those that no longer drive have no wheels.
        let gone = before.into_iter().filter(|(_, car)| car.weight.is_some());
        weigh.extend(gone.map(|(e, _)| e));
        weigh
    }

    /// What the wheels of `entity` weigh, on its body, if they do.
    pub fn weight(&self, entity: Entity) -> Option<MassProperties> {
        self.all.get(&entity)?.weight
    }

    /// How far the wheels of `entity` reach out of its middle.
    pub fn reach(&self, entity: Entity) -> f32 {
        let Some(car) = self.all.get(&entity) else {
            return 0.0;
        };
        // Tracks feel steps ahead of their wheels.
        let climb = if car.vehicle.tracks {
            car.vehicle.track_climb.max(0.0) * 2.0
        } else {
            0.0
        };
        let reach = (car.drives.wheels.iter())
            .map(|w| w.at.length() + w.radius * (1.0 + climb) + w.travel * 2.0 + w.width);
        reach.fold(0.0, f32::max)
    }

    /// Pushes everything that drives, just before a step of `h` seconds.
    pub fn step(&mut self, raw: &mut Raw, h: f32) {
        for car in self.all.values_mut() {
            let Vehicle {
                throttle,
                steer,
                brake,
                tracks,
                ..
            } = car.vehicle;
            let controls = if tracks {
                car.drives
                    .track_controls(raw, car.handle, throttle, steer, brake)
            } else {
                Controls::wheels(throttle, steer, brake)
            };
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
