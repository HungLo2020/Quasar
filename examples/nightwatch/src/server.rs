//! The shooter's server on `quasar-runtime`: 50 ms frames over a
//! 1,024-slot entity pool (Black Ops' `g_entities`).
//!
//! Each frame advances level time by 50 ms and runs every live slot in slot
//! order, re-reading the pool as it goes so an entity spawned into a later
//! slot runs in the same frame (as `G_RunFrame` does). Slots are handed out
//! by `G_Spawn` rules (`quasar_ecs::slots`): clients in slots 0..64, others
//! in the lowest free slot not freed within the last second. After each
//! frame the server builds a snapshot (every live slot in order) and
//! records its hash.

use quasar_ecs::slots::{Slot, SlotPolicy, SlotPool, spawn_at_slot, spawn_in_slot};
use quasar_runtime::prelude::*;
use std::time::Duration;

pub const CAPACITY: u32 = 1024;
pub const MAX_CLIENTS: u32 = 64;
pub const FRAME_MS: u64 = 50;

/// Marker for the game entity pool.
pub struct GEntities;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Kind {
    Player,
    Zombie,
    Grenade,
    Pickup,
}

/// One game entity's state.
#[derive(Component, Debug, Clone, Copy, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct GEnt {
    pub kind: Kind,
    pub origin: [f32; 2],
    pub health: i32,
    /// Level time (ms) at which it next thinks or expires.
    pub next_think: u64,
    pub spawned_at: u64,
}

#[derive(Resource, Debug, Default)]
pub struct LevelTime(pub u64);

/// The server's random stream (a 64-bit LCG).
#[derive(Resource, Debug)]
pub struct ServerRng(pub u64);

impl ServerRng {
    pub fn next(&mut self, n: u32) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((self.0 >> 33) % u64::from(n)) as u32
    }
}

/// One frame's snapshot record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SnapshotRecord {
    pub time: u64,
    pub live: u32,
    pub hash: u64,
}

/// A dynamic spawn and the free slots at that moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpawnRecord {
    pub time: u64,
    pub slot: u32,
    /// When the chosen slot was last freed, if ever.
    pub freed_at: Option<u64>,
    /// Lowest free dynamic slot not freed within the last second.
    pub lowest_stale: Option<u32>,
    /// Lowest free dynamic slot.
    pub lowest_free: Option<u32>,
}

/// Diagnostics the gate checks.
#[derive(Resource, Debug, Default)]
pub struct ServerLog {
    pub snapshots: Vec<SnapshotRecord>,
    /// Slots visited in the last frame, in visit order.
    pub visits: Vec<u32>,
    /// Every dynamic spawn, with the pool state it saw.
    pub spawns: Vec<SpawnRecord>,
    /// Spawns refused because the pool was full.
    pub refused: u32,
    pub peak: u32,
}

/// Spawns into the lowest slot `G_Spawn` allows, logging the choice.
pub fn spawn(world: &mut World, ent: GEnt) -> Option<u32> {
    let time = world.resource::<LevelTime>().0;
    let pool = world.resource::<SlotPool<GEntities>>();
    let free = |s: &u32| pool.get(*s).is_none();
    let lowest_free = (MAX_CLIENTS..CAPACITY).find(free);
    let lowest_stale = (MAX_CLIENTS..CAPACITY)
        .find(|s| free(s) && pool.freed_at(*s).is_none_or(|f| time - f >= 1000));
    let next = pool.next_free();
    let freed_at = next.and_then(|s| pool.freed_at(s));
    match spawn_in_slot::<GEntities>(world, ent) {
        Ok((_, slot)) => {
            world.resource_mut::<ServerLog>().spawns.push(SpawnRecord {
                time,
                slot,
                freed_at,
                lowest_stale,
                lowest_free,
            });
            Some(slot)
        }
        Err(_) => {
            world.resource_mut::<ServerLog>().refused += 1;
            None
        }
    }
}

fn nearest_player(players: &[[f32; 2]], at: [f32; 2]) -> Option<[f32; 2]> {
    players.iter().copied().min_by(|a, b| {
        let da = (a[0] - at[0]).powi(2) + (a[1] - at[1]).powi(2);
        let db = (b[0] - at[0]).powi(2) + (b[1] - at[1]).powi(2);
        da.total_cmp(&db)
    })
}

/// One server frame. Exclusive: the frame is one ordered pass over slots.
pub fn run_frame(world: &mut World) {
    let time = {
        let mut t = world.resource_mut::<LevelTime>();
        t.0 += FRAME_MS;
        t.0
    };
    world.resource_mut::<SlotPool<GEntities>>().set_time(time);
    world.resource_mut::<ServerLog>().visits.clear();

    let mut players = Vec::new();
    for slot in 0..MAX_CLIENTS {
        let pool = world.resource::<SlotPool<GEntities>>();
        if let Some(e) = pool.get(slot) {
            players.push(world.get::<GEnt>(e).unwrap().origin);
        }
    }

    // Spawn waves: zombies arrive in bursts until the pool is full (unless
    // a script runs the level).
    let burst = if world.contains_resource::<ScriptedLevel>() {
        0
    } else {
        12 + world.resource_mut::<ServerRng>().next(24)
    };
    for _ in 0..burst {
        let (x, z, health) = {
            let mut rng = world.resource_mut::<ServerRng>();
            let x = rng.next(200) as f32 - 100.0;
            let z = rng.next(200) as f32 - 100.0;
            (x, z, 60 + rng.next(80) as i32)
        };
        spawn(
            world,
            GEnt {
                kind: Kind::Zombie,
                origin: [x, z],
                health,
                next_think: time,
                spawned_at: time,
            },
        );
    }

    let mut slot = 0;
    while slot < CAPACITY {
        let Some(entity) = world.resource::<SlotPool<GEntities>>().get(slot) else {
            slot += 1;
            continue;
        };
        world.resource_mut::<ServerLog>().visits.push(slot);
        let mut ent = *world.get::<GEnt>(entity).unwrap();
        let mut free = false;
        match ent.kind {
            Kind::Player => {
                let a = (time as f32 / 1000.0) + slot as f32;
                ent.origin = [a.cos() * 30.0, a.sin() * 30.0];
                if time >= ent.next_think {
                    ent.next_think = time + 300;
                    spawn(
                        world,
                        GEnt {
                            kind: Kind::Grenade,
                            origin: ent.origin,
                            health: 0,
                            next_think: time + 1500,
                            spawned_at: time,
                        },
                    );
                }
            }
            Kind::Zombie => {
                if let Some(p) = nearest_player(&players, ent.origin) {
                    for (o, target) in ent.origin.iter_mut().zip(p) {
                        *o += (target - *o).clamp(-0.4, 0.4);
                    }
                }
                ent.health -= 1;
                free = ent.health <= 0;
                if free && world.resource_mut::<ServerRng>().next(4) == 0 {
                    spawn(
                        world,
                        GEnt {
                            kind: Kind::Pickup,
                            origin: ent.origin,
                            health: 0,
                            next_think: time + 3000,
                            spawned_at: time,
                        },
                    );
                }
            }
            Kind::Grenade => {
                if time >= ent.next_think {
                    // Explode: damage zombies in later and earlier slots.
                    let center = ent.origin;
                    let targets: Vec<Entity> = world
                        .resource::<SlotPool<GEntities>>()
                        .iter()
                        .map(|(_, e)| e)
                        .collect();
                    for t in targets {
                        let mut g = world.get_mut::<GEnt>(t).unwrap();
                        let d =
                            (g.origin[0] - center[0]).powi(2) + (g.origin[1] - center[1]).powi(2);
                        if g.kind == Kind::Zombie && d < 64.0 {
                            g.health -= 40;
                        }
                    }
                    free = true;
                }
            }
            Kind::Pickup => free = time >= ent.next_think,
        }
        if free {
            world.despawn(entity);
        } else {
            *world.get_mut::<GEnt>(entity).unwrap() = ent;
        }
        slot += 1;
    }

    // Snapshot: every live slot in order.
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    let mut eat = |bytes: &[u8]| {
        for b in bytes {
            hash = (hash ^ u64::from(*b)).wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    eat(&time.to_le_bytes());
    let pool = world.resource::<SlotPool<GEntities>>();
    let live = pool.len();
    for (slot, e) in pool.iter() {
        let g = world.get::<GEnt>(e).unwrap();
        eat(&slot.to_le_bytes());
        eat(&[g.kind as u8]);
        for v in g.origin {
            eat(&((v * 8.0).round() as i32).to_le_bytes());
        }
        eat(&g.health.to_le_bytes());
    }
    let mut log = world.resource_mut::<ServerLog>();
    log.snapshots.push(SnapshotRecord { time, live, hash });
    log.peak = log.peak.max(live);
}

/// The server app: clients in slots 0..`clients`.
pub fn server_app(seed: u64, clients: u32) -> App {
    let mut app = App::new();
    app.insert_resource(SlotPool::<GEntities>::new(
        CAPACITY,
        SlotPolicy {
            first_dynamic: MAX_CLIENTS,
            reuse_delay: 1000,
            delay_after: 2000,
        },
    ))
    .insert_resource(ServerRng(seed))
    .init_resource::<LevelTime>()
    .init_resource::<ServerLog>()
    .set_schedule_mode(FixedTick, ScheduleMode::Ordered)
    .add_systems(FixedTick, run_frame);
    app.set_clock(Clock::new(1000.0 / FRAME_MS as f64, 1));
    for c in 0..clients {
        spawn_at_slot::<GEntities>(
            app.world_mut(),
            c,
            GEnt {
                kind: Kind::Player,
                origin: [0.0, 0.0],
                health: 100,
                next_think: u64::from(c) * 75,
                spawned_at: 0,
            },
        )
        .expect("client slot");
    }
    app
}

/// Present when a script spawns the level's entities instead of the
/// built-in waves (a resource).
#[derive(Resource, Debug, Default)]
pub struct ScriptedLevel;

/// The server with a script running the level after each frame, through
/// `quasar-script` (engine Phase 5). `GEnt` is registered for reflection
/// so scripts can read and write its fields.
pub fn scripted_server_app(
    seed: u64,
    clients: u32,
    source: &str,
) -> Result<App, quasar_script::ScriptError> {
    use crate::script::{Program, TinyVm, natives, run_scripts};
    let program = Program::parse(source)?;
    let mut app = server_app(seed, clients);
    let mut registry = quasar_reflect::TypeRegistry::default();
    registry.register_component::<GEnt>();
    app.insert_resource(ScriptedLevel)
        .insert_resource(registry)
        .insert_resource(quasar_script::ScriptHost::new(
            TinyVm::new(program),
            natives(),
        ))
        .add_systems(FixedTick, run_scripts);
    Ok(app)
}

/// Runs `frames` server frames, one per runtime frame.
pub fn run_frames(seed: u64, clients: u32, frames: u64) -> App {
    let mut app = server_app(seed, clients);
    for _ in 0..frames {
        app.frame(Duration::from_millis(FRAME_MS));
    }
    app
}

/// The slot an entity occupies.
pub fn slot_of(world: &World, e: Entity) -> Option<u32> {
    world.get::<Slot<GEntities>>(e).map(|s| s.index())
}
