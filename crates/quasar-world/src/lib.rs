//! Quasar's shared world model.
//!
//! * [`cell`]: cells, neighborhoods and level (dimension) numbers.
//! * [`graph`]: tickets and level-based distance propagation (player,
//!   forced and expiring tickets; games map levels to their own statuses),
//!   immediate or deferred with a work budget, plus an ordered write log.
//! * [`stream`]: deterministic load and unload plans under per-update,
//!   in-flight and memory budgets, with level-to-status ladders.
//! * [`store`]: cell codecs and stores (memory, directory) for save and load.
//! * [`region`]: a packed store with many cells per container file.
//! * [`worker`]: background IO for any store (coalesced writes,
//!   read-your-writes, flush).

pub mod cell;
pub mod graph;
pub mod region;
pub mod store;
pub mod stream;
pub mod worker;

pub use cell::{Cell, LevelId, Neighborhood};
pub use graph::{DistanceGraph, LevelChange, Ticket, TicketId, TicketKind, UpdateMode};
pub use region::{RegionShape, RegionStore};
pub use store::{
    CellCodec, CellStore, DirStore, JsonCodec, MemoryStore, Persistence, StoreError, sync_dir,
    write_atomic,
};
pub use stream::{
    Budget, Residency, StatusLadder, StreamConfig, StreamPlan, StreamStats, Streamer,
};
pub use worker::{LoadHandle, Loaded, StoreWorker, WorkerOptions, WorkerStats};
