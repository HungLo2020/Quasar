//! Client/server networking for the Quasar engine layer.
//!
//! * Endpoints ([`Server`], [`Client`]) over any `quasar_net::Transport`:
//!   UDP, TCP (`TcpServerTransport`, `TcpClientTransport`, feature
//!   `streams`) or the in-memory network with simulated latency, jitter, loss and duplication
//!   (`quasar_net::MemoryNetwork`). A handshake checks the protocol version;
//!   connections move through [`Stage`]s (login, configuration, play) in
//!   order with their messages; channels are reliable-ordered (sent in
//!   parts, no faster than the line takes them, and resent) or unreliable. Compression and encryption hooks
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
//! * Byte-stream connections (`stream`, feature `streams`): the plumbing under a game's own
//!   wire protocol (game-defined framing, stages, stream ciphers and packet
//!   transforms, with no engine handshake or keepalive), for speaking an
//!   existing protocol byte for byte.
//!
//! * Connections on their own thread (`StreamDriver`, feature `streams`),
//!   and sleeping until a connection can go on (`StreamConnection::wait`,
//!   `Waker`).
//!
//! Only `StreamDriver` creates a thread. For the rest, call
//! `update(now_ms)` each tick.
#[cfg(feature = "streams")]
mod connection;
#[cfg(feature = "streams")]
mod driver;
mod endpoint;
pub mod lagcomp;
mod link;
mod listen;
pub mod prediction;
pub mod replication;
#[cfg(feature = "streams")]
pub mod stream;
#[cfg(feature = "streams")]
mod tcp;
#[cfg(feature = "streams")]
mod wait;
mod wire;

#[cfg(feature = "streams")]
pub use connection::Connection;
#[cfg(feature = "streams")]
pub use driver::{DriverConfig, StreamDriver};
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
#[cfg(feature = "streams")]
pub use stream::{
    ByteStream, Frame, Framing, LengthPrefix, LengthPrefixed, MemoryConnector, MemoryListener,
    MemoryStream, PacketLink, PacketLinkConfig, PacketTransform, StreamCipher, StreamConfig,
    StreamConnection, StreamError, StreamErrorKind, StreamEvent, StreamListener, StreamServer,
    StreamStats, memory_stream_pair, packet_link_pair,
};
#[cfg(feature = "streams")]
pub use tcp::{TcpClientTransport, TcpServerTransport};
#[cfg(feature = "streams")]
pub use wait::{Teller, WaitStream, Waiter, Waker, Woken};
pub use wire::{Reader, Writer};
