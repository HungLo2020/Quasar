//! Accurate positions at any distance.
//!
//! A [`Transform`] holds 32-bit numbers. They get coarse far from zero: a
//! few thousand units away nobody notices, at 100,000 units everything moves
//! in steps of a hundredth, and at a million things shake. In a level whose
//! player has a [`MovingOrigin`], zero follows the player: whenever they are
//! far from it, everything is counted from a new place near them. What is
//! around the player always has small numbers, and so physics, shadows,
//! particles and sound are as good a billion units out as at the start.
//!
//! ```
//! use quasar_components::{ComponentsPlugin, MovingOrigin, Origins, Transform, WorldPosition};
//! use quasar_components::InLevel;
//! use quasar_math::DVec3;
//! use quasar_runtime::prelude::*;
//!
//! let mut app = App::new();
//! app.add_plugins(ComponentsPlugin::default());
//! let far = DVec3::new(3.0e9, 0.0, 0.5);
//! let ship = app
//!     .world_mut()
//!     .spawn((MovingOrigin::default(), WorldPosition(far), Transform::IDENTITY))
//!     .id();
//! app.run_ticks(2);
//! let at = app.world().get::<Transform>(ship).unwrap().translation;
//! assert!(at.length() < 2000.0);
//! let origins = app.world().resource::<Origins>();
//! assert_eq!(origins.to_world(InLevel::MAIN, at), far);
//! ```
//!
//! Games that don't use it pay nothing: the origin stays at zero, and a
//! `Transform` is where something is in the world.
//!
//! - [`WorldPosition`] is where something really is, in 64-bit numbers. Give
//!   it to what starts far away, or orbits something. Everything else gets
//!   one when the origin first moves, so that nothing drifts, however often
//!   the player comes and goes. It and the `Transform` follow each other:
//!   change either.
//! - Scene files, saves and block coordinates always say where things are in
//!   the world.
//! - A place that a game keeps in a component or resource of its own is off
//!   when the origin moves. [`OriginAppExt::follow_origin`] moves such a
//!   component along, and everything else can listen for [`OriginMoved`].
//!
//! The origin moves after a tick, by multiples of [`STEP`] units, so that
//! grids of any usual size stay where they are.
use crate::level::{InLevel, Level, Resting};
use crate::motion;
use crate::multiplayer::Elsewhere;
use crate::transform::{GlobalTransform, Transform, propagate};
use quasar_ecs::prelude::*;
use quasar_ecs::query::Allow;
use quasar_math::{DVec3, Vec3};
use quasar_runtime::App;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

/// Origins move by multiples of this.
pub const STEP: f64 = 1024.0;

/// Where something is in its level, exactly: see [the module](self). For
/// entities that are not part of another one.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[require(Transform, Synced)]
#[serde(transparent)]
pub struct WorldPosition(pub DVec3);

/// How a [`WorldPosition`] and its [`Transform`] stand to each other.
#[derive(Component, Clone, Copy, Debug, Default)]
pub enum Synced {
    /// The position counts.
    #[default]
    New,
    /// What they were when they last agreed.
    Agree(InLevel, DVec3, Vec3),
    /// It is part of another entity, and only the `Transform` means
    /// anything. That counts when it isn't any more.
    Part,
}

/// Keeps the origin of its level near this entity: the player, or the
/// camera. The first one counts when a level has several. See [the
/// module](self).
#[derive(Component, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct MovingOrigin {
    /// How far from the origin it may get, on each axis.
    pub distance: f32,
}

impl MovingOrigin {
    fn is_far(&self, from_origin: DVec3) -> bool {
        let room = f64::from(self.distance).max(STEP / 2.0);
        from_origin.is_finite() && from_origin.abs().max_element() > room
    }
}

impl Default for MovingOrigin {
    fn default() -> Self {
        Self { distance: 2048.0 }
    }
}

/// The origin of a level has moved (an [`Event`] for observers, right when
/// it happens). All of its entities have moved already.
#[derive(Event, Clone, Copy, Debug, PartialEq)]
pub struct OriginMoved {
    pub level: InLevel,
    /// How far. A place `p` in the level's numbers is `p - by` from now on.
    pub by: Vec3,
}

/// Which entities a mover is for.
#[derive(Clone, Copy)]
enum Of {
    Level(InLevel),
    One(Entity),
}

type Mover = Arc<dyn Fn(&mut World, Of, Vec3) + Send + Sync>;

/// Where each level's numbers are counted from (a resource).
#[derive(Resource, Clone, Default)]
pub struct Origins {
    at: HashMap<InLevel, DVec3>,
    movers: Vec<Mover>,
}

impl std::fmt::Debug for Origins {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Origins").field(&self.at).finish()
    }
}

impl Origins {
    /// Where a level's zero is in the world.
    pub fn of(&self, level: InLevel) -> DVec3 {
        self.at.get(&level).copied().unwrap_or_default()
    }

    /// Where a place in a level's numbers (a [`GlobalTransform`]'s) is in
    /// the world.
    pub fn to_world(&self, level: InLevel, place: Vec3) -> DVec3 {
        self.of(level) + place.as_dvec3()
    }

    /// Forgets a level.
    pub(crate) fn forget(&mut self, level: InLevel) {
        self.at.remove(&level);
    }

    /// The other way round.
    pub fn to_local(&self, level: InLevel, place: DVec3) -> Vec3 {
        (place - self.of(level)).as_vec3()
    }
}

/// Lets a game's own places move with the origin.
pub trait OriginAppExt {
    /// Calls `shift` for every `C` in a level whose origin moved: subtract
    /// the second argument from each place in it.
    ///
    /// ```
    /// use quasar_components::{ComponentsPlugin, OriginAppExt};
    /// use quasar_math::Vec3;
    /// use quasar_runtime::prelude::*;
    /// #[derive(Component)]
    /// struct Home(Vec3);
    /// let mut app = App::new();
    /// app.add_plugins(ComponentsPlugin::default());
    /// app.follow_origin(|home: &mut Home, by| home.0 -= by);
    /// ```
    fn follow_origin<C: Component<Mutability = quasar_ecs::component::Mutable>>(
        &mut self,
        shift: fn(&mut C, Vec3),
    ) -> &mut Self;
}

impl OriginAppExt for App {
    fn follow_origin<C: Component<Mutability = quasar_ecs::component::Mutable>>(
        &mut self,
        shift: fn(&mut C, Vec3),
    ) -> &mut Self {
        let mover = move |world: &mut World, of: Of, by: Vec3| match of {
            Of::One(entity) => {
                if let Some(mut c) = world.get_mut::<C>(entity) {
                    shift(&mut c, by);
                }
            }
            Of::Level(level) => {
                let mut all = world.query_filtered::<(&InLevel, &mut C), Allow<Resting>>();
                for (_, mut c) in all.iter_mut(world).filter(|(l, _)| **l == level) {
                    shift(&mut c, by);
                }
            }
        };
        let world = self.world_mut();
        let mut origins = world.get_resource_or_init::<Origins>();
        origins.movers.push(Arc::new(mover));
        self
    }
}

/// Makes every [`WorldPosition`] and its [`Transform`] agree again.
/// [`propagate_transforms`](crate::propagate_transforms) does it first.
pub(crate) fn sync(world: &mut World) {
    // Who starts far away is never seen at a coarse place.
    let mut new = world.query_filtered::<(Entity, &WorldPosition, &Synced, &MovingOrigin, &InLevel), Without<Elsewhere>>();
    let mut new: Vec<(Entity, InLevel, DVec3, MovingOrigin)> = new
        .iter(world)
        .filter(|(_, _, synced, ..)| matches!(synced, Synced::New))
        .map(|(e, place, _, origin, level)| (e, *level, place.0, *origin))
        .collect();
    if !new.is_empty() && world.contains_resource::<Origins>() {
        new.sort_by_key(|(e, ..)| std::cmp::Reverse(*e));
        for (_, level, place, moving) in new {
            let from = world.resource::<Origins>().of(level);
            if moving.is_far(place - from) {
                set_origin(world, level, (place / STEP).round() * STEP);
            }
        }
    }
    agree(world);
}

fn agree(world: &mut World) {
    let Some(origins) = world.get_resource::<Origins>() else {
        return;
    };
    let at = origins.at.clone();
    let parts = parts(world);
    let mut all = world.query_filtered::<(
        Entity,
        &InLevel,
        &mut WorldPosition,
        &mut Transform,
        &mut Synced,
    ), Allow<Resting>>();
    for (entity, level, mut place, mut transform, mut synced) in all.iter_mut(world) {
        if !parts.is_empty() && parts.contains(&entity) {
            *synced = Synced::Part;
            continue;
        }
        let now = transform.translation;
        let origin = || at.get(level).copied().unwrap_or_default();
        match *synced {
            Synced::Agree(l, p, t) if p == place.0 && l == *level => {
                if t == now {
                    continue;
                }
                // Only what was added: there is no more to be known from
                // the coarse number of something far away.
                place.0 += now.as_dvec3() - t.as_dvec3();
            }
            Synced::Part => place.0 = origin() + now.as_dvec3(),
            // Moved to another place in another level.
            Synced::Agree(l, p, t) if p == place.0 && l != *level && t != now => {
                place.0 = origin() + now.as_dvec3();
            }
            _ => {
                let to = (place.0 - origin()).as_vec3();
                if now != to {
                    transform.translation = to;
                }
            }
        }
        *synced = Synced::Agree(*level, place.0, transform.translation);
    }
}

/// Those with a [`WorldPosition`] that hang on something.
fn parts(world: &mut World) -> HashSet<Entity> {
    let mut all =
        world.query_filtered::<(Entity, &ChildOf), (With<WorldPosition>, Allow<Resting>)>();
    let hang = all.iter(world);
    hang.filter(|(_, p)| !is_in_the_open(world, Some(p)))
        .map(|(e, _)| e)
        .collect()
}

/// Whether something with that parent has its place in the level.
fn is_in_the_open(world: &World, parent: Option<&ChildOf>) -> bool {
    parent.is_none_or(|p| {
        let parent = world.entity(p.parent());
        parent.contains::<Level>() || !parent.contains::<Transform>()
    })
}

/// `AfterTick`: keeps origins near what they follow.
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct OriginSystems;

pub(crate) fn follow(world: &mut World) {
    let mut all = world.query::<(
        Entity,
        &MovingOrigin,
        &InLevel,
        &GlobalTransform,
        Has<Elsewhere>,
    )>();
    // Our own player first, then those of others.
    let mut far: Vec<((bool, Entity), InLevel, Option<DVec3>)> = all
        .iter(world)
        .map(|(e, origin, level, at, elsewhere)| {
            let at = at.translation().as_dvec3();
            ((elsewhere, e), *level, origin.is_far(at).then_some(at))
        })
        .collect();
    far.sort_by_key(|(e, ..)| *e);
    let mut done: Vec<InLevel> = Vec::new();
    for (_, level, at) in far {
        if !done.contains(&level) {
            done.push(level);
            if let Some(at) = at {
                let by = (at / STEP).round() * STEP;
                let to = world.resource::<Origins>().of(level) + by;
                set_origin(world, level, to);
            }
        }
    }
}

type InTheOpen = (
    Entity,
    &'static Transform,
    &'static InLevel,
    Option<&'static ChildOf>,
);

/// Counts everything in a level from another place. [`MovingOrigin`] does it
/// by itself.
pub fn set_origin(world: &mut World, level: InLevel, to: DVec3) {
    let old = world.get_resource_or_init::<Origins>().of(level);
    if old == to || !to.is_finite() {
        return;
    }
    let by = to - old;
    agree(world);
    // From here on they know where they are, however far that gets.
    let mut new = world
        .query_filtered::<InTheOpen, (Without<WorldPosition>, Without<Level>, Allow<Resting>)>();
    let new: Vec<(Entity, WorldPosition)> = new
        .iter(world)
        .filter(|(_, _, l, _)| **l == level)
        .filter(|(_, _, _, parent)| is_in_the_open(world, *parent))
        .map(|(e, t, ..)| (e, WorldPosition(old + t.translation.as_dvec3())))
        .collect();
    world.insert_batch(new);
    let mut origins = world.resource_mut::<Origins>();
    if to == DVec3::ZERO {
        origins.at.remove(&level);
    } else {
        origins.at.insert(level, to);
    }
    let movers = origins.movers.clone();
    // The place counts now, not the numbers.
    let mut all = world.query_filtered::<(
        &InLevel,
        &WorldPosition,
        &mut Transform,
        &mut Synced,
        &mut motion::Motion,
    ), Allow<Resting>>();
    for (l, place, mut transform, mut synced, mut motion) in all.iter_mut(world) {
        if *l != level || matches!(*synced, Synced::Part) {
            continue;
        }
        let now = (place.0 - to).as_vec3();
        let shift = transform.translation - now;
        transform.translation = now;
        *synced = Synced::Agree(level, place.0, now);
        motion.shift(shift);
    }
    motion::shift_drawn(world, level, by.as_vec3());
    for mover in movers {
        mover(world, Of::Level(level), by.as_vec3());
    }
    propagate(world);
    world.trigger(OriginMoved {
        level,
        by: by.as_vec3(),
    });
}

/// Moves the components of `entity`, and of all below it, that [follow the
/// origin](OriginAppExt::follow_origin) from the numbers of when the origin
/// was at `from` to those of now: for something that was stored away.
pub fn catch_up(world: &mut World, entity: Entity, from: DVec3) {
    let level = world.get::<InLevel>(entity).copied().unwrap_or_default();
    let origins = world.get_resource_or_init::<Origins>();
    let by = (origins.of(level) - from).as_vec3();
    if by == Vec3::ZERO {
        return;
    }
    let movers = origins.movers.clone();
    let mut stack = vec![entity];
    while let Some(entity) = stack.pop() {
        for mover in &movers {
            mover(world, Of::One(entity), by);
        }
        stack.extend(world.get::<Children>(entity).into_iter().flatten());
    }
}
