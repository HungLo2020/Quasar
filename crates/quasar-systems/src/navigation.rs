//! Finding the way: [`NavigationPlugin`] walks every entity with an
//! [`Agent`] to its target.
//!
//! The plugin works out where an agent can walk from the colliders of the
//! physics world, so a scene needs nothing extra for it: no baked map, no
//! marked floors. When a wall is built or dug away, agents find another way.
//! Searches run in the background and look only at the part of the level
//! they pass through. Agents also walk on a [`Terrain`](quasar_components::Terrain). `quasar_nav::crowd` does the work, and works without
//! entities.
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
//!     ComponentsPlugin,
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

#[cfg(all(feature = "physics-3d", feature = "terrain"))]
mod lands;

pub use quasar_components::navigation::*;
#[cfg(feature = "physics-3d")]
pub use quasar_nav::{SearchOptions, navmesh_support::NavMesh};

use crate::physics::{
    Body, BodyKind, Character, CharacterState, Physics, PhysicsSettings, PhysicsSystems, Velocity,
    global, gravity_of, is_ladder,
};
#[cfg(feature = "tilemap")]
use crate::physics::{SeenTiles, seen};
use quasar_components::level::running_levels;
use quasar_components::multiplayer::Replica;
use quasar_components::{InLevel, Level, OriginMoved, Transform, propagate_transforms};
use quasar_ecs::prelude::*;
use quasar_math::Vec3;
use quasar_nav::crowd::{self, Abilities, Areas, Crowd, CrowdSettings, Scene, Status, Thing, Told};
use quasar_reflect::TypeRegistry;
use quasar_runtime::{App, Clock, EngineJobs, JobsPlugin, Plugin, PostTick};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};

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
            app.add_plugins(JobsPlugin::default());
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
                    navigation.crowd.shift(moved.by);
                    #[cfg(all(feature = "physics-3d", feature = "terrain"))]
                    navigation.lands.clear();
                }
            },
        );
        app.world_mut()
            .resource_mut::<TypeRegistry>()
            .register_component::<Agent>()
            .with_default::<Agent>()
            .register_component::<NavLink>()
            .with_default::<NavLink>()
            .register_state::<AgentState>()
            .register_resource::<NavigationSettings>()
            .with_default::<NavigationSettings>();
    }
}

impl NavigationSettings {
    fn for_crowd(&self, step: f32) -> CrowdSettings {
        CrowdSettings {
            cell_size: self.cell_size,
            every_ticks: self.every_ticks,
            search_limit: self.search_limit,
            fixed_delay: self.fixed_delay,
            step,
        }
    }
}

/// What is known of where agents can walk (a resource).
///
/// It answers for the main level. [`Navigation::level`] is the same for each
/// of the others.
#[derive(Resource, Default)]
pub struct Navigation {
    /// Those of the other levels, in the main one's.
    others: BTreeMap<InLevel, Navigation>,
    crowd: Crowd<Entity>,
    /// How strongly 2D agents are pulled down.
    pull: f32,
    #[cfg(feature = "tilemap")]
    tiles: HashMap<Entity, Tiles>,
    #[cfg(all(feature = "physics-3d", feature = "terrain"))]
    lands: lands::Lands,
    /// The kinds of links, a bit for each.
    kinds: Vec<String>,
    problems: Vec<String>,
}

fn is_flat(world: &World) -> bool {
    world.resource::<Physics>().is_flat()
}

/// `kinds` are those of links that there are, a bit for each.
fn abilities(agent: &Agent, kinds: &[String]) -> Abilities {
    let bits = kinds.iter().enumerate();
    let own = bits.filter(|(_, kind)| agent.links.contains(kind));
    Abilities {
        speed: agent.speed,
        radius: agent.radius,
        height: agent.height,
        step_height: agent.step_height,
        max_slope: agent.max_slope,
        max_depth: agent.max_depth,
        jump: agent.jump,
        max_drop: agent.max_drop,
        climb: agent.climb,
        stop_distance: agent.stop_distance,
        avoid: agent.avoid,
        priority: agent.priority,
        links: own.map(|(i, _)| 1 << i).sum(),
    }
}

/// What physics knows by number, as entities.
struct Things<'a> {
    world: &'a World,
    /// Where tile maps changed.
    dug: HashMap<Entity, Areas>,
}

impl Scene<Entity> for Things<'_> {
    fn what(&self, user_data: u128) -> Thing<Entity> {
        if is_ladder(user_data) {
            return Thing::Ladder;
        }
        match Entity::try_from_bits(user_data as u64) {
            Some(e) if self.world.get::<Agent>(e).is_some() => Thing::Agent(e),
            Some(e) if self.world.get::<Character>(e).is_some() => Thing::Walker,
            // The crowd knows it from `Lands`: colliders are not everywhere.
            #[cfg(all(feature = "physics-3d", feature = "terrain"))]
            Some(e) if self.world.get::<crate::terrain::TerrainLand>(e).is_some() => Thing::Land,
            _ => Thing::Ground,
        }
    }

    fn changed(&self, user_data: u128) -> Option<Areas> {
        let entity = Entity::try_from_bits(user_data as u64)?;
        self.dug.get(&entity).cloned()
    }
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

    /// What is known of a level as it is now, without playing it: for tools
    /// that work on the scenes of a game. While a game runs, the resource
    /// already knows it. `None` without the physics plugin.
    ///
    /// It knows what has a [`Collider`](crate::physics::Collider), tile maps,
    /// landscapes and waters. The blocks of a voxel world are only there
    /// while the game runs.
    pub fn look_at(world: &mut World, level: InLevel) -> Option<Self> {
        if !world.contains_resource::<Physics>() {
            return None;
        }
        propagate_transforms(world);
        #[cfg(feature = "tilemap")]
        crate::tilemap::make_ready(world);
        #[cfg(feature = "terrain")]
        crate::terrain::make_ready(world);
        #[cfg(feature = "water")]
        crate::water::make_ready(world);
        let physics = Physics::still(world, level);
        let mut navigation = Self::default();
        navigation.look(world, level, &physics);
        navigation.pull = pull(world, level);
        let step = world.get_resource::<Clock>();
        let step = step.map_or(1.0 / 60.0, |clock| clock.step_duration().as_secs_f32());
        let step = crate::physics::step_length(world.resource::<PhysicsSettings>(), step);
        let settings = world.get_resource::<NavigationSettings>().copied();
        let settings = settings.unwrap_or_default().for_crowd(step);
        navigation.crowd.set_settings(settings);
        Some(navigation)
    }

    /// A navigation mesh of everywhere an agent like this can be between two
    /// corners of a box, or in all of the level with corners at infinity.
    /// [`Agent`]s don't need one. It is for a program without the physics
    /// world, such as a server, for your own searches, and to look at.
    ///
    /// `like` is as in [`find_path`](Self::find_path). See
    /// [`Crowd::mesh`] for how exact it is and how long it takes. `None`
    /// before the first tick and in 2D.
    #[cfg(feature = "physics-3d")]
    pub fn mesh(
        &self,
        agent: &Agent,
        like: Option<Entity>,
        least: impl Into<Vec3>,
        most: impl Into<Vec3>,
    ) -> Option<NavMesh> {
        self.crowd
            .mesh(&abilities(agent, &self.kinds), like, least, most)
    }

    /// The way an agent like this would take from one place to another: the
    /// corners from start to end, and whether it gets there or only near.
    /// `None` when it can't stand at `from`, or before the first tick.
    ///
    /// This searches right now. An [`Agent`] with a target searches in the
    /// background.
    ///
    /// It passes what the [`Collider`](crate::physics::Collider) of the agent
    /// `like` passes. Without one, everything is in its way.
    ///
    /// In a 2D world with gravity this is the way of an agent on foot, and
    /// the places are those of its feet.
    pub fn find_path(
        &self,
        agent: &Agent,
        like: Option<Entity>,
        from: impl Into<Vec3>,
        to: impl Into<Vec3>,
    ) -> Option<(Vec<Vec3>, bool)> {
        self.crowd
            .find_path(&abilities(agent, &self.kinds), like, from, to, self.pull)
    }

    /// Lets an agent that waits at the start of a [`NavLink`] walk on to its
    /// other end, for example once a door is open.
    pub fn cross(&mut self, agent: Entity) {
        self.crowd.cross(agent);
        for level in self.others.values_mut() {
            level.crowd.cross(agent);
        }
    }

    /// Brings the links up to date.
    fn link(&mut self, world: &mut World, level: InLevel) {
        let mut found = world.query::<(Entity, &NavLink, Option<&InLevel>)>();
        let here = found
            .iter(world)
            .filter(|(_, link, own)| link.enabled && own.copied().unwrap_or_default() == level);
        let here: Vec<_> = here
            .map(|(entity, link, _)| (entity, link.clone()))
            .collect();
        let mut links = Vec::with_capacity(here.len());
        for (entity, link) in here {
            let place = global(world, entity);
            links.push((
                entity.to_bits(),
                crowd::Link {
                    from: place.translation.into(),
                    to: place.transform_point3(Vec3::from_array(link.to)),
                    both_ways: link.both_ways,
                    cost: link.cost,
                    kinds: self.kind(&link.kind),
                    waits: link.waits,
                },
            ));
        }
        self.crowd.set_links(links);
    }

    /// The bit of a kind of links.
    fn kind(&mut self, name: &str) -> u32 {
        if name.is_empty() {
            return 0;
        }
        let known = self.kinds.iter().position(|kind| kind == name);
        let i = known.unwrap_or_else(|| {
            if self.kinds.len() == 32 {
                self.problem("more than 32 kinds of links; the later ones act as one".into());
                return 31;
            }
            self.kinds.push(name.to_owned());
            self.kinds.len() - 1
        });
        1 << i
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

    /// Brings the crowd up to date with the physics world.
    fn look(&mut self, world: &mut World, level: InLevel, physics: &Physics) {
        self.link(world, level);
        #[cfg(feature = "tilemap")]
        let dug = {
            let flat = physics.is_flat();
            let now = Tiles::all(world, level);
            let known = std::mem::replace(&mut self.tiles, now);
            let now = self.tiles.iter();
            let dug =
                now.filter_map(|(e, now)| Some((*e, now.since(known.get(e)?, world, *e, flat)?)));
            dug.collect()
        };
        #[cfg(not(feature = "tilemap"))]
        let dug = HashMap::new();
        #[cfg(all(feature = "physics-3d", feature = "terrain"))]
        if !physics.is_flat() {
            self.lands.look(world, level, &mut self.crowd);
        }
        #[cfg(all(feature = "physics-3d", feature = "water"))]
        if !physics.is_flat() {
            let mut waters = world.query::<(Entity, &crate::water::WaterNow, &InLevel)>();
            let here = waters.iter(world).filter(|(.., own)| **own == level);
            let here = here.map(|(entity, now, _)| (entity.to_bits(), &now.surface));
            self.crowd.set_waters(here);
        }
        let world = &*world;
        let things = Things { world, dug };
        #[cfg(feature = "physics-2d")]
        if let Some(physics) = physics.dim2() {
            self.crowd.look_2d(physics, &things);
        }
        #[cfg(feature = "physics-3d")]
        if let Some(physics) = physics.dim3() {
            self.crowd.look_3d(physics, &things);
        }
    }

    /// Runs one tick of one level.
    fn tick(
        &mut self,
        world: &mut World,
        level: InLevel,
        found: Vec<(Entity, Agent)>,
        settings: &CrowdSettings,
        jobs: &EngineJobs,
        dt: f32,
    ) -> Vec<OnLink> {
        let mut events = Vec::new();
        if !found.is_empty() && self.crowd.is_due(settings) {
            world.resource_scope(|world, physics: Mut<Physics>| {
                if let Some(physics) = physics.level(level) {
                    self.look(world, level, physics);
                }
            });
        }
        let agents = self.agents(world, level, found);
        for told in self.crowd.update(&agents, settings, jobs, dt) {
            let Ok(i) = agents.binary_search_by_key(&told.id, |a| a.id) else {
                continue;
            };
            if told.steers
                && let Some(problem) = drive(world, level, &agents[i], &mut self.crowd, &told, dt)
            {
                self.problem(problem);
            }
            let crossing = told.crossing.and_then(|on| {
                Some(LinkCrossing {
                    link: Entity::try_from_bits(on.link)?,
                    from: on.from,
                    to: on.to,
                    waits: on.waits,
                })
            });
            if let Some(mut state) = world.get_mut::<AgentState>(told.id) {
                OnLink::between(&state, crossing, &agents[i], &mut events);
                state.set_if_neq(AgentState {
                    status: match told.status {
                        Status::Idle => AgentStatus::Idle,
                        Status::Searching => AgentStatus::Searching,
                        Status::Moving => AgentStatus::Moving,
                        Status::Arrived => AgentStatus::Arrived,
                        Status::Unreachable => AgentStatus::Unreachable,
                    },
                    goal: told.goal,
                    path: told.path,
                    velocity: told.velocity,
                    crossing,
                });
            }
        }
        events
    }

    /// The agents of a level as they are now, sorted.
    fn agents(
        &self,
        world: &mut World,
        level: InLevel,
        mut found: Vec<(Entity, Agent)>,
    ) -> Vec<crowd::Agent<Entity>> {
        found.sort_unstable_by_key(|(e, _)| *e);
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
        let falls = |e: Entity| {
            let character = world.get::<Character>(e).filter(|c| c.gravity > 0.0)?;
            let state = world.get::<CharacterState>(e).copied().unwrap_or_default();
            (self.pull > 0.0).then_some(crowd::Falls {
                gravity: self.pull * character.gravity,
                on_ground: state.on_ground,
                climbing: state.climbing,
            })
        };
        let agents = found.into_iter().map(|(id, agent)| crowd::Agent {
            id,
            at: place(id),
            goal: match &agent.target {
                AgentTarget::None => None,
                AgentTarget::Place { at } => Some(Vec3::from_array(*at)),
                AgentTarget::Entity { name } => named[name].map(place),
            },
            can: abilities(&agent, &self.kinds),
            falls: falls(id),
        });
        agents.collect()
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
    let jobs = world.resource::<EngineJobs>().clone();
    let mut found: BTreeMap<InLevel, Vec<(Entity, Agent)>> = BTreeMap::new();
    let mut agents = world.query_filtered::<(Entity, &InLevel, &Agent), Without<Replica>>();
    for (e, level, agent) in agents.iter(world) {
        found.entry(*level).or_default().push((e, agent.clone()));
    }
    let running = running_levels(world);
    let mut events = Vec::new();
    world.resource_scope(|world, mut navigation: Mut<Navigation>| {
        let step = crate::physics::step_length(world.resource::<PhysicsSettings>(), dt);
        let settings = settings.for_crowd(step);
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
            one.pull = pull(world, level);
            events.extend(one.tick(world, level, found, &settings, &jobs, dt));
        }
    });
    // Now that whoever hears of it can use `Navigation`.
    for event in events {
        match event {
            OnLink::Reached(event) => world.trigger(event),
            OnLink::Left(event) => world.trigger(event),
        }
    }
}

/// What happened to an agent on a link.
enum OnLink {
    Reached(LinkReached),
    Left(LinkLeft),
}

impl OnLink {
    fn between(
        before: &AgentState,
        now: Option<LinkCrossing>,
        agent: &crowd::Agent<Entity>,
        events: &mut Vec<Self>,
    ) {
        let ends = |on: LinkCrossing| (on.link, on.from, on.to);
        if before.crossing.map(ends) == now.map(ends) {
            return;
        }
        let agent_at = agent.at;
        let agent = agent.id;
        events.extend(before.crossing.map(|on| {
            Self::Left(LinkLeft {
                agent,
                link: on.link,
                crossed: agent_at.distance(on.to) < agent_at.distance(on.from),
            })
        }));
        events.extend(now.map(|on| {
            Self::Reached(LinkReached {
                agent,
                link: on.link,
                from: on.from,
                to: on.to,
            })
        }));
    }
}

/// How strongly agents in a 2D level are pulled down.
fn pull(world: &World, level: InLevel) -> f32 {
    match is_flat(world) {
        true => (-gravity_of(world, level).y).max(0.0),
        false => 0.0,
    }
}

/// Moves an agent the way it can be moved. Returns what is wrong with it.
fn drive(
    world: &mut World,
    level: InLevel,
    agent: &crowd::Agent<Entity>,
    crowd: &mut Crowd<Entity>,
    told: &Told<Entity>,
    dt: f32,
) -> Option<String> {
    let (entity, velocity) = (told.id, told.velocity);
    let flat = is_flat(world);
    let side_view = flat && gravity_of(world, level).y != 0.0;
    let warn = |falls: bool| {
        (falls && side_view)
            .then(|| "a 2D agent that falls needs a Character instead of a Body".to_owned())
    };
    if let Some(mut character) = world.get_mut::<Character>(entity) {
        if agent.falls.is_some() {
            let jumps = told.jump > 0.0;
            character.set_if_neq(Character {
                walk: Vec3::X * velocity.x,
                jump: if jumps { told.jump } else { character.jump },
                drop: told.drop,
                climb: velocity.y,
                ..*character
            });
            return None;
        }
        if character.walk != velocity {
            character.walk = velocity;
        }
        // What flies goes through platforms.
        if flat && !character.drop {
            character.drop = true;
        }
        return warn(character.gravity != 0.0);
    }
    let body = world.get::<Body>(entity).copied();
    if let Some(body) = body.filter(|b| b.kind == BodyKind::Dynamic) {
        if let Some(mut own) = world.get_mut::<Velocity>(entity) {
            let mut linear = velocity;
            if flat {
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
    let to = crowd.place_after(agent, velocity, dt);
    if to == agent.at {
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
    chunks: SeenTiles,
}

#[cfg(feature = "tilemap")]
impl Tiles {
    fn of(world: &World, entity: Entity) -> Option<Self> {
        let grid = world.get::<crate::tilemap::TileGrid>(entity)?;
        Some(Self {
            grid: grid.id(),
            map: world.get::<quasar_components::TileMap>(entity)?.clone(),
            place: *world.get(entity)?,
            chunks: seen(grid),
        })
    }

    /// Those of all tile maps in a level.
    fn all(world: &mut World, level: InLevel) -> HashMap<Entity, Self> {
        let mut maps =
            world.query_filtered::<(Entity, Option<&InLevel>), With<crate::tilemap::TileGrid>>();
        let maps = maps
            .iter(world)
            .filter(|(_, at)| at.copied().unwrap_or_default() == level);
        maps.filter_map(|(e, _)| Some((e, Self::of(world, e)?)))
            .collect()
    }

    /// The areas that changed since `before`, or `None` when all of it did.
    fn since(&self, before: &Self, world: &World, entity: Entity, flat: bool) -> Option<Areas> {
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
                if flat {
                    at.truncate()
                } else {
                    quasar_math::Vec2::new(at.x, at.z)
                }
            });
            let least = corners.into_iter().fold(corners[0], quasar_math::Vec2::min);
            let most = corners.into_iter().fold(corners[0], quasar_math::Vec2::max);
            [least.to_array(), most.to_array()]
        });
        Some(areas.collect())
    }
}
