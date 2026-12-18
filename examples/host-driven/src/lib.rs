//! A legacy-style game migrating onto Quasar one subsystem at a time.
//!
//! The game keeps its own loop ([`run`]) and its own storage: a 64-slot
//! [`Gentities`] array reused lowest-free-slot first (Black Ops'
//! `G_Spawn`), and a [`ChunkTable`] loaded around the player by the game's
//! old streaming code. Each loop iteration runs the legacy frame and then
//! one runtime frame (`App::frame`).
//!
//! What has migrated: `quasar-world` streaming runs alongside in verify
//! mode (a `StreamingSource` mirrors the player), and the remote-control
//! API exposes both legacy stores (`legacy.*` queries) so the inspector,
//! scripts and agents can read and edit them; `legacy.audit` checks the
//! engine's streaming against the chunk table.

use quasar_bridge::{BridgeExt, LegacyStore, set_by_path};
use quasar_components::{ComponentsPlugin, Transform};
use quasar_runtime::prelude::*;
use quasar_tools::RemoteControlPlugin;
use quasar_world::{
    Cell, LevelDesc, LevelId, Neighborhood, StreamConfig, StreamingSource, WorldPlugin,
    WorldStreams,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::time::Duration;

pub const SLOTS: usize = 64;
pub const CHUNK: f32 = 16.0;
pub const VIEW: i32 = 2;
pub const FRAME: Duration = Duration::from_millis(50);

/// One game entity record.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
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

fn slot_key(key: &Value) -> Result<usize, String> {
    key.as_u64()
        .map(|k| k as usize)
        .filter(|k| *k < SLOTS)
        .ok_or_else(|| format!("slot must be 0..{SLOTS}"))
}

impl LegacyStore for Gentities {
    const NAME: &'static str = "gentities";

    fn keys(&self) -> Vec<Value> {
        self.slots
            .iter()
            .enumerate()
            .filter(|(_, s)| s.is_some())
            .map(|(i, _)| json!(i))
            .collect()
    }

    fn record(&self, key: &Value) -> Option<Value> {
        let slot = slot_key(key).ok()?;
        self.slots[slot]
            .as_ref()
            .map(|e| serde_json::to_value(e).expect("gentity serializes"))
    }

    fn set_field(&mut self, key: &Value, path: &str, value: Value) -> Result<(), String> {
        let slot = slot_key(key)?;
        let e = self.slots[slot]
            .as_mut()
            .ok_or_else(|| format!("slot {slot} is free"))?;
        set_by_path(e, path, value)
    }
}

/// One loaded chunk in the game's old table.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChunkRecord {
    pub loaded_at: u64,
    pub seed: u32,
}

/// The game's chunk table, keyed by column.
#[derive(Resource, Debug, Clone, Default, PartialEq)]
pub struct ChunkTable {
    pub chunks: BTreeMap<(i32, i32), ChunkRecord>,
}

fn column_key(key: &Value) -> Option<(i32, i32)> {
    let a = key.as_array()?;
    Some((a.first()?.as_i64()? as i32, a.get(1)?.as_i64()? as i32))
}

impl LegacyStore for ChunkTable {
    const NAME: &'static str = "chunks";

    fn keys(&self) -> Vec<Value> {
        self.chunks.keys().map(|(x, z)| json!([x, z])).collect()
    }

    fn record(&self, key: &Value) -> Option<Value> {
        let rec = self.chunks.get(&column_key(key)?)?;
        Some(serde_json::to_value(rec).expect("chunk serializes"))
    }

    fn resident_cells(&self) -> Option<Vec<Cell>> {
        Some(
            self.chunks
                .keys()
                .map(|(x, z)| Cell::column(*x, *z))
                .collect(),
        )
    }
}

/// The game's own clock.
#[derive(Resource, Debug, Default)]
pub struct LegacyTime(pub u64);

/// The ECS entity mirroring the player for engine streaming.
#[derive(Component)]
pub struct PlayerMirror;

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

/// Copies the legacy player into the mirror's transform (the first
/// migrated system; runs before ticks).
fn mirror_player(ents: Res<Gentities>, mut mirror: Query<&mut Transform, With<PlayerMirror>>) {
    let Some(p) = ents.slots[0].as_ref() else {
        return;
    };
    for mut t in &mut mirror {
        t.translation = p.origin.into();
    }
}

/// Builds the runtime app the legacy loop drives. `remote` listens for
/// tools on a local address.
pub fn build_app(remote: Option<String>) -> App {
    let mut app = App::new();
    app.add_plugins((
        ComponentsPlugin::default(),
        WorldPlugin,
        RemoteControlPlugin {
            listen: remote,
            stdio: false,
        },
    ))
    .init_resource::<Gentities>()
    .init_resource::<ChunkTable>()
    .init_resource::<LegacyTime>()
    .add_legacy_store::<Gentities>()
    .add_legacy_store::<ChunkTable>()
    .add_systems(PreTick, mirror_player);
    let level = app.world_mut().resource_mut::<WorldStreams>().add_level(
        LevelDesc::new("overworld", CHUNK as f64, Neighborhood::Columns),
        StreamConfig {
            neighborhood: Neighborhood::Columns,
            max_level: 40,
            load_level: 33,
            budget: Default::default(),
        },
    );
    app.world_mut().resource_mut::<Gentities>().spawn(Gentity {
        classname: "player".into(),
        origin: [0.0, 0.0, 0.0],
        health: 100,
        spawned_at: 0,
    });
    app.world_mut().spawn((
        PlayerMirror,
        Transform::default(),
        StreamingSource {
            level,
            radius: VIEW as u32,
        },
    ));
    app
}

pub const OVERWORLD: LevelId = LevelId(0);

/// The game's own loop: legacy frame, then one runtime frame.
pub fn run(app: &mut App, frames: u64) {
    for _ in 0..frames {
        legacy_frame(app.world_mut());
        app.frame(FRAME);
    }
}
