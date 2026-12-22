//! The MattMC-shaped server simulation on `quasar-runtime` (engine gate 1).
//!
//! It is the same game as in the window, without a picture and 20 times a
//! second. The player moves, then every creature has its turn: it does all
//! of its behaviours before the next one begins. They are the ones of
//! `creatures.rs`; mice (`kinds/mouse.json`) also have young and die. The
//! engine loads the blocks after that. With [`Determinism`] every tick's
//! state is hashed into a [`TickJournal`], so runs can be compared tick by
//! tick.

use crate::creatures::{self, Breeds, Creature};
use crate::game::{self, Home, Played, VoxelBlocks, home};
use crate::settings::Settings;
use quasar_components::{BehaviourSystems, Dice, Transform, Turn};
use quasar_core::Rng;
use quasar_ecs::prelude::*;
use quasar_math::{IVec3, Vec3};
use quasar_runtime::prelude::*;
use quasar_sim::StateHasher;
use quasar_systems::voxel::VoxelLoading;

/// Server tick rate (Minecraft's 20 Hz).
pub const SERVER_HZ: f64 = 20.0;
/// No more come up when there are so many.
pub const MOST_MICE: usize = 48;

/// Server settings.
#[derive(Clone, Copy, Debug)]
pub struct ServerSettings {
    /// World seed (terrain, spawner and per-creature's dice).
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
        .hash_state("blocks", |world, h| {
            h.write_u64(world.resource::<Played>().0);
            h.write_u64(game::state_hash(world));
        })
        .hash_resource::<ServerRandom>()
        .hash_component::<Turn>()
        .hash_component::<Dice>()
        .hash_component::<Transform>()
        // The player, then every creature on its turn, then new ones.
        .add_systems(
            FixedTick,
            spawn_mice
                .after(BehaviourSystems)
                .run_if(resource_exists::<Home>),
        );
    game::load(&mut app);
    app
}

/// Lets mice come up near the player.
fn spawn_mice(world: &mut World) {
    let tick = world.resource::<Clock>().tick();
    if !tick.is_multiple_of(10) || mice(world) >= MOST_MICE {
        return;
    }
    let (_, player) = game::player(world);
    let mut random = world.resource_mut::<ServerRandom>();
    let mut near = |n: f32| n.floor() as i32 + random.0.range_i32(-16..17);
    let (x, z) = (near(player.x), near(player.z));
    let heading = random.0.next_f32() * std::f32::consts::TAU;
    let (voxels, rules) = home(world);
    let cell = IVec3::new(x, rules.terrain.height(x, z) + 1, z);
    if rules.is_solid(voxels, cell) {
        return;
    }
    let creature = Creature {
        heading,
        ..Creature::default()
    };
    let feet = cell.as_vec3() + Vec3::new(0.5, 0.0, 0.5);
    creatures::put(world, "mouse".into(), feet, creature);
}

/// How many there are.
pub fn mice(world: &mut World) -> usize {
    world.query::<&Breeds>().iter(world).count()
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
