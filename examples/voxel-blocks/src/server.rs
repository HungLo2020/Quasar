//! The MattMC-shaped server simulation on `quasar-runtime` (engine gate 1).
//!
//! A 20 Hz ordered `FixedTick` steps the block world, then ticks mobs
//! entity-major in insertion order, each with its own Java-compatible
//! random stream, then runs the spawner. Mobs are ECS entities with stable
//! network IDs. With [`Determinism`] every tick's state is hashed into a
//! [`TickJournal`], so runs can be compared tick by tick.

use crate::world::{BlockWorld, Input, autoplay_input};
use quasar_compat_java::{JavaRandom, MthTable};
use quasar_ecs::prelude::*;
use quasar_math::IVec3;
use quasar_runtime::prelude::*;
use quasar_sim::StateHasher;

/// Server tick rate (Minecraft's 20 Hz).
pub const SERVER_HZ: f64 = 20.0;
/// Most mobs alive at once.
pub const MOB_CAP: usize = 48;

/// Server settings.
#[derive(Clone, Copy, Debug)]
pub struct ServerSettings {
    /// World seed (terrain, spawner and per-mob streams).
    pub seed: u64,
    /// Streaming radius in chunks.
    pub radius: i32,
    /// Meshing/generation workers (0 = available parallelism).
    pub workers: usize,
    /// Drive the player with the scripted bot.
    pub autoplay: bool,
}

impl Default for ServerSettings {
    fn default() -> Self {
        Self {
            seed: 0x5eed,
            radius: 3,
            workers: 0,
            autoplay: true,
        }
    }
}

/// The block world (a resource).
#[derive(Resource)]
pub struct Blocks(pub BlockWorld);

impl StableHash for Blocks {
    fn stable_hash(&self, h: &mut StateHasher) {
        h.write_u64(self.0.tick());
        h.write_u64(self.0.state_hash());
    }
}

/// The spawner's random stream (a resource), like a Minecraft level's
/// `random`.
#[derive(Resource)]
pub struct ServerRandom(pub JavaRandom);

impl StableHash for ServerRandom {
    fn stable_hash(&self, h: &mut StateHasher) {
        h.write_u64(self.0.state() as u64);
    }
}

/// Minecraft's sine table (a resource).
#[derive(Resource, Default)]
pub struct Mth(pub MthTable);

/// Marker for the mob tick list.
pub struct Mobs;

/// A wandering mob (a component).
#[derive(Component, Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Mob {
    /// Feet position in blocks.
    pub position: [f64; 3],
    /// Heading in radians.
    pub heading: f32,
    /// Ticks alive.
    pub age: u32,
}

impl StableHash for Mob {
    fn stable_hash(&self, h: &mut StateHasher) {
        self.position.stable_hash(h);
        self.heading.stable_hash(h);
        self.age.stable_hash(h);
    }
}

/// Builds the server app: world, spawner, ordered tick and per-tick hashing.
pub fn server_app(settings: ServerSettings) -> App {
    let mut world = BlockWorld::new(settings.seed, settings.radius, settings.workers);
    world.sync_meshing = true;
    // The server never draws.
    world.meshing = false;
    world.settle();
    let mut app = App::new();
    app.set_clock(Clock::new(SERVER_HZ, 10))
        .add_plugins(Determinism {
            seed: settings.seed,
        })
        .insert_resource(Blocks(world))
        .insert_resource(ServerRandom(JavaRandom::new(settings.seed as i64)))
        .insert_resource(AutoplayServer(settings.autoplay))
        .init_resource::<NextInput>()
        .init_resource::<Mth>()
        .init_resource::<EntityOrder<Mobs>>()
        .init_resource::<NetworkIds>()
        .hash_resource::<Blocks>()
        .hash_resource::<ServerRandom>()
        .hash_component::<NetworkId>()
        .hash_component::<Mob>()
        .hash_component::<EntityRng<JavaRandom>>()
        .hash_state("mob order", |world, h| {
            let ids: Vec<u32> = world
                .resource::<EntityOrder<Mobs>>()
                .iter()
                .filter_map(|e| world.get::<NetworkId>(e).map(|id| id.0))
                .collect();
            ids.stable_hash(h);
        })
        // Ordered: world, then mobs entity-major, then the spawner.
        .add_systems(FixedTick, step_world)
        .add_systems(FixedTick, tick_mobs)
        .add_systems(FixedTick, spawn_mobs);
    app
}

#[derive(Resource)]
struct AutoplayServer(bool);

/// The player's input for the next tick (a resource), set by whatever
/// drives the server: a network client, or nothing (then the scripted bot
/// or no input, by [`ServerSettings::autoplay`]).
#[derive(Resource, Default)]
pub struct NextInput(pub Option<Input>);

fn step_world(
    mut blocks: ResMut<Blocks>,
    autoplay: Res<AutoplayServer>,
    mut next: ResMut<NextInput>,
) {
    let input = match next.0.take() {
        Some(input) => input,
        None if autoplay.0 => autoplay_input(&blocks.0),
        None => Input::default(),
    };
    blocks.0.update(input);
}

/// Spawns a mob with its own stream, seeded from the world seed and its
/// network ID (never from the ECS handle).
pub(crate) fn spawn_mob(world: &mut World, position: [f64; 3], heading: f32) -> Entity {
    let seed = world.resource::<RngStreams>().seed();
    let id = world.resource_mut::<NetworkIds>().allocate();
    let rng = JavaRandom::new(entity_seed(seed, u64::from(id.0)) as i64);
    world
        .spawn((
            id,
            Mob {
                position,
                heading,
                age: 0,
            },
            EntityRng(rng),
            InOrder::<Mobs>::new(),
        ))
        .id()
}

fn tick_mobs(world: &mut World) {
    run_in_order::<Mobs>(world, |world, entity| {
        let (mut mob, mut rng) = {
            let e = world.entity(entity);
            (
                *e.get::<Mob>().unwrap(),
                e.get::<EntityRng<JavaRandom>>().unwrap().0.clone(),
            )
        };
        mob.age += 1;
        if rng.next_int_bounded(40) == 0 {
            mob.heading = rng.next_float() * std::f32::consts::TAU;
        }
        let (sin, cos) = {
            let mth = &world.resource::<Mth>().0;
            (mth.sin(mob.heading), mth.cos(mob.heading))
        };
        let blocks = &world.resource::<Blocks>().0;
        let cell = |p: [f64; 3]| {
            IVec3::new(
                p[0].floor() as i32,
                p[1].floor() as i32,
                p[2].floor() as i32,
            )
        };
        let mut next = mob.position;
        next[0] += f64::from(cos) * 0.15;
        next[2] += f64::from(sin) * 0.15;
        if blocks.is_solid(cell(next)) {
            // Step up one block if there is headroom, else turn around.
            let up = [next[0], next[1] + 1.0, next[2]];
            if !blocks.is_solid(cell(up)) && !blocks.is_solid(cell([up[0], up[1] + 1.0, up[2]])) {
                next = up;
            } else {
                next = mob.position;
                mob.heading += std::f32::consts::PI;
            }
        }
        // Fall until standing on something solid.
        let below = [next[0], next[1] - 0.5, next[2]];
        if !blocks.is_solid(cell(below)) {
            next[1] -= 0.5;
        } else {
            next[1] = next[1].floor();
        }
        mob.position = next;
        let despawn = rng.next_float() < 0.004;
        let breed = !despawn && rng.next_int_bounded(400) == 0;
        let child_heading = rng.next_float() * std::f32::consts::TAU;
        {
            let mut e = world.entity_mut(entity);
            *e.get_mut::<Mob>().unwrap() = mob;
            e.get_mut::<EntityRng<JavaRandom>>().unwrap().0 = rng;
        }
        if despawn {
            world.despawn(entity);
        } else if breed && world.resource::<EntityOrder<Mobs>>().len() < MOB_CAP {
            // Spawned mid-walk: joins the end of the list, first ticked next tick.
            spawn_mob(world, mob.position, child_heading);
        }
    });
}

fn spawn_mobs(world: &mut World) {
    let tick = world.resource::<Clock>().tick();
    if !tick.is_multiple_of(10) || world.resource::<EntityOrder<Mobs>>().len() >= MOB_CAP {
        return;
    }
    let (x, z, heading) = {
        let player = world.resource::<Blocks>().0.player.position;
        let mut random = world.resource_mut::<ServerRandom>();
        let dx = random.0.next_int_bounded(33) - 16;
        let dz = random.0.next_int_bounded(33) - 16;
        let heading = random.0.next_float() * std::f32::consts::TAU;
        (
            player.x.floor() as i32 + dx,
            player.z.floor() as i32 + dz,
            heading,
        )
    };
    let blocks = &world.resource::<Blocks>().0;
    let y = blocks.terrain.height(x, z) + 1;
    if blocks.is_solid(IVec3::new(x, y, z)) {
        return;
    }
    spawn_mob(
        world,
        [f64::from(x) + 0.5, f64::from(y), f64::from(z) + 0.5],
        heading,
    );
}

/// Runs `ticks` server ticks headless (one tick per frame) and returns the
/// app for inspection.
pub fn run_ticks(settings: ServerSettings, ticks: u64) -> App {
    let mut app = server_app(settings);
    let step = app.world().resource::<Clock>().step_duration();
    app.set_time_source(TimeSource::Fixed(step));
    for _ in 0..ticks {
        app.update();
    }
    app
}
