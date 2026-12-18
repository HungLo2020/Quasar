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
//! Endpoints create no threads: call `update(now_ms)` each tick.
mod endpoint;
mod link;
pub mod replication;
mod tcp;
mod wire;

pub use endpoint::{
    Client, ClientState, Compression, ConnectionId, Encryption, EndpointConfig, Event, Server,
    Stage,
};
pub use link::{Channel, FRAGMENT, LinkStats, MAX_PACKET};
pub use quasar_net::{LinkConditions, MemoryNetwork, MemoryTransport, Transport, UdpTransport};
pub use replication::{
    ApplyStats, Change, Codec, ComponentKind, Decoded, Everyone, Interest, QuasarCodec, Registry,
    Replica, Replicate, ReplicateError, ReplicationClient, ReplicationPriority, ReplicationServer,
    Value, ViewStats,
};
pub use tcp::{TcpClientTransport, TcpServerTransport};
pub use wire::{Reader, Writer};
