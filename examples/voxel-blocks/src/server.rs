//! The MattMC-shaped server simulation on `quasar-runtime` (engine gate 1).
//!
//! It is the same game as in the window, without a picture. A 20 Hz ordered
//! `FixedTick` moves the player, then ticks mobs entity-major in insertion
//! order, each with its own random stream, then runs the spawner; the
//! engine loads the blocks after that. Mobs are ECS entities with stable
//! network IDs. With [`Determinism`] every tick's state is hashed into a
//! [`TickJournal`], so runs can be compared tick by tick.

use crate::game::{self, Home, Played, VoxelBlocks, home};
use crate::settings::Settings;
use quasar_core::Rng;
use quasar_ecs::prelude::*;
use quasar_math::IVec3;
use quasar_runtime::prelude::*;
use quasar_sim::StateHasher;
use quasar_systems::voxel::VoxelLoading;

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

/// The spawner's random stream (a resource).
#[derive(Resource)]
pub struct ServerRandom(pub Rng);

impl StableHash for ServerRandom {
    fn stable_hash(&self, h: &mut StateHasher) {
        for word in self.0.state() {
            h.write_u64(word);
        }
    }
}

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
    let game = VoxelBlocks::new(Settings {
        seed: settings.seed,
        radius: settings.radius,
        workers: settings.workers,
        autoplay: settings.autoplay,
        ..Settings::default()
    });
    let mut app = game
        .and_then(|game| game.unseen().app())
        .expect("the game's own blocks and scene");
    app.set_clock(Clock::new(SERVER_HZ, 10))
        .insert_resource(VoxelLoading::Wait)
        .set_schedule_mode(TickEnd, ScheduleMode::Ordered)
        .add_plugins(Determinism {
            seed: settings.seed,
        })
        .insert_resource(ServerRandom(Rng::seed_from_label(settings.seed, "spawner")))
        .init_resource::<EntityOrder<Mobs>>()
        .init_resource::<NetworkIds>()
        .hash_state("blocks", |world, h| {
            h.write_u64(world.resource::<Played>().0);
            h.write_u64(game::state_hash(world));
        })
        .hash_resource::<ServerRandom>()
        .hash_component::<NetworkId>()
        .hash_component::<Mob>()
        .hash_component::<EntityRng<Rng>>()
        .hash_state("mob order", |world, h| {
            let ids: Vec<u32> = world
                .resource::<EntityOrder<Mobs>>()
                .iter()
                .filter_map(|e| world.get::<NetworkId>(e).map(|id| id.0))
                .collect();
            ids.stable_hash(h);
        })
        // Ordered: the player, then mobs entity-major, then the spawner.
        .add_systems(
            FixedTick,
            (tick_mobs, spawn_mobs)
                .chain()
                .run_if(resource_exists::<Home>),
        );
    game::load(&mut app);
    app
}

/// Spawns a mob with its own stream, seeded from the world seed and its
/// network ID (never from the ECS handle).
pub(crate) fn spawn_mob(world: &mut World, position: [f64; 3], heading: f32) -> Entity {
    let seed = world.resource::<RngStreams>().seed();
    let id = world.resource_mut::<NetworkIds>().allocate();
    let rng = Rng::seed_from_u64(entity_seed(seed, u64::from(id.0)));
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
                e.get::<EntityRng<Rng>>().unwrap().0.clone(),
            )
        };
        mob.age += 1;
        if rng.below_u64(40) == 0 {
            mob.heading = rng.next_f32() * std::f32::consts::TAU;
        }
        let (sin, cos) = mob.heading.sin_cos();
        let (voxels, rules) = home(world);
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
        if rules.is_solid(voxels, cell(next)) {
            // Step up one block if there is headroom, else turn around.
            let up = [next[0], next[1] + 1.0, next[2]];
            if !rules.is_solid(voxels, cell(up))
                && !rules.is_solid(voxels, cell([up[0], up[1] + 1.0, up[2]]))
            {
                next = up;
            } else {
                next = mob.position;
                mob.heading += std::f32::consts::PI;
            }
        }
        // Fall until standing on something solid.
        let below = [next[0], next[1] - 0.5, next[2]];
        if !rules.is_solid(voxels, cell(below)) {
            next[1] -= 0.5;
        } else {
            next[1] = next[1].floor();
        }
        mob.position = next;
        let despawn = rng.next_f32() < 0.004;
        let breed = !despawn && rng.below_u64(400) == 0;
        let child_heading = rng.next_f32() * std::f32::consts::TAU;
        {
            let mut e = world.entity_mut(entity);
            *e.get_mut::<Mob>().unwrap() = mob;
            e.get_mut::<EntityRng<Rng>>().unwrap().0 = rng;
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
        let (_, player) = game::player(world);
        let mut random = world.resource_mut::<ServerRandom>();
        let dx = random.0.range_i32(-16..17);
        let dz = random.0.range_i32(-16..17);
        let heading = random.0.next_f32() * std::f32::consts::TAU;
        (
            player.x.floor() as i32 + dx,
            player.z.floor() as i32 + dz,
            heading,
        )
    };
    let (voxels, rules) = home(world);
    let y = rules.terrain.height(x, z) + 1;
    if rules.is_solid(voxels, IVec3::new(x, y, z)) {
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
