// The simulation shared by `two` and `three`. Each of those modules defines
// `rapier` and the conversions between the components' numbers and its own,
// then includes this file, so both work alike from one source.

use super::models::{self, Hull, Hulls};
use super::{Changes, Pair, PhysicsSettings, Place, RayHit, close, data, global, is_ladder, step_length};
#[cfg(feature = "tilemap")]
use super::{SeenTiles, seen};
use quasar_assets::AssetFiles;
use quasar_components::multiplayer::Replica;
use quasar_physics::{StepConfig, WorldConfig};
use quasar_components::physics::{
    Body, BodyKind, Character, CharacterState, Collider, ColliderShape, Force, Joint, JointKind,
    Tie, Velocity,
};
use quasar_components::render::{Mesh, Shape, Sprite};
use quasar_components::{GlobalTransform, InLevel, Transform};
use quasar_components::{Limp, Sitting};
use quasar_ecs::prelude::*;
use quasar_math::{Quat, Vec3};
use rapier::dynamics::{
    CoefficientCombineRule, GenericJoint, ImpulseJointHandle, JointAxesMask, JointAxis, LockedAxes, MassProperties, RigidBody,
    RigidBodyBuilder, RigidBodyHandle, RigidBodyType, RopeJointBuilder, SpringJointBuilder,
};
use rapier::geometry::{
    ActiveCollisionTypes, ColliderBuilder, ColliderHandle, Group, InteractionGroups,
    InteractionTestMode, SharedShape,
};
use rapier::pipeline::{ActiveHooks, QueryFilter, QueryFilterFlags};
use std::collections::{BTreeMap, BTreeSet, HashSet};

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
    /// What a [`Force`] or a liquid did when that last woke it. `None`
    /// without any.
    steady: Option<Steady>,
    /// The weight it was given when it was last weighed.
    mass: f32,
}

/// What keeps a body with a [`Force`] or in a liquid as it is: as long as
/// none of it changes, the body may fall asleep.
#[derive(Clone, Copy)]
struct Steady {
    /// How pushes, lift, flow and gravity together speed it up when it is
    /// still, and how it is turned, in radians.
    push: Vec3,
    turn: Vec3,
    /// How fast it was, if something drives it. One that gets faster, however
    /// slowly, must not stop.
    velocity: Option<Velocity>,
}

impl Steady {
    /// Whether that is as good as the same. The pushes of an engine that
    /// holds its place may differ a little, by a thousandth of a weight.
    fn is_like(&self, other: &Self) -> bool {
        self.push.abs_diff_eq(other.push, 0.01)
            && self.turn.abs_diff_eq(other.turn, 0.01)
            && match (self.velocity, other.velocity) {
                (Some(a), Some(b)) => {
                    a.linear.abs_diff_eq(b.linear, 0.0005)
                        && a.angular.abs_diff_eq(b.angular, 0.05)
                }
                (a, b) => a.is_none() && b.is_none(),
            }
    }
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

struct ColliderEntry {
    handle: ColliderHandle,
    source: Source,
    scale: Vec3,
    /// Where it is, from its body (or in the world).
    place: Place,
    /// What it was made from.
    #[cfg(feature = "tilemap")]
    tiles: SeenTiles,
    /// The platforms and ladders in each chunk of a tile map.
    #[cfg(feature = "tilemap")]
    extras: BTreeMap<(i32, i32), Vec<ColliderHandle>>,
}

/// Which component of an entity made a joint.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Made {
    Joint,
    Tie,
}

struct JointEntry {
    handle: ImpulseJointHandle,
    joint: Joint,
    /// For a [`Tie`].
    to: Option<Entity>,
    drive: JointDrive,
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
    joints: BTreeMap<(Entity, Made), JointEntry>,
    /// Colliders without a body that something is tied to. They get a
    /// static one, so that the two can be kept from colliding.
    posts: BTreeSet<Entity>,
    /// Holds joints to the world.
    anchor: Option<RigidBodyHandle>,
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
    /// Bodies that slept until they came from another level, in this tick.
    came: Vec<Entity>,
}

/// How far from a moving origin things still move.
const ROOM: f32 = 65_536.0;

/// What travels faster waits for ground that isn't loaded yet, in units a
/// second. Slower things stop at its edge like at a wall.
const FLIES: f32 = 2.0;
/// Seconds after which something that came asleep from another level sleeps
/// again, unless it falls.
const LOOKS: f32 = 0.5;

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

    /// Whether an entity has a body here.
    pub fn has_body(&self, e: Entity) -> bool {
        self.bodies.contains_key(&e)
    }

    /// Whether anything here was made for an entity.
    pub fn knows(&self, e: Entity) -> bool {
        self.bodies.contains_key(&e)
            || self.colliders.contains_key(&e)
            || [Made::Joint, Made::Tie].iter().any(|m| self.joints.contains_key(&(e, *m)))
            || self.posts.contains(&e)
            || self.failed.contains_key(&e)
    }

    /// Hands bodies over to the level they went to, as they are: with their
    /// colliders, blocks and wheels, and the joints between them.
    pub fn hand_over(&mut self, to: &mut Self, world: &World, going: &[Entity]) {
        let known = going.iter().filter_map(|e| Some(self.bodies.get(e)?.handle));
        let known: Vec<RigidBodyHandle> = known.collect();
        let moved = move_bodies(self.world.raw_mut(), to.world.raw_mut(), &known);
        for e in going {
            let Some(mut entry) = self.bodies.remove(e) else {
                continue;
            };
            let Some(handle) = moved.body(entry.handle) else {
                continue;
            };
            entry.handle = handle;
            let body = to.world.raw_mut().bodies.get_mut(handle);
            if let (Some(body), Some(at)) = (body, world.get::<GlobalTransform>(*e)) {
                let (_, turn, at) = at.0.to_scale_rotation_translation();
                if at.is_finite() && turn.is_finite() {
                    entry.place = Place { at, turn };
                    body.set_position(pose(entry.place), false);
                }
                if body.is_sleeping() {
                    to.came.push(*e);
                }
            }
            to.bodies.insert(*e, entry);
            if self.held.remove(e) {
                to.held.insert(*e);
            }
            self.blocks.hand_over(&mut to.blocks, *e, &moved);
            self.vehicles.hand_over(&mut to.vehicles, *e, &moved);
        }
        // Who rides along looks for what is below before the first step.
        let raw = to.world.raw_mut();
        raw.bodies
            .propagate_modified_body_positions_to_colliders(&mut raw.colliders);
        for body in known.iter().filter_map(|old| moved.body(*old)) {
            let colliders = raw.bodies.get(body).map_or(&[][..], |b| b.colliders());
            for (handle, collider) in colliders
                .iter()
                .filter_map(|h| Some((*h, raw.colliders.get(*h)?)))
            {
                let around = collider.compute_aabb();
                raw.broad_phase
                    .set_aabb(&raw.integration_parameters, handle, around);
            }
        }
        let own = |entry: &ColliderEntry| moved.collider(entry.handle);
        let colliders: Vec<(Entity, ColliderHandle)> = self
            .colliders
            .iter()
            .filter_map(|(e, entry)| Some((*e, own(entry)?)))
            .collect();
        for (e, handle) in colliders {
            let Some(mut entry) = self.colliders.remove(&e) else {
                continue;
            };
            entry.handle = handle;
            // The other level numbers its layers in its own way.
            let groups = to.groups(&entry.source.collider);
            let mut regroup = |handle| {
                if let Some(collider) = to.world.raw_mut().colliders.get_mut(handle)
                    && collider.collision_groups() != InteractionGroups::none()
                {
                    collider.set_collision_groups(groups);
                }
            };
            regroup(handle);
            #[cfg(feature = "tilemap")]
            for extra in entry.extras.values_mut().flatten() {
                if let Some(new) = moved.collider(*extra) {
                    *extra = new;
                    regroup(new);
                }
            }
            to.colliders.insert(e, entry);
        }
        let joints: Vec<((Entity, Made), ImpulseJointHandle)> = self
            .joints
            .iter()
            .filter_map(|(e, entry)| Some((*e, moved.joint(entry.handle)?)))
            .collect();
        for (e, handle) in joints {
            if let Some(entry) = self.joints.remove(&e)
                && let (Some(child), Some(parent)) =
                    (moved.body(entry.child), moved.body(entry.parent))
            {
                let entry = JointEntry {
                    handle,
                    child,
                    parent,
                    ..entry
                };
                set_contacts(&mut to.world, handle, &entry.joint);
                to.joints.insert(e, entry);
            }
        }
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
        root: &AssetFiles,
        changes: &Changes,
        problems: &mut Vec<String>,
    ) -> Vec<Pair> {
        self.follow(world, root, changes);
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
        let weigh = self.vehicles.follow(world, self.level, |e| {
            let entry = self.bodies.get(&e);
            entry
                .filter(|b| b.kind == BodyKind::Dynamic)
                .map(|b| b.handle)
        });
        for e in weigh {
            self.weigh(world, e);
        }
        self.follow_blocks(world, gravity, dt);
        let lifts = self.drive(world, gravity, dt);
        for e in std::mem::take(&mut self.came) {
            let body = self.bodies.get(&e).map(|b| b.handle);
            if let Some(body) = body.and_then(|h| self.world.raw_mut().bodies.get_mut(h)) {
                rest_again(body, LOOKS);
            }
        }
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
                let ladder = |c: &rapier::geometry::Collider| is_ladder(c.user_data);
                let Some(walked) =
                    self.world.walk(walk.collider, &walk.walker, &mut walk.state, ladder)
                else {
                    continue;
                };
                walk.moved += walked.moved;
                walk.turned += walked.turned;
                let raw = self.world.raw();
                let pairs = walked.touched.into_iter();
                touched.extend(pairs.filter_map(|other| pair(raw, walk.collider, other)));
            }
            self.vehicles.step(self.world.raw_mut(), h);
            self.drive_joints();
            self.world.step_fixed();
        }
        self.world.drain_events();
        self.blocks.settle(&self.world.raw().bodies);
        self.write(world);
        self.vehicles.write(world);
        for walk in walks {
            if let Some(mut state) = world.get_mut::<CharacterState>(walk.entity) {
                state.set_if_neq(CharacterState {
                    on_ground: walk.state.on_ground,
                    climbing: walk.state.climbing,
                    velocity: vec3(walk.moved) / dt,
                    carried: vec3(walk.state.carried),
                    on: walk.state.carrier.and_then(|on| {
                        let body = self.world.raw().bodies.get(on)?;
                        entity(body.user_data)
                    }),
                    turned: walk.turned.to_degrees(),
                    rise: walk.state.rise,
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

    /// Brings the world up to date with what the game changed since the
    /// last tick.
    pub fn follow(&mut self, world: &World, root: &AssetFiles, changes: &Changes) {
        let mut colliders = BTreeSet::new();
        let mut joints = BTreeSet::new();
        for e in &changes.gone {
            let known = self.knows(*e);
            let alive = world.get_entity(*e).ok();
            let alive = alive.filter(|_| self.is_here(world, *e));
            if !known && alive.is_none() {
                continue;
            }
            // Who sits is moved with the seat, and who is limp with their
            // limbs. Both are in nobody's way.
            let sits = alive.is_some_and(|e| e.contains::<Sitting>() || e.contains::<Limp>());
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
                && let Some(entry) = self.joints.remove(&(*e, Made::Joint))
            {
                self.world.remove_impulse_joint(entry.handle);
            }
            if alive.is_some() {
                below(world, *e, &mut colliders, &mut joints);
            }
        }

        let mut weigh = BTreeSet::new();
        // A post that got a body is an ordinary body from now on.
        self.posts
            .retain(|e| world.get::<Body>(*e).is_none() && world.get::<Character>(*e).is_none());
        let posts: Vec<_> = self.posts.iter().map(|e| (*e, false)).collect();
        for (e, character) in changes.bodies.iter().copied().chain(posts) {
            if self.place_body(world, e, character) {
                below(world, e, &mut colliders, &mut joints);
            }
            if (self.bodies.get(&e)).is_some_and(|b| b.mass != mass_of(world, e)) {
                weigh.insert(e);
            }
        }
        for e in &changes.parents {
            below(world, *e, &mut colliders, &mut joints);
        }
        colliders.extend(&changes.colliders);
        // Files that were missing may have arrived.
        colliders.extend(self.failed.keys());
        colliders.retain(|e| self.is_here(world, *e) && !sits(world, *e));
        for e in colliders {
            weigh.extend(self.place_collider(world, e, root));
        }
        for body in weigh {
            self.weigh(world, body);
        }
        joints.extend(&changes.joints);
        let lost = self
            .joints
            .iter()
            .filter(|((_, made), _)| *made == Made::Joint)
            .filter(|(_, j)| !self.world.impulse_joints.contains(j.handle))
            .map(|((e, _), _)| *e);
        joints.extend(lost);
        joints.retain(|e| self.is_here(world, *e));
        for e in joints {
            if let Some(post) = self.above(world, e)
                && world.get::<Joint>(e).is_some()
            {
                self.post(world, post, root);
            }
            self.place_joint(world, e);
        }
        let old = (self.joints.iter())
            .filter(|((e, made), _)| *made == Made::Tie && !changes.ties.contains(e));
        let old: Vec<Entity> = old.map(|((e, _), _)| *e).collect();
        for e in old.iter().chain(&changes.ties) {
            self.place_tie(world, *e, root);
        }
    }

    /// Gives a collider without a body a static one, so that something can be
    /// tied to it.
    fn post(&mut self, world: &World, e: Entity, root: &AssetFiles) {
        if self.bodies.contains_key(&e) {
            return;
        }
        self.posts.insert(e);
        self.place_body(world, e, false);
        let mut own = BTreeSet::new();
        below(world, e, &mut own, &mut BTreeSet::new());
        for e in own {
            self.place_collider(world, e, root);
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
        self.hold_tied(&mut held);
        for e in self.held.union(&held) {
            let Some(entry) = self.bodies.get(e) else {
                continue;
            };
            // What doesn't fall by itself stays solid.
            let is_on = entry.kind != BodyKind::Dynamic || !held.contains(e);
            let bodies = &mut self.world.raw_mut().bodies;
            if (bodies.get(entry.handle)).is_some_and(|b| b.is_enabled() != is_on)
                && let Some(body) = bodies.get_mut(entry.handle)
            {
                body.set_enabled(is_on);
            }
        }
        self.held = held;
    }

    /// Adds what is tied to something held: a joint to it does nothing, so
    /// that would fall.
    fn hold_tied(&self, held: &mut BTreeSet<Entity>) {
        if held.is_empty() || self.joints.is_empty() {
            return;
        }
        let ties = self.ties();
        let mut next: Vec<Entity> = held.iter().copied().collect();
        while let Some(e) = next.pop() {
            let tied = ties.get(&e).into_iter().flatten();
            next.extend(tied.copied().filter(|e| held.insert(*e)));
        }
    }

    /// What each thing that moves by itself is tied to, if it is.
    fn ties(&self) -> BTreeMap<Entity, Vec<Entity>> {
        let bodies = &self.world.raw().bodies;
        let dynamic = |handle: RigidBodyHandle| {
            let body = bodies.get(handle).filter(|b| b.is_dynamic())?;
            entity(body.user_data)
        };
        let mut ties: BTreeMap<Entity, Vec<Entity>> = BTreeMap::new();
        for joint in self.joints.values() {
            if let (Some(a), Some(b)) = (dynamic(joint.child), dynamic(joint.parent)) {
                ties.entry(a).or_default().push(b);
                ties.entry(b).or_default().push(a);
            }
        }
        ties
    }

    /// How fast things that are tied together travel as a whole. What only
    /// turns on a ship goes nowhere.
    fn drifts(&self) -> BTreeMap<Entity, Vec3> {
        let mut drifts = BTreeMap::new();
        if self.joints.is_empty() {
            return drifts;
        }
        let ties = self.ties();
        let bodies = &self.world.raw().bodies;
        for first in ties.keys() {
            if drifts.contains_key(first) {
                continue;
            }
            let mut group = BTreeSet::from([*first]);
            let mut next = vec![*first];
            while let Some(e) = next.pop() {
                let tied = ties.get(&e).into_iter().flatten().copied();
                next.extend(tied.filter(|e| group.insert(*e)));
            }
            let (mut pull, mut mass) = (Vec3::ZERO, 0.0);
            for e in &group {
                if let Some(body) = self.bodies.get(e).and_then(|b| bodies.get(b.handle)) {
                    pull += vec3(body.linvel()) * body.mass();
                    mass += body.mass();
                }
            }
            let speed = if mass > 0.0 { pull / mass } else { Vec3::ZERO };
            drifts.extend(group.into_iter().map(|e| (e, speed)));
        }
        drifts
    }

    /// What moves, and where it can be after the next tick.
    fn movers(&self, world: &World, gravity: Vec3, dt: f32, lands: bool) -> Vec<Mover> {
        let raw = self.world.raw();
        let mut movers = Vec::new();
        let drifts = self.drifts();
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
                let reach = Vec3::ZERO;
                let is_box = self.vehicles.reach(*e) > 0.0;
                let (body, way) = (Some(entry.handle), Vec3::ZERO);
                movers.push(Mover {
                    id: *e,
                    body,
                    is_box,
                    way,
                    center,
                    min,
                    max,
                    reach,
                    asleep,
                });
                continue;
            }
            let travels = match drifts.get(e) {
                Some(speed) => *speed,
                None => vec3(body.linvel()),
            };
            let flies = entry.kind == BodyKind::Dynamic && !asleep && travels.length() > FLIES;
            let way = if flies { travels * dt } else { Vec3::ZERO };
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
            let wheels = Vec3::splat(self.vehicles.reach(*e));
            let has_wheels = wheels.x > 0.0;
            for collider in body.colliders().iter().filter_map(|h| raw.colliders.get(*h)) {
                let exact = has_wheels.then(|| Blocks::bounds(collider)).flatten();
                let around = exact.unwrap_or_else(|| collider.compute_aabb());
                min = min.min(vec3(around.mins));
                max = max.max(vec3(around.maxs));
            }
            min = min.min(entry.place.at - wheels);
            max = max.max(entry.place.at + wheels);
            movers.push(Mover {
                id: *e,
                body: Some(entry.handle),
                is_box: has_wheels,
                way,
                center: entry.place.at,
                min,
                max,
                reach,
                asleep,
            });
        }
        movers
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

fn name(world: &World, e: Entity) -> String {
    match world.get::<Name>(e) {
        Some(name) => name.to_string(),
        None => format!("entity {e}"),
    }
}

include!("bodies.rs");
include!("colliders.rs");
#[cfg(feature = "tilemap")]
include!("tiles.rs");
include!("joints.rs");
include!("moving.rs");
include!("answers.rs");
