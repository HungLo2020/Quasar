//! Quasar's shared world model.
//!
//! * [`cell`]: cells, neighborhoods and the level (dimension) registry.
//! * [`graph`]: tickets and level-based distance propagation, the generic
//!   form of Minecraft's chunk ticket system.
//! * [`stream`]: deterministic load and unload plans under per-update,
//!   in-flight and memory budgets, with level-to-status ladders.
//! * [`store`]: cell codecs and stores (memory, directory) for save and load.
//! * `runtime` (feature `runtime`): [`WorldStreams`](runtime::WorldStreams)
//!   and [`StreamingSource`](runtime::StreamingSource) for quasar-runtime
//!   apps.
//!
//! Everything except the `runtime` module works without the engine layer.

pub mod cell;
pub mod graph;
#[cfg(feature = "runtime")]
pub mod runtime;
pub mod store;
pub mod stream;

pub use cell::{Cell, LevelDesc, LevelId, Levels, Neighborhood};
pub use graph::{DistanceGraph, LevelChange, Ticket, TicketId, TicketKind};
#[cfg(feature = "runtime")]
pub use runtime::{SOURCE_TICKET, StreamingSource, WorldPlugin, WorldStreams, update_streaming};
pub use store::{CellCodec, CellStore, DirStore, JsonCodec, MemoryStore, Persistence, StoreError};
pub use stream::{
    Budget, Residency, StatusLadder, StreamConfig, StreamPlan, StreamStats, Streamer,
    minecraft_statuses,
};
