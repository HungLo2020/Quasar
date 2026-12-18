//! Transitional bridges: let a game move onto the engine layer one
//! subsystem at a time.
//!
//! A game that migrates keeps its old storage (MattMC's chunk table and
//! `Ent` records, Black Ops' `gentity` array) for a while. Put that storage
//! in a resource, implement [`LegacyStore`] for it and register it with
//! [`BridgeExt::add_legacy_store`]; engine tools then see it through the
//! remote-control API:
//!
//! * `legacy.stores`: every store with its record count;
//! * `legacy.keys` `{"store", "offset"?, "limit"?}`: record keys in the
//!   game's own order (slot order for entity pools);
//! * `legacy.get` `{"store", "key"}`: one record as JSON;
//! * `legacy.set` `{"store", "key", "path", "value"}`: change a field;
//! * `legacy.cells` `{"store"}`: the streaming cells a store has resident;
//! * `legacy.audit` `{"store", "level"}`: compares those cells with what
//!   `quasar-world` streaming has resident in a level (verify mode while
//!   streaming migrates).
//!
//! Host-driven games keep their own loop and call `App::frame` once per
//! iteration (see `examples/host-driven`). This crate is removed when the
//! migrations finish.

use quasar_ecs::prelude::*;
use quasar_runtime::App;
use quasar_tools::RemoteExt;
use quasar_world::{Cell, LevelId, WorldStreams};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

/// Storage a game still owns outside the ECS, viewed as JSON records.
pub trait LegacyStore: Resource<Mutability = quasar_ecs::component::Mutable> {
    /// Name used by tools (`gentities`, `chunks`).
    const NAME: &'static str;
    /// Record keys in the game's own order.
    fn keys(&self) -> Vec<Value>;
    /// One record, if the key exists.
    fn record(&self, key: &Value) -> Option<Value>;
    /// Changes a field of a record (`path` like `origin.0`). Read-only by
    /// default.
    fn set_field(&mut self, key: &Value, path: &str, value: Value) -> Result<(), String> {
        let _ = (key, path, value);
        Err(format!("{} is read-only", Self::NAME))
    }
    /// Streaming cells this store has resident (chunk tables), if it has
    /// any.
    fn resident_cells(&self) -> Option<Vec<Cell>> {
        None
    }
}

type KeysFn = fn(&World) -> Option<Vec<Value>>;
type RecordFn = fn(&World, &Value) -> Option<Option<Value>>;
type SetFn = fn(&mut World, &Value, &str, Value) -> Option<Result<(), String>>;
type CellsFn = fn(&World) -> Option<Option<Vec<Cell>>>;

#[derive(Clone, Copy)]
struct StoreFns {
    keys: KeysFn,
    record: RecordFn,
    set: SetFn,
    cells: CellsFn,
}

/// The registered legacy stores.
#[derive(Resource, Default)]
pub struct LegacyStores {
    stores: BTreeMap<&'static str, StoreFns>,
}

impl LegacyStores {
    /// Store names, sorted.
    pub fn names(&self) -> Vec<&'static str> {
        self.stores.keys().copied().collect()
    }
}

fn keys_of<R: LegacyStore>(w: &World) -> Option<Vec<Value>> {
    w.get_resource::<R>().map(R::keys)
}
fn record_of<R: LegacyStore>(w: &World, key: &Value) -> Option<Option<Value>> {
    w.get_resource::<R>().map(|r| r.record(key))
}
fn set_of<R: LegacyStore>(
    w: &mut World,
    key: &Value,
    path: &str,
    value: Value,
) -> Option<Result<(), String>> {
    w.get_resource_mut::<R>()
        .map(|mut r| r.set_field(key, path, value))
}
fn cells_of<R: LegacyStore>(w: &World) -> Option<Option<Vec<Cell>>> {
    w.get_resource::<R>().map(R::resident_cells)
}

/// Cells one side has that the other lacks.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Audit {
    /// Resident in `quasar-world` streaming but not in the legacy store.
    pub missing: Vec<Cell>,
    /// Resident in the legacy store but not in streaming.
    pub extra: Vec<Cell>,
}

impl Audit {
    pub fn matches(&self) -> bool {
        self.missing.is_empty() && self.extra.is_empty()
    }
}

/// Compares a legacy store's resident cells with a streaming level's.
pub fn audit(legacy: &[Cell], streamer: &quasar_world::Streamer) -> Audit {
    let legacy: BTreeSet<Cell> = legacy.iter().copied().collect();
    let streamed: BTreeSet<Cell> = streamer.resident().map(|(c, _)| c).collect();
    Audit {
        missing: streamed.difference(&legacy).copied().collect(),
        extra: legacy.difference(&streamed).copied().collect(),
    }
}

/// Registration on [`App`].
pub trait BridgeExt {
    /// Exposes a legacy store to tools (registers the `legacy.*` remote
    /// queries on first use). The resource itself is the game's.
    fn add_legacy_store<R: LegacyStore>(&mut self) -> &mut Self;
}

impl BridgeExt for App {
    fn add_legacy_store<R: LegacyStore>(&mut self) -> &mut Self {
        let first = self.world().get_resource::<LegacyStores>().is_none();
        if first {
            self.init_resource::<LegacyStores>();
            register_queries(self);
        }
        self.world_mut()
            .resource_mut::<LegacyStores>()
            .stores
            .insert(
                R::NAME,
                StoreFns {
                    keys: keys_of::<R>,
                    record: record_of::<R>,
                    set: set_of::<R>,
                    cells: cells_of::<R>,
                },
            );
        self
    }
}

fn store(world: &World, args: &Value) -> Result<(&'static str, StoreFns), String> {
    let name = args
        .get("store")
        .and_then(Value::as_str)
        .ok_or("missing 'store'")?;
    let stores = world.resource::<LegacyStores>();
    stores
        .stores
        .get_key_value(name)
        .map(|(n, f)| (*n, *f))
        .ok_or_else(|| format!("no legacy store {name:?} (have {:?})", stores.names()))
}

fn gone(name: &str) -> String {
    format!("legacy store {name:?} has no resource")
}

fn cells_json(cells: &[Cell]) -> Value {
    Value::Array(cells.iter().map(|c| json!([c.x, c.y, c.z])).collect())
}

fn register_queries(app: &mut App) {
    app.add_remote_query("legacy.stores", |world, _| {
        let stores = world.resource::<LegacyStores>();
        let list: Vec<Value> = stores
            .stores
            .iter()
            .map(|(name, f)| {
                json!({
                    "name": name,
                    "records": (f.keys)(world).map(|k| k.len()),
                })
            })
            .collect();
        Ok(Value::Array(list))
    })
    .add_remote_query("legacy.keys", |world, args| {
        let (name, f) = store(world, args)?;
        let keys = (f.keys)(world).ok_or_else(|| gone(name))?;
        let offset = args.get("offset").and_then(Value::as_u64).unwrap_or(0) as usize;
        let limit = args
            .get("limit")
            .and_then(Value::as_u64)
            .map_or(usize::MAX, |l| l as usize);
        Ok(json!({
            "total": keys.len(),
            "keys": keys.into_iter().skip(offset).take(limit).collect::<Vec<_>>(),
        }))
    })
    .add_remote_query("legacy.get", |world, args| {
        let (name, f) = store(world, args)?;
        let key = args.get("key").ok_or("missing 'key'")?;
        (f.record)(world, key)
            .ok_or_else(|| gone(name))?
            .ok_or_else(|| format!("{name} has no record {key}"))
    })
    .add_remote_query("legacy.set", |world, args| {
        let (name, f) = store(world, args)?;
        let key = args.get("key").ok_or("missing 'key'")?;
        let path = args
            .get("path")
            .and_then(Value::as_str)
            .ok_or("missing 'path'")?;
        let value = args.get("value").cloned().ok_or("missing 'value'")?;
        (f.set)(world, key, path, value).ok_or_else(|| gone(name))??;
        (f.record)(world, key)
            .flatten()
            .ok_or_else(|| format!("{name} has no record {key}"))
    })
    .add_remote_query("legacy.cells", |world, args| {
        let (name, f) = store(world, args)?;
        let cells = (f.cells)(world)
            .ok_or_else(|| gone(name))?
            .ok_or_else(|| format!("{name} has no streaming cells"))?;
        Ok(cells_json(&cells))
    })
    .add_remote_query("legacy.audit", |world, args| {
        let (name, f) = store(world, args)?;
        let cells = (f.cells)(world)
            .ok_or_else(|| gone(name))?
            .ok_or_else(|| format!("{name} has no streaming cells"))?;
        let streams = world
            .get_resource::<WorldStreams>()
            .ok_or("no quasar-world streaming in this app")?;
        let level = match args.get("level") {
            Some(Value::String(n)) => streams.levels().id(n),
            Some(v) => v.as_u64().map(|i| LevelId(i as u32)),
            None => Some(LevelId(0)),
        }
        .ok_or("unknown level")?;
        let streamer = streams.streamer(level).ok_or("unknown level")?;
        let a = audit(&cells, streamer);
        Ok(json!({
            "matches": a.matches(),
            "missing": cells_json(&a.missing),
            "extra": cells_json(&a.extra),
        }))
    });
}

/// Sets a field of any serde record by path (`origin.0`, `flags`), for
/// [`LegacyStore::set_field`] implementations.
pub fn set_by_path<T: Serialize + DeserializeOwned>(
    record: &mut T,
    path: &str,
    value: Value,
) -> Result<(), String> {
    let mut tree = serde_json::to_value(&*record).map_err(|e| e.to_string())?;
    let mut at = &mut tree;
    for part in path.split('.').filter(|p| !p.is_empty()) {
        at = match at {
            Value::Object(map) => map
                .get_mut(part)
                .ok_or_else(|| format!("no field {part:?}"))?,
            Value::Array(items) => {
                let i: usize = part.parse().map_err(|_| format!("bad index {part:?}"))?;
                items
                    .get_mut(i)
                    .ok_or_else(|| format!("index {i} out of range"))?
            }
            _ => return Err(format!("cannot descend into {part:?}")),
        };
    }
    *at = value;
    *record = serde_json::from_value(tree).map_err(|e| e.to_string())?;
    Ok(())
}
