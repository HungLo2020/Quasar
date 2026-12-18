//! Replication: late join, interest, deltas and the bandwidth budget.
use quasar_ecs::ids::{NetworkId, NetworkIds};
use quasar_ecs::prelude::*;
use quasar_replicate::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Arc;

#[derive(Component, Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Position([f32; 3]);

#[derive(Component, Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Health(u32);

#[derive(Component, Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Label(String);

fn registry() -> Arc<Registry> {
    let mut r = Registry::new();
    r.register::<Position>();
    r.register::<Health>();
    r.register::<Label>();
    Arc::new(r)
}

/// 50 entities on a line, x = 0, 4, 8, ...
fn server_world() -> World {
    let mut world = World::new();
    world.init_resource::<NetworkIds>();
    for i in 0..50 {
        let id = world.resource_mut::<NetworkIds>().allocate();
        world.spawn((
            id,
            Replicate,
            Position([i as f32 * 4.0, 0.0, 0.0]),
            Health(100),
            Label(format!("crate {i}")),
        ));
    }
    world
}

/// Viewers per client; relevant within 20 units.
struct Viewers(BTreeMap<ConnectionId, f32>);
impl Interest for Viewers {
    fn relevant(&self, client: ConnectionId, world: &World, entity: Entity) -> bool {
        let x = self.0.get(&client).copied().unwrap_or(0.0);
        world
            .get::<Position>(entity)
            .is_some_and(|p| (p.0[0] - x).abs() <= 20.0)
    }
}

/// Server state of the entities relevant to a viewer at `x`, by id.
fn expected(world: &mut World, x: f32) -> BTreeMap<u32, (Position, Health, Option<Label>)> {
    let mut q = world.query::<(&NetworkId, &Position, &Health, Option<&Label>)>();
    q.iter(world)
        .filter(|(_, p, _, _)| (p.0[0] - x).abs() <= 20.0)
        .map(|(id, p, h, l)| (id.0, (p.clone(), h.clone(), l.cloned())))
        .collect()
}

fn mirrored(world: &mut World) -> BTreeMap<u32, (Position, Health, Option<Label>)> {
    let mut q =
        world.query_filtered::<(&NetworkId, &Position, &Health, Option<&Label>), With<Replica>>();
    q.iter(world)
        .map(|(id, p, h, l)| (id.0, (p.clone(), h.clone(), l.cloned())))
        .collect()
}

struct Peer {
    world: World,
    client: ReplicationClient,
}

fn peer() -> Peer {
    Peer {
        world: World::new(),
        client: ReplicationClient::new(registry()),
    }
}

fn pump(
    server: &mut ReplicationServer,
    world: &mut World,
    interest: &Viewers,
    peers: &mut BTreeMap<ConnectionId, Peer>,
) -> BTreeMap<ConnectionId, usize> {
    let mut sizes = BTreeMap::new();
    for (client, bytes) in server.update(world, interest) {
        sizes.insert(client, bytes.len());
        let p = peers.get_mut(&client).unwrap();
        p.client.apply(&mut p.world, &bytes).unwrap();
    }
    sizes
}

#[test]
fn late_joiners_interest_and_deltas_converge_on_the_server_state() {
    let mut world = server_world();
    let mut server = ReplicationServer::new(registry());
    let (a, b) = (ConnectionId(1), ConnectionId(2));
    let mut interest = Viewers(BTreeMap::from([(a, 0.0), (b, 100.0)]));
    let mut peers = BTreeMap::from([(a, peer())]);
    server.add_client(a);
    pump(&mut server, &mut world, &interest, &mut peers);
    assert_eq!(
        mirrored(&mut peers.get_mut(&a).unwrap().world),
        expected(&mut world, 0.0)
    );
    assert_eq!(peers[&a].client.len(), 6);

    // Changes before b joins.
    let first = peers[&a].client.entity(NetworkId(1)).unwrap();
    let e2 = world.resource::<NetworkIds>().get(NetworkId(2)).unwrap();
    world.get_mut::<Health>(e2).unwrap().0 = 40;
    world.entity_mut(e2).remove::<Label>();
    let sizes = pump(&mut server, &mut world, &interest, &mut peers);
    let stats = server.stats(a).unwrap();
    assert_eq!(
        (stats.sets, stats.spawns, stats.despawns),
        (1, 0, 0),
        "only the change goes out"
    );
    assert!(sizes[&a] < 16, "a delta is a few bytes, not {}", sizes[&a]);
    assert_eq!(
        mirrored(&mut peers.get_mut(&a).unwrap().world),
        expected(&mut world, 0.0)
    );
    assert_eq!(
        peers[&a].client.entity(NetworkId(1)),
        Some(first),
        "entities persist"
    );

    // Late join: b gets its whole view at once.
    peers.insert(b, peer());
    server.add_client(b);
    pump(&mut server, &mut world, &interest, &mut peers);
    assert_eq!(
        mirrored(&mut peers.get_mut(&b).unwrap().world),
        expected(&mut world, 100.0)
    );
    assert_eq!(server.stats(a).unwrap().bytes, 0, "a had nothing new");

    // Interest: a walks to x = 60; old entities leave, new ones enter.
    interest.0.insert(a, 60.0);
    pump(&mut server, &mut world, &interest, &mut peers);
    let stats = server.stats(a).unwrap();
    assert_eq!((stats.despawns, stats.spawns), (6, 11));
    assert_eq!(
        mirrored(&mut peers.get_mut(&a).unwrap().world),
        expected(&mut world, 60.0)
    );
    // Walking back re-sends current values, including the earlier change.
    interest.0.insert(a, 0.0);
    pump(&mut server, &mut world, &interest, &mut peers);
    let a_world = &mut peers.get_mut(&a).unwrap().world;
    assert_eq!(mirrored(a_world), expected(&mut world, 0.0));
    let e = peers[&a].client.entity(NetworkId(2)).unwrap();
    let a_world = &peers.get_mut(&a).unwrap().world;
    assert_eq!(a_world.get::<Health>(e), Some(&Health(40)));
    assert!(a_world.get::<Label>(e).is_none());

    // Despawn on the server despawns on the client.
    world.despawn(e2);
    pump(&mut server, &mut world, &interest, &mut peers);
    assert!(peers[&a].client.entity(NetworkId(2)).is_none());
    assert_eq!(
        mirrored(&mut peers.get_mut(&a).unwrap().world),
        expected(&mut world, 0.0)
    );
}

#[test]
fn the_budget_caps_each_message_and_priority_orders_what_goes_first() {
    let mut world = server_world();
    // A boss far down the list is more urgent.
    let boss = world.resource::<NetworkIds>().get(NetworkId(31)).unwrap();
    world.entity_mut(boss).insert(ReplicationPriority(50.0));
    let mut server = ReplicationServer::new(registry());
    server.budget = 120;
    let a = ConnectionId(1);
    let interest = Viewers(BTreeMap::from([(a, 100.0)]));
    let mut peers = BTreeMap::from([(a, peer())]);
    server.add_client(a);
    let sizes = pump(&mut server, &mut world, &interest, &mut peers);
    assert!(
        peers[&a].client.entity(NetworkId(31)).is_some(),
        "highest priority first"
    );
    let mut ticks = 1;
    let mut largest = sizes[&a];
    while server.stats(a).unwrap().deferred > 0 {
        let sizes = pump(&mut server, &mut world, &interest, &mut peers);
        largest = largest.max(sizes.get(&a).copied().unwrap_or(0));
        ticks += 1;
        assert!(ticks < 20);
    }
    assert!(ticks >= 3, "11 entities do not fit in one 120-byte message");
    assert!(largest <= 120 + 4, "budget respected: {largest}");
    assert_eq!(
        mirrored(&mut peers.get_mut(&a).unwrap().world),
        expected(&mut world, 100.0)
    );
}

#[test]
fn replication_runs_over_a_lossy_network() {
    let network = MemoryNetwork::new(
        LinkConditions {
            latency: 2,
            jitter: 2,
            loss: 0.15,
            duplicate: 0.05,
        },
        3,
    );
    let server_end = network.endpoint();
    let address = server_end.address();
    let mut endpoint = Server::new(server_end, EndpointConfig::default());
    let mut client = Client::new(
        network.endpoint(),
        address,
        "viewer",
        EndpointConfig::default(),
    );
    let mut world = server_world();
    let mut replication = ReplicationServer::new(registry());
    let mut mirror = peer();
    let mut viewer = Viewers(BTreeMap::new());
    let mut now = 0;
    for tick in 0..400u32 {
        now += 50;
        // The world moves: every entity's health ticks down.
        let mut q = world.query::<&mut Health>();
        for mut h in q.iter_mut(&mut world) {
            h.0 = 100 - tick.min(99);
        }
        for event in endpoint.take_events() {
            if let quasar_replicate::Event::Connected(id) = event {
                replication.add_client(id);
                viewer.0.insert(id, 40.0);
            }
        }
        if tick < 300 {
            for (id, bytes) in replication.update(&mut world, &viewer) {
                endpoint.send(id, Channel::Reliable, &bytes);
            }
        }
        endpoint.update(now).unwrap();
        client.update(now).unwrap();
        for event in client.take_events() {
            if let quasar_replicate::Event::Message { payload, .. } = event {
                mirror.client.apply(&mut mirror.world, &payload).unwrap();
            }
        }
        network.step();
    }
    assert_eq!(mirrored(&mut mirror.world), expected(&mut world, 40.0));
    assert!(endpoint.stats(endpoint.connections()[0]).unwrap().resent > 0);
}
