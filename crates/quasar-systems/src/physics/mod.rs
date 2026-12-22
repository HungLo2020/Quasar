//! Physics for games on Quasar's runtime: [`PhysicsPlugin`] moves the
//! entities that have a [`Body`], [`Character`] or [`Joint`], and keeps
//! them out of each other's [`Collider`]s.
//!
//! The components are plain data from `quasar-components`, the same in 2D
//! and 3D and in scenes, the editor and code. This module acts on them with
//! Rapier.
//!
#![cfg_attr(feature = "physics-2d", doc = "```")]
#![cfg_attr(not(feature = "physics-2d"), doc = "```ignore")]
//! use quasar_components::{ComponentsPlugin, Transform};
//! use quasar_systems::physics::{Body, Collider, Physics, PhysicsPlugin};
//! use quasar_runtime::prelude::*;
//! use std::time::Duration;
//!
//! let mut app = App::new();
//! app.add_plugins((ComponentsPlugin::default(), PhysicsPlugin::two_d()));
//! app.world_mut().spawn((Collider::rectangle(20.0, 1.0), Transform::IDENTITY));
//! let crate_ = app
//!     .world_mut()
//!     .spawn((Body::default(), Collider::rectangle(1.0, 1.0), Transform::from_xyz(0.0, 4.0, 0.0)))
//!     .id();
//! app.startup();
//! for _ in 0..60 {
//!     app.frame(Duration::from_millis(50));
//! }
//! // It fell and lies on the ground, whose top is at 0.5.
//! let y = app.world().get::<Transform>(crate_).unwrap().translation.y;
//! assert!((y - 1.0).abs() < 0.02, "{y}");
//! // Physics answers questions about the world.
//! let hit = app.world().resource::<Physics>()
//!     .cast_ray([0.0, 10.0, 0.0].into(), [0.0, -1.0, 0.0].into(), 50.0)
//!     .unwrap();
//! assert_eq!(hit.entity, crate_);
//! ```
//!
//! Physics runs in `PostTick` ([`PhysicsSystems`]), after the tick's game
//! systems, in steps of at most 1/60 s ([`PhysicsSettings::steps_per_second`])
//! however slow the game ticks.

#[cfg(all(feature = "physics-3d", feature = "voxel"))]
pub(crate) mod blocks;
#[cfg(all(feature = "physics-3d", feature = "terrain"))]
mod lands;
mod models;
#[cfg(feature = "physics-3d")]
mod near;
#[cfg(any(
    feature = "physics-2d",
    not(all(feature = "voxel", feature = "terrain"))
))]
mod no_blocks;
#[cfg(feature = "physics-3d")]
mod seats;
#[cfg(feature = "physics-3d")]
mod three;
#[cfg(feature = "physics-2d")]
mod two;
#[cfg(feature = "physics-3d")]
mod vehicles;

pub use quasar_components::physics::*;

pub(crate) use crate::global;
use quasar_components::level::running_levels;
use quasar_components::vehicle::{ChaseCamera, Seat, Vehicle, Wheel};
use quasar_components::{
    AssetRoot, GlobalTransform, InLevel, Level, OriginMoved, Resting, propagate_transforms,
};
use quasar_ecs::prelude::*;
use quasar_ecs::query::Allow;
use quasar_math::{Quat, Vec3};
use quasar_reflect::TypeRegistry;
use quasar_runtime::{App, Clock, Plugin, PostTick};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Finds the body that an entity is part of, and whose it is.
type BodyOf<'a, H> = &'a dyn Fn(&World, Entity) -> Option<(Entity, H)>;

#[cfg(not(any(feature = "physics-2d", feature = "physics-3d")))]
compile_error!("the `components` feature needs `dim2` or `dim3`");

/// How many seconds the simulation goes on at a time in a tick of `dt`.
pub(crate) fn step_length(settings: &PhysicsSettings, dt: f32) -> f32 {
    let rate = if settings.steps_per_second.is_finite() {
        settings.steps_per_second.clamp(1.0, 10_000.0)
    } else {
        60.0
    };
    let least = (dt / quasar_physics::MAX_FIXED_DT).ceil();
    dt / (dt * rate - 1e-3).ceil().max(least).max(1.0)
}

/// The entity a body or collider belongs to, and whether it is a ladder.
fn data(e: Entity, ladder: bool) -> u128 {
    u128::from(e.to_bits()) | if ladder { LADDER } else { 0 }
}

/// Whether a collider with this data is something to climb.
pub(crate) fn is_ladder(user_data: u128) -> bool {
    user_data & LADDER != 0
}

const LADDER: u128 = 1 << 64;

/// Whether a game's physics is flat.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dimensions {
    /// X and Y, turning around Z. Z is only the drawing order.
    #[cfg(feature = "physics-2d")]
    Two,
    #[cfg(feature = "physics-3d")]
    Three,
}

/// How physics runs (a resource, changeable while the game plays).
#[derive(Resource, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PhysicsSettings {
    /// World units a second, every second. Zero for games seen from above.
    pub gravity: Vec3,
    /// The least steps a second. More are steadier and cost more.
    pub steps_per_second: f32,
}

impl Default for PhysicsSettings {
    fn default() -> Self {
        Self {
            gravity: Vec3::new(0.0, -9.81, 0.0),
            steps_per_second: 60.0,
        }
    }
}

/// Adds physics to a game that has `ComponentsPlugin`: the [`Physics`] and
/// [`PhysicsSettings`] resources, [`Touch`] messages, and the components
/// for scenes and the editor.
pub struct PhysicsPlugin {
    pub dimensions: Dimensions,
    pub settings: PhysicsSettings,
}

impl PhysicsPlugin {
    /// 2D physics.
    #[cfg(feature = "physics-2d")]
    pub fn two_d() -> Self {
        Self {
            dimensions: Dimensions::Two,
            settings: PhysicsSettings::default(),
        }
    }

    /// 3D physics.
    #[cfg(feature = "physics-3d")]
    pub fn three_d() -> Self {
        Self {
            dimensions: Dimensions::Three,
            settings: PhysicsSettings::default(),
        }
    }

    /// Sets the gravity.
    pub fn with_gravity(mut self, gravity: impl Into<Vec3>) -> Self {
        self.settings.gravity = gravity.into();
        self
    }
}

/// The systems that move things, in `PostTick`. Run a system `.after` it to
/// see where everything ended up in the same tick.
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PhysicsSystems;

macro_rules! each {
    ($simulation:expr, $s:ident => $body:expr) => {
        match $simulation {
            #[cfg(feature = "physics-2d")]
            Simulation::Two($s) => $body,
            #[cfg(feature = "physics-3d")]
            Simulation::Three($s) => $body,
        }
    };
}

impl Plugin for PhysicsPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<TypeRegistry>()
            .init_resource::<AssetRoot>()
            .init_resource::<Gone>()
            .insert_resource(self.settings)
            .insert_resource(Physics::new(self.dimensions, InLevel::MAIN))
            .add_message::<Touch>()
            .add_systems(
                PostTick,
                run.in_set(PhysicsSystems).before(propagate_transforms),
            );
        #[cfg(feature = "physics-3d")]
        if self.dimensions == Dimensions::Three {
            seats::add(app);
        }
        #[cfg(feature = "tilemap")]
        {
            crate::tilemap::TileMapPlugin::ensure(app);
            app.world_mut().add_observer(
                |t: On<Remove<crate::tilemap::TileGrid>>, mut gone: ResMut<Gone>| {
                    gone.0.push(t.entity);
                },
            );
        }
        #[cfg(feature = "water")]
        crate::water::WaterPlugin::ensure(app);
        #[cfg(feature = "terrain")]
        crate::terrain::TerrainPlugin::ensure(app);
        let world = app.world_mut();
        world.add_observer(
            |moved: On<OriginMoved>,
             mut physics: ResMut<Physics>,
             places: Query<&GlobalTransform, Allow<Resting>>| {
                if let Some(physics) = physics.level_mut(moved.level) {
                    let place = |e| places.get(e).ok().map(GlobalTransform::translation);
                    each!(&mut physics.simulation, s => s.shift(moved.by, place));
                }
            },
        );
        world.add_observer(|t: On<Remove<Body>>, mut gone: ResMut<Gone>| gone.0.push(t.entity));
        world
            .add_observer(|t: On<Remove<Character>>, mut gone: ResMut<Gone>| gone.0.push(t.entity));
        world.add_observer(|t: On<Remove<Collider>>, mut gone: ResMut<Gone>| gone.0.push(t.entity));
        world.add_observer(|t: On<Remove<Joint>>, mut gone: ResMut<Gone>| gone.0.push(t.entity));
        world.add_observer(|t: On<Remove<ChildOf>>, mut gone: ResMut<Gone>| gone.0.push(t.entity));
        world
            .resource_mut::<TypeRegistry>()
            .register_component::<Body>()
            .with_default::<Body>()
            .register_component::<Velocity>()
            .with_default::<Velocity>()
            .register_component::<Force>()
            .with_default::<Force>()
            .register_component::<Collider>()
            .with_default::<Collider>()
            .register_component::<Character>()
            .with_default::<Character>()
            .register_component::<Joint>()
            .with_default::<Joint>()
            .register_component::<Vehicle>()
            .with_default::<Vehicle>()
            .register_component::<Wheel>()
            .with_default::<Wheel>()
            .register_component::<Seat>()
            .with_default::<Seat>()
            .register_component::<ChaseCamera>()
            .with_default::<ChaseCamera>()
            .register_resource::<PhysicsSettings>()
            .with_default::<PhysicsSettings>();
    }
}

/// Entities that lost something physics keeps track of since the last tick.
#[derive(Resource, Default)]
struct Gone(Vec<Entity>);

/// Two entities started or stopped touching (a message). [`Touching`] lists
/// what touches an entity now.
#[derive(Message, Clone, Copy, Debug, PartialEq, Eq)]
pub struct Touch {
    /// The two that touch: the entities with the [`Body`] or [`Character`],
    /// or the collider's own when it has neither. They may be gone when
    /// touching stopped because one was despawned.
    pub entities: [Entity; 2],
    /// The entities with the [`Collider`]s, in the same order.
    pub colliders: [Entity; 2],
    /// Whether it started (or else stopped).
    pub started: bool,
    /// Whether one of the colliders is a trigger.
    pub trigger: bool,
}

impl Touch {
    /// The other entity, if `entity` is one of the two.
    pub fn other(&self, entity: Entity) -> Option<Entity> {
        match self.entities {
            [a, b] if a == entity => Some(b),
            [a, b] if b == entity => Some(a),
            _ => None,
        }
    }
}

/// What a ray hit first.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RayHit {
    /// The entity with the [`Body`] or [`Character`], or the collider's own.
    pub entity: Entity,
    /// The entity with the [`Collider`].
    pub collider: Entity,
    pub distance: f32,
    pub point: Vec3,
    /// Which way the surface faces.
    pub normal: Vec3,
}

/// Two touching colliders, smallest entity first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Pair {
    colliders: [Entity; 2],
    entities: [Entity; 2],
    trigger: bool,
}

impl Pair {
    fn new(a: (Entity, Entity), b: (Entity, Entity), trigger: bool) -> Self {
        let (a, b) = if a.0 <= b.0 { (a, b) } else { (b, a) };
        Self {
            colliders: [a.0, b.0],
            entities: [a.1, b.1],
            trigger,
        }
    }

    fn touch(self, started: bool) -> Touch {
        Touch {
            entities: self.entities,
            colliders: self.colliders,
            started,
            trigger: self.trigger,
        }
    }
}

enum Simulation {
    #[cfg(feature = "physics-2d")]
    Two(Box<two::Simulation>),
    #[cfg(feature = "physics-3d")]
    Three(Box<three::Simulation>),
}

/// The physics world (a resource): ask it what is where.
///
/// It knows things as they were after the last tick. Triggers are left out
/// of every answer.
///
/// It answers for the main level. [`Physics::level`] is the same for each of
/// the others.
#[derive(Resource)]
pub struct Physics {
    simulation: Simulation,
    touching: Vec<Pair>,
    problems: Vec<String>,
    /// What left since its last tick, for a level that rests.
    gone: Vec<Entity>,
    /// Those of the other levels, in the main one's.
    others: BTreeMap<InLevel, Physics>,
}

impl Physics {
    fn new(dimensions: Dimensions, level: InLevel) -> Self {
        Self {
            simulation: match dimensions {
                #[cfg(feature = "physics-2d")]
                Dimensions::Two => Simulation::Two(Box::new(two::Simulation::new(level))),
                #[cfg(feature = "physics-3d")]
                Dimensions::Three => Simulation::Three(Box::new(three::Simulation::new(level))),
            },
            touching: Vec::new(),
            problems: Vec::new(),
            gone: Vec::new(),
            others: BTreeMap::new(),
        }
    }

    /// The physics of one [`Level`]: what is in
    /// others is not there. None for a level that is gone, or that had no
    /// tick yet.
    pub fn level(&self, level: InLevel) -> Option<&Physics> {
        match level {
            InLevel::MAIN => Some(self),
            _ => self.others.get(&level),
        }
    }

    /// [`level`](Self::level), to add something of your own to it.
    pub fn level_mut(&mut self, level: InLevel) -> Option<&mut Physics> {
        match level {
            InLevel::MAIN => Some(self),
            _ => self.others.get_mut(&level),
        }
    }

    /// Whether it is flat.
    pub fn dimensions(&self) -> Dimensions {
        match &self.simulation {
            #[cfg(feature = "physics-2d")]
            Simulation::Two(_) => Dimensions::Two,
            #[cfg(feature = "physics-3d")]
            Simulation::Three(_) => Dimensions::Three,
        }
    }

    /// The first thing a ray from `from` hits within `distance`.
    pub fn cast_ray(&self, from: Vec3, direction: Vec3, distance: f32) -> Option<RayHit> {
        self.cast_ray_where(from, direction, distance, |_| true)
    }

    /// Like [`cast_ray`](Self::cast_ray), passing through every entity
    /// `wanted` is false for (the one that looks or shoots, for example).
    pub fn cast_ray_where(
        &self,
        from: Vec3,
        direction: Vec3,
        distance: f32,
        wanted: impl Fn(Entity) -> bool,
    ) -> Option<RayHit> {
        each!(&self.simulation, s => s.cast_ray(from, direction, distance, &wanted))
    }

    /// The entities within `radius` of `center`, in a stable order.
    pub fn within(&self, center: Vec3, radius: f32) -> Vec<Entity> {
        let mut found = each!(&self.simulation, s => s.within(center, radius));
        found.sort_unstable();
        found.dedup();
        found
    }

    /// The entities in a box around `center`, turned by `turn`, in a stable
    /// order. `half` is half its width, height and depth.
    pub fn within_box(&self, center: Vec3, half: Vec3, turn: Quat) -> Vec<Entity> {
        let mut found = each!(&self.simulation, s => s.within_box(center, half, turn));
        found.sort_unstable();
        found.dedup();
        found
    }

    /// The point around which a [`Body`] turns, and that its
    /// [`Velocity`] is the speed of. None if it has no body yet.
    pub fn center_of_mass(&self, entity: Entity) -> Option<Vec3> {
        each!(&self.simulation, s => s.center_of_mass(entity))
    }

    /// Rapier's 2D world, for what the components don't cover.
    #[cfg(feature = "physics-2d")]
    pub fn dim2(&self) -> Option<&quasar_physics::dim2::PhysicsWorld> {
        match &self.simulation {
            Simulation::Two(s) => Some(&s.world),
            #[cfg(feature = "physics-3d")]
            _ => None,
        }
    }

    /// Rapier's 2D world. Bodies that belong to entities follow their
    /// components; add your own freely.
    #[cfg(feature = "physics-2d")]
    pub fn dim2_mut(&mut self) -> Option<&mut quasar_physics::dim2::PhysicsWorld> {
        match &mut self.simulation {
            Simulation::Two(s) => Some(&mut s.world),
            #[cfg(feature = "physics-3d")]
            _ => None,
        }
    }

    /// Rapier's 3D world, for what the components don't cover.
    #[cfg(feature = "physics-3d")]
    pub fn dim3(&self) -> Option<&quasar_physics::dim3::PhysicsWorld> {
        match &self.simulation {
            Simulation::Three(s) => Some(&s.world),
            #[cfg(feature = "physics-2d")]
            _ => None,
        }
    }

    /// Rapier's 3D world. Bodies that belong to entities follow their
    /// components; add your own freely.
    #[cfg(feature = "physics-3d")]
    pub fn dim3_mut(&mut self) -> Option<&mut quasar_physics::dim3::PhysicsWorld> {
        match &mut self.simulation {
            Simulation::Three(s) => Some(&mut s.world),
            #[cfg(feature = "physics-2d")]
            _ => None,
        }
    }

    /// What could not be done, such as a collider whose model is missing.
    /// Each is also printed once.
    pub fn problems(&self) -> &[String] {
        &self.problems
    }
}

/// Where something is in the world.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Place {
    at: Vec3,
    turn: Quat,
}

impl Place {
    fn near(&self, other: &Self) -> bool {
        let room = 1e-4 * self.at.abs().max_element().max(1.0);
        self.at.abs_diff_eq(other.at, room) && self.turn.dot(other.turn).abs() > 1.0 - 1e-6
    }
}

fn close(a: Vec3, b: Vec3) -> bool {
    a.abs_diff_eq(b, 1e-4 * a.abs().max_element().max(1e-3))
}

/// Runs one tick.
fn run(world: &mut World) {
    let dt = world.resource::<Clock>().step_duration().as_secs_f32();
    let settings = *world.resource::<PhysicsSettings>();
    let root: PathBuf = world.resource::<AssetRoot>().0.clone();
    propagate_transforms(world);
    let mut gone = std::mem::take(&mut world.resource_mut::<Gone>().0);
    // Those that went to another level are gone from the one they were in.
    gone.extend(
        world
            .query_filtered::<Entity, (Changed<InLevel>, Allow<Resting>)>()
            .iter(world),
    );
    let running = running_levels(world);
    world.resource_scope(|world, mut physics: Mut<Physics>| {
        let physics = &mut *physics;
        let dimensions = physics.dimensions();
        physics.others.retain(|level, other| {
            let stays = level
                .entity()
                .is_some_and(|e| world.get::<Level>(e).is_some());
            if stays {
                other.gone.extend(&gone);
            }
            if !running.contains(level) {
                // It has no tick to notice who left.
                let before = std::mem::take(&mut other.touching);
                let here = |e: &Entity| world.get::<InLevel>(*e) == Some(level);
                let now: Vec<Pair> = before
                    .iter()
                    .filter(|p| stays && p.colliders.iter().chain(&p.entities).all(here))
                    .copied()
                    .collect();
                if now != before {
                    tell(world, &before, &now);
                }
                other.touching = now;
            }
            stays
        });
        physics.gone = gone;
        for level in running {
            let one = match level {
                InLevel::MAIN => &mut *physics,
                _ => physics
                    .others
                    .entry(level)
                    .or_insert_with(|| Physics::new(dimensions, level)),
            };
            let own = level.entity().and_then(|e| world.get::<Level>(e));
            let settings = PhysicsSettings {
                gravity: own.and_then(|l| l.gravity).unwrap_or(settings.gravity),
                ..settings
            };
            one.tick(world, &settings, dt, &root);
        }
    });
}

impl Physics {
    /// Runs one tick of this level.
    fn tick(&mut self, world: &mut World, settings: &PhysicsSettings, dt: f32, root: &Path) {
        let mut problems = Vec::new();
        let mut gone = std::mem::take(&mut self.gone);
        gone.sort_unstable();
        gone.dedup();
        let mut now = each!(&mut self.simulation, s => {
            s.tick(world, settings, dt, root, &gone, &mut problems)
        });
        for problem in &problems {
            if !self.problems.contains(problem) {
                eprintln!("physics: {problem}");
            }
        }
        self.problems = problems;
        now.sort_unstable();
        now.dedup_by_key(|p| p.colliders);
        if now != self.touching {
            tell(world, &self.touching, &now);
            self.touching = now;
        }
    }
}

/// Updates [`Touching`] and sends [`Touch`] messages. Both lists are sorted.
fn tell(world: &mut World, before: &[Pair], now: &[Pair]) {
    let find = |list: &[Pair], pair: &Pair| list.binary_search(pair).is_ok();
    let stopped = before.iter().filter(|p| !find(now, p));
    let started = now.iter().filter(|p| !find(before, p));
    let touches: Vec<Touch> = stopped
        .map(|p| p.touch(false))
        .chain(started.map(|p| p.touch(true)))
        .collect();
    let mut changed: Vec<Entity> = touches
        .iter()
        .flat_map(|t| t.entities.into_iter().chain(t.colliders))
        .collect();
    changed.sort_unstable();
    changed.dedup();
    let mut lists: Vec<Vec<Entity>> = vec![Vec::new(); changed.len()];
    for pair in now {
        for (i, other) in [(0, 1), (1, 0)] {
            let mut on = [Some(pair.colliders[i]), Some(pair.entities[i])];
            if on[0] == on[1] {
                on[1] = None;
            }
            for entity in on.into_iter().flatten() {
                if let Ok(at) = changed.binary_search(&entity) {
                    lists[at].push(pair.entities[other]);
                }
            }
        }
    }
    for (entity, mut list) in changed.into_iter().zip(lists) {
        list.sort_unstable();
        list.dedup();
        if let Ok(mut entity) = world.get_entity_mut(entity) {
            match entity.get_mut::<Touching>() {
                Some(mut touching) => {
                    touching.set_if_neq(Touching(list));
                }
                None => {
                    entity.insert(Touching(list));
                }
            }
        }
    }
    world.write_message_batch(touches);
}
