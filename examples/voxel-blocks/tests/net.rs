//! Engine Phase 4: the voxel fixture over the network.
//!
//! * Listen mode (server and player in one process over the in-memory
//!   link) gives the same results as a dedicated server and a client over
//!   TCP.
//! * Gate 4: a dedicated server with the player and scripted bots over TCP,
//!   replicating through the fixture's own codec.

use std::time::{Duration, Instant};

use quasar_replicate::{Client, EndpointConfig, Server, TcpClientTransport, TcpServerTransport};
use quasar_runtime::prelude::*;
use voxel_blocks::net::{ListenGame, NetClient, NetServer, PLAYER, Snapshot, Status};
use voxel_blocks::server::ServerSettings;

const TICKS: u32 = 120;

fn settings() -> ServerSettings {
    ServerSettings {
        seed: 0x00c0_ffee,
        radius: 2,
        workers: 2,
        autoplay: false,
    }
}

struct Outcome {
    journal: TickJournal,
    server: Snapshot,
    clients: Vec<(Vec<Status>, Snapshot)>,
}

fn listen() -> Outcome {
    let mut game = ListenGame::new(settings(), TICKS);
    assert_eq!(*game.server.app.world().resource::<Role>(), Role::Listen);
    game.run(20_000).unwrap();
    Outcome {
        journal: game.server.app.world().resource::<TickJournal>().clone(),
        server: game.server.entities(),
        clients: vec![(game.client.statuses.clone(), game.client.entities())],
    }
}

/// A dedicated server and `names` clients over TCP on localhost.
fn dedicated(names: &[&str], ticks: u32) -> Outcome {
    let config = EndpointConfig {
        resend: false,
        ..EndpointConfig::default()
    };
    let transport = TcpServerTransport::bind("127.0.0.1:0").unwrap();
    let address = transport.local_addr().unwrap();
    let mut server = NetServer::new(
        settings(),
        Server::new(transport, config.clone()),
        Role::Server,
        names.len(),
        ticks,
    );
    let mut clients: Vec<_> = names
        .iter()
        .enumerate()
        .map(|(i, name)| {
            let t = TcpClientTransport::connect(address).unwrap();
            let addr = t.server();
            NetClient::new(
                Client::new(t, addr, name, config.clone()),
                name,
                i as u32 + 1,
            )
        })
        .collect();
    let started = Instant::now();
    loop {
        let now = started.elapsed().as_millis() as u64;
        server.update(now).unwrap();
        for c in &mut clients {
            c.update(now).unwrap();
        }
        if server.finished() && clients.iter().all(|c| c.last_tick() == ticks) {
            break;
        }
        assert!(
            started.elapsed() < Duration::from_secs(240),
            "stalled at tick {}",
            server.tick()
        );
        std::thread::sleep(Duration::from_micros(200));
    }
    Outcome {
        journal: server.app.world().resource::<TickJournal>().clone(),
        server: server.entities(),
        clients: clients
            .iter_mut()
            .map(|c| (c.statuses.clone(), c.entities()))
            .collect(),
    }
}

#[test]
fn listen_mode_matches_dedicated_server_and_client() {
    let local = listen();
    let remote = dedicated(&[PLAYER], TICKS);
    assert_eq!(local.journal.records().len(), TICKS as usize);
    assert_eq!(
        local.journal.first_divergence(&remote.journal),
        None,
        "server ticks diverged"
    );
    assert!(
        local.server.mobs.len() >= 3,
        "{:?}",
        local.server.mobs.len()
    );
    assert_eq!(local.server, remote.server);
    for outcome in [&local, &remote] {
        let (statuses, mirror) = &outcome.clients[0];
        assert_eq!(statuses.len(), TICKS as usize, "a status per tick");
        assert_eq!(mirror, &outcome.server, "client mirror matches the server");
    }
    assert_eq!(local.clients[0].0, remote.clients[0].0, "same statuses");
    // The scripted player moved and built: the world changed under it.
    let first = local.clients[0].0.first().unwrap();
    let last = local.clients[0].0.last().unwrap();
    assert_ne!(first.player, last.player);
    assert_ne!(first.world_hash, last.world_hash);
}

#[test]
fn gate4_voxel_server_with_scripted_bots_over_tcp() {
    let names = [PLAYER, "bot-a", "bot-b", "bot-c", "bot-d"];
    let ticks = 200;
    let a = dedicated(&names, ticks);
    assert_eq!(a.server.avatars.len(), 4);
    for (statuses, mirror) in &a.clients {
        assert_eq!(statuses.len(), ticks as usize);
        assert_eq!(mirror, &a.server, "every client mirrors the server exactly");
        assert_eq!(statuses, &a.clients[0].0, "every client heard the same");
    }
    // Bots walked away from where they spawned.
    let spread: Vec<_> = a.server.avatars.values().map(|v| v.position).collect();
    assert!(spread.windows(2).any(|w| w[0] != w[1]), "{spread:?}");
    // Commands gate the ticks, so a second run over real sockets with
    // different timing replays exactly.
    let b = dedicated(&names, ticks);
    assert_eq!(a.journal.first_divergence(&b.journal), None);
    assert_eq!(a.server, b.server);
}
