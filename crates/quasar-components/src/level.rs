//! Several places at once: another dimension, a ship and a planet, a house
//! behind a door.
//!
//! An entity with a [`Level`] is a place of its own, and everything below it
//! (`ChildOf`) is in it. Things in different levels never meet: they are
//! drawn, heard, lit and pushed only by what is in their own. Whatever is
//! below no level is in the main one, so a game with one place needs none of
//! this.
//!
//! ```
//! use quasar_components::level::{InLevel, Level, LevelCommands, Levels};
//! use quasar_components::{ComponentsPlugin, Transform};
//! use quasar_runtime::prelude::*;
//!
//! #[derive(Component)]
//! struct Walker;
//!
//! /// Whoever walks past x = 10 comes out in the cellar.
//! fn door(walkers: Query<(Entity, &Transform), With<Walker>>, levels: Levels, mut commands: Commands) {
//!     let Some(cellar) = levels.find("cellar") else { return };
//!     for (walker, at) in &walkers {
//!         if at.translation.x > 10.0 && levels.of(walker) != cellar {
//!             commands.entity(walker).move_to_level(cellar, Transform::IDENTITY);
//!         }
//!     }
//! }
//!
//! let mut app = App::new();
//! app.add_plugins(ComponentsPlugin).add_systems(FixedTick, door);
//! app.world_mut().spawn(Level::new("cellar"));
//! let walker = app.world_mut().spawn((Walker, Transform::from_xyz(11.0, 0.0, 0.0))).id();
//! let lamp = app.world_mut().spawn((Transform::IDENTITY, ChildOf(walker))).id();
//! app.run_ticks(1);
//! // What it carries comes along.
//! assert_ne!(*app.world().get::<InLevel>(lamp).unwrap(), InLevel::MAIN);
//! ```
//!
//! Levels with the same [name](Level::name) are one place to saves and to the
//! players of a multiplayer game, see [`places`]. A big world can so have
//! several groups of moving things that each count from an
//! [origin](crate::MovingOrigin) nearby.
//!
//! [`ViewedLevel`] says which one is on the screen: that of the camera. A
//! level with [`Level::rests`] stands still while nobody is in it.

use crate::motion::Motion;
use crate::multiplayer::Elsewhere;
use crate::position::{Origins, Synced, WorldPosition, catch_up};
use crate::render::Camera;
use crate::tilemap::TileViewer;
use crate::transform::{GlobalTransform, Transform};
use crate::voxel::VoxelViewer;
// The derive of `SystemParam` names it.
use quasar_ecs::__bevy as bevy_ecs;
use quasar_ecs::prelude::*;
use quasar_ecs::query::Allow;
use quasar_ecs::system::SystemParam;
use quasar_math::{DVec3, Vec3};
use quasar_runtime::{App, Extract, FrozenTick, PreFrame, PreTick};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// A place of its own: what is below this entity is in it.
#[derive(Component, Clone, Debug, PartialEq, Serialize, Deserialize)]
#[require(InLevel)]
#[serde(default)]
pub struct Level {
    /// What code calls it. Saves and other players know the place by it:
    /// levels of one name are one place to them, and a level without a name
    /// is part of the main one ([`places`]).
    pub name: String,
    /// Levels run from the lowest to the highest, after the main one, and
    /// by name when equal.
    pub order: i32,
    /// Its own gravity, instead of the game's.
    pub gravity: Option<Vec3>,
    /// Whether it stands still while nobody is in it: no active [`Camera`],
    /// no [`VoxelViewer`], no [`TileViewer`] and no [`KeepsAwake`]. Its entities are
    /// [`Resting`] then.
    pub rests: bool,
}

impl Default for Level {
    fn default() -> Self {
        Self::new("")
    }
}

impl Level {
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            order: 0,
            gravity: None,
            rests: false,
        }
    }

    pub fn with_gravity(mut self, gravity: impl Into<Vec3>) -> Self {
        self.gravity = Some(gravity.into());
        self
    }

    pub fn with_order(mut self, order: i32) -> Self {
        self.order = order;
        self
    }

    /// Lets it stand still while nobody is in it.
    pub fn resting(mut self) -> Self {
        self.rests = true;
        self
    }
}

/// Which level an entity is in. Everything with a [`Transform`] has one, and
/// Quasar keeps it right: it follows from the entity's parents. To change
/// it, use [`LevelCommands::move_to_level`] or give the entity another
/// parent.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[component(immutable)]
pub struct InLevel(Option<Entity>);

impl InLevel {
    /// Outside of every [`Level`] entity.
    pub const MAIN: Self = Self(None);

    /// In the level of an entity with a [`Level`].
    pub const fn new(level: Entity) -> Self {
        Self(Some(level))
    }

    /// The entity with the [`Level`]; none for the main level.
    pub const fn entity(self) -> Option<Entity> {
        self.0
    }
}

/// Keeps a level that [rests](Level::rests) going while this entity is in
/// it: a player on a server, a machine that must not stop.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeepsAwake;

/// On everything in a level that rests. Such entities are left out of every
/// query that doesn't ask for them, so nothing happens to them. To find them
/// anyway (for a save, say), add `Allow<Resting>` to the query.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Resting;

/// On the entity of a level that rests.
#[derive(Component, Clone, Copy, Debug, Default)]
pub struct Rests;

/// The level that is on the screen and heard (a resource).
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ViewedLevel {
    level: InLevel,
    /// Shows this one whatever the camera is in, for tools. It doesn't rest
    /// meanwhile.
    pub instead: Option<InLevel>,
}

impl ViewedLevel {
    /// The level of the active camera with the lowest order.
    pub fn level(&self) -> InLevel {
        self.instead.unwrap_or(self.level)
    }

    /// Whether something in `level` is to be drawn and heard. What has no
    /// place at all (music without a [`Transform`]) always is.
    pub fn shows(&self, level: Option<&InLevel>) -> bool {
        level.is_none_or(|l| *l == self.level())
    }
}

/// Finds levels in a system.
#[derive(SystemParam)]
pub struct Levels<'w, 's> {
    levels: Query<'w, 's, (Entity, &'static Level)>,
    places: Query<'w, 's, &'static InLevel, Allow<Resting>>,
}

impl Levels<'_, '_> {
    /// The first level called `name`.
    pub fn find(&self, name: &str) -> Option<InLevel> {
        let named = self.levels.iter().filter(|(_, l)| l.name == name);
        let first = named.min_by(|a, b| in_order(*a, *b));
        first.map(|(e, _)| InLevel::new(e))
    }

    /// The level `entity` is in.
    pub fn of(&self, entity: Entity) -> InLevel {
        self.places.get(entity).copied().unwrap_or_default()
    }

    /// What a level is and how it is set up; none for the main one.
    pub fn get(&self, level: InLevel) -> Option<&Level> {
        self.levels.get(level.0?).ok().map(|(_, l)| l)
    }

    /// What code calls a level; nothing for the main one.
    pub fn name(&self, level: InLevel) -> &str {
        self.get(level).map_or("", |l| &l.name)
    }

    /// All but the main one, in the order they run.
    pub fn iter(&self) -> impl Iterator<Item = (InLevel, &Level)> {
        let mut all: Vec<_> = self.levels.iter().collect();
        all.sort_by(|a, b| in_order(*a, *b));
        all.into_iter().map(|(e, l)| (InLevel::new(e), l))
    }
}

/// Which of two levels runs first.
fn in_order((a, first): (Entity, &Level), (b, second): (Entity, &Level)) -> std::cmp::Ordering {
    let by_name = || first.name.cmp(&second.name);
    let by_entity = || a.index().cmp(&b.index());
    let by_order = first.order.cmp(&second.order);
    by_order.then_with(by_name).then_with(by_entity)
}

/// The main level and all others, in the order they run, but for those that
/// rest.
pub fn running_levels(world: &mut World) -> Vec<InLevel> {
    let mut levels = world.query_filtered::<(Entity, &Level), Without<Rests>>();
    let mut all: Vec<_> = levels.iter(world).collect();
    all.sort_by(|a, b| in_order(*a, *b));
    std::iter::once(InLevel::MAIN)
        .chain(all.into_iter().map(|(e, _)| InLevel::new(e)))
        .collect()
}

/// What code calls a level; nothing for the main one.
pub fn level_name(world: &World, level: InLevel) -> &str {
    let level = level.0.and_then(|l| world.get::<Level>(l));
    level.map_or("", |l| &l.name)
}

/// The first level called `name`: the one that stands for the place.
pub fn first_called(world: &mut World, name: &str) -> Option<Entity> {
    let mut levels = world.query_filtered::<(Entity, &Level), Allow<Resting>>();
    let named = levels.iter(world).filter(|(_, l)| l.name == name);
    named.min_by(|a, b| in_order(*a, *b)).map(|(e, _)| e)
}

/// The level that stands for the place each level is in: the first one with
/// its name, or the main one if it has none. Things that are loaded go there.
/// The main level is left out, as it stands for itself.
pub fn places(world: &mut World) -> HashMap<InLevel, InLevel> {
    let mut levels = world.query::<(Entity, &Level)>();
    let mut all: Vec<_> = levels.iter(world).collect();
    all.sort_by(|a, b| in_order(*a, *b));
    let mut first = HashMap::new();
    first.insert("", InLevel::MAIN);
    let mut places = HashMap::new();
    for (entity, l) in all {
        let level = InLevel::new(entity);
        places.insert(level, *first.entry(&l.name).or_insert(level));
    }
    places
}

/// Puts entities into levels.
pub trait LevelCommands {
    /// Moves the entity, with everything below it, to `at` in another level
    /// (or the same). It leaves the parent it had. `at` is in that level's
    /// own numbers, which only matters for one with a
    /// [`MovingOrigin`](crate::MovingOrigin).
    ///
    /// Between levels of one [name](Level::name) an entity that stays where
    /// it is in the world goes on as if nothing had happened. Anything else
    /// is a [jump](Motion::jump).
    fn move_to_level(&mut self, to: InLevel, at: Transform) -> &mut Self;

    /// Puts a new entity into the level that `other` is in: a bullet where
    /// the gun is.
    fn in_level_of(&mut self, other: Entity) -> &mut Self;
}

impl LevelCommands for EntityCommands<'_> {
    fn move_to_level(&mut self, to: InLevel, at: Transform) -> &mut Self {
        self.queue(move |mut entity: EntityWorldMut| {
            let id = entity.id();
            entity.world_scope(|world| move_to_level(world, id, to, at));
        })
    }

    fn in_level_of(&mut self, other: Entity) -> &mut Self {
        self.queue(move |mut entity: EntityWorldMut| {
            let level = entity.world().get::<InLevel>(other).copied();
            if let Some(level) = level.and_then(InLevel::entity) {
                entity.insert(ChildOf(level));
            }
        })
    }
}

/// [`LevelCommands::move_to_level`] at once. Nothing happens when the
/// entity or the level is gone.
pub fn move_to_level(world: &mut World, entity: Entity, to: InLevel, at: Transform) {
    if to.0.is_some_and(|l| world.get::<Level>(l).is_none()) {
        return;
    }
    let stays = stays(world, entity, to, &at);
    let Ok(mut moved) = world.get_entity_mut(entity) else {
        return;
    };
    match to.0 {
        Some(level) => moved.insert(ChildOf(level)),
        None => moved.remove::<ChildOf>(),
    };
    moved.insert(at);
    if moved.contains::<WorldPosition>() {
        let origin = moved.world().get_resource::<Origins>();
        let place = origin.map_or(at.translation.as_dvec3(), |o| {
            o.to_world(to, at.translation)
        });
        moved.insert((WorldPosition(place), Synced::New));
    }
    if let Some(mut motion) = moved.get_mut::<Motion>() {
        match stays {
            Some((_, by)) => motion.shift(by),
            None => motion.jump(),
        }
    }
    if let Some((from, _)) = stays {
        catch_up(world, entity, from);
    }
}

/// How far something may be off after a move between two levels of a place
/// for it not to be a jump: what is lost to rounding.
const ROUNDING: f64 = 0.01;

/// Whether `entity` is at the same spot of the same place when it is at `at`
/// in `to`. Then this is the origin it was counted from, and how much smaller
/// its numbers get.
fn stays(world: &World, entity: Entity, to: InLevel, at: &Transform) -> Option<(DVec3, Vec3)> {
    let from = *world.get::<InLevel>(entity)?;
    let now = world.get::<Transform>(entity)?;
    let parent = world.get::<ChildOf>(entity).map(ChildOf::parent);
    let is_open = parent.is_none_or(|p| Some(p) == from.0);
    if from == to || !is_open || level_name(world, from) != level_name(world, to) {
        return None;
    }
    let origins = world.get_resource::<Origins>();
    let origin = |level| origins.map_or(DVec3::ZERO, |o| o.of(level));
    let place = |level, at: &Transform| origin(level) + at.translation.as_dvec3();
    let is_near = place(from, now).distance(place(to, at)) < ROUNDING;
    is_near.then(|| (origin(from), now.translation - at.translation))
}

type Above<'w, 's> = Query<'w, 's, (Option<&'static ChildOf>, Has<Level>), Allow<Resting>>;

/// The level `entity` belongs to, going by its parents.
fn find_level(above: &Above, entity: Entity) -> InLevel {
    let mut next = Some(entity);
    while let Some(entity) = next {
        let Ok((parent, is_level)) = above.get(entity) else {
            break;
        };
        if is_level {
            return InLevel::new(entity);
        }
        next = parent.map(ChildOf::parent);
    }
    InLevel::MAIN
}

#[derive(SystemParam)]
struct Sorting<'w, 's> {
    levels: Query<'w, 's, Has<Rests>, With<Level>>,
    above: Above<'w, 's>,
    children: Query<'w, 's, &'static Children, Allow<Resting>>,
    now: Query<'w, 's, (Option<&'static InLevel>, Has<Resting>), Allow<Resting>>,
    commands: Commands<'w, 's>,
}

impl Sorting<'_, '_> {
    /// Gives `entity` and everything below it the level it is in.
    fn sort(&mut self, entity: Entity, level: InLevel) {
        let rests = level.0.is_some_and(|l| self.levels.get(l) == Ok(true));
        let mut stack = vec![entity];
        while let Some(entity) = stack.pop() {
            let Ok((now, resting)) = self.now.get(entity) else {
                continue;
            };
            let rests = rests && level.0 != Some(entity);
            if now.copied().unwrap_or_default() == level && resting == rests {
                continue;
            }
            let mut to = self.commands.entity(entity);
            to.try_insert(level);
            if rests {
                to.try_insert(Resting);
            } else if resting {
                to.try_remove::<Resting>();
            }
            if let Ok(children) = self.children.get(entity) {
                let inner = children.iter().filter(|c| !self.levels.contains(*c));
                stack.extend(inner);
            }
        }
    }
}

fn on_parent(t: On<Insert<ChildOf>>, mut sorting: Sorting) {
    // Without any level there is only the main one.
    if !sorting.levels.is_empty() {
        let level = find_level(&sorting.above, t.entity);
        sorting.sort(t.entity, level);
    }
}

fn on_no_parent(t: On<Remove<ChildOf>>, mut sorting: Sorting) {
    if !sorting.levels.is_empty() && !sorting.levels.contains(t.entity) {
        sorting.sort(t.entity, InLevel::MAIN);
    }
}

fn on_level(t: On<Insert<Level>>, mut sorting: Sorting) {
    sorting.sort(t.entity, InLevel::new(t.entity));
}

fn on_no_level(t: On<Remove<Level>>, mut sorting: Sorting, origins: Option<ResMut<Origins>>) {
    if let Some(mut origins) = origins {
        origins.forget(InLevel::new(t.entity));
    }
    let parent = sorting.above.get(t.entity).ok().and_then(|(p, _)| p);
    let level = parent.map(|p| find_level(&sorting.above, p.parent()));
    sorting.commands.entity(t.entity).try_remove::<Rests>();
    sorting.sort(t.entity, level.unwrap_or_default());
}

type Awake = Or<(
    With<Camera>,
    With<VoxelViewer>,
    With<TileViewer>,
    With<KeepsAwake>,
)>;

type AnyViewer = (Has<VoxelViewer>, Has<TileViewer>);

/// Puts levels nobody is in to rest, and wakes those someone came to.
#[allow(clippy::type_complexity)]
fn rest(
    levels: Query<(Entity, &Level, Has<Rests>)>,
    awake: Query<(&InLevel, Option<&Camera>, Has<KeepsAwake>, AnyViewer), (Awake, Allow<Resting>)>,
    viewed: Option<Res<ViewedLevel>>,
    children: Query<&Children, Allow<Resting>>,
    mut places: Query<Option<&mut GlobalTransform>, Allow<Resting>>,
    mut commands: Commands,
) {
    for (entity, level, rests) in &levels {
        let place = InLevel::new(entity);
        let visited = || {
            awake.iter().any(|(at, camera, keeps, (blocks, tiles))| {
                *at == place && (blocks || tiles || keeps || camera.is_some_and(|c| c.active))
            })
        };
        let watched = viewed.as_ref().is_some_and(|v| v.instead == Some(place));
        let should = level.rests && !watched && !visited();
        if should == rests {
            continue;
        }
        if should {
            commands.entity(entity).insert(Rests);
        } else {
            commands.entity(entity).remove::<Rests>();
        }
        let mut stack: Vec<Entity> = Vec::new();
        let below = |e: Entity, stack: &mut Vec<Entity>| {
            if let Ok(children) = children.get(e) {
                stack.extend(children.iter().filter(|c| !levels.contains(*c)));
            }
        };
        below(entity, &mut stack);
        while let Some(e) = stack.pop() {
            below(e, &mut stack);
            if should {
                commands.entity(e).try_insert(Resting);
                continue;
            }
            // What changed on the way to rest, or since, was not seen by
            // anyone who looks for changes.
            commands.entity(e).try_remove::<Resting>().try_insert(place);
            if let Ok(Some(mut at)) = places.get_mut(e) {
                at.set_changed();
            }
        }
    }
}

/// Puts levels to rest and wakes them now, instead of before the next tick:
/// for a world that was just made and is looked at before it runs.
pub fn rest_now(world: &mut World) {
    let done = world.run_system_cached(rest);
    debug_assert!(done.is_ok(), "{done:?}");
}

/// Finds the [`ViewedLevel`].
pub fn find_viewed(
    cameras: Query<(&Camera, &InLevel), Without<Elsewhere>>,
    levels: Levels,
    mut viewed: ResMut<ViewedLevel>,
) {
    let active = cameras.iter().filter(|(c, _)| c.active);
    let first = active.clone().map(|(c, _)| c.order).min();
    let seen = |level: InLevel| {
        active
            .clone()
            .any(|(c, l)| Some(c.order) == first && *l == level)
    };
    let level = if first.is_none() || seen(InLevel::MAIN) {
        InLevel::MAIN
    } else {
        let mut others = levels.iter().map(|(l, _)| l);
        others.find(|l| seen(*l)).unwrap_or_default()
    };
    if viewed.level != level {
        viewed.level = level;
    }
}

pub(crate) fn add(app: &mut App) {
    let world = app.world_mut();
    world.register_disabling_component::<Resting>();
    world.init_resource::<ViewedLevel>();
    world.add_observer(on_parent);
    world.add_observer(on_no_parent);
    world.add_observer(on_level);
    world.add_observer(on_no_level);
    app.add_systems(PreTick, rest.before(crate::motion::before_tick))
        .add_systems(FrozenTick, rest)
        .add_systems(PreFrame, find_viewed)
        .add_systems(Extract, find_viewed.in_set(crate::MotionSystems));
}
