//! A game that keeps its own loop and storage and uses parts of Quasar.
//!
//! The game keeps its own loop ([`run`]) and its own storage: a 64-slot
//! [`Gentities`] array reused lowest-free-slot first (Black Ops'
//! `G_Spawn`), and a [`ChunkTable`] loaded around the player by the game's
//! old streaming code. Each loop iteration runs the legacy frame and then
//! one runtime frame (`App::frame`).
//!
//! [`Streaming`] lets `quasar-world` stream the same chunks around the player; [`streaming_matches`] compares the two, as one does
//! while moving a game over to the engine's streaming.

use quasar_runtime::prelude::*;
use quasar_world::{Cell, Neighborhood, StreamConfig, Streamer, TicketId, TicketKind};
use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

pub const SLOTS: usize = 64;
pub const CHUNK: f32 = 16.0;
pub const VIEW: i32 = 2;
const LOAD_LEVEL: u32 = 33;
pub const FRAME: Duration = Duration::from_millis(50);

/// One game entity record.
#[derive(Debug, Clone, PartialEq)]
pub struct Gentity {
    pub classname: String,
    pub origin: [f32; 3],
    pub health: i32,
    pub spawned_at: u64,
}

/// The game's entity array: slot order is iteration order.
#[derive(Resource, Debug, Clone, PartialEq)]
pub struct Gentities {
    pub slots: Vec<Option<Gentity>>,
}

impl Default for Gentities {
    fn default() -> Self {
        Self {
            slots: vec![None; SLOTS],
        }
    }
}

impl Gentities {
    /// `G_Spawn`: the lowest free slot.
    pub fn spawn(&mut self, e: Gentity) -> Option<usize> {
        let slot = self.slots.iter().position(Option::is_none)?;
        self.slots[slot] = Some(e);
        Some(slot)
    }
}

/// One loaded chunk in the game's old table.
#[derive(Debug, Clone, PartialEq)]
pub struct ChunkRecord {
    pub loaded_at: u64,
    pub seed: u32,
}

/// The game's chunk table, keyed by column.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct ChunkTable {
    pub chunks: BTreeMap<(i32, i32), ChunkRecord>,
}

/// Whether the engine streams exactly the chunks that the game has loaded.
pub fn streaming_matches(world: &World) -> bool {
    let streamer = &world.resource::<Streaming>().streamer;
    let streamed: BTreeSet<Cell> = streamer.resident().map(|(cell, _)| cell).collect();
    let chunks = world.resource::<ChunkTable>().chunks.keys();
    streamed == chunks.map(|(x, z)| Cell::column(*x, *z)).collect()
}

/// The game's own clock.
#[derive(Resource, Debug, Default)]
pub struct LegacyTime(pub u64);

/// The engine's streaming, with a ticket where the player is.
#[derive(Resource)]
pub struct Streaming {
    pub streamer: Streamer,
    player: TicketId,
}

impl Default for Streaming {
    fn default() -> Self {
        let config = StreamConfig::new(Neighborhood::Columns, LOAD_LEVEL, 7);
        let mut streamer = Streamer::new(config);
        let start = Cell::column(0, 0);
        let player = streamer.add_source(TicketKind::new("player"), start, VIEW as u32);
        Self { streamer, player }
    }
}

/// The legacy frame: the game's own update, before the runtime frame.
pub fn legacy_frame(world: &mut World) {
    let time = {
        let mut t = world.resource_mut::<LegacyTime>();
        t.0 += 1;
        t.0
    };
    let mut ents = world.resource_mut::<Gentities>();
    // Slot order, as the original's G_RunFrame.
    let player = ents.slots[0].as_ref().map(|p| p.origin).unwrap_or_default();
    for (slot, entry) in ents.slots.iter_mut().enumerate().take(SLOTS) {
        let Some(e) = entry.as_mut() else {
            continue;
        };
        if slot == 0 {
            // The player walks east and slowly south.
            e.origin[0] += 0.8;
            e.origin[2] += 0.3;
            continue;
        }
        for axis in [0, 2] {
            let d = player[axis] - e.origin[axis];
            e.origin[axis] += d.clamp(-0.5, 0.5);
        }
        e.health -= 7;
        if e.health <= 0 {
            *entry = None;
        }
    }
    if time % 10 == 0 {
        let origin = [player[0] + 20.0, 0.0, player[2] - 10.0];
        ents.spawn(Gentity {
            classname: "actor_zombie".into(),
            origin,
            health: 100,
            spawned_at: time,
        });
    }
    let player = ents.slots[0].as_ref().map(|p| p.origin).unwrap_or_default();
    // The old streaming: columns within VIEW of the player's column.
    let (px, pz) = (
        (player[0] / CHUNK).floor() as i32,
        (player[2] / CHUNK).floor() as i32,
    );
    let mut table = world.resource_mut::<ChunkTable>();
    table
        .chunks
        .retain(|(x, z), _| (x - px).abs() <= VIEW && (z - pz).abs() <= VIEW);
    for x in px - VIEW..=px + VIEW {
        for z in pz - VIEW..=pz + VIEW {
            table.chunks.entry((x, z)).or_insert(ChunkRecord {
                loaded_at: time,
                seed: (x as u32).wrapping_mul(73_856_093) ^ (z as u32).wrapping_mul(19_349_663),
            });
        }
    }
}

/// Keeps the ticket at the legacy player (the first migrated system).
fn follow_player(ents: Res<Gentities>, clock: Res<Clock>, mut streaming: ResMut<Streaming>) {
    let Streaming { streamer, player } = &mut *streaming;
    if let Some(p) = ents.slots[0].as_ref() {
        let cell = Cell::containing(p.origin.map(f64::from), CHUNK.into(), Neighborhood::Columns);
        let level = streamer.config().source_level(VIEW as u32);
        streamer.move_ticket(*player, cell, level);
    }
    streamer.update(clock.tick());
}

/// Builds the runtime app the legacy loop drives.
pub fn build_app() -> App {
    let mut app = App::new();
    app.init_resource::<Streaming>()
        .init_resource::<Gentities>()
        .init_resource::<ChunkTable>()
        .init_resource::<LegacyTime>()
        .add_systems(PreTick, follow_player);
    app.world_mut().resource_mut::<Gentities>().spawn(Gentity {
        classname: "player".into(),
        origin: [0.0, 0.0, 0.0],
        health: 100,
        spawned_at: 0,
    });
    app
}

/// The game's own loop: legacy frame, then one runtime frame.
pub fn run(app: &mut App, frames: u64) {
    for _ in 0..frames {
        legacy_frame(app.world_mut());
        app.frame(FRAME);
    }
}
