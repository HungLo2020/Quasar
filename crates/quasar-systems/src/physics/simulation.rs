// The simulation shared by `two` and `three`. Each of those modules defines
// `rapier` and the conversions between the components' numbers and its own,
// then includes this file, so both work alike from one source.

use super::models::{Hull, Hulls};
use super::{Pair, PhysicsSettings, Place, RayHit, close, data, global, is_ladder, step_length};
use quasar_components::multiplayer::{Mine, Replica};
use quasar_physics::{StepConfig, WorldConfig};
use quasar_components::physics::{
    Body, BodyKind, Character, CharacterState, Collider, ColliderShape, Force, Joint, JointKind,
    Velocity,
};
use quasar_components::render::{Mesh, Shape, Sprite};
use quasar_components::{GlobalTransform, InLevel, Sitting, Transform};
use quasar_ecs::prelude::*;
use quasar_math::{Quat, Vec3};
use rapier::control::{
    CharacterCollision, CharacterLength, KinematicCharacterController,
};
use rapier::dynamics::{
    CoefficientCombineRule, GenericJoint, ImpulseJointHandle, JointAxesMask, JointAxis, LockedAxes, RigidBody,
    RigidBodyBuilder, RigidBodyHandle, RigidBodySet, RigidBodyType, RopeJointBuilder, SpringJointBuilder,
};
use rapier::geometry::{
    ActiveCollisionTypes, ColliderBuilder, ColliderHandle, Group, InteractionGroups,
    InteractionTestMode, SharedShape,
};
use rapier::pipeline::{ActiveHooks, QueryFilter, QueryFilterFlags, QueryPipeline};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::Path;

/// The entity a body or collider belongs to.
pub(super) fn entity(user_data: u128) -> Option<Entity> {
    // What is above it tells what kind of collider it is.
    Entity::try_from_bits(user_data as u64)
}

struct BodyEntry {
    handle: RigidBodyHandle,
    /// Where it was put, or ended up, in the last tick.
    place: Place,
    /// The velocity last read from it.
    velocity: Velocity,
    kind: BodyKind,
    character: bool,
    asleep: bool,
    forced: bool,
    /// How much a liquid lifted it in the last tick.
    lift: f32,
}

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

/// Everything a collider's shape follows from.
#[derive(Clone, PartialEq)]
struct Source {
    collider: Collider,
    /// What it is drawn with, for [`ColliderShape::Auto`].
    drawn: Option<Drawn>,
    /// The entity of the body it belongs to.
    body: Option<Entity>,
    /// Whether a model may be hollow.
    exact: bool,
}

#[derive(Clone, PartialEq)]
enum Drawn {
    Mesh(Shape),
    Sprite([f32; 2]),
    /// The size of a tile, and which loading of the map.
    #[cfg(feature = "tilemap")]
    Tiles([f32; 2], u64),
}

/// Which chunks of which layers a tile map's collider was made from.
#[cfg(feature = "tilemap")]
type SeenTiles = BTreeMap<(usize, (i32, i32)), u64>;

struct ColliderEntry {
    handle: ColliderHandle,
    source: Source,
    scale: Vec3,
    /// Where it is, from its body (or in the world).
    place: Place,
    #[cfg(feature = "tilemap")]
    tiles: SeenTiles,
    /// The platforms and ladders in each chunk of a tile map.
    #[cfg(feature = "tilemap")]
    extras: BTreeMap<(i32, i32), Vec<ColliderHandle>>,
}

struct JointEntry {
    handle: ImpulseJointHandle,
    joint: Joint,
    child: RigidBodyHandle,
    parent: RigidBodyHandle,
}

/// The Rapier world and which entity each of its parts belongs to.
#[derive(Default)]
pub(super) struct Simulation {
    pub world: PhysicsWorld,
    /// The level it is for. It knows nothing of the others.
    level: InLevel,
    bodies: BTreeMap<Entity, BodyEntry>,
    colliders: BTreeMap<Entity, ColliderEntry>,
    joints: BTreeMap<Entity, JointEntry>,
    /// Colliders without a body that something is tied to. They get a
    /// static one, so that the two can be kept from colliding.
    posts: BTreeSet<Entity>,
    /// Holds joints to the world.
    anchor: Option<RigidBodyHandle>,
    /// No bodies at all, for [`Self::step_walk`].
    nothing: RigidBodySet,
    layers: Vec<String>,
    hulls: Hulls,
    /// Entities whose collider could not be made, with why.
    failed: BTreeMap<Entity, String>,
    /// Voxel worlds.
    blocks: Blocks,
    /// Landscapes.
    lands: Lands,
    /// What drives.
    vehicles: Vehicles,
    /// Bodies that wait for the ground around them to load, or for the
    /// origin to come nearer.
    held: BTreeSet<Entity>,
    /// Whether the level's origin ever moved.
    is_moved: bool,
}

/// How far from a moving origin things still move.
const ROOM: f32 = 65_536.0;

impl Simulation {
    pub fn new(level: InLevel) -> Self {
        Self {
            level,
            ..Self::default()
        }
    }

    /// All numbers of the world got smaller by `by`: nothing moved. `place`
    /// says where an entity is now, which is more exact than taking away.
    pub fn shift(&mut self, by: Vec3, place: impl Fn(Entity) -> Option<Vec3>) {
        self.is_moved = true;
        let raw = self.world.raw_mut();
        let moved = |e: &Entity, at: &mut Vec3| {
            let now = place(*e).unwrap_or(*at - by);
            now - std::mem::replace(at, now)
        };
        for (e, entry) in &mut self.bodies {
            let on = moved(e, &mut entry.place.at);
            if let Some(body) = raw.bodies.get_mut(entry.handle) {
                let mut at = *body.position();
                at.translation += vector(on);
                body.set_position(at, false);
            }
        }
        for (e, entry) in &mut self.colliders {
            if entry.source.body.is_some() {
                continue;
            }
            let on = moved(e, &mut entry.place.at);
            if let Some(collider) = raw.colliders.get_mut(entry.handle) {
                let mut at = *collider.position();
                at.translation += vector(on);
                collider.set_position(at);
            }
        }
        // The ground of block worlds, and what holds joints to the world.
        let own: HashSet<ColliderHandle> = self.colliders.values().map(|c| c.handle).collect();
        for (handle, collider) in raw.colliders.iter_mut() {
            if collider.parent().is_none() && !own.contains(&handle) {
                let mut at = *collider.position();
                at.translation -= vector(by);
                collider.set_position(at);
            }
        }
        self.blocks.shift(by);
        self.lands.shift(by);
        if let Some(anchor) = self.anchor.and_then(|a| raw.bodies.get_mut(a)) {
            let mut at = *anchor.position();
            at.translation -= vector(by);
            anchor.set_position(at, false);
        }
        // For who looks for something before the next tick.
        raw.bodies
            .propagate_modified_body_positions_to_colliders(&mut raw.colliders);
        raw.detect_collisions(&(), &());
    }

    /// Whether an entity is in this level.
    fn is_here(&self, world: &World, e: Entity) -> bool {
        world.get::<InLevel>(e).copied().unwrap_or_default() == self.level
    }

    /// Runs one tick of `dt` seconds and returns which colliders touch.
    pub fn tick(
        &mut self,
        world: &mut World,
        settings: &PhysicsSettings,
        dt: f32,
        root: &Path,
        gone: &[Entity],
        problems: &mut Vec<String>,
    ) -> Vec<Pair> {
        self.follow(world, root, gone);
        problems.extend(self.failed.values().cloned());
        let h = step_length(settings, dt);
        let steps = (dt / h).round() as u32;
        let gravity = if settings.gravity.is_finite() {
            settings.gravity
        } else {
            problems.push("the gravity is not a number".into());
            Vec3::ZERO
        };
        let config = WorldConfig::<DIM> {
            gravity: vector(gravity).to_array(),
            step: StepConfig {
                fixed_dt: h,
                ..Default::default()
            },
        };
        if self.world.config() != config {
            // Both were checked above.
            let _ = self.world.set_gravity(config.gravity);
            let _ = self.world.set_step_config(config.step);
        }
        self.vehicles.follow(world, self.level, |e| {
            let entry = self.bodies.get(&e);
            entry
                .filter(|b| b.kind == BodyKind::Dynamic)
                .map(|b| b.handle)
        });
        self.follow_blocks(world, gravity, dt);
        let lifts = self.drive(world, gravity, dt);
        let walkers: Vec<Entity> = self
            .bodies
            .iter()
            .filter(|(e, b)| b.character && !self.held.contains(e))
            .map(|(e, _)| *e)
            .collect();
        let mut walks: Vec<Walk> = walkers
            .iter()
            .filter_map(|e| self.walk(world, *e))
            .collect();
        let mut touched = Vec::new();
        for step in 1..=steps {
            for (handle, from, to) in &lifts {
                let t = step as f32 / steps as f32;
                let next = Place {
                    at: from.at.lerp(to.at, t),
                    turn: from.turn.slerp(to.turn, t),
                };
                if let Some(body) = self.world.bodies.get_mut(*handle) {
                    body.set_next_kinematic_position(pose(next));
                }
            }
            for walk in &mut walks {
                self.step_walk(walk, gravity, h, &mut touched);
            }
            self.vehicles.step(self.world.raw_mut(), h);
            self.world.step_fixed();
        }
        self.world.drain_events();
        self.blocks.settle(&self.world.raw().bodies);
        self.write(world);
        self.vehicles.write(world);
        for walk in walks {
            if let Some(mut state) = world.get_mut::<CharacterState>(walk.entity) {
                state.set_if_neq(CharacterState {
                    on_ground: walk.on_ground,
                    climbing: walk.climbing,
                    velocity: vec3(walk.moved) / dt,
                    rise: walk.rise,
                });
            }
            if walk.jumped
                && let Some(mut character) = world.get_mut::<Character>(walk.entity)
            {
                character.jump = 0.0;
            }
        }
        self.touching(touched)
    }

    // ── Following the components ────────────────────────────────────────

    /// Brings the world up to date with what the game changed since the
    /// last tick.
    fn follow(&mut self, world: &mut World, root: &Path, gone: &[Entity]) {
        let mut colliders = BTreeSet::new();
        let mut joints = BTreeSet::new();
        for e in gone {
            let known = self.bodies.contains_key(e)
                || self.colliders.contains_key(e)
                || self.joints.contains_key(e)
                || self.posts.contains(e);
            let alive = world.get_entity(*e).ok();
            let alive = alive.filter(|_| self.is_here(world, *e));
            if !known && alive.is_none() {
                continue;
            }
            // Who sits is moved with the seat, and in nobody's way.
            let sits = alive.is_some_and(|e| e.contains::<Sitting>());
            let has_body = !sits
                && alive.is_some_and(|e| e.contains::<Body>() || e.contains::<Character>());
            if !has_body {
                self.posts.remove(e);
            }
            if !has_body && let Some(entry) = self.bodies.remove(e) {
                self.world.remove_body(entry.handle);
                // Its colliders that are left stand on their own now.
                self.colliders.retain(|c, entry| {
                    let own = entry.source.body == Some(*e);
                    if own {
                        colliders.insert(*c);
                    }
                    !own
                });
            }
            if !alive.is_some_and(|e| e.contains::<Collider>()) {
                self.failed.remove(e);
                if let Some(entry) = self.colliders.remove(e) {
                    self.remove(&entry);
                    if let Some(body) = entry.source.body {
                        self.weigh(world, body);
                    }
                }
            }
            if sits {
                let mut own = BTreeSet::new();
                below(world, *e, &mut own, &mut BTreeSet::new());
                for own in own {
                    if let Some(entry) = self.colliders.remove(&own) {
                        self.remove(&entry);
                    }
                }
                continue;
            }
            if has_body && !self.bodies.contains_key(e) {
                self.place_body(world, *e, world.get::<Character>(*e).is_some());
            }
            if !alive.is_some_and(|e| e.contains::<Joint>())
                && let Some(entry) = self.joints.remove(e)
            {
                self.world.remove_impulse_joint(entry.handle);
            }
            if alive.is_some() {
                below(world, *e, &mut colliders, &mut joints);
            }
        }

        let changed: Vec<(Entity, bool)> = world
            .query_filtered::<(Entity, &InLevel, Has<Character>), (
                Or<(With<Body>, With<Character>)>,
                Without<Sitting>,
                Or<(
                    // What another computer moves is only in the way here.
                    Added<Replica>,
                    Added<Mine>,
                    Changed<InLevel>,
                    Changed<Body>,
                    Added<Character>,
                    Changed<GlobalTransform>,
                )>,
            )>()
            .iter(world)
            .filter(|(_, level, _)| **level == self.level)
            .map(|(e, _, character)| (e, character))
            .collect();
        // A post that got a body is an ordinary body from now on.
        self.posts
            .retain(|e| world.get::<Body>(*e).is_none() && world.get::<Character>(*e).is_none());
        let posts: Vec<_> = self.posts.iter().map(|e| (*e, false)).collect();
        for (e, character) in changed.into_iter().chain(posts) {
            if self.place_body(world, e, character) {
                below(world, e, &mut colliders, &mut joints);
            }
        }
        let moved = world
            .query_filtered::<Entity, Changed<ChildOf>>()
            .iter(world)
            .filter(|e| self.is_here(world, *e))
            .collect::<Vec<_>>();
        for e in moved {
            below(world, e, &mut colliders, &mut joints);
        }
        colliders.extend(
            world
                .query_filtered::<Entity, (
                    With<Collider>,
                    Or<(
                        Changed<InLevel>,
                        Changed<Collider>,
                        Changed<GlobalTransform>,
                        Changed<Mesh>,
                        Changed<Sprite>,
                    )>,
                )>()
                .iter(world),
        );
        #[cfg(feature = "tilemap")]
        colliders.extend(
            world
                .query_filtered::<Entity, (
                    With<Collider>,
                    Or<(
                        Changed<quasar_components::TileMap>,
                        Changed<crate::tilemap::TileGrid>,
                    )>,
                )>()
                .iter(world),
        );
        // Files that were missing may have arrived.
        colliders.extend(self.failed.keys());
        colliders.retain(|e| self.is_here(world, *e) && !sits(world, *e));
        let mut weigh = BTreeSet::new();
        for e in colliders {
            weigh.extend(self.place_collider(world, e, root));
        }
        for body in weigh {
            self.weigh(world, body);
        }
        joints.extend(
            world
                .query_filtered::<Entity, (With<Joint>, Or<(Changed<Joint>, Changed<InLevel>)>)>()
                .iter(world),
        );
        let lost = self
            .joints
            .iter()
            .filter(|(_, j)| !self.world.impulse_joints.contains(j.handle))
            .map(|(e, _)| *e);
        joints.extend(lost);
        joints.retain(|e| self.is_here(world, *e));
        for e in joints {
            if let Some(post) = self.above(world, e)
                && !self.bodies.contains_key(&post)
                && world.get::<Joint>(e).is_some()
            {
                self.posts.insert(post);
                self.place_body(world, post, false);
                let mut own = BTreeSet::new();
                below(world, post, &mut own, &mut BTreeSet::new());
                for e in own {
                    self.place_collider(world, e, root);
                }
            }
            self.place_joint(world, e);
        }
    }

    /// Gives what moves the parts of voxel worlds and landscapes that it can
    /// reach.
    fn follow_blocks(&mut self, world: &mut World, gravity: Vec3, dt: f32) {
        let (blocks, lands) = (self.blocks.is_needed(world), self.lands.is_needed(world));
        let mut held = BTreeSet::new();
        if blocks || lands {
            let movers = self.movers(world, gravity, dt, lands);
            let feel = Collider::default();
            let style = style(self.groups(&feel), &feel);
            let level = self.level;
            if lands {
                self.lands
                    .follow(world, level, &mut self.world, &style, &movers);
            }
            if blocks {
                // Those whose blocks are not there yet.
                let bodies = &self.bodies;
                let body_of = |world: &World, e: Entity| {
                    let above = |e: &Entity| world.get::<ChildOf>(*e).map(ChildOf::parent);
                    let mut all = std::iter::successors(Some(e), above);
                    all.find_map(|e| Some((e, bodies.get(&e)?.handle)))
                };
                let found = self
                    .blocks
                    .update(world, level, &mut self.world, &style, &movers, &body_of);
                held = found.held;
                for e in found.weigh {
                    self.weigh(world, e);
                }
                for e in found.wake {
                    let body = self.bodies.get(&e).map(|b| b.handle);
                    if let Some(body) = body.and_then(|h| self.world.raw_mut().bodies.get_mut(h)) {
                        body.wake_up(true);
                    }
                }
            }
        }
        if self.is_moved {
            // Nothing out there can touch anything exactly, so it waits
            // until the origin comes nearer.
            let far = self.bodies.iter();
            let far = far.filter(|(_, b)| b.place.at.abs().max_element() > ROOM);
            held.extend(far.map(|(e, _)| *e));
        }
        for e in self.held.symmetric_difference(&held) {
            let Some(entry) = self.bodies.get(e).filter(|b| b.kind == BodyKind::Dynamic) else {
                continue;
            };
            if let Some(body) = self.world.raw_mut().bodies.get_mut(entry.handle) {
                body.set_enabled(!held.contains(e));
            }
        }
        self.held = held;
    }

    /// What moves, and where it can be after the next tick.
    fn movers(&self, world: &World, gravity: Vec3, dt: f32, lands: bool) -> Vec<Mover> {
        let raw = self.world.raw();
        let mut movers = Vec::new();
        for (e, entry) in &self.bodies {
            if entry.kind == BodyKind::Static {
                continue;
            }
            let Some(body) = raw.bodies.get(entry.handle) else {
                continue;
            };
            let set = world.get::<Velocity>(*e).copied().unwrap_or_default();
            let asleep = body.is_sleeping() && set == entry.velocity;
            if asleep && !lands && self.blocks.knows(*e) {
                let (center, min, max) = (entry.place.at, entry.place.at, entry.place.at);
                movers.push(Mover { entity: *e, center, min, max, asleep });
                continue;
            }
            let mut speed = set.linear.abs().max(vec3(body.linvel()).abs());
            if let (true, Some(c)) = (entry.character, world.get::<Character>(*e)) {
                let rise = world.get::<CharacterState>(*e).map_or(0.0, |s| s.rise);
                speed = speed.max(c.walk.abs() + Vec3::splat(rise.abs().max(c.jump)));
            }
            if !speed.is_finite() {
                speed = Vec3::ZERO;
            }
            let reach = (speed + gravity.abs() * dt) * dt;
            let (mut min, mut max) = (entry.place.at, entry.place.at);
            for collider in body.colliders().iter().filter_map(|h| raw.colliders.get(*h)) {
                let around = collider.compute_aabb();
                min = min.min(vec3(around.mins));
                max = max.max(vec3(around.maxs));
            }
            let wheels = Vec3::splat(self.vehicles.reach(*e));
            min = min.min(entry.place.at - wheels);
            max = max.max(entry.place.at + wheels);
            movers.push(Mover {
                entity: *e,
                center: entry.place.at,
                min: min - reach,
                max: max + reach,
                asleep,
            });
        }
        movers
    }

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
                lift: 0.0,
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

    /// Makes or updates an entity's collider. Returns the bodies whose
    /// weight changed.
    fn place_collider(&mut self, world: &World, e: Entity, root: &Path) -> Vec<Entity> {
        let (Some(collider), Some(global)) =
            (world.get::<Collider>(e), world.get::<GlobalTransform>(e))
        else {
            return Vec::new();
        };
        let body = std::iter::successors(Some(e), |e| world.get::<ChildOf>(*e).map(ChildOf::parent))
            .find(|e| self.bodies.contains_key(e));
        let (scale, turn, at) = global.0.to_scale_rotation_translation();
        if !at.is_finite() || !turn.is_finite() || !scale.is_finite() {
            self.failed
                .insert(e, format!("{}: its transform is not a number", name(world, e)));
            return Vec::new();
        }
        let scale = scale.abs();
        let mut now = Place { at, turn };
        if let Some(body) = body {
            let base = world
                .get::<GlobalTransform>(body)
                .map_or(Quat::IDENTITY, |g| g.0.to_scale_rotation_translation().1);
            let from = world
                .get::<GlobalTransform>(body)
                .map_or(Vec3::ZERO, |g| g.translation());
            now = Place {
                at: base.inverse() * (at - from),
                turn: base.inverse() * turn,
            };
        }
        let source = Source {
            drawn: match collider.shape {
                #[cfg(feature = "tilemap")]
                ColliderShape::Auto if world.get::<quasar_components::TileMap>(e).is_some() => {
                    drawn_tiles(world, e)
                }
                ColliderShape::Auto => world
                    .get::<Mesh>(e)
                    .map(|m| Drawn::Mesh(m.shape.clone()))
                    .or_else(|| world.get::<Sprite>(e).map(|s| Drawn::Sprite(s.size))),
                _ => None,
            },
            exact: !(collider.trigger || collider.climb)
                && body.is_none_or(|b| self.bodies[&b].kind == BodyKind::Static),
            collider: collider.clone(),
            body,
        };
        let same = self.colliders.get_mut(&e).filter(|entry| {
            entry.source == source && close(entry.scale, scale) && !self.failed.contains_key(&e)
        });
        if let Some(entry) = same {
            let moved = !entry.place.near(&now);
            if moved {
                entry.place = now;
                let offset = offset_of(collider, &source, scale);
                if let Some(c) = self.world.raw_mut().colliders.get_mut(entry.handle) {
                    let at = pose(now) * offset;
                    if body.is_some() {
                        c.set_position_wrt_parent(at);
                    } else {
                        c.set_position(at);
                    }
                }
            }
            #[cfg(feature = "tilemap")]
            if let (Some(grid), Some(Drawn::Tiles(..))) =
                (world.get::<crate::tilemap::TileGrid>(e), &entry.source.drawn)
                && let Some(c) = self.world.raw_mut().colliders.get_mut(entry.handle)
            {
                let dug = dig(grid, &mut entry.tiles, c);
                if moved {
                    self.tile_extras(grid, e, None);
                } else if !dug.is_empty() {
                    self.tile_extras(grid, e, Some(&dug));
                }
                return body.filter(|_| !dug.is_empty()).into_iter().collect();
            }
            return Vec::new();
        }
        let mut weigh: Vec<Entity> = body.into_iter().collect();
        if let Some(old) = self.colliders.remove(&e) {
            self.remove(&old);
            weigh.extend(old.source.body.filter(|b| self.bodies.contains_key(b)));
        }
        #[cfg(feature = "tilemap")]
        let mut tiles = SeenTiles::new();
        let made = match &source.drawn {
            #[cfg(feature = "tilemap")]
            Some(Drawn::Tiles(size, _)) => world
                .get::<crate::tilemap::TileGrid>(e)
                .ok_or_else(|| "its map is not loaded".to_owned())
                .and_then(|grid| {
                    tiles = seen(grid);
                    solid(grid, *size, scale)
                }),
            _ => shape(&source, scale, &mut self.hulls, root),
        };
        let shape = match made {
            Ok(shape) => shape,
            Err(why) => {
                self.failed
                    .insert(e, format!("{}: no collider: {why}", name(world, e)));
                return weigh;
            }
        };
        self.failed.remove(&e);
        let groups = self.groups(collider);
        let built = ColliderBuilder::new(shape)
            .position(pose(now) * offset_of(collider, &source, scale))
            .sensor(collider.trigger || collider.climb)
            .friction(collider.friction.max(0.0))
            .friction_combine_rule(CoefficientCombineRule::Min)
            .restitution(collider.bounce.max(0.0))
            .restitution_combine_rule(CoefficientCombineRule::Max)
            .collision_groups(groups)
            .active_collision_types(
                ActiveCollisionTypes::all() - ActiveCollisionTypes::FIXED_FIXED,
            )
            .active_hooks(if collider.one_way {
                ONE_WAY
            } else {
                ActiveHooks::empty()
            })
            .user_data(data(e, collider.climb));
        let parent = body.map(|b| self.bodies[&b].handle);
        let handle = self.world.raw_mut().insert_collider(built, parent);
        self.colliders.insert(
            e,
            ColliderEntry {
                handle,
                source,
                scale,
                place: now,
                #[cfg(feature = "tilemap")]
                tiles,
                #[cfg(feature = "tilemap")]
                extras: BTreeMap::new(),
            },
        );
        #[cfg(feature = "tilemap")]
        if let Some(grid) = world.get::<crate::tilemap::TileGrid>(e) {
            self.tile_extras(grid, e, None);
        }
        weigh
    }

    fn remove(&mut self, entry: &ColliderEntry) {
        self.world.remove_collider(entry.handle);
        #[cfg(feature = "tilemap")]
        for handle in entry.extras.values().flatten() {
            self.world.remove_collider(*handle);
        }
    }

    /// Makes the platforms and ladders of a tile map anew: all of them, or
    /// those in chunks that `changed`.
    #[cfg(feature = "tilemap")]
    fn tile_extras(
        &mut self,
        grid: &quasar_tilemap::Grid,
        e: Entity,
        changed: Option<&BTreeSet<(i32, i32)>>,
    ) {
        let Some(entry) = self.colliders.get_mut(&e) else {
            return;
        };
        let Some(Drawn::Tiles(size, _)) = entry.source.drawn else {
            return;
        };
        let raw = self.world.raw_mut();
        let Some(tiles) = raw.colliders.get(entry.handle) else {
            return;
        };
        let (groups, material) = (tiles.collision_groups(), *tiles.material());
        let collider = &entry.source.collider;
        let base = pose(entry.place) * offset_of(collider, &entry.source, entry.scale);
        let size = Vec3::new(size[0], size[1], size[0])
            * Vec3::new(entry.scale.x, entry.scale.y, entry.scale.x);
        let parent = entry.source.body.and_then(|b| self.bodies.get(&b)).map(|b| b.handle);
        let chunks: BTreeSet<(i32, i32)> = match changed {
            // What is on top of a ladder may be in the chunk above.
            Some(changed) => changed.iter().flat_map(|&(x, y)| [(x, y), (x, y + 1)]).collect(),
            None => {
                let all = entry.tiles.keys().map(|(_, at)| *at);
                all.chain(entry.extras.keys().copied()).collect()
            }
        };
        for at in chunks {
            for old in entry.extras.remove(&at).into_iter().flatten() {
                raw.remove_collider(old);
            }
            if collider.trigger || collider.climb {
                continue;
            }
            let part = |x: i32, y: i32, wide: i32, high: i32| {
                let tiles = Vec3::new(wide as f32, high as f32, 1.0);
                let middle = Vec3::new(
                    x as f32 + tiles.x / 2.0,
                    -(y as f32 + tiles.y / 2.0),
                    0.5,
                );
                ColliderBuilder::new(cuboid(tiles * size))
                    .position(base * Pose::from_translation(vector(middle * size)))
            };
            let platforms = grid.platforms_in_chunk(at).into_iter().map(|(x, y, count)| {
                part(x, y, count, 1)
                    .friction(material.friction)
                    .friction_combine_rule(material.friction_combine_rule)
                    .restitution(material.restitution)
                    .restitution_combine_rule(material.restitution_combine_rule)
                    .density(0.0)
                    .collision_groups(groups)
                    .active_collision_types(
                        ActiveCollisionTypes::all() - ActiveCollisionTypes::FIXED_FIXED,
                    )
                    .active_hooks(ONE_WAY)
                    .user_data(data(e, false))
            });
            // Climbing asks for them; they don't have to notice anything.
            let ladders = grid.ladders_in_chunk(at).into_iter().map(|(x, y, count)| {
                part(x, y, 1, count)
                    .sensor(true)
                    .collision_groups(InteractionGroups::none())
                    .user_data(data(e, true))
            });
            let made: Vec<ColliderHandle> = platforms
                .chain(ladders)
                .map(|built| raw.insert_collider(built, parent))
                .collect();
            if !made.is_empty() {
                entry.extras.insert(at, made);
            }
        }
    }

    /// Shares a body's mass out over its colliders by size.
    fn weigh(&mut self, world: &World, e: Entity) {
        let Some(entry) = self.bodies.get(&e) else {
            return;
        };
        let mass = world.get::<Body>(e).map_or(0.0, |b| b.mass.max(0.0));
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
        let blocks = self.blocks.mass(e);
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
            && !self.blocks.weigh(e, share, extra, body, &raw.colliders)
        {
            body.set_additional_mass(extra, true);
        }
    }

    /// The groups a collider is in and meets: a bit for each layer name.
    fn groups(&mut self, collider: &Collider) -> InteractionGroups {
        if self.layers.is_empty() {
            self.layers.push(String::new());
        }
        let mut bit = |name: &String| {
            let at = self.layers.iter().position(|l| l == name).unwrap_or_else(|| {
                self.layers.push(name.clone());
                if self.layers.len() == 33 {
                    eprintln!("physics: more than 31 layers; the later ones act as one");
                }
                self.layers.len() - 1
            });
            Group::from_bits_truncate(1 << at.min(31))
        };
        let own = bit(&collider.layer);
        let ignored = collider
            .ignores
            .iter()
            .fold(Group::empty(), |all, l| all | bit(l));
        InteractionGroups::new(own, !ignored, InteractionTestMode::And)
    }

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
                if let Some(live) = raw.impulse_joints.get_mut(old.handle, true) {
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

    // ── Moving ──────────────────────────────────────────────────────────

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
                let soaked = in_liquid(world, *e);
                let (lift, drag) = (soaked.lift, soaked.drag);
                if entry.forced {
                    body.reset_forces(false);
                    body.reset_torques(false);
                }
                if pushed {
                    body.add_force(vector(force.push), true);
                    body.add_torque(torque(force.turn), true);
                }
                if lift > 0.0 || drag > 0.0 {
                    let mass = body.mass();
                    // Slowed down, but never the other way.
                    let drag = drag.min(0.5 / dt.max(1e-6));
                    let pull = gravity * body.gravity_scale() * mass;
                    let slow = (vec3(body.linvel()) - soaked.flow) * (mass * drag);
                    // What floats still may fall asleep.
                    let wake = (lift - entry.lift).abs() > 1e-3;
                    body.add_force(vector(-pull * lift - slow), wake);
                    if soaked.lever != Vec3::ZERO {
                        body.add_torque(torque(soaked.lever.cross(-pull * lift)), wake);
                    }
                    let spin = body.angvel() * -drag * dt;
                    body.set_angvel(body.angvel() + spin, wake);
                }
                entry.lift = lift;
                entry.forced = pushed || lift > 0.0 || drag > 0.0;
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
        let character = *world.get::<Character>(e)?;
        let state = world.get::<CharacterState>(e).copied().unwrap_or_default();
        let entry = self.colliders.get(&e)?;
        Some(Walk {
            entity: e,
            body: self.bodies.get(&e)?.handle,
            collider: entry.handle,
            on_ground: state.on_ground,
            climbing: state.climbing,
            rise: state.rise,
            moved: Vector::ZERO,
            jumped: character.jump > 0.0,
            jump: character.jump,
            character,
            in_liquid: in_liquid(world, e),
        })
    }

    /// Moves a character for one step of `h` seconds.
    fn step_walk(&mut self, walk: &mut Walk, gravity: Vec3, h: f32, touched: &mut Vec<Pair>) {
        let raw = self.world.raw_mut();
        let (Some(body), Some(collider)) =
            (raw.bodies.get(walk.body), raw.colliders.get(walk.collider))
        else {
            return;
        };
        let character = walk.character;
        let pull = vector(gravity) * character.gravity;
        let up = (-pull).try_normalize().unwrap_or(Vector::Y);
        let falls = pull != Vector::ZERO;
        let mut wish = if character.walk.is_finite() {
            vector(character.walk)
        } else {
            Vector::ZERO
        };
        if falls {
            wish -= up * wish.dot(up);
            let soaked = walk.in_liquid;
            if character.swim != 0.0 && soaked.depth > 0.3 {
                // Its own strength holds it; at the surface it stops.
                let near = ((soaked.depth - 0.7) / 0.2).clamp(0.0, 1.0);
                let part = if character.swim > 0.0 { near } else { 1.0 };
                let wanted = character.swim * part;
                walk.rise += (wanted - walk.rise) * (8.0 * h).min(1.0);
            } else {
                walk.rise -= pull.length() * (1.0 - soaked.lift) * h;
                walk.rise /= 1.0 + soaked.drag * h;
            }
        } else {
            walk.rise = 0.0;
        }
        // Wading is slower than walking.
        wish /= 1.0 + walk.in_liquid.drag * 0.25;
        if walk.in_liquid.flow != Vec3::ZERO {
            let flow = vector(walk.in_liquid.flow);
            wish += (flow - up * flow.dot(up)) * walk.in_liquid.depth;
        }
        let jumping = walk.jump > 0.0;
        if jumping {
            walk.rise = walk.jump;
            walk.jump = 0.0;
            walk.on_ground = false;
        }
        let start = *body.position();
        let shape = collider.shared_shape().clone();
        let offset = collider
            .position_wrt_parent()
            .copied()
            .unwrap_or(Pose::IDENTITY);
        let size = shape.compute_local_aabb().extents().min_element();
        let climb = if character.climb.is_finite() {
            character.climb
        } else {
            0.0
        };
        // Standing still on the ground is not hanging on.
        let hangs = walk.climbing && !walk.on_ground && !character.drop;
        let holds = climb != 0.0 || hangs;
        walk.climbing =
            falls && !jumping && holds && at_ladder(raw, &(start * offset), shape.as_ref(), up);
        if walk.climbing {
            walk.rise = climb;
            walk.on_ground = false;
        }
        let rising = walk.rise > 0.0;
        let drops = character.drop || climb < 0.0;
        if drops && walk.on_ground {
            // Off the platform, if it is on one.
            walk.on_ground = false;
        }
        let solid = |_: ColliderHandle, other: &rapier::geometry::Collider| {
            if !other.active_hooks().contains(ONE_WAY) {
                return true;
            }
            let own = other.position();
            if drops && (own.rotation * Vector::Y).dot(up) > 0.5 {
                return false;
            }
            // Only what it is above now.
            let feet = shape.compute_aabb(&(own.inverse() * start * offset)).mins.y;
            feet >= other.shape().compute_local_aabb().maxs.y - size * 0.01 - 1e-3
        };
        let filter = QueryFilter {
            flags: QueryFilterFlags::EXCLUDE_SENSORS,
            groups: Some(collider.collision_groups()),
            exclude_rigid_body: Some(walk.body),
            predicate: Some(&solid),
            ..Default::default()
        };
        // Rapier would carry the character along with what moves under it, a
        // step late; it is carried below instead, so Rapier sees no bodies.
        let queries = QueryPipeline {
            bodies: &self.nothing,
            dispatcher: &Nearby,
            ..raw.query_pipeline_with_filter(filter)
        };
        let step = character.step_height.max(0.0);
        let slope = character.max_slope.clamp(0.0, 90.0).to_radians();
        let controller = KinematicCharacterController {
            up,
            offset: CharacterLength::Absolute((size * 0.02).clamp(1e-4, 0.02)),
            // See `step_up`.
            autostep: None,
            max_slope_climb_angle: slope,
            min_slope_slide_angle: slope,
            snap_to_ground: (falls && walk.on_ground && !rising)
                .then_some(CharacterLength::Absolute(step.max(size * 0.1))),
            ..Default::default()
        };
        // The ground it stands on may move along.
        let mut carried = Vector::ZERO;
        if walk.on_ground {
            let below = queries.cast_shape(
                &(start * offset),
                -up,
                shape.as_ref(),
                rapier::parry::query::ShapeCastOptions {
                    max_time_of_impact: size * 0.1,
                    stop_at_penetration: true,
                    ..Default::default()
                },
            );
            if let Some((ground, _)) = below {
                touched.extend(pair(raw, walk.collider, ground));
                let ground = raw
                    .colliders
                    .get(ground)
                    .and_then(|c| raw.bodies.get(c.parent()?));
                if let Some(ground) = ground.filter(|g| g.is_kinematic()) {
                    let moved = *ground.next_position() * ground.position().inverse();
                    carried = moved * start.translation - start.translation;
                }
            }
        }
        let mut hits: Vec<CharacterCollision> = Vec::new();
        // Without a wish, Rapier only moves it out of what it is stuck in.
        let freed = controller.move_shape(
            h,
            &queries,
            shape.as_ref(),
            &(start * offset),
            Vector::ZERO,
            |hit| hits.push(hit),
        );
        let free = Pose::from_translation(freed.translation) * start;
        let mut go = |from: Vector, by: Vector| {
            let from = Pose::from_translation(carried + from) * free * offset;
            controller.move_shape(h, &queries, shape.as_ref(), &from, by, |hit| hits.push(hit))
        };
        // In the air it goes up or down first and then to the side, or it
        // would hang on to a wall that it presses against. On the ground it
        // is kept down by snapping, not by falling into it.
        let mut own = freed.translation;
        let mut lands = false;
        if !walk.on_ground {
            let moved = go(Vector::ZERO, up * (walk.rise * h));
            own += moved.translation;
            let far = moved.translation.dot(up);
            // Something it only scrapes past does not hold it.
            lands = moved.grounded && far > (walk.rise * h * 0.5).min(-1e-4);
            if rising && far < walk.rise * h * 0.5 {
                // Bumped its head.
                walk.rise = 0.0;
            }
        }
        if walk.on_ground || wish != Vector::ZERO {
            let moved = go(own - freed.translation, wish * h);
            let ahead = moved.translation.dot(wish.normalize_or_zero());
            let stuck = walk.on_ground && !rising && ahead < wish.length() * h * 0.9;
            let climbed = if stuck && step > 0.0 {
                let from = Pose::from_translation(carried + own - freed.translation) * free * offset;
                step_up(&queries, shape.as_ref(), &from, up, wish * h, step, slope, size)
            } else {
                None
            };
            own += climbed.unwrap_or(moved.translation);
            lands |= walk.on_ground && (moved.grounded || climbed.is_some());
        }
        walk.moved += own;
        walk.on_ground = falls && lands && !rising;
        if walk.on_ground {
            walk.rise = 0.0;
            walk.climbing = false;
        }
        for hit in &hits {
            if let Some(pair) = pair(raw, walk.collider, hit.handle) {
                touched.push(pair);
            }
        }
        if character.mass > 0.0 {
            let mut queries = raw.broad_phase.as_query_pipeline_mut(
                raw.narrow_phase.query_dispatcher(),
                &mut raw.bodies,
                &mut raw.colliders,
                filter,
            );
            controller.solve_character_collision_impulses(
                h,
                &mut queries,
                shape.as_ref(),
                character.mass,
                &hits,
            );
        }
        if let Some(body) = raw.bodies.get_mut(walk.body) {
            body.set_next_kinematic_position(
                Pose::from_translation(carried + own) * start,
            );
        }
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

    // ── Answers ─────────────────────────────────────────────────────────

    fn touching(&self, mut pairs: Vec<Pair>) -> Vec<Pair> {
        let raw = self.world.raw();
        pairs.extend(
            raw.narrow_phase
                .contact_pairs()
                .filter(|p| p.has_any_active_contact())
                .filter_map(|p| pair(raw, p.collider1, p.collider2)),
        );
        pairs.extend(
            raw.narrow_phase
                .intersection_pairs()
                .filter(|(_, _, touching)| *touching)
                .filter_map(|(a, b, _)| pair(raw, a, b)),
        );
        pairs
    }

    pub fn cast_ray(
        &self,
        from: Vec3,
        direction: Vec3,
        distance: f32,
        wanted: &dyn Fn(Entity) -> bool,
    ) -> Option<RayHit> {
        let raw = self.world.raw();
        let block = self.blocks.cast_ray(from, direction, distance, wanted);
        let distance = block.map_or(distance, |hit| hit.distance);
        let land = self.lands.cast_ray(from, direction, distance, wanted);
        let block = land.or(block);
        let distance = block.map_or(distance, |hit| hit.distance);
        let wanted = |handle: ColliderHandle, _: &rapier::geometry::Collider| {
            owner(raw, handle).is_some_and(|(own, e)| !self.is_ground(own, handle) && wanted(e))
        };
        let hit = self.world.raycast_filtered(
            vector(from).to_array(),
            vector(direction).to_array(),
            distance,
            true,
            QueryFilter {
                flags: QueryFilterFlags::EXCLUDE_SENSORS,
                predicate: Some(&wanted),
                ..Default::default()
            },
        );
        let Some(hit) = hit else {
            return block;
        };
        let (collider, entity) = owner(raw, hit.collider)?;
        let mut point = vec3(Vector::from_array(hit.point));
        if DIM == 2 {
            point.z = from.z;
        }
        Some(RayHit {
            entity,
            collider,
            distance: hit.distance,
            point,
            normal: vec3(Vector::from_array(hit.normal)),
        })
    }

    pub fn within(&self, center: Vec3, radius: f32) -> Vec<Entity> {
        if !center.is_finite() || !radius.is_finite() || radius <= 0.0 {
            return Vec::new();
        }
        let at = Pose::from_translation(vector(center));
        self.within_shape(at, &SharedShape::ball(radius))
            .chain(self.blocks.within(center, radius))
            .chain(self.lands.within(center, radius))
            .collect()
    }

    pub fn within_box(&self, center: Vec3, half: Vec3, turn: Quat) -> Vec<Entity> {
        let fine = center.is_finite() && half.is_finite() && turn.is_finite();
        if !fine || half.min_element() <= 0.0 {
            return Vec::new();
        }
        let at = pose(Place { at: center, turn });
        self.within_shape(at, &cuboid(half * 2.0))
            .chain(self.blocks.within_box(center, half, turn))
            .chain(self.lands.within_box(center, half, turn))
            .collect()
    }

    /// Whether a collider of an entity is part of a block world or a
    /// landscape. Those are not everywhere, and hollow.
    fn is_ground(&self, e: Entity, handle: ColliderHandle) -> bool {
        (self.blocks.contains(e) || self.lands.contains(e))
            && !is_own(&self.colliders, e, handle)
    }

    /// Where the weight of an entity's body is.
    pub fn center_of_mass(&self, e: Entity) -> Option<Vec3> {
        let body = self.world.raw().bodies.get(self.bodies.get(&e)?.handle)?;
        Some(vec3(body.center_of_mass()))
    }

    /// The entities in a shape, other than those.
    fn within_shape(&self, at: Pose, shape: &SharedShape) -> impl Iterator<Item = Entity> + '_ {
        let raw = self.world.raw();
        let filter = QueryFilter {
            flags: QueryFilterFlags::EXCLUDE_SENSORS,
            ..Default::default()
        };
        let found: Vec<_> = raw
            .intersect_shape(at, shape.as_ref(), filter)
            .map(|(handle, _)| handle)
            .collect();
        let found = found.into_iter().filter_map(|h| Some((h, owner(raw, h)?)));
        found
            .filter(|(h, (own, _))| !self.is_ground(*own, *h))
            .map(|(_, (_, e))| e)
    }
}

/// The way onto a step of at most `height` that stops a character from going
/// `ahead`. Rapier has this too, but leaves round shapes hanging on the
/// edge, where they slide off again.
#[allow(clippy::too_many_arguments)]
fn step_up(
    queries: &QueryPipeline,
    shape: &dyn rapier::geometry::Shape,
    from: &Pose,
    up: Vector,
    ahead: Vector,
    height: f32,
    slope: f32,
    size: f32,
) -> Option<Vector> {
    let gap = (size * 0.02).clamp(1e-4, 0.02);
    let cast = |at: Vector, way: Vector, distance: f32| {
        let filter = QueryFilter {
            flags: queries.filter.flags | QueryFilterFlags::EXCLUDE_DYNAMIC,
            ..queries.filter
        };
        QueryPipeline { filter, ..*queries }.cast_shape(
            &(Pose::from_translation(at) * *from),
            way,
            shape,
            rapier::parry::query::ShapeCastOptions {
                max_time_of_impact: distance,
                target_distance: gap,
                stop_at_penetration: false,
                compute_impact_geometry_on_penetration: true,
            },
        )
    };
    let distance = ahead.length();
    let way = ahead.try_normalize()?;
    // Far enough to stand on it.
    let onto = distance.max(size * 0.3);
    let lift = cast(Vector::ZERO, up, height).map_or(height, |(_, hit)| hit.time_of_impact);
    let above = up * lift;
    if let Some((_, hit)) = cast(above, way, onto)
        && hit.time_of_impact < onto
    {
        return None;
    }
    let (_, hit) = cast(above + way * onto, -up, lift)?;
    let rise = lift - hit.time_of_impact;
    let level = hit.normal1.dot(up) >= slope.cos() - 1e-4;
    (level && rise > gap).then_some(up * rise + way * onto)
}

/// A character on its way through a tick.
struct Walk {
    entity: Entity,
    body: RigidBodyHandle,
    collider: ColliderHandle,
    character: Character,
    /// How much of its weight a liquid takes, and how much that slows it.
    in_liquid: Soaked,
    on_ground: bool,
    climbing: bool,
    rise: f32,
    moved: Vector,
    jump: f32,
    jumped: bool,
}

/// Whether a character's feet or its middle are at something to climb.
fn at_ladder(
    raw: &rapier::pipeline::PhysicsWorld,
    at: &Pose,
    shape: &dyn rapier::geometry::Shape,
    up: Vector,
) -> bool {
    let ladder =
        |_: ColliderHandle, c: &rapier::geometry::Collider| c.is_sensor() && is_ladder(c.user_data);
    let queries = raw.query_pipeline_with_filter(QueryFilter {
        predicate: Some(&ladder),
        ..Default::default()
    });
    let tall = shape.compute_aabb(at).half_extents().dot(up.abs());
    let middle = at.translation;
    [middle - up * tall, middle]
        .into_iter()
        .any(|p| queries.intersect_point(p).next().is_some())
}

fn vec3_turn(radians: AngVector) -> Vec3 {
    turning_degrees(radians) * (std::f32::consts::PI / 180.0)
}

/// Whether a collider is that of the entity's [`Collider`].
fn is_own(all: &BTreeMap<Entity, ColliderEntry>, e: Entity, handle: ColliderHandle) -> bool {
    all.get(&e).is_some_and(|own| own.handle == handle)
}

/// The entities of a collider and of what it belongs to.
fn owner(raw: &rapier::pipeline::PhysicsWorld, handle: ColliderHandle) -> Option<(Entity, Entity)> {
    let collider = raw.colliders.get(handle)?;
    let own = entity(collider.user_data)?;
    let body = collider
        .parent()
        .and_then(|b| entity(raw.bodies.get(b)?.user_data));
    Some((own, body.unwrap_or(own)))
}

fn pair(
    raw: &rapier::pipeline::PhysicsWorld,
    a: ColliderHandle,
    b: ColliderHandle,
) -> Option<Pair> {
    let trigger = raw.colliders.get(a)?.is_sensor() || raw.colliders.get(b)?.is_sensor();
    Some(Pair::new(owner(raw, a)?, owner(raw, b)?, trigger))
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

/// Every collider and joint of `e` and below it.
fn below(
    world: &World,
    e: Entity,
    colliders: &mut BTreeSet<Entity>,
    joints: &mut BTreeSet<Entity>,
) {
    let mut stack = vec![e];
    while let Some(e) = stack.pop() {
        if world.get::<Collider>(e).is_some() {
            colliders.insert(e);
        }
        if world.get::<Joint>(e).is_some() {
            joints.insert(e);
        }
        if let Some(children) = world.get::<Children>(e) {
            stack.extend(children.iter());
        }
    }
}

/// Whether an entity, or what it is on, sits on a seat.
fn sits(world: &World, e: Entity) -> bool {
    let mut above = std::iter::successors(Some(e), |e| world.get::<ChildOf>(*e).map(ChildOf::parent));
    above.any(|e| world.get::<Sitting>(e).is_some())
}

fn name(world: &World, e: Entity) -> String {
    match world.get::<Name>(e) {
        Some(name) => name.to_string(),
        None => format!("entity {e}"),
    }
}

/// Where a shape's centre is from its entity.
fn offset_of(collider: &Collider, source: &Source, scale: Vec3) -> Pose {
    let mut at = Vec3::from_array(collider.offset) * scale;
    // The top of a plane is its surface.
    if source.drawn == Some(Drawn::Mesh(Shape::Plane)) {
        at.y -= SHEET / 2.0;
    }
    // Tiles are as deep as they are wide, half of it in front.
    #[cfg(feature = "tilemap")]
    if let Some(Drawn::Tiles([wide, _], _)) = source.drawn {
        at.z -= wide * scale.x / 2.0;
    }
    Pose::from_translation(vector(at))
}

/// How thick a flat shape's collider is.
const SHEET: f32 = 0.1;

fn shape(
    source: &Source,
    scale: Vec3,
    hulls: &mut Hulls,
    root: &Path,
) -> Result<SharedShape, String> {
    let wide = if DIM == 2 {
        scale.x
    } else {
        scale.x.max(scale.z)
    };
    let round = |radius: f32, height: f32| (radius * wide, height * scale.y);
    let sizes = |values: &[f32]| {
        if values.iter().all(|v| v.is_finite() && *v > 1e-5) {
            Ok(())
        } else {
            Err("its size must be more than 0".to_owned())
        }
    };
    let cuboid = |size: Vec3| {
        sizes(&size.to_array()[..DIM])?;
        Ok(cuboid(size))
    };
    let sphere = |radius: f32| {
        let radius = radius * if DIM == 2 { wide.max(scale.y) } else { scale.max_element() };
        sizes(&[radius])?;
        Ok(SharedShape::ball(radius))
    };
    let cylinder = |radius: f32, height: f32| {
        let (radius, height) = round(radius, height);
        sizes(&[radius, height])?;
        Ok(cylinder(radius, height))
    };
    match &source.collider.shape {
        ColliderShape::Box { size } => cuboid(Vec3::from_array(*size) * scale),
        ColliderShape::Sphere { radius } => sphere(*radius),
        ColliderShape::Cylinder { radius, height } => cylinder(*radius, *height),
        ColliderShape::Capsule { radius, height } => {
            let (radius, height) = round(*radius, *height);
            sizes(&[radius, height])?;
            let half = height / 2.0 - radius;
            Ok(if half > 1e-5 {
                SharedShape::capsule_y(half, radius)
            } else {
                SharedShape::ball(radius)
            })
        }
        ColliderShape::Auto => match &source.drawn {
            #[cfg(feature = "tilemap")]
            Some(Drawn::Tiles(..)) => Err("its tiles are made elsewhere".into()),
            None => Err("its shape is `auto`, and it has no Mesh or Sprite to take it from".into()),
            Some(Drawn::Sprite(size)) => {
                cuboid(Vec3::new(size[0] * scale.x, size[1] * scale.y, SHEET))
            }
            Some(Drawn::Mesh(Shape::Cube)) => cuboid(scale),
            Some(Drawn::Mesh(Shape::Sphere)) => sphere(0.5),
            Some(Drawn::Mesh(Shape::Cylinder)) => cylinder(0.5, 1.0),
            Some(Drawn::Mesh(Shape::Plane)) => cuboid(Vec3::new(scale.x, SHEET, scale.z)),
            Some(Drawn::Mesh(Shape::Quad)) => cuboid(Vec3::new(scale.x, scale.y, SHEET)),
            Some(Drawn::Mesh(Shape::Model(path))) => {
                let hull = hulls.get(root, path).map_err(|e| format!("{path}: {e}"))?;
                model(&hull, scale, source.exact).map_err(|e| format!("{path}: {e}"))
            }
        },
    }
}

/// The tiles of a map as something to collide with.
#[cfg(feature = "tilemap")]
fn drawn_tiles(world: &World, e: Entity) -> Option<Drawn> {
    let map = world.get::<quasar_components::TileMap>(e)?;
    let size = map.tile_size.abs();
    // Without its grid, the map is missing or on its way.
    let (shape, id) = world
        .get::<crate::tilemap::TileGrid>(e)
        .map_or((1.0, u64::MAX), |g| (g.shape(), g.id()));
    Some(Drawn::Tiles([size, size * shape], id))
}

#[cfg(feature = "tilemap")]
fn seen(grid: &quasar_tilemap::Grid) -> SeenTiles {
    (0..grid.layers().len())
        .flat_map(|l| grid.chunks(l).map(move |(at, c)| ((l, at), c.version())))
        .collect()
}

/// The solid tiles in a chunk's area and whether each place is one.
#[cfg(feature = "tilemap")]
fn solid_tiles(
    grid: &quasar_tilemap::Grid,
    at: (i32, i32),
) -> impl Iterator<Item = (rapier::parry::math::IVector, bool)> {
    use quasar_tilemap::CHUNK_SIZE as SIZE;
    let all = grid.solid_in_chunk(at).into_iter().enumerate();
    all.map(move |(i, solid)| {
        let i = i as i32;
        (tile(at.0 * SIZE + i % SIZE, at.1 * SIZE + i / SIZE), solid)
    })
}

/// The solid tiles of a map as one shape. Rapier knows which of their sides
/// touch another tile, so nothing gets caught on the seams.
#[cfg(feature = "tilemap")]
fn solid(
    grid: &quasar_tilemap::Grid,
    size: [f32; 2],
    scale: Vec3,
) -> Result<SharedShape, String> {
    let size = Vec3::new(size[0], size[1], size[0]) * Vec3::new(scale.x, scale.y, scale.x);
    if !size.is_finite() || size.min_element() <= 1e-5 {
        return Err("its size must be more than 0".into());
    }
    let chunks: BTreeSet<_> = seen(grid).into_keys().map(|(_, at)| at).collect();
    let tiles: Vec<_> = chunks
        .into_iter()
        .flat_map(|at| solid_tiles(grid, at))
        .filter_map(|(at, solid)| solid.then_some(at))
        .collect();
    Ok(SharedShape::voxels(vector(size), &tiles))
}

/// Brings a map's collider up to date with the tiles that changed. Returns
/// the chunks they are in.
#[cfg(feature = "tilemap")]
fn dig(
    grid: &quasar_tilemap::Grid,
    old: &mut SeenTiles,
    collider: &mut rapier::geometry::Collider,
) -> BTreeSet<(i32, i32)> {
    let now = seen(grid);
    if now == *old {
        return BTreeSet::new();
    }
    let changed: BTreeSet<_> = now
        .iter()
        .filter(|(k, v)| old.get(k) != Some(v))
        .chain(old.iter().filter(|(k, _)| !now.contains_key(k)))
        .map(|((_, at), _)| *at)
        .collect();
    *old = now;
    if let Some(voxels) = collider.shape_mut().as_voxels_mut() {
        for (at, solid) in changed.iter().flat_map(|at| solid_tiles(grid, *at)) {
            let was = voxels.voxel_state(at).is_some_and(|s| !s.is_empty());
            if was != solid {
                voxels.set_voxel(at, solid);
            }
        }
    }
    changed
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
