//! Listen mode: a server and its local client in one process, joined by an
//! in-memory link (singleplayer, or a host that also plays).
//!
//! The game code is the same as for a dedicated server and a remote client;
//! only the transport differs. [`ListenLink::new`] makes the pair and
//! [`ListenLink::pump`] advances both endpoints and the link by one step.
//! For a server on its own thread, [`ListenLink::threaded`] makes a pair
//! that each side updates from its own loop.
use std::io;

use quasar_net::{LinkConditions, MemoryNetwork, MemoryTransport};

use crate::{Client, EndpointConfig, Server};

/// The in-memory link between a listen server and its local client.
pub struct ListenLink {
    network: MemoryNetwork,
    now: u64,
    step_ms: u64,
}

impl ListenLink {
    /// A perfect link, a server and a client named `name` that is already
    /// connecting. Each [`pump`](Self::pump) advances the clock `step_ms`.
    pub fn new(
        name: &str,
        config: EndpointConfig,
        step_ms: u64,
    ) -> (Self, Server<MemoryTransport>, Client<MemoryTransport>) {
        Self::with_conditions(name, config, step_ms, LinkConditions::default(), 0)
    }

    /// Like [`new`](Self::new) with simulated latency, loss and
    /// duplication (for testing a game's netcode in one process).
    pub fn with_conditions(
        name: &str,
        config: EndpointConfig,
        step_ms: u64,
        conditions: LinkConditions,
        seed: u64,
    ) -> (Self, Server<MemoryTransport>, Client<MemoryTransport>) {
        let network = MemoryNetwork::new(conditions, seed);
        let server_end = network.endpoint();
        let address = server_end.address();
        let server = Server::new(server_end, config.clone());
        let client = Client::new(network.endpoint(), address, name, config);
        (
            Self {
                network,
                now: 0,
                step_ms: step_ms.max(1),
            },
            server,
            client,
        )
    }

    /// A server and a connecting client named `name` on a perfect in-memory
    /// link with no shared pump, for a listen server on its own thread
    /// (`quasar_runtime::ListenServer`). Each side updates its own endpoint
    /// from its own loop with its own clock in milliseconds; datagrams are
    /// delivered as they are sent.
    pub fn threaded(
        name: &str,
        config: EndpointConfig,
    ) -> (Server<MemoryTransport>, Client<MemoryTransport>) {
        let network = MemoryNetwork::new(LinkConditions::default(), 0);
        let server_end = network.endpoint();
        let address = server_end.address();
        let server = Server::new(server_end, config.clone());
        let client = Client::new(network.endpoint(), address, name, config);
        (server, client)
    }

    /// Another local client (split screen, or test bots in one process).
    pub fn add_client(
        &self,
        server: &Server<MemoryTransport>,
        name: &str,
        config: EndpointConfig,
    ) -> Client<MemoryTransport> {
        Client::new(
            self.network.endpoint(),
            server.transport().address(),
            name,
            config,
        )
    }

    /// Updates the server, then each client, then delivers packets.
    /// Returns the link's clock in milliseconds.
    pub fn pump(
        &mut self,
        server: &mut Server<MemoryTransport>,
        clients: &mut [&mut Client<MemoryTransport>],
    ) -> io::Result<u64> {
        self.now += self.step_ms;
        server.update(self.now)?;
        for client in clients.iter_mut() {
            client.update(self.now)?;
        }
        self.network.step();
        Ok(self.now)
    }

    /// The link's clock in milliseconds.
    pub fn now(&self) -> u64 {
        self.now
    }

    /// The simulated network.
    pub fn network(&self) -> &MemoryNetwork {
        &self.network
    }
}
