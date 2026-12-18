//! Client/server networking for the Quasar engine layer.
//!
//! * Endpoints ([`Server`], [`Client`]) over any `quasar_net::Transport`:
//!   UDP, TCP ([`TcpServerTransport`], [`TcpClientTransport`]) or the
//!   in-memory network with simulated latency, jitter, loss and duplication
//!   (`quasar_net::MemoryNetwork`). A handshake checks the protocol version;
//!   connections move through [`Stage`]s (login, configuration, play) in
//!   order with their messages; channels are reliable-ordered (any size,
//!   fragmented and resent) or unreliable. Compression and encryption hooks
//!   wrap packet bodies; [`LinkStats`] reports round trip, resends and
//!   bandwidth.
//!
//! * Replication ([`ReplicationServer`], [`ReplicationClient`]): entities
//!   marked [`Replicate`] with registered components go to each client that
//!   finds them relevant ([`Interest`]), as deltas within a byte budget, in
//!   priority order, through a pluggable [`Codec`].
//!
//! * Prediction ([`Prediction`], [`InputQueue`]): clients apply inputs
//!   locally and rewind and replay when the server disagrees; servers take
//!   one buffered input per tick.
//!
//! * Lag compensation ([`HitboxHistory`]): hit checks against hitboxes as
//!   they were at the shooter's view time.
//!
//! * Listen mode ([`ListenLink`]): server and local client in one process
//!   over an in-memory link, with the same code as a dedicated server.
//!
//! Endpoints create no threads: call `update(now_ms)` each tick.
mod endpoint;
pub mod lagcomp;
mod link;
mod listen;
pub mod prediction;
pub mod replication;
mod tcp;
mod wire;

pub use endpoint::{
    Client, ClientState, Compression, ConnectionId, Encryption, EndpointConfig, Event, Server,
    Stage,
};
pub use lagcomp::{Hitbox, HitboxHistory, RewindHit, view_time};
pub use link::{Channel, FRAGMENT, LinkStats, MAX_PACKET};
pub use listen::ListenLink;
pub use prediction::{
    InputQueue, InputStats, Prediction, PredictionModel, PredictionStats, Reconcile,
};
pub use quasar_net::{LinkConditions, MemoryNetwork, MemoryTransport, Transport, UdpTransport};
pub use replication::{
    ApplyStats, Change, Codec, ComponentKind, Decoded, Everyone, Interest, QuasarCodec, Registry,
    Replica, Replicate, ReplicateError, ReplicationClient, ReplicationPriority, ReplicationServer,
    Value, ViewStats,
};
pub use tcp::{TcpClientTransport, TcpServerTransport};
pub use wire::{Reader, Writer};
