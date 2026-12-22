//! Quasar's shared world model.
//!
//! * [`cell`]: cells, neighborhoods and the level (dimension) registry.
//! * [`graph`]: tickets and level-based distance propagation (player,
//!   forced and expiring tickets; games map levels to their own statuses),
//!   immediate or deferred with a work budget, plus an ordered write log.
//! * [`stream`]: deterministic load and unload plans under per-update,
//!   in-flight and memory budgets, with level-to-status ladders.
//! * [`store`]: cell codecs and stores (memory, directory) for save and load.
//! * [`region`]: a packed store with many cells per container file.
//! * [`worker`]: background IO for any store (coalesced writes,
//!   read-your-writes, flush).
//! * `runtime` (feature `runtime`): [`runtime::WorldStreams`]
//!   and [`runtime::StreamingSource`] for quasar-runtime
//!   apps.
//!
//! Everything except the `runtime` module works without the engine layer.

pub mod cell;
pub mod graph;
pub mod region;
#[cfg(feature = "runtime")]
pub mod runtime;
pub mod store;
pub mod stream;
pub mod worker;

pub use cell::{Cell, LevelDesc, LevelId, Levels, Neighborhood};
pub use graph::{DistanceGraph, LevelChange, Ticket, TicketId, TicketKind, UpdateMode};
pub use region::{RegionShape, RegionStore};
#[cfg(feature = "runtime")]
pub use runtime::{SOURCE_TICKET, StreamingSource, WorldPlugin, WorldStreams, update_streaming};
pub use store::{
    CellCodec, CellStore, DirStore, JsonCodec, MemoryStore, Persistence, StoreError, sync_dir,
    write_atomic,
};
pub use stream::{
    Budget, Residency, StatusLadder, StreamConfig, StreamPlan, StreamStats, Streamer,
};
pub use worker::{LoadHandle, Loaded, StoreWorker, WorkerOptions, WorkerStats};
