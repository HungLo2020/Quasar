//! Many agents that find their own way through a physics world, in 2D and 3D.
//!
//! A [`Crowd`] works out where an agent can walk from the colliders, so a
//! level needs nothing extra for it: no baked map, no marked floors. When a
//! wall is built or dug away, agents find another way. Searches run in the
//! background and look only at the part of the level they pass through.
//!
//! It moves nothing itself: each tick it says how fast each agent should go,
//! around walls and past the others.
//!
#![cfg_attr(feature = "crowd3d", doc = "```")]
#![cfg_attr(not(feature = "crowd3d"), doc = "```ignore")]
//! use quasar_jobs::JobPool;
//! use quasar_math::Vec3;
//! use quasar_nav::crowd::{Abilities, Agent, Crowd, CrowdSettings, Status, Thing};
//! use quasar_physics::dim3::PhysicsWorld;
//! use quasar_physics::rapier3d::prelude::*;
//!
//! let mut world = PhysicsWorld::default();
//! let floor = ColliderBuilder::cuboid(10.0, 0.5, 10.0).translation(Vector::new(0.0, -0.5, 0.0));
//! world.insert_collider(floor, None);
//! // A wall between it and its goal.
//! let wall = ColliderBuilder::cuboid(0.5, 1.5, 4.0).translation(Vector::new(0.0, 1.5, 0.0));
//! world.insert_collider(wall, None);
//!
//! let jobs = JobPool::manual();
//! let settings = CrowdSettings::default();
//! let mut crowd = Crowd::<u32>::default();
//! let mut guard = Agent {
//!     id: 7,
//!     at: Vec3::new(-5.0, 0.0, 0.0),
//!     goal: Some(Vec3::new(5.0, 0.0, 0.0)),
//!     can: Abilities::default(),
//!     falls: None,
//! };
//! let dt = 1.0 / 20.0;
//! for _ in 0..200 {
//!     if crowd.is_due(&settings) {
//!         crowd.look_3d(&world, &|_| Thing::Ground);
//!     }
//!     let told = crowd.update(&[guard], &settings, &jobs, dt).remove(0);
//!     if told.status == Status::Arrived {
//!         break;
//!     }
//!     // Or as the speed of a character or a body.
//!     guard.at = crowd.place_after(&guard, told.velocity, dt);
//! }
//! assert!(guard.at.distance(Vec3::new(5.0, 0.0, 0.0)) < 1.0);
//! ```

mod avoid;
mod changes;
mod far;
#[cfg(feature = "terrain")]
mod land;
#[cfg(all(test, feature = "crowd3d"))]
mod level;
mod links;
mod map;
#[cfg(all(feature = "crowd3d", feature = "navmesh"))]
mod mesh;
#[cfg(all(feature = "crowd3d", feature = "navmesh"))]
mod outline;
#[cfg(feature = "crowd2d")]
mod side;
#[cfg(all(test, feature = "crowd2d"))]
mod tests;
#[cfg(feature = "crowd3d")]
mod three;
#[cfg(feature = "crowd2d")]
mod two;
#[cfg(feature = "crowd2d")]
mod walker;
#[cfg(feature = "water")]
mod water;

use changes::{Changes, News, Way};
#[cfg(feature = "terrain")]
pub use land::Landscape;
use links::Links;
pub use links::{Crossing, Link};
use map::{Fit, FitKey, Ground, Map, Route, flatten, raise};
use quasar_jobs::{JobError, JobHandle, JobPool};
use quasar_math::{Vec2, Vec3};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

/// Areas on the ground plane, least and most: X and Y in 2D, X and Z in 3D.
pub type Areas = Vec<[[f32; 2]; 2]>;

/// How a [`Crowd`] looks for ways.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CrowdSettings {
    /// How finely to look at the world, in world units. Smaller finds
    /// narrower gaps and takes longer. 0 is half the agent's radius.
    pub cell_size: f32,
    /// How many ticks pass between looks at what was built or moved, and
    /// between searches of one agent.
    pub every_ticks: u32,
    /// How many places one search may look at before it settles for the
    /// nearest one it found.
    pub search_limit: u32,
    /// Use a way exactly this many ticks after looking for it, waiting for
    /// it if need be, so that every run of a game goes the same. 0 uses it as
    /// soon as it is there.
    pub fixed_delay: u32,
    /// How many seconds physics moves things at a time. Jumps in 2D are
    /// played through with it before they are planned.
    pub step: f32,
}

impl Default for CrowdSettings {
    fn default() -> Self {
        Self {
            cell_size: 0.0,
            every_ticks: 5,
            search_limit: 200_000,
            fixed_delay: 0,
            step: 1.0 / 60.0,
        }
    }
}

/// How large an agent is and what it can do.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Abilities {
    /// World units a second.
    pub speed: f32,
    /// How much room it needs to each side.
    pub radius: f32,
    /// How much room it needs above the ground. Not used in 2D seen from
    /// above.
    pub height: f32,
    /// The highest step it can walk up. Not used in 2D seen from above.
    pub step_height: f32,
    /// The steepest slope it can walk on, in degrees. Not used in 2D.
    pub max_slope: f32,
    /// The deepest water it walks into. One that is in deeper water gets out
    /// of it. Only used in 3D.
    pub max_depth: f32,
    /// How fast it takes off when it jumps, in world units a second; 0 never
    /// jumps. Only used in 2D seen from the side, like the next two.
    pub jump: f32,
    /// The deepest it lets itself fall; 0 stays on its ledge.
    pub max_drop: f32,
    /// How fast it climbs ladders; 0 leaves them alone.
    pub climb: f32,
    /// It has arrived when this near its goal.
    pub stop_distance: f32,
    /// Go around other agents.
    pub avoid: bool,
    /// Who gives way when agents meet: those with less of it do, by as much as
    /// they have less. From 0.01 to 100.
    pub priority: f32,
    /// The kinds of [`Link`]s it can take, a bit for each. It takes those
    /// without a kind anyway.
    pub links: u32,
}

impl Default for Abilities {
    fn default() -> Self {
        Self {
            speed: 3.0,
            radius: 0.4,
            height: 1.8,
            step_height: 0.3,
            max_slope: 45.0,
            max_depth: 1.0,
            jump: 0.0,
            max_drop: 10.0,
            climb: 0.0,
            stop_distance: 0.5,
            avoid: true,
            priority: 1.0,
            links: 0,
        }
    }
}

/// An agent as it is this tick.
#[derive(Clone, Copy, Debug)]
pub struct Agent<K> {
    pub id: K,
    /// Where its body is.
    pub at: Vec3,
    /// Where it wants to be.
    pub goal: Option<Vec3>,
    pub can: Abilities,
    /// For one that falls in a 2D world, so it lives in a world seen from the
    /// side. Without it, a 2D agent goes anywhere in X and Y. Not used in 3D.
    pub falls: Option<Falls>,
}

/// An agent in a 2D world seen from the side.
#[derive(Clone, Copy, Debug)]
pub struct Falls {
    /// How fast it falls faster, in world units a second, each second.
    pub gravity: f32,
    pub on_ground: bool,
    /// It holds on to a ladder.
    pub climbing: bool,
}

/// What an agent is doing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    /// It has no goal.
    Idle,
    /// It is looking for a way, and knows of none to this goal yet.
    Searching,
    Moving,
    Arrived,
    /// There is no way to its goal. It goes as near as it can get.
    Unreachable,
}

/// `elsewhere`: its goal is not the one it looked for.
fn status(reached: Option<bool>, lost: bool, arrived: bool, elsewhere: bool) -> Status {
    match reached {
        None | Some(false) if elsewhere => Status::Searching,
        None if lost => Status::Unreachable,
        None => Status::Searching,
        Some(false) => Status::Unreachable,
        Some(true) if arrived => Status::Arrived,
        Some(true) => Status::Moving,
    }
}

/// What an agent should do now.
#[derive(Clone, Debug)]
pub struct Told<K> {
    pub id: K,
    pub status: Status,
    /// Where it is going.
    pub goal: Vec3,
    /// The corners of the way that is left, the next one first.
    pub path: Vec<Vec3>,
    /// How fast to go. Seen from the side, X is walking and Y is climbing.
    pub velocity: Vec3,
    /// Take off at this speed now, if it is above 0.
    pub jump: f32,
    /// Fall through the platform it is on.
    pub drop: bool,
    /// The [`Link`] it is on. While that one [`waits`](Crossing::waits), the
    /// crowd does not steer, and the game moves the agent to its end.
    pub crossing: Option<Crossing>,
    /// Whether to do it. Without a goal, only once, to stop it.
    pub steers: bool,
}

impl<K> Told<K> {
    fn idle(id: K, steers: bool) -> Self {
        Self {
            id,
            status: Status::Idle,
            goal: Vec3::ZERO,
            path: Vec::new(),
            velocity: Vec3::ZERO,
            jump: 0.0,
            drop: false,
            crossing: None,
            steers,
        }
    }
}

/// What a collider or a body is to a [`Crowd`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Thing<K> {
    /// One of the crowd. The others go around it.
    Agent(K),
    /// Something that walks, such as a player: it has moved on by the time an
    /// agent gets there. Only asked of bodies.
    Walker,
    /// A sensor to climb, in 2D.
    Ladder,
    /// Anything else: ground and walls. What moves is left out until it rests.
    Ground,
    /// A part of a landscape that the crowd knows as a whole from
    /// `Crowd::put_land`, or anything else that agents need not mind.
    Land,
}

/// Tells a [`Crowd`] what is what in the physics world. A closure from
/// `user_data` to a [`Thing`] will do.
pub trait Scene<K> {
    /// What a collider or a body with this `user_data` is.
    fn what(&self, user_data: u128) -> Thing<K>;

    /// Where a collider made of cells (Rapier's voxels) changed since the last
    /// look, if that is known. Then the rest of it is not looked at again.
    fn changed(&self, _user_data: u128) -> Option<Areas> {
        None
    }
}

impl<K, F: Fn(u128) -> Thing<K>> Scene<K> for F {
    fn what(&self, user_data: u128) -> Thing<K> {
        self(user_data)
    }
}

enum Watch<K> {
    #[cfg(feature = "crowd2d")]
    Two(two::Watch<K>),
    #[cfg(feature = "crowd3d")]
    Three(three::Watch<K>),
}

/// Agents that find their own way, and what is known of where they can walk.
/// `K` names an agent.
pub struct Crowd<K> {
    watch: Option<Watch<K>>,
    ground: Option<Arc<dyn Ground>>,
    #[cfg(feature = "terrain")]
    lands: land::Lands,
    #[cfg(feature = "water")]
    waters: water::Waters,
    /// Where landscapes and waters changed since the last look.
    #[cfg(any(feature = "terrain", feature = "water"))]
    reshaped: Areas,
    links: Arc<Links>,
    /// By [`Fit::key`].
    maps: HashMap<FitKey, Arc<Map>>,
    changes: Changes,
    tick: u64,
    walkers: BTreeMap<K, Walker>,
    /// The rank of the newest one.
    known: f32,
    /// For agents in worlds seen from the side, by [`side::Able::key`].
    #[cfg(feature = "crowd2d")]
    sides: HashMap<side::AbleKey, Arc<side::Side>>,
    #[cfg(feature = "crowd2d")]
    side_walkers: BTreeMap<K, walker::SideWalker>,
    flat: bool,
    /// How it looked for ways in the last tick.
    settings: CrowdSettings,
    /// [`Ground::tiles`] of the ground.
    #[cfg(feature = "crowd2d")]
    tiles: Option<[f32; 2]>,
}

impl<K> Default for Crowd<K> {
    fn default() -> Self {
        Self {
            watch: None,
            ground: None,
            #[cfg(feature = "terrain")]
            lands: Default::default(),
            #[cfg(feature = "water")]
            waters: Default::default(),
            #[cfg(any(feature = "terrain", feature = "water"))]
            reshaped: Areas::new(),
            links: Arc::default(),
            maps: HashMap::new(),
            changes: Changes::default(),
            tick: 0,
            walkers: BTreeMap::new(),
            known: 0.0,
            #[cfg(feature = "crowd2d")]
            sides: HashMap::new(),
            #[cfg(feature = "crowd2d")]
            side_walkers: BTreeMap::new(),
            flat: false,
            settings: CrowdSettings::default(),
            #[cfg(feature = "crowd2d")]
            tiles: None,
        }
    }
}

/// What an agent is up to.
#[derive(Default)]
struct Walker {
    search: Option<Search>,
    route: Option<Route>,
    /// The corner of the route it is heading for.
    next: usize,
    /// Where the target was when the route was looked for.
    goal: Vec3,
    /// The last change of the level it knows of, and what those since it
    /// looked for its route mean to it.
    seen: u64,
    news: News,
    /// When it last looked for a way.
    asked: Option<u64>,
    /// It is somewhere no way leads from.
    lost: bool,
    arrived: bool,
    /// It had arrived, and may have been pushed away since.
    been: bool,
    /// How high its origin is above the ground.
    lift: Option<f32>,
    velocity: Vec2,
    /// The map it is on, by [`Fit::key`].
    map: FitKey,
    /// It was told to move, so it has to be told to stop.
    driven: bool,
    /// The kinds of links it could take when it looked for its route.
    links: u32,
    on: Option<On>,
    /// Which of two that are in each other's way gives way more, from 0 to 1.
    /// If all did the same, some would stand before each other forever.
    rank: f32,
    /// Where it was in the last tick, on the ground plane.
    was: Option<Vec2>,
    /// For how many seconds it has not moved though it was told to.
    stood: f32,
}

/// An agent on a link.
struct On {
    crossing: Crossing,
    /// How long it has been walking on it.
    spent: f32,
}

struct Search<R = Route> {
    job: JobHandle<Option<R>>,
    since: u64,
    version: u64,
    goal: Vec3,
}

/// An agent, and what fits it.
struct Mover<K> {
    id: K,
    at: Vec3,
    goal: Option<Vec3>,
    can: Abilities,
    fit: Fit,
    #[cfg(feature = "crowd2d")]
    falls: Option<Falls>,
}

impl<K: Copy + Ord> Crowd<K> {
    /// The map for agents like this, also when there is none now.
    fn map_for(&self, fit: Fit) -> Option<Arc<Map>> {
        if let Some(map) = self.maps.get(&fit.key()) {
            return Some(map.clone());
        }
        let cell = cell_size(&self.settings, &fit);
        let ground = self.ground.clone()?;
        let links = self.links.clone();
        Some(Arc::new(Map::new(ground, links, fit, cell, self.flat)))
    }

    /// A navigation mesh of everywhere an agent like this can be between two
    /// corners of a box, for use without the physics world: in a program that
    /// has none, or in a file made ahead of time. A [`Crowd`] itself needs no
    /// mesh. Corners at infinity make it all of the level; of ground that
    /// never ends, only as far as the rest of the level goes.
    ///
    /// The mesh is where the middle of the agent can be, so it stays away from
    /// walls by the agent's radius, to within half a
    /// [`cell`](CrowdSettings::cell_size). Its heights are right to within
    /// half a step. Like [`find_path`](Self::find_path), this uses the settings
    /// of the last [`update`](Self::update) and works right now. `None`
    /// before the first look and in 2D.
    ///
    /// Agents of other sizes need a mesh of their own.
    #[cfg(all(feature = "crowd3d", feature = "navmesh"))]
    pub fn mesh(
        &self,
        can: &Abilities,
        like: Option<K>,
        least: impl Into<Vec3>,
        most: impl Into<Vec3>,
    ) -> Option<crate::navmesh_support::NavMesh> {
        let (least, most) = (least.into(), most.into());
        if self.flat || least.is_nan() || most.is_nan() {
            return None;
        }
        let (mut from, mut to) = (least.to_array(), most.to_array());
        let areas = self.ground.as_ref()?.areas();
        for (axis, side) in [(0, 0), (2, 1)] {
            let ends = |i: usize| areas.iter().map(move |area| area[i][side]);
            let known = |i: usize| ends(i).filter(|v| v.is_finite());
            let first = known(0).reduce(f32::min).unwrap_or(0.0);
            let last = known(1).reduce(f32::max).unwrap_or(0.0);
            // What never ends goes on where the caller wants it to.
            if from[axis].is_infinite() || ends(0).all(f32::is_finite) {
                from[axis] = from[axis].max(first);
            }
            if to[axis].is_infinite() || ends(1).all(f32::is_finite) {
                to[axis] = to[axis].min(last);
            }
        }
        let map = self.map_for(fit(can, like.map_or([u32::MAX; 2], |k| self.layers(k))))?;
        let (vertices, triangles) = mesh::mesh(&map.view(), from, to);
        crate::navmesh_support::NavMesh::new(vertices, triangles).ok()
    }

    /// The way an agent like this would take from one place to another: the
    /// corners from start to end, and whether it gets there or only near.
    /// `None` when it can't stand at `from`, or before the first look.
    ///
    /// This searches right now, with the settings of the last
    /// [`update`](Self::update). An agent with a goal searches in the
    /// background.
    ///
    /// It passes what the collider of the agent `like` passes. Without one,
    /// everything is in its way.
    ///
    /// `gravity` above 0 asks for the way on foot through a 2D world seen
    /// from the side. The places are then those of its feet.
    pub fn find_path(
        &self,
        can: &Abilities,
        like: Option<K>,
        from: impl Into<Vec3>,
        to: impl Into<Vec3>,
        #[cfg_attr(not(feature = "crowd2d"), expect(unused_variables))] gravity: f32,
    ) -> Option<(Vec<Vec3>, bool)> {
        let settings = &self.settings;
        let fit = fit(can, like.map_or([u32::MAX; 2], |k| self.layers(k)));
        #[cfg(feature = "crowd2d")]
        if self.flat && gravity > 0.0 {
            let able = able(can, fit, gravity, settings.step);
            let side = match self.sides.get(&able.key()) {
                Some(side) => side.clone(),
                None => {
                    let ground = self.ground.clone()?;
                    let strips = side::strips(self.tiles, &fit, settings.cell_size);
                    Arc::new(side::Side::new(ground, self.links.clone(), able, strips))
                }
            };
            let (from, to) = (from.into().truncate(), to.into().truncate());
            let route = side.route(from, to, false, walker::most(settings))?;
            let corners = route.legs.iter().map(|l| l.to);
            let points = [route.start].into_iter().chain(corners);
            return Some((points.map(|p| p.extend(0.0)).collect(), route.reached));
        }
        let map = self.map_for(fit)?;
        let route = map.route(
            from.into(),
            to.into(),
            settings.search_limit as usize,
            can.links,
        )?;
        Some((route.points, route.reached))
    }

    /// All numbers got smaller by `by`. What is known of the ground is
    /// looked at again, and landscapes and waters have to be put again; until then
    /// everyone goes on along their way.
    pub fn shift(&mut self, by: Vec3) {
        (self.watch, self.ground) = (None, None);
        #[cfg(feature = "terrain")]
        self.lands.clear();
        #[cfg(feature = "water")]
        self.waters.clear();
        self.links = Arc::default();
        self.maps.clear();
        self.changes.forget();
        for walker in self.walkers.values_mut() {
            walker.search = None;
            walker.goal -= by;
            if let Some(route) = &mut walker.route {
                route.points.iter_mut().for_each(|p| *p -= by);
            }
            if let Some(on) = &mut walker.on {
                on.crossing.shift(by);
            }
        }
        #[cfg(feature = "crowd2d")]
        {
            self.sides.clear();
            self.side_walkers.values_mut().for_each(|w| w.shift(by));
        }
    }

    /// Settings for [`find_path`](Self::find_path) and other questions before
    /// the first [`update`](Self::update), which brings its own.
    pub fn set_settings(&mut self, settings: CrowdSettings) {
        self.settings = settings;
    }

    /// Whether it is time to look at the physics world again, before
    /// [`update`](Self::update).
    pub fn is_due(&self, settings: &CrowdSettings) -> bool {
        self.ground.is_none() || (self.tick + 1).is_multiple_of(every(settings))
    }

    /// Looks for what was built, moved or dug away in a 2D world.
    #[cfg(feature = "crowd2d")]
    pub fn look_2d(&mut self, physics: &quasar_physics::dim2::PhysicsWorld, scene: &impl Scene<K>) {
        if !matches!(self.watch, Some(Watch::Two(_))) {
            self.watch = Some(Watch::Two(Default::default()));
        }
        self.flat = true;
        if let Some(Watch::Two(watch)) = &mut self.watch
            && let Some(changed) = watch.look(physics, scene)
        {
            let ground = Arc::new(watch.parts());
            self.renew(ground, &changed);
        }
    }

    /// Looks for what was built, moved or dug away in a 3D world.
    #[cfg(feature = "crowd3d")]
    pub fn look_3d(&mut self, physics: &quasar_physics::dim3::PhysicsWorld, scene: &impl Scene<K>) {
        if !matches!(self.watch, Some(Watch::Three(_))) {
            self.watch = Some(Watch::Three(Default::default()));
        }
        self.flat = false;
        let Some(Watch::Three(watch)) = &mut self.watch else {
            return;
        };
        let changed = watch.look(physics, scene);
        #[cfg(any(feature = "terrain", feature = "water"))]
        let changed = match std::mem::take(&mut self.reshaped) {
            reshaped if reshaped.is_empty() => changed,
            mut reshaped => {
                reshaped.extend(changed.into_iter().flatten());
                Some(reshaped)
            }
        };
        if let Some(changed) = changed {
            let ground = watch.standing(
                #[cfg(feature = "terrain")]
                self.lands.clone(),
                #[cfg(feature = "water")]
                self.waters.clone(),
            );
            self.renew(ground, &changed);
        }
    }

    /// Takes in a landscape for agents in 3D, or a new state of the one with
    /// this `id`. `changed` says where it is not as it was before; without
    /// it, everything is looked at again. Agents know of it after the next
    /// [`look_3d`](Self::look_3d), which has to leave out its colliders: they
    /// are [`Thing::Land`].
    #[cfg(feature = "terrain")]
    pub fn put_land(&mut self, id: u64, land: Landscape, changed: Option<Areas>) {
        self.reshaped.extend(self.lands.put(id, land, changed));
    }

    /// Takes a landscape away.
    #[cfg(feature = "terrain")]
    pub fn remove_land(&mut self, id: u64) {
        self.reshaped.extend(self.lands.remove(id));
    }

    /// Says which waters there are, each with a number of its owner, for
    /// agents in 3D: they stay out of what is deeper than their
    /// [`max_depth`](Abilities::max_depth). Waves don't count. Meant to be
    /// called before every [`look_3d`](Self::look_3d); only what moved is
    /// looked at again.
    #[cfg(feature = "water")]
    pub fn set_waters<'a>(
        &mut self,
        waters: impl IntoIterator<Item = (u64, &'a quasar_outdoors::WaterSurface)>,
    ) {
        self.reshaped.extend(self.waters.set(waters));
    }

    /// Says which [`Link`]s there are, each with a number to know it by. Meant to
    /// be called before every look; only what is different counts as a change.
    /// To close one, leave it out.
    ///
    /// An agent that is already on its way over a link stays on it. One that
    /// still waits at its start turns away when it is gone.
    pub fn set_links(&mut self, links: impl IntoIterator<Item = (u64, Link)>) {
        let links = Links::new(links);
        let flat = self.flat;
        let areas = links.since(&self.links, |p| flatten(flat, p).0);
        if areas.is_empty() {
            return;
        }
        self.links = Arc::new(links);
        if let Some(ground) = self.ground.clone() {
            self.renew(ground, &areas);
        }
    }

    /// Tells an agent that waits at the start of a [`Link`] to walk on to its
    /// end, for example after a door has opened.
    pub fn cross(&mut self, agent: K) {
        #[cfg(feature = "crowd2d")]
        if let Some(walker) = self.side_walkers.get_mut(&agent) {
            walker.cross();
        }
        let walker = self.walkers.get_mut(&agent);
        if let Some(on) = walker.and_then(|w| w.on.as_mut()) {
            on.crossing.waits = false;
        }
    }

    /// Brings the maps up to date with the ground.
    fn renew(&mut self, ground: Arc<dyn Ground>, areas: &Areas) {
        for map in self.maps.values_mut() {
            *map = Arc::new(map.renewed(ground.clone(), self.links.clone(), areas));
        }
        #[cfg(feature = "crowd2d")]
        for side in self.sides.values_mut() {
            *side = Arc::new(side.renewed(ground.clone(), self.links.clone(), areas));
        }
        #[cfg(feature = "crowd2d")]
        {
            self.tiles = ground.tiles();
        }
        self.ground = Some(ground);
        self.changes.add(areas.clone());
    }

    fn layers(&self, agent: K) -> [u32; 2] {
        let layers = match &self.watch {
            #[cfg(feature = "crowd2d")]
            Some(Watch::Two(watch)) => watch.agents.get(&agent),
            #[cfg(feature = "crowd3d")]
            Some(Watch::Three(watch)) => watch.agents.get(&agent),
            None => None,
        };
        layers.copied().unwrap_or([u32::MAX; 2])
    }

    fn map(&mut self, fit: Fit, settings: &CrowdSettings) -> Option<Arc<Map>> {
        let ground = self.ground.as_ref()?;
        let cell = cell_size(settings, &fit);
        let (links, flat) = (&self.links, self.flat);
        let new = || Arc::new(Map::new(ground.clone(), links.clone(), fit, cell, flat));
        let map = self.maps.entry(fit.key()).or_insert_with(new);
        if map.cell != cell {
            *map = new();
        }
        Some(map.clone())
    }

    /// Runs one tick of `dt` seconds, with all agents that there are. Says
    /// what each should do; not in their order.
    pub fn update(
        &mut self,
        agents: &[Agent<K>],
        settings: &CrowdSettings,
        jobs: &JobPool,
        dt: f32,
    ) -> Vec<Told<K>> {
        self.tick += 1;
        self.settings = *settings;
        let usable = agents.iter().filter(|a| a.at.is_finite());
        let mut movers: Vec<Mover<K>> = usable
            .map(|agent| Mover {
                id: agent.id,
                at: agent.at,
                goal: agent.goal.filter(|g| g.is_finite()),
                can: agent.can,
                fit: fit(&agent.can, self.layers(agent.id)),
                #[cfg(feature = "crowd2d")]
                falls: agent.falls.filter(|f| self.flat && f.gravity > 0.0),
            })
            .collect();
        movers.sort_unstable_by_key(|m| m.id);
        if self.tick.is_multiple_of(every(settings)) {
            // Sizes nobody has any more.
            let used: Vec<_> = movers.iter().map(|m| m.fit.key()).collect();
            self.maps.retain(|key, _| used.contains(key));
        }
        let mut told = Vec::with_capacity(movers.len());
        #[cfg(feature = "crowd2d")]
        {
            let (side, rest) = movers.into_iter().partition(|m| m.falls.is_some());
            self.walk_sides(side, settings, jobs, dt, &mut told);
            movers = rest;
        }
        self.walkers
            .retain(|id, _| movers.binary_search_by_key(id, |m| m.id).is_ok());
        let mut plans: Vec<avoid::Plan> = Vec::with_capacity(movers.len());
        let mut maps = Vec::with_capacity(movers.len());
        for mover in &movers {
            let Some(map) = self.map(mover.fit, settings) else {
                return told;
            };
            let (tick, flat) = (self.tick, self.flat);
            let walker = self.walkers.entry(mover.id).or_insert_with(|| {
                // Spreads them evenly.
                self.known = (self.known + 0.618_034).fract();
                Walker {
                    rank: self.known,
                    ..Default::default()
                }
            });
            walker.map = mover.fit.key();
            walker.take_route(mover, tick, settings, flat, dt);
            walker.look_for_route(mover, &map, tick, &self.changes, settings, jobs);
            plans.push(walker.plan(mover, &map, dt));
            maps.push(map);
        }
        let flat = self.flat;
        let velocities = avoid::steer(&plans, dt, |i, to| {
            let at = movers[i].at;
            maps[i].open(at, raise(flat, to.to_array(), at.y))
        });
        let found = plans.iter().zip(&velocities).zip(&maps);
        for (mover, ((plan, velocity), map)) in movers.iter().zip(found) {
            let Some(walker) = self.walkers.get_mut(&mover.id) else {
                continue;
            };
            walker.velocity = *velocity;
            let steers = plan.active || walker.driven;
            walker.driven = plan.active;
            let velocity = raise(flat, velocity.to_array(), 0.0);
            told.push(walker.told(mover, map.cell, velocity, steers));
        }
        told
    }

    /// Where an agent is after going at `velocity` for `dt` seconds, for one
    /// that nothing else moves. In 3D it stays on the ground.
    pub fn place_after(&mut self, agent: &Agent<K>, velocity: Vec3, dt: f32) -> Vec3 {
        let mut to = agent.at + velocity * dt;
        let Some(walker) = self.walkers.get_mut(&agent.id) else {
            return to;
        };
        if let Some(on) = walker.on.as_ref().filter(|_| !self.flat) {
            // Straight there, over whatever is below.
            let end = on.crossing.to + Vec3::Y * walker.lift.unwrap_or(0.0);
            return agent.at.move_towards(end, agent.can.speed.abs() * dt);
        }
        if let Some(map) = self.maps.get(&walker.map).filter(|m| !m.flat)
            && let Some(ground) = map.ground(to)
        {
            let at = agent.at;
            let own = || at.y - map.ground(at).unwrap_or(at.y);
            let lift = *walker.lift.get_or_insert_with(own);
            // Steps are climbed, not jumped.
            let most = (agent.can.speed.abs() * dt * 2.0).max(1e-3);
            to.y += (ground + lift - to.y).clamp(-most, most);
        }
        to
    }
}

fn every(settings: &CrowdSettings) -> u64 {
    u64::from(settings.every_ticks.max(1))
}

fn cell_size(settings: &CrowdSettings, fit: &Fit) -> f32 {
    if settings.cell_size.is_finite() && settings.cell_size > 0.0 {
        settings.cell_size.max(fit.radius * 0.05)
    } else {
        fit.radius * 0.5
    }
}

#[cfg(feature = "crowd2d")]
fn able(can: &Abilities, fit: Fit, gravity: f32, step: f32) -> side::Able {
    let or = |v: f32, other: f32| if v.is_finite() { v.max(0.0) } else { other };
    side::Able {
        fit,
        speed: or(can.speed, 0.0),
        jump: or(can.jump, 0.0),
        gravity,
        drop: or(can.max_drop, f32::MAX),
        climb: or(can.climb, 0.0),
        step,
        links: can.links,
    }
}

fn fit(can: &Abilities, layers: [u32; 2]) -> Fit {
    let or = |v: f32, other: f32| if v.is_finite() { v } else { other };
    let radius = or(can.radius, 0.4).max(0.01);
    Fit {
        radius,
        height: or(can.height, 1.8).max(radius * 0.1),
        step: or(can.step_height, 0.3).max(0.0),
        slope: or(can.max_slope, 45.0).clamp(0.0, 80.0).to_radians(),
        wade: or(can.max_depth, f32::MAX).max(0.0),
        layers,
    }
}

/// How far `at` is from the line from `a` to `b`.
fn off_line(at: Vec2, a: Vec2, b: Vec2) -> f32 {
    let along = b - a;
    let part = ((at - a).dot(along) / along.length_squared().max(1e-12)).clamp(0.0, 1.0);
    at.distance(a + along * part)
}

impl Walker {
    /// Takes over the route that was looked for, if it is there.
    fn take_route(
        &mut self,
        mover: &Mover<impl Copy>,
        tick: u64,
        settings: &CrowdSettings,
        flat: bool,
        dt: f32,
    ) {
        let Some(search) = &self.search else {
            return;
        };
        let delay = u64::from(settings.fixed_delay);
        let result = if delay == 0 {
            search.job.try_take()
        } else if tick - search.since >= delay {
            Some(search.job.wait())
        } else {
            None
        };
        let Some(result) = result else {
            return;
        };
        let Some(search) = self.search.take() else {
            return;
        };
        let Some(goal) = mover.goal else {
            return;
        };
        let route = result.ok().flatten();
        self.goal = search.goal;
        (self.seen, self.news) = (search.version, News::None);
        self.lost = route.is_none();
        self.next = 1;
        // It may have been sent elsewhere since; then it looks again soon.
        let same = goal.distance(search.goal) <= mover.can.stop_distance;
        (self.arrived, self.been) = (self.arrived && same, self.been && same);
        self.route = route;
        let Some(route) = &self.route else {
            return;
        };
        // It went on while the search ran: skip what is behind it.
        let plane = |p: Vec3| Vec2::from_array(flatten(flat, p).0);
        let at = plane(mover.at);
        let gone = (tick - search.since + 1) as f32 * mover.can.speed.abs() * dt;
        let (mut nearest, mut length) = (f32::MAX, 0.0);
        for (i, pair) in route.points.windows(2).enumerate() {
            let (a, b) = (plane(pair[0]), plane(pair[1]));
            let off = off_line(at, a, b);
            if off <= nearest + 1e-4 {
                nearest = off;
                self.next = i + 1;
            }
            length += a.distance(b);
            let link = route.links.first().is_some_and(|ride| ride.at <= i + 1);
            if link || length > gone + mover.fit.radius * 2.0 {
                break;
            }
        }
        if route.links.first().is_some_and(|ride| ride.at == 0) {
            self.next = 0;
        }
    }

    /// Starts looking for a way when it has none or needs another.
    fn look_for_route(
        &mut self,
        mover: &Mover<impl Copy>,
        map: &Arc<Map>,
        tick: u64,
        changes: &Changes,
        settings: &CrowdSettings,
        jobs: &JobPool,
    ) {
        let Some(goal) = mover.goal else {
            // Forget everything but that it may have to be stopped.
            *self = Self {
                driven: self.driven,
                rank: self.rank,
                was: self.was,
                ..Self::default()
            };
            return;
        };
        if self.search.is_some() || self.on.is_some() {
            return;
        }
        // Looking for what can't be reached takes longest.
        let hopeless = self.lost
            || self
                .route
                .as_ref()
                .is_some_and(|r| !r.reached && !r.goes_on);
        if self.links != mover.can.links {
            (self.links, self.news) = (mover.can.links, News::Near);
        }
        if self.seen != changes.version {
            let news = self.judge(mover, map, hopeless, changes);
            (self.seen, self.news) = (changes.version, self.news.max(news));
        }
        let every = every(settings);
        let since = self.asked.map_or(u64::MAX, |asked| tick - asked);
        let moved = goal.distance(self.goal);
        // Only pushed off its way, which is still right.
        let mut pushed = false;
        let wanted = match &self.route {
            None => true,
            Some(route) if self.arrived && route.reached => self.is_left(mover, goal, map.cell),
            Some(route) => {
                let far = mover.at.distance(goal) * 0.1;
                // Others can push it to where something is between it and its
                // next corner. On its way it needs no look.
                let plane = |p: Vec3| Vec2::from_array(flatten(map.flat, p).0);
                let strayed = |from: Vec3, to: Vec3| {
                    off_line(plane(mover.at), plane(from), plane(to)) > map.cell * 0.5
                };
                let blocked = || {
                    let from = route.points.get(self.next.saturating_sub(1));
                    let ends = from.copied().zip(route.points.get(self.next).copied());
                    ends.is_some_and(|(a, b)| strayed(a, b) && !map.open(mover.at, b))
                };
                let other = self.news.is_due(since, every) || moved > map.cell.max(far);
                let off = !other && since >= every && since.is_multiple_of(every) && blocked();
                pushed = off && self.news == News::None;
                other || off
            }
        };
        // Soon enough that it need not stand and wait where its way ends.
        let ends = self.route.as_ref().is_some_and(|route| {
            let left = mover.at.distance(route.points[self.next]);
            route.goes_on
                && self.next + 1 == route.points.len()
                && left < mover.can.speed.abs() * 0.5 + mover.fit.radius
        });
        let wanted = wanted || ends;
        let wait = if hopeless && self.news != News::Near {
            every * 4
        } else {
            every
        };
        if !wanted || since < wait {
            return;
        }
        self.asked = Some(tick);
        let (from, most, map) = (mover.at, settings.search_limit as usize, map.clone());
        let kinds = self.links;
        let rest = self.route.as_ref().filter(|_| pushed && !ends);
        let rest = rest.map(|route| route.after(self.next));
        // What it goes back to leads where it wanted to go then.
        let goal = if rest.is_some() { self.goal } else { goal };
        let job = jobs.spawn(move |_| {
            let back = rest.and_then(|rest| {
                let back = map.route(from, rest.points[0], most, kinds)?;
                back.reached.then(|| back.and(rest))
            });
            Ok::<_, JobError>(back.or_else(|| map.route(from, goal, most, kinds)))
        });
        if jobs.is_manual() {
            jobs.run_all();
        }
        // When the pool is full it tries again later.
        self.search = job.ok().map(|job| Search {
            job,
            since: tick,
            version: changes.version,
            goal,
        });
    }

    /// What the changes that it doesn't know of mean to it.
    fn judge(&self, mover: &Mover<impl Copy>, map: &Map, stuck: bool, changes: &Changes) -> News {
        let plane = |p: Vec3| Vec2::from_array(flatten(map.flat, p).0);
        let (at, goal) = (plane(mover.at), plane(self.goal));
        let ahead = self
            .route
            .as_ref()
            .map_or(&[][..], |r| &r.points[self.next..]);
        let points = [at].into_iter().chain(ahead.iter().map(|p| plane(*p)));
        let mut way = Way {
            length: 0.0,
            room: mover.fit.radius + map.cell,
            cuts: map
                .links
                .cuts(mover.can.links, |p| flatten(map.flat, p).0)
                .collect(),
        };
        if let Some(route) = &self.route {
            let pairs = points.clone().zip(points.clone().skip(1));
            way.length = pairs.map(|(a, b)| a.distance(b)).sum();
            for ride in route.links.iter().filter(|ride| ride.at >= self.next) {
                let [from, to] = [ride.at, ride.at + 1].map(|i| plane(route.points[i]));
                way.length += ride.cost - from.distance(to);
            }
            // The rest of a very long one isn't known yet.
            let rest = points.last().unwrap_or(at).distance(goal);
            way.length += rest * if route.goes_on { 1.5 } else { 1.0 };
        }
        changes.news(self.seen, [at, goal], &way, stuck)
    }

    /// Whether its goal went on from where the route leads, and it is not at
    /// the new one either.
    fn is_left(&self, mover: &Mover<impl Copy>, goal: Vec3, cell: f32) -> bool {
        goal.distance(self.goal) > cell && mover.at.distance(goal) > mover.can.stop_distance + cell
    }

    /// Goes on over the link it is on. False when it is on none, or not any
    /// more.
    fn ride(
        &mut self,
        mover: &Mover<impl Copy>,
        map: &Map,
        dt: f32,
        plan: &mut avoid::Plan,
    ) -> bool {
        let Some(on) = &mut self.on else {
            return false;
        };
        let Crossing {
            link,
            from,
            to,
            waits,
        } = on.crossing;
        let plane = |p: Vec3| Vec2::from_array(flatten(map.flat, p).0);
        let left = plane(to) - plan.at;
        let near = if waits {
            plan.radius
        } else {
            (plan.speed * dt).max(plan.radius * 0.25)
        };
        let level = || {
            let ground = map.ground(mover.at);
            map.flat || ground.is_some_and(|y| (y - to.y).abs() <= map.fit.step + 1e-3)
        };
        if left.length() <= near && level() {
            self.on = None;
            return false;
        }
        let begun = plane(from).distance(plan.at) > plan.radius;
        let shut = waits && !begun && !map.links.has(link);
        let lost = |p: Vec3| p.distance(mover.at) > from.distance(to) + 4.0 * map.fit.height;
        on.spent += if waits { 0.0 } else { dt };
        // Something is in the way.
        let stuck = on.spent * plan.speed > from.distance(to) * 2.0 + plan.speed;
        if shut || stuck || (lost(from) && lost(to)) {
            (self.on, self.route, self.asked) = (None, None, None);
            return true;
        }
        plan.avoid = false;
        if waits {
            plan.active = false;
        } else if dt > 0.0 {
            plan.wanted = left.normalize_or_zero() * plan.speed.min(left.length() / dt);
        }
        true
    }

    /// Where it would go if it were alone.
    fn plan(&mut self, mover: &Mover<impl Copy>, map: &Map, dt: f32) -> avoid::Plan {
        let flat = map.flat;
        let (at, height) = flatten(flat, mover.at);
        let at = Vec2::from_array(at);
        // How fast it really is. What is faster than that was put somewhere else.
        let by = self.was.map_or(Vec2::ZERO, |was| at - was);
        let most = 10.0 * dt * mover.can.speed.abs().max(1.0);
        let walks = by.length() <= most && dt > 0.0;
        let walked = if walks { by / dt } else { Vec2::ZERO };
        let told = if mover.goal.is_some() {
            self.velocity
        } else {
            walked
        };
        // The game may let it stand though it has somewhere to go.
        let stands = walked.length() < told.length() * 0.2 && told.length() > mover.can.speed * 0.2;
        self.stood = if stands { self.stood + dt } else { 0.0 };
        let held = mover.goal.is_none() || self.stood > 0.5;
        let mut plan = avoid::Plan {
            at,
            height,
            tall: mover.fit.height,
            radius: mover.fit.radius,
            speed: mover.can.speed.max(0.0),
            wanted: Vec2::ZERO,
            before: told,
            avoid: mover.can.avoid,
            held,
            priority: mover.can.priority.clamp(0.01, 100.0),
            rank: self.rank,
            active: mover.goal.is_some(),
            there: false,
        };
        self.was = Some(at);
        if !plan.speed.is_finite() {
            plan.speed = 0.0;
        }
        if self.ride(mover, map, dt, &mut plan) {
            return plan;
        }
        let Some(route) = &self.route else {
            return plan;
        };
        let point = |i: usize| Vec2::from_array(flatten(flat, route.points[i]).0);
        let last = route.points.len() - 1;
        let step = plan.speed * dt;
        // Not everyone has to go over the same corner: who was pushed off the way
        // goes on from there.
        let round = |i: usize| {
            i < last
                && i > 0
                && off_line(at, point(i - 1), point(i)) > map.cell * 0.5
                && route
                    .links
                    .iter()
                    .all(|ride| ride.at != i && ride.at + 1 != i)
                && at.distance(point(i)) < plan.speed + plan.radius
                && map.ground(mover.at).is_some()
                && map.open(mover.at, route.points[i + 1])
        };
        if round(self.next) {
            self.next += 1;
        }
        let ride = loop {
            let ride = route.links.iter().find(|ride| ride.at >= self.next);
            let there = at.distance(point(self.next)) <= step.max(plan.radius * 0.25);
            if self.next == last || !there || ride.is_some_and(|ride| ride.at == self.next) {
                break ride.map(|ride| (ride, there && ride.at == self.next));
            }
            self.next += 1;
        };
        if let Some((ride, true)) = ride {
            self.next += 1;
            self.arrived = false;
            // What it finds from here would not lead over the link.
            self.search = None;
            self.on = Some(On {
                crossing: Crossing {
                    link: ride.link,
                    from: route.points[ride.at],
                    to: route.points[ride.at + 1],
                    waits: ride.waits,
                },
                spent: 0.0,
            });
            self.ride(mover, map, dt, &mut plan);
            return plan;
        }
        let mut left = at.distance(point(self.next));
        for i in self.next..last {
            left += point(i).distance(point(i + 1));
        }
        let stop = if route.reached {
            mover.can.stop_distance.max(0.0)
        } else {
            0.0
        };
        // It has not arrived while it is on the floor above, or before a link.
        let away = match ride {
            Some(_) => f32::INFINITY,
            None => left - stop.max(plan.radius * 0.02),
        };
        self.been |= away <= 0.0;
        plan.there = self.been && away <= plan.radius * 2.0;
        if self.arrived && away <= plan.radius * 0.5 {
            return plan;
        }
        self.arrived = away <= 0.0;
        if !self.arrived && dt > 0.0 {
            let way = (point(self.next) - at).normalize_or_zero();
            // Well into where it has to be, for those who can't take tiny steps.
            let least = stop.min(plan.radius * 0.5).max(plan.radius * 0.02);
            plan.wanted = way * plan.speed.min(away.max(least) / dt);
        }
        plan
    }

    fn told<K: Copy>(&self, mover: &Mover<K>, cell: f32, velocity: Vec3, steers: bool) -> Told<K> {
        let Some(goal) = mover.goal else {
            return Told::idle(mover.id, steers);
        };
        Told {
            id: mover.id,
            status: status(
                self.route.as_ref().map(|r| r.reached || r.goes_on),
                self.lost,
                self.arrived
                    && self.route.as_ref().is_none_or(|r| !r.goes_on)
                    && !self.is_left(mover, goal, cell),
                goal.distance(self.goal) > cell.max(mover.at.distance(goal) * 0.1),
            ),
            goal,
            path: match &self.route {
                Some(route) if !self.arrived => route.points[self.next..].to_vec(),
                _ => Vec::new(),
            },
            velocity,
            jump: 0.0,
            drop: false,
            crossing: self.on.as_ref().map(|on| on.crossing),
            steers,
        }
    }
}
