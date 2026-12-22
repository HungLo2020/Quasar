//! Moving grids saved, loaded and seen by players over a bad network.
use quasar_math::{DQuat, DVec3, IVec3};
use quasar_net::{LinkConditions, MemoryNetwork, MemoryTransport};
use quasar_replicate::{Channel, Client, ConnectionId, EndpointConfig, Event, Server, Stage};
use quasar_voxel::{
    ChannelId, Cube16, EditBatch, EditOptions, GridId, GridTransform, Schema, StorageKind, Volume,
};
use quasar_voxel_world::grids::*;
use quasar_world::Cell;
use std::collections::BTreeMap;
use std::sync::Arc;

struct Ship {
    record: GridRecord,
    volume: Volume<Cube16>,
    /// What is in its chests.
    data: BTreeMap<[i32; 3], ChunkData>,
}

struct Game {
    codec: GridChunkCodec<Cube16>,
    block: ChannelId<u16>,
    ships: BTreeMap<GridId, Ship>,
}

fn chunk_of(cell: IVec3) -> [i32; 3] {
    cell.div_euclid(IVec3::splat(16)).to_array()
}

impl Game {
    fn new() -> Self {
        let mut schema = Schema::new();
        let block = schema.channel("block", StorageKind::Paletted, 0u16);
        Self {
            codec: GridChunkCodec::new(Arc::new(schema)),
            block,
            ships: BTreeMap::new(),
        }
    }

    fn schema(&self) -> Arc<Schema> {
        let mut schema = Schema::new();
        schema.channel("block", StorageKind::Paletted, 0u16);
        Arc::new(schema)
    }

    fn build(&mut self, id: u64, scene: &str, x: f64, length: i32) {
        let mut volume = Volume::with_schema(self.schema());
        let mut batch = EditBatch::new();
        batch.fill(self.block, IVec3::ZERO, IVec3::new(length - 1, 3, 9), 2);
        volume.apply(&batch, EditOptions::default());
        let at = GridTransform::new(DVec3::new(x, 0.0, 0.0), DQuat::IDENTITY);
        let mut record = GridRecord::new(GridId(id), scene, at);
        record.bounds = Some([IVec3::ZERO, IVec3::new(length - 1, 3, 9)]);
        let data = BTreeMap::new();
        let ship = Ship {
            record,
            volume,
            data,
        };
        self.ships.insert(GridId(id), ship);
    }

    fn bytes(&self, grid: GridId, chunk: IVec3) -> Option<Vec<u8>> {
        let ship = self.ships.get(&grid)?;
        let data = ship.data.get(&chunk.to_array()).cloned();
        let chunk = ship.volume.chunk(chunk)?;
        Some(self.codec.write(chunk, &data.unwrap_or_default()))
    }

    fn put(&mut self, grid: GridId, chunk: IVec3, bytes: &[u8]) {
        let ship = self.ships.get_mut(&grid).unwrap();
        ship.volume.remove_chunk(chunk);
        ship.data.remove(&chunk.to_array());
        if bytes.is_empty() {
            return;
        }
        let (blocks, data) = self.codec.read(bytes).unwrap();
        ship.volume.insert_chunk(chunk, blocks);
        if !data.is_empty() {
            ship.data.insert(chunk.to_array(), data);
        }
    }

    /// Everything about a ship's blocks, to compare.
    fn all(&self, grid: GridId) -> BTreeMap<[i32; 3], Vec<u8>> {
        let ship = &self.ships[&grid];
        let chunks = ship.volume.chunk_coords().into_iter();
        chunks
            .map(|c| (c.to_array(), self.bytes(grid, c).unwrap()))
            .collect()
    }

    /// Changes blocks, and what is in one of them.
    fn edit(&mut self, grid: GridId, cells: &[(IVec3, u16)], chest: Option<&[u8]>) -> GridEdit {
        let ship = self.ships.get_mut(&grid).unwrap();
        let mut batch = EditBatch::new();
        for (cell, block) in cells {
            batch.set(self.block, *cell, *block);
        }
        let result = ship.volume.apply(&batch, EditOptions::default());
        let mut edit = GridEdit::from_changes(&result.changes);
        if let Some(items) = chest {
            let (cell, name) = (cells[0].0, "items".to_owned());
            edit.data.push((cell, name, Some(items.to_vec())));
            set_data(ship, &edit);
        }
        edit
    }
}

fn set_data(ship: &mut Ship, edit: &GridEdit) {
    for (cell, name, bytes) in &edit.data {
        let data = ship.data.entry(chunk_of(*cell)).or_default();
        data.set(*cell, name, bytes.clone());
    }
}

impl GridSource for Game {
    fn chunks(&self, grid: GridId) -> Vec<IVec3> {
        self.ships[&grid].volume.chunk_coords()
    }
    fn chunk(&self, grid: GridId, chunk: IVec3) -> Option<Vec<u8>> {
        self.bytes(grid, chunk)
    }
    fn about(&self, grid: GridId) -> Vec<u8> {
        format!("ship {}", grid.0).into_bytes()
    }
}

struct Player {
    client: Client<MemoryTransport>,
    follower: GridFollower,
    game: Game,
}

impl Player {
    fn hear(&mut self, bytes: &[u8]) {
        let news = self.follower.receive(bytes, &CompactWire).unwrap();
        match news {
            Some(GridNews::Appeared { grid, about }) => {
                assert_eq!(about, format!("ship {}", grid.0).into_bytes());
                let state = self.follower.state(grid).unwrap();
                let ship = Ship {
                    record: GridRecord::new(grid, &*state.scene, state.transform),
                    volume: Volume::with_schema(self.game.schema()),
                    data: BTreeMap::new(),
                };
                self.game.ships.insert(grid, ship);
            }
            Some(GridNews::Chunk { grid, chunk, bytes }) => self.game.put(grid, chunk, &bytes),
            Some(GridNews::Edited { grid, edit }) => {
                let ship = self.game.ships.get_mut(&grid).unwrap();
                edit.apply(&mut ship.volume).unwrap();
                set_data(ship, &edit);
            }
            Some(GridNews::Scene { grid, scene }) => {
                self.game.ships.get_mut(&grid).unwrap().record.scene = scene;
            }
            Some(GridNews::Gone { grid }) => drop(self.game.ships.remove(&grid)),
            Some(GridNews::Complete { .. }) | None => {}
        }
    }
}

struct Session {
    net: MemoryNetwork,
    server: Server<MemoryTransport>,
    connections: Vec<ConnectionId>,
    host: GridHost<ConnectionId>,
    game: Game,
    viewers: Vec<GridViewer<ConnectionId>>,
    players: Vec<Player>,
    tick: u64,
    /// Packets and their bytes for each player in the last tick.
    sent: Vec<(usize, usize)>,
}

impl Session {
    fn new(players: usize, conditions: LinkConditions) -> Self {
        let net = MemoryNetwork::new(conditions, 9);
        let config = EndpointConfig::default();
        let server = Server::new(net.endpoint(), config.clone());
        let player = |i: usize| Player {
            client: Client::new(net.endpoint(), 0, &format!("{i}"), config.clone()),
            follower: GridFollower::new(),
            game: Game::new(),
        };
        let mut session = Self {
            players: (0..players).map(player).collect(),
            net,
            server,
            connections: Vec::new(),
            host: GridHost::new(GridHostConfig::default()),
            game: Game::new(),
            viewers: Vec::new(),
            tick: 0,
            sent: Vec::new(),
        };
        while session.connections.len() < players {
            session.tick();
            assert!(session.tick < 1000, "nobody connects");
        }
        let mut order: Vec<_> = session.connections.clone();
        order.sort_by_key(|c| session.server.name(*c).unwrap().to_owned());
        session.viewers = order
            .into_iter()
            .map(|key| GridViewer {
                key,
                scene: "sea".into(),
                eye: DVec3::ZERO,
                range: 100.0,
            })
            .collect();
        session
    }

    fn tick(&mut self) {
        self.tick += 1;
        for ship in self.game.ships.values() {
            self.host.set((&ship.record).into());
        }
        let packets = self
            .host
            .tick(self.tick, &self.viewers, &self.game, &CompactWire);
        self.sent = vec![(0, 0); self.viewers.len()];
        for packet in packets {
            let to = self.viewers.iter().position(|v| v.key == packet.to);
            let sent = &mut self.sent[to.unwrap()];
            *sent = (sent.0 + 1, sent.1 + packet.bytes.len());
            let channel = match packet.is_reliable {
                true => Channel::Reliable,
                false => Channel::Unreliable,
            };
            self.server.send(packet.to, channel, &packet.bytes);
        }
        let now = self.tick * 50;
        self.server.update(now).unwrap();
        self.net.step();
        for event in self.server.take_events() {
            if let Event::Connected(connection) = event {
                self.server.set_stage(connection, Stage::Play);
                self.connections.push(connection);
            }
        }
        for player in &mut self.players {
            player.client.update(now).unwrap();
            for event in player.client.take_events() {
                if let Event::Message { payload, .. } = event {
                    player.hear(&payload);
                }
            }
        }
    }

    fn ticks(&mut self, count: usize) {
        for _ in 0..count {
            self.tick();
        }
    }

    fn check(&self, player: usize, grid: u64) {
        let (grid, player) = (GridId(grid), &self.players[player]);
        assert!(player.follower.is_complete(grid));
        assert_eq!(player.game.all(grid), self.game.all(grid));
        let there = player.follower.transform_at(grid, self.tick as f64);
        let there = there.unwrap();
        let here = self.game.ships[&grid].record.transform;
        assert!((there.position - here.position).length() < 1e-3);
        assert!(there.rotation.dot(here.rotation).abs() > 1.0 - 1e-6);
    }
}

fn bad() -> LinkConditions {
    LinkConditions {
        latency: 2,
        jitter: 3,
        loss: 0.2,
        duplicate: 0.1,
    }
}

#[test]
fn players_see_the_same_ships_over_a_bad_network() {
    let mut session = Session::new(2, bad());
    session.game.build(1, "sea", 20.0, 90);
    session.game.build(2, "sea", 5000.0, 20);
    session.viewers[1].eye = DVec3::new(5000.0, 0.0, 0.0);
    for i in 0..200i32 {
        // It sails, turns and is worked on while the player still gets it.
        let ship = session.game.ships.get_mut(&GridId(1)).unwrap();
        ship.record.transform.position.z += 0.2;
        ship.record.transform.rotation *= DQuat::from_rotation_y(0.01);
        let cell = IVec3::new(i * 7 % 100, i % 6, i % 10);
        let items = [i as u8; 3];
        let chest = (i % 5 == 0).then_some(&items[..]);
        let edit = session
            .game
            .edit(GridId(1), &[(cell, (i % 4) as u16)], chest);
        session.host.edited(GridId(1), edit);
        session.tick();
    }
    session.ticks(60);
    session.check(0, 1);
    session.check(1, 2);
    let seen: Vec<_> = session.players[0].follower.grids().collect();
    assert_eq!(seen, [GridId(1)], "nothing of the one far away");

    // They swap places.
    let eyes = session.viewers[0].eye;
    session.viewers[0].eye = std::mem::replace(&mut session.viewers[1].eye, eyes);
    session.ticks(100);
    session.check(0, 2);
    session.check(1, 1);
    assert!(!session.players[0].game.ships.contains_key(&GridId(1)));
    // One is gone.
    session.host.remove(GridId(2));
    session.game.ships.remove(&GridId(2));
    session.ticks(40);
    assert!(session.players[0].game.ships.is_empty());
}

#[test]
fn only_what_changes_is_sent() {
    let mut session = Session::new(1, LinkConditions::default());
    session.game.build(1, "sea", 0.0, 90);
    session.ticks(10);
    session.check(0, 1);
    let whole: usize = session.game.all(GridId(1)).values().map(Vec::len).sum();
    for _ in 0..20 {
        session.tick();
        assert_eq!(session.sent[0], (0, 0), "a parked ship costs nothing");
    }
    let edit = session
        .game
        .edit(GridId(1), &[(IVec3::new(5, 5, 5), 3)], None);
    session.host.edited(GridId(1), edit);
    session.tick();
    let (packets, bytes) = session.sent[0];
    assert!(packets == 1 && bytes < 20 && bytes * 5 < whole, "{bytes}");

    // Moving takes a pose in every other tick, then one more to say it rests.
    let mut packets = 0;
    for i in 0..40 {
        if i < 20 {
            let ship = session.game.ships.get_mut(&GridId(1)).unwrap();
            ship.record.transform.position.x += 0.5;
        }
        session.tick();
        packets += session.sent[0].0;
        assert!(session.sent[0].1 < 160);
    }
    assert!((11..=12).contains(&packets), "{packets}");
    session.check(0, 1);

    // Much at once: the chunk is sent whole, also when it is empty then.
    let all = (0..4096).map(|i| IVec3::new(i % 16, i / 256, i / 16 % 16));
    let fill: Vec<_> = all.map(|c| (c, (c.x * c.z % 7) as u16)).collect();
    let edit = session.game.edit(GridId(1), &fill, None);
    session.host.edited(GridId(1), edit);
    session.tick();
    assert_eq!(session.sent[0].0, 1);
    session.ticks(3);
    session.check(0, 1);
}

#[test]
fn ships_move_smoothly_and_start_without_a_drift() {
    let mut session = Session::new(1, LinkConditions::default());
    session.game.build(1, "sea", 0.0, 10);
    session.ticks(100);
    let x = |session: &Session, tick: f64| {
        let at = session.players[0].follower.transform_at(GridId(1), tick);
        at.unwrap().position.x
    };
    let start = session.tick;
    for _ in 0..30 {
        let ship = session.game.ships.get_mut(&GridId(1)).unwrap();
        ship.record.transform.position.x += 0.5;
        session.tick();
    }
    assert_eq!(x(&session, start as f64 - 50.0), 0.0, "it rested then");
    for i in 0..100 {
        let tick = start as f64 + 2.0 + f64::from(i) * 0.25;
        let expected = (tick - start as f64) * 0.5;
        let got = x(&session, tick);
        assert!((got - expected).abs() < 0.6, "{tick}: {got} {expected}");
    }
    // It goes on without news, for a while.
    let now = session.tick as f64;
    assert!((x(&session, now + 2.0) - 16.0).abs() < 0.6);
    assert_eq!(x(&session, now + 50.0), x(&session, now + 500.0));

    // Put somewhere else: nobody sees it in between.
    let mut state = GridState::from(&session.game.ships[&GridId(1)].record);
    session.ticks(10);
    let mut follower = GridFollower::new();
    let mut host = GridHost::new(GridHostConfig::default());
    let viewer = [GridViewer {
        key: 0,
        scene: "sea".into(),
        eye: DVec3::ZERO,
        range: 1e3,
    }];
    for tick in 0..10 {
        if tick == 5 {
            state.transform.position.x += 100.0;
            state.jumps += 1;
        }
        host.set(state.clone());
        for packet in host.tick(tick, &viewer, &session.game, &CompactWire) {
            follower.receive(&packet.bytes, &CompactWire).unwrap();
        }
    }
    let x = |tick| follower.transform_at(GridId(1), tick).unwrap().position.x;
    assert_eq!((x(4.9), x(5.0)), (15.0, 115.0));
}

#[test]
fn a_ship_takes_its_passengers_to_another_scene_without_sending_it_again() {
    let mut session = Session::new(2, LinkConditions::default());
    session.game.build(1, "sea", 0.0, 90);
    session.ticks(10);
    session.game.ships.get_mut(&GridId(1)).unwrap().record.scene = "sky".into();
    session.viewers[0].scene = "sky".into();
    session.tick();
    assert_eq!(session.sent[0].0, 1, "only that it is elsewhere");
    session.ticks(3);
    session.check(0, 1);
    let ships = |p: usize| &session.players[p].game.ships;
    assert_eq!(ships(0)[&GridId(1)].record.scene, "sky");
    assert!(ships(1).is_empty(), "the one who stayed sees it go");
}

#[test]
fn ships_are_saved_and_come_back_with_the_sea() {
    let dir = tempfile::tempdir().unwrap();
    let cell = |c: IVec3| Cell::new(c.x, c.y, c.z);
    let mut game = Game::new();
    game.build(1, "sea", 20.0, 90);
    game.edit(GridId(1), &[(IVec3::new(3, 4, 5), 3)], Some(&[7, 7]));
    let before = game.all(GridId(1));
    let saver = GridSaver::new(GridStore::open_regions(dir.path()).unwrap()).unwrap();
    let save = |game: &Game, chunks: &[IVec3]| {
        let mut commit = GridCommit::new();
        commit.put(game.ships[&GridId(1)].record.clone());
        for chunk in chunks {
            let ship = &game.ships[&GridId(1)];
            let codec = game.codec.clone();
            let blocks = ship.volume.chunk(*chunk).unwrap().clone();
            let data = ship.data.get(&chunk.to_array()).cloned();
            commit.chunk_with(GridId(1), cell(*chunk), move || {
                codec.write(&blocks, &data.unwrap_or_default())
            });
        }
        saver.commit(commit).unwrap();
    };
    save(&game, &game.ships[&GridId(1)].volume.chunk_coords());
    // It sails on, and only a chunk that changed is saved.
    let ship = game.ships.get_mut(&GridId(1)).unwrap();
    ship.record.transform.position.x = 1000.0;
    let record = ship.record.clone();
    save(&game, &[]);
    drop(saver);

    let mut store = GridStore::open_regions(dir.path()).unwrap();
    let mut areas = GridAreas::new(16.0, quasar_world::Neighborhood::Columns);
    let home = areas.area_of(record.sphere().0);
    areas.set_areas("sea", [Cell::column(1, 0), Cell::column(3, 0)]);
    assert!(areas.plan(store.index()).load.is_empty());
    areas.set_areas("sea", [home]);
    assert_eq!(areas.plan(store.index()).load, [GridId(1)]);
    let stored = store.load(GridId(1)).unwrap().unwrap();
    assert_eq!(stored.record, record);
    let mut again = Game::new();
    let ship = Ship {
        record: stored.record,
        volume: Volume::with_schema(again.schema()),
        data: BTreeMap::new(),
    };
    again.ships.insert(GridId(1), ship);
    for (at, bytes) in &stored.chunks {
        again.put(GridId(1), IVec3::new(at.x, at.y, at.z), bytes);
    }
    assert_eq!(again.all(GridId(1)), before);
    let chest = &again.ships[&GridId(1)].data[&[0, 0, 0]];
    assert_eq!(chest.get(IVec3::new(3, 4, 5), "items"), Some(&[7u8, 7][..]));
}
