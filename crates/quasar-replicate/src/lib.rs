//! Client/server networking for the Quasar engine layer.
//!
//! * Endpoints ([`Server`], [`Client`]) over any `quasar_net::Transport`:
//!   UDP, TCP (`TcpServerTransport`, `TcpClientTransport`, feature
//!   `streams`) or the in-memory network with simulated latency, jitter, loss and duplication
//!   (`quasar_net::MemoryNetwork`). A handshake checks the protocol version;
//!   connections move through [`Stage`]s (login, configuration, play) in
//!   order with their messages; channels are reliable-ordered (sent in
//!   parts, no faster than the line takes them, and resent) or unreliable. A game can plug in compression
//!   ([`Compression`]) and a cipher from a library ([`Encryption`]; Quasar
//!   has none of its own). [`LinkStats`] reports round trip, resends and
//!   bandwidth.
//!
//! * Things that move ([`moves`], [`follow`], [`Known`]): the host tells each
//!   player where the things near them moved to, in few bytes, and there
//!   they follow smoothly, however late or lost the news are.
//!
//! * One's own player ([`prediction`]): moves at once, and is put right if
//!   the host saw it otherwise, exactly ([`Prediction`]) or in small steps
//!   ([`SmoothPrediction`]). The host takes one input a tick out of an
//!   [`InputLine`].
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
pub mod follow;
mod known;
pub mod lagcomp;
mod link;
mod listen;
pub mod moves;
pub mod prediction;
#[cfg(feature = "streams")]
pub mod stream;
#[cfg(feature = "streams")]
mod tcp;
#[cfg(feature = "streams")]
mod wait;

#[cfg(feature = "streams")]
pub use connection::Connection;
#[cfg(feature = "streams")]
pub use driver::{DriverConfig, StreamDriver};
pub use endpoint::{
    Client, ClientState, Compression, ConnectionId, Encryption, EndpointConfig, Event, MAX_TAG,
    Server, Stage,
};
pub use follow::{Followed, Following, HostClock};
pub use known::{Known, Look};
pub use lagcomp::{Hitbox, HitboxHistory, RewindHit, view_time};
pub use link::{Channel, FRAGMENT, LinkStats, MAX_PACKET};
pub use listen::ListenLink;
pub use moves::{Inputs, Moved, MovedFrom, Moves, Place};
pub use prediction::{
    Correction, InputLine, Prediction, PredictionModel, PredictionStats, Reconcile,
    SmoothPrediction,
};
pub use quasar_net::{
    LinkConditions, MemoryNetwork, MemoryTransport, Reader, Transport, UdpTransport, Writer,
};
#[cfg(feature = "tls")]
pub use quasar_tls as tls;
#[cfg(feature = "tls")]
pub use stream::TlsListener;
#[cfg(feature = "websocket")]
pub use stream::websocket;
#[cfg(feature = "streams")]
pub use stream::{
    ByteStream, Frame, Framing, LengthPrefix, LengthPrefixed, MemoryConnector, MemoryListener,
    MemoryStream, PacketLink, PacketLinkConfig, PacketTransform, StreamCipher, StreamConfig,
    StreamConnection, StreamError, StreamErrorKind, StreamEvent, StreamListener, StreamServer,
    StreamStats, connect_tcp, memory_stream_pair, packet_link_pair,
};
#[cfg(feature = "streams")]
pub use tcp::{TcpClientTransport, TcpServerTransport};
#[cfg(feature = "streams")]
pub use wait::{Teller, WaitListener, WaitStream, Waiter, Waker, Woken};
