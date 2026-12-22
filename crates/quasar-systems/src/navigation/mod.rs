//! Finding the way: [`NavigationPlugin`] walks every entity with an
//! [`Agent`] to its target.
//!
//! The plugin works out where an agent can walk from the colliders of the
//! physics world, so a scene needs nothing extra for it: no baked map, no
//! marked floors. When a wall is built or dug away, agents find another way.
//! Searches run in the background and look only at the part of the level
//! they pass through.
//!
#![cfg_attr(feature = "physics-3d", doc = "```")]
#![cfg_attr(not(feature = "physics-3d"), doc = "```ignore")]
//! use quasar_components::{ComponentsPlugin, Transform};
//! use quasar_runtime::prelude::*;
//! use quasar_systems::navigation::{Agent, AgentState, AgentStatus, NavigationPlugin};
//! use quasar_systems::physics::{Collider, PhysicsPlugin};
//! use std::time::Duration;
//!
//! let mut app = App::new();
//! app.add_plugins((
//!     ComponentsPlugin::default(),
//!     PhysicsPlugin::three_d(),
//!     NavigationPlugin,
//! ));
//! let world = app.world_mut();
//! world.spawn((Collider::cuboid(20.0, 1.0, 20.0), Transform::from_xyz(0.0, -0.5, 0.0)));
//! // A wall between it and its target.
//! world.spawn((Collider::cuboid(1.0, 3.0, 8.0), Transform::from_xyz(0.0, 1.5, 0.0)));
//! let mut agent = Agent::default();
//! agent.go_to([5.0, 0.0, 0.0]);
//! let guard = world.spawn((agent, Transform::from_xyz(-5.0, 0.0, 0.0))).id();
//! app.startup();
//! for _ in 0..400 {
//!     app.frame(Duration::from_millis(50));
//! #   std::thread::sleep(Duration::from_millis(1));
//! }
//! assert_eq!(app.world().get::<AgentState>(guard).unwrap().status, AgentStatus::Arrived);
//! ```

mod map;
#[cfg(feature = "physics-2d")]
mod side;
mod steer;
#[cfg(feature = "physics-3d")]
mod three;
#[cfg(feature = "physics-2d")]
mod two;
#[cfg(feature = "physics-2d")]
mod walker;

pub use quasar_components::navigation::*;

use crate::physics::{
    Body, BodyKind, Character, Dimensions, Physics, PhysicsSettings, PhysicsSystems, Velocity,
    global,
};
use map::{Fit, Ground, Map, Route, flatten, raise};
use quasar_components::level::running_levels;
use quasar_components::multiplayer::Replica;
use quasar_components::{InLevel, Level, OriginMoved, Transform, propagate_transforms};
use quasar_ecs::prelude::*;
use quasar_jobs::{JobError, JobHandle};
use quasar_math::{Vec2, Vec3};
use quasar_reflect::TypeRegistry;
use quasar_runtime::{App, Clock, EngineJobs, JobsPlugin, Plugin, PostTick};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

/// How agents find their way (a resource, changeable while the game plays).
#[derive(Resource, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NavigationSettings {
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
    /// it if need be, so that every run of a game goes the same: for replays
    /// and lock-step multiplayer. 0 uses it as soon as it is there.
    pub fixed_delay: u32,
}

impl Default for NavigationSettings {
    fn default() -> Self {
        Self {
            cell_size: 0.0,
            every_ticks: 5,
            search_limit: 200_000,
            fixed_delay: 0,
        }
    }
}

/// Moves the [`Agent`]s. Add it after [`PhysicsPlugin`](crate::physics::PhysicsPlugin).
#[derive(Clone, Copy, Debug, Default)]
pub struct NavigationPlugin;

/// The system that steers agents, in `PostTick` after physics. What it
/// decides moves them in the next tick.
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct NavigationSystems;

impl Plugin for NavigationPlugin {
    fn build(&self, app: &mut App) {
        if !app.world().contains_resource::<EngineJobs>() {
            app.add_plugins(JobsPlugin { workers: Some(0) });
        }
        app.init_resource::<TypeRegistry>()
            .init_resource::<NavigationSettings>()
            .init_resource::<Navigation>()
            .add_systems(
                PostTick,
                run.in_set(NavigationSystems)
                    .after(PhysicsSystems)
                    .before(propagate_transforms),
            );
        app.world_mut().add_observer(
            |moved: On<OriginMoved>, mut navigation: ResMut<Navigation>| {
                let navigation = match moved.level {
                    InLevel::MAIN => Some(&mut *navigation),
                    level => navigation.others.get_mut(&level),
                };
                if let Some(navigation) = navigation {
                    navigation.shift(moved.by);
                }
            },
        );
        app.world_mut()
            .resource_mut::<TypeRegistry>()
            .register_component::<Agent>()
            .with_default::<Agent>()
            .register_resource::<NavigationSettings>()
            .with_default::<NavigationSettings>();
    }
}

enum Watch {
    #[cfg(feature = "physics-2d")]
    Two(two::Watch),
    #[cfg(feature = "physics-3d")]
    Three(three::Watch),
}

/// What is known of where agents can walk (a resource).
///
/// It answers for the main level. [`Navigation::level`] is the same for each
/// of the others.
#[derive(Resource, Default)]
pub struct Navigation {
    /// Those of the other levels, in the main one's.
    others: BTreeMap<InLevel, Navigation>,
    watch: Option<Watch>,
    ground: Option<Arc<dyn Ground>>,
    /// By [`Fit::key`].
    maps: HashMap<[u32; 6], Arc<Map>>,
    /// Goes up when the world changes.
    version: u64,
    tick: u64,
    walkers: BTreeMap<Entity, Walker>,
    /// For agents in worlds seen from the side, by [`side::Able::key`].
    #[cfg(feature = "physics-2d")]
    sides: HashMap<[u32; 12], Arc<side::Side>>,
    #[cfg(feature = "physics-2d")]
    side_walkers: BTreeMap<Entity, walker::SideWalker>,
    flat: bool,
    /// How strongly 2D agents are pulled down.
    pull: f32,
    /// How many seconds physics moves things at a time.
    step: f32,
    problems: Vec<String>,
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
    /// The world the route was found in.
    version: u64,
    /// When it last looked for a way.
    asked: Option<u64>,
    /// It is somewhere no way leads from.
    lost: bool,
    arrived: bool,
    /// How high its origin is above the ground.
    lift: Option<f32>,
    velocity: Vec2,
    /// It was told to move, so it has to be told to stop.
    driven: bool,
}

struct Search<R = Route> {
    job: JobHandle<Option<R>>,
    since: u64,
    version: u64,
    goal: Vec3,
}

/// An agent as it is this tick.
struct Mover {
    entity: Entity,
    agent: Agent,
    at: Vec3,
    goal: Option<Vec3>,
    fit: Fit,
    flat: bool,
}

impl Navigation {
    /// What is known of one [`Level`]. None for
    /// one that is gone, or where no agent was yet.
    pub fn level(&self, level: InLevel) -> Option<&Navigation> {
        match level {
            InLevel::MAIN => Some(self),
            _ => self.others.get(&level),
        }
    }

    /// The way an agent like this would take from one place to another: the
    /// corners from start to end, and whether it gets there or only near.
    /// `None` when it can't stand at `from`, or before the first tick.
    ///
    /// This searches right now. An [`Agent`] with a target searches in the
    /// background.
    ///
    /// In a 2D world with gravity this is the way of an agent on foot, and
    /// the places are those of its feet.
    pub fn find_path(
        &self,
        agent: &Agent,
        from: impl Into<Vec3>,
        to: impl Into<Vec3>,
    ) -> Option<(Vec<Vec3>, bool)> {
        let settings = NavigationSettings::default();
        let fit = fit(agent, [u32::MAX; 2]);
        #[cfg(feature = "physics-2d")]
        if self.pull > 0.0 {
            let able = able(agent, fit, self.pull, self.step);
            let side = match self.sides.get(&able.key()) {
                Some(side) => side.clone(),
                None => {
                    let ground = self.ground.clone()?;
                    let strips = side::strips(&*ground, &fit, settings.cell_size);
                    Arc::new(side::Side::new(ground, able, strips))
                }
            };
            let (from, to) = (from.into().truncate(), to.into().truncate());
            let route = side.route(from, to, false, settings.search_limit as usize)?;
            let corners = route.legs.iter().map(|l| l.to);
            let points = [route.start].into_iter().chain(corners);
            return Some((points.map(|p| p.extend(0.0)).collect(), route.reached));
        }
        let map = match self.maps.get(&fit.key()) {
            Some(map) => map.clone(),
            None => Arc::new(Map::new(
                self.ground.clone()?,
                fit,
                cell_size(&settings, &fit),
                self.flat,
            )),
        };
        let route = map.route(from.into(), to.into(), settings.search_limit as usize)?;
        Some((route.points, route.reached))
    }

    /// All numbers got smaller by `by`. What is known of the ground is
    /// looked at again; until then everyone goes on along their way.
    fn shift(&mut self, by: Vec3) {
        (self.watch, self.ground) = (None, None);
        self.maps.clear();
        self.version += 1;
        for walker in self.walkers.values_mut() {
            walker.search = None;
            walker.goal -= by;
            if let Some(route) = &mut walker.route {
                route.points.iter_mut().for_each(|p| *p -= by);
            }
        }
        #[cfg(feature = "physics-2d")]
        {
            self.sides.clear();
            self.side_walkers.values_mut().for_each(|w| w.shift(by));
        }
    }

    /// What is wrong with the setup, if anything. Each is also printed once.
    pub fn problems(&self) -> &[String] {
        &self.problems
    }

    fn problem(&mut self, what: String) {
        if !self.problems.contains(&what) {
            eprintln!("navigation: {what}");
            self.problems.push(what);
        }
    }

    /// Brings `ground` and the maps up to date with the physics world.
    fn look(&mut self, world: &World, physics: &Physics) {
        let dimensions = physics.dimensions();
        let watch = self.watch.get_or_insert_with(|| match dimensions {
            #[cfg(feature = "physics-2d")]
            Dimensions::Two => Watch::Two(two::Watch::default()),
            #[cfg(feature = "physics-3d")]
            Dimensions::Three => Watch::Three(three::Watch::default()),
        });
        let changed = match watch {
            #[cfg(feature = "physics-2d")]
            Watch::Two(watch) => {
                self.flat = true;
                physics.dim2().and_then(|p| watch.look(p, world))
            }
            #[cfg(feature = "physics-3d")]
            Watch::Three(watch) => physics.dim3().and_then(|p| watch.look(p, world)),
        };
        if let Some((ground, areas)) = changed {
            for map in self.maps.values_mut() {
                *map = Arc::new(map.renewed(ground.clone(), &areas));
            }
            #[cfg(feature = "physics-2d")]
            for side in self.sides.values_mut() {
                *side = Arc::new(side.renewed(ground.clone(), &areas));
            }
            self.ground = Some(ground);
            self.version += 1;
        }
    }

    fn layers(&self, agent: Entity) -> [u32; 2] {
        let layers = match &self.watch {
            #[cfg(feature = "physics-2d")]
            Some(Watch::Two(watch)) => watch.agents.get(&agent),
            #[cfg(feature = "physics-3d")]
            Some(Watch::Three(watch)) => watch.agents.get(&agent),
            None => None,
        };
        layers.copied().unwrap_or([u32::MAX; 2])
    }

    fn map(&mut self, fit: Fit, settings: &NavigationSettings) -> Option<Arc<Map>> {
        let ground = self.ground.as_ref()?;
        let cell = cell_size(settings, &fit);
        let map = self
            .maps
            .entry(fit.key())
            .or_insert_with(|| Arc::new(Map::new(ground.clone(), fit, cell, self.flat)));
        if map.cell != cell {
            *map = Arc::new(Map::new(ground.clone(), fit, cell, self.flat));
        }
        Some(map.clone())
    }
}

fn cell_size(settings: &NavigationSettings, fit: &Fit) -> f32 {
    if settings.cell_size.is_finite() && settings.cell_size > 0.0 {
        settings.cell_size.max(fit.radius * 0.05)
    } else {
        fit.radius * 0.5
    }
}

#[cfg(feature = "physics-2d")]
fn able(agent: &Agent, fit: Fit, gravity: f32, step: f32) -> side::Able {
    let or = |v: f32, other: f32| if v.is_finite() { v.max(0.0) } else { other };
    side::Able {
        fit,
        speed: or(agent.speed, 0.0),
        jump: or(agent.jump, 0.0),
        gravity,
        drop: or(agent.max_drop, f32::MAX),
        climb: or(agent.climb, 0.0),
        step,
    }
}

fn fit(agent: &Agent, layers: [u32; 2]) -> Fit {
    let or = |v: f32, other: f32| if v.is_finite() { v } else { other };
    let radius = or(agent.radius, 0.4).max(0.01);
    Fit {
        radius,
        height: or(agent.height, 1.8).max(radius * 0.1),
        step: or(agent.step_height, 0.3).max(0.0),
        slope: or(agent.max_slope, 45.0).clamp(0.0, 80.0).to_radians(),
        layers,
    }
}

/// Runs one tick.
fn run(world: &mut World) {
    if !world.contains_resource::<Physics>() {
        world
            .resource_mut::<Navigation>()
            .problem("agents need the physics plugin, which knows what is in their way".into());
        return;
    }
    let dt = world.resource::<Clock>().step_duration().as_secs_f32();
    let settings = *world.resource::<NavigationSettings>();
    let gravity = world.resource::<PhysicsSettings>().gravity;
    let jobs = world.resource::<EngineJobs>().clone();
    let mut found: BTreeMap<InLevel, Vec<(Entity, Agent)>> = BTreeMap::new();
    let mut agents = world.query_filtered::<(Entity, &InLevel, &Agent), Without<Replica>>();
    for (e, level, agent) in agents.iter(world) {
        found.entry(*level).or_default().push((e, agent.clone()));
    }
    let running = running_levels(world);
    world.resource_scope(|world, mut navigation: Mut<Navigation>| {
        #[cfg(feature = "physics-2d")]
        let two = world.resource::<Physics>().dimensions() == Dimensions::Two;
        #[cfg(not(feature = "physics-2d"))]
        let two = false;
        let step = crate::physics::step_length(world.resource::<PhysicsSettings>(), dt);
        let pull = if two { (-gravity.y).max(0.0) } else { 0.0 };
        let navigation = &mut *navigation;
        navigation.others.retain(|level, _| {
            let entity = level.entity();
            entity.is_some_and(|e| world.get::<Level>(e).is_some())
        });
        for level in running {
            let found = found.remove(&level).unwrap_or_default();
            let one = match level {
                InLevel::MAIN => &mut *navigation,
                _ if found.is_empty() && !navigation.others.contains_key(&level) => continue,
                _ => navigation.others.entry(level).or_default(),
            };
            (one.step, one.pull) = (step, pull);
            one.tick(world, level, found, &settings, &jobs, dt);
        }
    });
}

impl Navigation {
    /// Runs one tick of one level.
    fn tick(
        &mut self,
        world: &mut World,
        level: InLevel,
        mut found: Vec<(Entity, Agent)>,
        settings: &NavigationSettings,
        jobs: &EngineJobs,
        dt: f32,
    ) {
        found.sort_unstable_by_key(|(e, _)| *e);
        self.walkers
            .retain(|e, _| found.binary_search_by_key(e, |(e, _)| *e).is_ok());
        self.tick += 1;
        if found.is_empty() {
            return;
        }
        let every = u64::from(settings.every_ticks.max(1));
        if self.ground.is_none() || self.tick.is_multiple_of(every) {
            if let Some(physics) = world.resource::<Physics>().level(level) {
                self.look(world, physics);
            }
            // Sizes nobody has any more.
            let used: Vec<_> = found
                .iter()
                .map(|(e, a)| fit(a, self.layers(*e)).key())
                .collect();
            self.maps.retain(|key, _| used.contains(key));
        }
        #[cfg_attr(not(feature = "physics-2d"), expect(unused_mut))]
        let mut movers = self.movers(world, level, found);
        #[cfg(feature = "physics-2d")]
        {
            let falls = |m: &Mover| {
                let character = world.get::<Character>(m.entity);
                self.pull > 0.0 && character.is_some_and(|c| c.gravity > 0.0)
            };
            let (side, rest) = movers.into_iter().partition(falls);
            self.walk_sides(world, side, settings, jobs, dt);
            movers = rest;
        }
        let mut plans: Vec<steer::Plan> = Vec::with_capacity(movers.len());
        let mut maps = Vec::with_capacity(movers.len());
        for mover in &movers {
            let Some(map) = self.map(mover.fit, settings) else {
                return;
            };
            let (tick, version) = (self.tick, self.version);
            let walker = self.walkers.entry(mover.entity).or_default();
            walker.take_route(mover, tick, settings, dt);
            walker.look_for_route(mover, &map, tick, version, settings, jobs);
            plans.push(walker.plan(mover, self.flat, dt));
            maps.push(map);
        }
        let velocities = steer::steer(&plans, |i, to| {
            maps[i].open(
                movers[i].at,
                raise(self.flat, to.to_array(), movers[i].at.y),
            )
        });
        for ((mover, map), (plan, velocity)) in
            movers.iter().zip(&maps).zip(plans.iter().zip(&velocities))
        {
            let Some(walker) = self.walkers.get_mut(&mover.entity) else {
                continue;
            };
            walker.velocity = *velocity;
            let moved = raise(self.flat, velocity.to_array(), 0.0);
            let state = walker.state(mover, moved);
            if let Some(mut old) = world.get_mut::<AgentState>(mover.entity) {
                old.set_if_neq(state);
            }
            if plan.active || walker.driven {
                walker.driven = plan.active;
                if let Some(problem) = drive(world, mover, map, walker, moved, dt) {
                    self.problem(problem);
                }
            }
        }
    }

    fn movers(&self, world: &mut World, level: InLevel, found: Vec<(Entity, Agent)>) -> Vec<Mover> {
        let mut named: HashMap<String, Option<Entity>> = found
            .iter()
            .filter_map(|(_, agent)| match &agent.target {
                AgentTarget::Entity { name } => Some((name.clone(), None)),
                _ => None,
            })
            .collect();
        if !named.is_empty() {
            let mut names = world.query::<(Entity, &Name, Option<&InLevel>)>();
            for (entity, name, at) in names.iter(world) {
                if at.copied().unwrap_or_default() != level {
                    continue;
                }
                if let Some(found) = named.get_mut(name.as_str()) {
                    // The first one, when several have the name.
                    *found = Some(found.map_or(entity, |f| f.min(entity)));
                }
            }
        }
        let place = |e: Entity| Vec3::from(global(world, e).translation);
        found
            .into_iter()
            .filter_map(|(entity, agent)| {
                let at = place(entity);
                let goal = match &agent.target {
                    AgentTarget::None => None,
                    AgentTarget::Place { at } => Some(Vec3::from_array(*at)),
                    AgentTarget::Entity { name } => named[name].map(place),
                };
                at.is_finite().then(|| Mover {
                    entity,
                    at,
                    goal: goal.filter(|g| g.is_finite()),
                    fit: fit(&agent, self.layers(entity)),
                    flat: self.flat,
                    agent,
                })
            })
            .collect()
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
    fn take_route(&mut self, mover: &Mover, tick: u64, settings: &NavigationSettings, dt: f32) {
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
        self.version = search.version;
        self.lost = route.is_none();
        self.next = 1;
        // It may have been sent elsewhere since; then it looks again soon.
        self.arrived &= goal.distance(search.goal) <= mover.agent.stop_distance;
        self.route = route;
        let Some(route) = &self.route else {
            return;
        };
        // It went on while the search ran: skip what is behind it.
        let flat = |p: Vec3| Vec2::from_array(flatten(mover.flat, p).0);
        let at = flat(mover.at);
        let gone = (tick - search.since + 1) as f32 * mover.agent.speed.abs() * dt;
        let (mut nearest, mut length) = (f32::MAX, 0.0);
        for (i, pair) in route.points.windows(2).enumerate() {
            let (a, b) = (flat(pair[0]), flat(pair[1]));
            let off = off_line(at, a, b);
            if off <= nearest + 1e-4 {
                nearest = off;
                self.next = i + 1;
            }
            length += a.distance(b);
            if length > gone + mover.fit.radius * 2.0 {
                break;
            }
        }
    }

    /// Starts looking for a way when it has none or needs another.
    fn look_for_route(
        &mut self,
        mover: &Mover,
        map: &Arc<Map>,
        tick: u64,
        version: u64,
        settings: &NavigationSettings,
        jobs: &EngineJobs,
    ) {
        let Some(goal) = mover.goal else {
            // Forget everything but that it may have to be stopped.
            *self = Self {
                driven: self.driven,
                ..Self::default()
            };
            return;
        };
        if self.search.is_some() {
            return;
        }
        let every = u64::from(settings.every_ticks.max(1));
        let since = self.asked.map_or(u64::MAX, |asked| tick - asked);
        let moved = goal.distance(self.goal);
        let wanted = match &self.route {
            None => true,
            Some(route) if self.arrived && route.reached => {
                moved > map.cell && mover.at.distance(goal) > mover.agent.stop_distance + map.cell
            }
            Some(route) => {
                let far = mover.at.distance(goal) * 0.1;
                let corner = route.points.get(self.next);
                self.version != version
                    || moved > map.cell.max(far)
                    || corner.is_some_and(|c| since >= every && !map.open(mover.at, *c))
            }
        };
        // Looking for what can't be reached takes longest.
        let hopeless = self.lost || self.route.as_ref().is_some_and(|r| !r.reached);
        let wait = if hopeless && self.version == version {
            every * 4
        } else {
            every
        };
        if !wanted || since < wait {
            return;
        }
        self.asked = Some(tick);
        let (from, most, map) = (mover.at, settings.search_limit as usize, map.clone());
        let job = jobs.spawn(move |_| Ok::<_, JobError>(map.route(from, goal, most)));
        if jobs.is_manual() {
            jobs.run_all();
        }
        // When the pool is full it tries again later.
        self.search = job.ok().map(|job| Search {
            job,
            since: tick,
            version,
            goal,
        });
    }

    /// Where it would go if it were alone.
    fn plan(&mut self, mover: &Mover, flat: bool, dt: f32) -> steer::Plan {
        let (at, height) = flatten(flat, mover.at);
        let at = Vec2::from_array(at);
        let mut plan = steer::Plan {
            at,
            height,
            tall: mover.fit.height,
            radius: mover.fit.radius,
            speed: mover.agent.speed.max(0.0),
            wanted: Vec2::ZERO,
            before: self.velocity,
            avoid: mover.agent.avoid,
            active: mover.goal.is_some(),
        };
        if !plan.speed.is_finite() {
            plan.speed = 0.0;
        }
        let Some(route) = &self.route else {
            return plan;
        };
        let point = |i: usize| Vec2::from_array(flatten(flat, route.points[i]).0);
        let last = route.points.len() - 1;
        let step = plan.speed * dt;
        while self.next < last && at.distance(point(self.next)) <= step.max(plan.radius * 0.25) {
            self.next += 1;
        }
        let mut left = at.distance(point(self.next));
        for i in self.next..last {
            left += point(i).distance(point(i + 1));
        }
        let stop = if route.reached {
            mover.agent.stop_distance.max(0.0)
        } else {
            0.0
        };
        // It has not arrived while it is on the floor above.
        let away = left - stop.max(plan.radius * 0.02);
        if self.arrived && away <= plan.radius * 0.5 {
            return plan;
        }
        self.arrived = away <= 0.0;
        if !self.arrived && dt > 0.0 {
            let way = (point(self.next) - at).normalize_or_zero();
            plan.wanted = way * plan.speed.min(away.max(plan.radius * 0.02) / dt);
        }
        plan
    }

    fn state(&self, mover: &Mover, velocity: Vec3) -> AgentState {
        let Some(goal) = mover.goal else {
            return AgentState::default();
        };
        let status = match &self.route {
            None if self.lost => AgentStatus::Unreachable,
            None => AgentStatus::Searching,
            Some(route) if !route.reached => AgentStatus::Unreachable,
            Some(_) if self.arrived => AgentStatus::Arrived,
            Some(_) => AgentStatus::Moving,
        };
        AgentState {
            status,
            goal,
            path: match &self.route {
                Some(route) if !self.arrived => route.points[self.next..].to_vec(),
                _ => Vec::new(),
            },
            velocity,
        }
    }
}

/// Moves an agent the way it can be moved. Returns what is wrong with it.
fn drive(
    world: &mut World,
    mover: &Mover,
    map: &Map,
    walker: &mut Walker,
    velocity: Vec3,
    dt: f32,
) -> Option<String> {
    let entity = mover.entity;
    let side_view = map.flat && world.resource::<PhysicsSettings>().gravity.y != 0.0;
    let warn = |falls: bool| {
        (falls && side_view)
            .then(|| "a 2D agent that falls needs a Character instead of a Body".to_owned())
    };
    if let Some(mut character) = world.get_mut::<Character>(entity) {
        if character.walk != velocity {
            character.walk = velocity;
        }
        // What flies goes through platforms.
        if map.flat && !character.drop {
            character.drop = true;
        }
        return warn(character.gravity != 0.0);
    }
    let body = world.get::<Body>(entity).copied();
    if let Some(body) = body.filter(|b| b.kind == BodyKind::Dynamic) {
        if let Some(mut own) = world.get_mut::<Velocity>(entity) {
            let mut linear = velocity;
            if map.flat {
                linear.z = own.linear.z;
            } else {
                linear.y = own.linear.y;
            }
            if own.linear != linear {
                own.linear = linear;
            }
        }
        return warn(body.gravity != 0.0);
    }
    let mut to = mover.at + velocity * dt;
    if !map.flat
        && let Some(ground) = map.ground(to)
    {
        let lift = *walker
            .lift
            .get_or_insert_with(|| mover.at.y - map.ground(mover.at).unwrap_or(mover.at.y));
        // Steps are climbed, not jumped.
        let most = (mover.agent.speed.abs() * dt * 2.0).max(1e-3);
        to.y += (ground + lift - to.y).clamp(-most, most);
    }
    if to == mover.at {
        return None;
    }
    let local = match world.get::<ChildOf>(entity) {
        Some(parent) => global(world, parent.parent())
            .inverse()
            .transform_point3(to),
        None => to,
    };
    if local.is_finite()
        && let Some(mut transform) = world.get_mut::<Transform>(entity)
    {
        transform.translation = local;
    }
    None
}

/// A tile map's tiles when they were last looked at.
#[cfg(feature = "tilemap")]
#[derive(Clone, PartialEq)]
struct Tiles {
    grid: u64,
    map: quasar_components::TileMap,
    place: quasar_components::GlobalTransform,
    chunks: BTreeMap<(usize, (i32, i32)), u64>,
}

#[cfg(feature = "tilemap")]
impl Tiles {
    fn of(world: &World, entity: Entity) -> Option<Self> {
        let grid = world.get::<crate::tilemap::TileGrid>(entity)?;
        Some(Self {
            grid: grid.id(),
            map: world.get::<quasar_components::TileMap>(entity)?.clone(),
            place: *world.get(entity)?,
            chunks: (0..grid.layers().len())
                .flat_map(|l| grid.chunks(l).map(move |(at, c)| ((l, at), c.version())))
                .collect(),
        })
    }

    /// The areas that changed since `before`, or `None` when all of it did.
    fn since(
        &self,
        before: &Self,
        world: &World,
        entity: Entity,
        flat: bool,
    ) -> Option<Vec<[[f32; 2]; 2]>> {
        use quasar_tilemap::CHUNK_SIZE as SIZE;
        if (self.grid, &self.map, &self.place) != (before.grid, &before.map, &before.place) {
            return None;
        }
        let shape = world.get::<crate::tilemap::TileGrid>(entity)?.shape();
        let new = self
            .chunks
            .iter()
            .filter(|(at, version)| before.chunks.get(at) != Some(version));
        let gone = before
            .chunks
            .iter()
            .filter(|(at, _)| !self.chunks.contains_key(at));
        let areas = new.chain(gone).map(|((_, (x, y)), _)| {
            let (x, y) = (x * SIZE, y * SIZE);
            let corners = [(-1, -1), (SIZE, -1), (-1, SIZE), (SIZE, SIZE)].map(|(dx, dy)| {
                let at = self.map.middle_of(&self.place, shape, x + dx, y + dy);
                Vec2::from_array(flatten(flat, at).0)
            });
            let least = corners.into_iter().fold(corners[0], Vec2::min);
            let most = corners.into_iter().fold(corners[0], Vec2::max);
            [least.to_array(), most.to_array()]
        });
        Some(areas.collect())
    }
}
