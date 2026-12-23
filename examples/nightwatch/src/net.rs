//! Networked arena for the shooter fixture (engine gate 4): up to 64 bot
//! clients play a 60 Hz deathmatch against an authoritative server over
//! `quasar-replicate`.
//!
//! The netcode follows the classic shooter model:
//!
//! * Clients send each tick's command unreliably, repeating the last few
//!   unconfirmed ones ([`Inputs`]); the server takes one per tick from an
//!   [`InputLine`] per client.
//! * Clients predict their own movement ([`Prediction`]) and reconcile with
//!   the state the server returns for their last processed command.
//! * The server broadcasts where every player is each tick ([`Moves`]);
//!   clients draw others a little in the past ([`HostClock`], [`Following`]).
//! * Each command says which (fractional) server tick the shooter was
//!   looking at; the server checks shots against its [`HitboxHistory`] at
//!   that time.

use std::collections::BTreeMap;

use quasar_math::{DVec3, Vec3};
use quasar_replicate::{
    Channel, Client, ConnectionId, EndpointConfig, Event, FRAGMENT, Following, Hitbox,
    HitboxHistory, HostClock, InputLine, Inputs, LinkConditions, MemoryNetwork, MemoryTransport,
    Moved, MovedFrom, Moves, Place, Prediction, PredictionModel, Reconcile, Server,
};
use serde::{Deserialize, Serialize};

/// Server ticks per second.
pub const TICK_HZ: u32 = 60;
/// Commands repeated in every command packet.
const REDUNDANCY: usize = 4;
/// Arena half size.
const ARENA: f32 = 40.0;
/// Movement per tick at full input.
const SPEED: f32 = 0.15;
/// Player hitbox half extents.
const HALF: Vec3 = Vec3::new(0.5, 1.0, 0.5);

/// A player's movement state (predicted by its own client).
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Mover {
    /// Position on the arena floor (x, z).
    pub position: [f32; 2],
}

/// One tick of a player's command.
#[derive(Clone, Copy, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct Command {
    /// Movement direction, each axis -1, 0 or 1.
    pub dir: [i8; 2],
    /// A shot this tick, in this direction on the floor (x, z).
    pub shot: Option<[f32; 2]>,
}

/// The movement rules, shared by server and clients.
#[derive(Clone, Copy, Debug, Default)]
pub struct Movement;

impl PredictionModel for Movement {
    type State = Mover;
    type Input = Command;
    fn step(&mut self, s: &mut Mover, c: &Command) {
        for (p, d) in s.position.iter_mut().zip(c.dir) {
            *p = (*p + f32::from(d) * SPEED).clamp(-ARENA, ARENA);
        }
    }
}

fn spawn_point(index: u32) -> [f32; 2] {
    let a = index as f32 * 0.618_034 * std::f32::consts::TAU;
    let r = 8.0 + (index % 8) as f32 * 3.0;
    [a.cos() * r, a.sin() * r]
}

/// A bot's scripted movement: a direction held for a while, by seed.
fn bot_dir(seed: u32, seq: u32) -> [i8; 2] {
    let phase = (seq / 45).wrapping_add(seed.wrapping_mul(7));
    let h = phase.wrapping_mul(0x9e37_79b9).rotate_left(11) ^ seed;
    [(h % 3) as i8 - 1, ((h / 3) % 3) as i8 - 1]
}

// Server --------------------------------------------------------------------

struct ServerPlayer {
    conn: ConnectionId,
    index: u32,
    mover: Mover,
    line: InputLine<Command>,
    /// Commands that never came.
    missing: u32,
    hits: u32,
}

/// Shot outcomes counted by the server.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ShotStats {
    /// Shots received.
    pub shots: u32,
    /// Shots that hit when checked at the shooter's view time.
    pub rewound_hits: u32,
    /// Of those, the ones that would have hit the same player without
    /// rewinding (checked against the newest hitboxes).
    pub present_hits: u32,
    /// Shots whose view time fell outside the history (clamped).
    pub clamped: u32,
}

/// The authoritative arena server.
pub struct ArenaServer {
    endpoint: Server<MemoryTransport>,
    players: Vec<ServerPlayer>,
    history: HitboxHistory<u32>,
    tick: u32,
    expected: usize,
    /// Snapshot hash per tick (for determinism checks).
    pub hashes: Vec<u64>,
    /// Shot counters.
    pub shots: ShotStats,
}

impl ArenaServer {
    fn new(endpoint: Server<MemoryTransport>, expected: usize) -> Self {
        Self {
            endpoint,
            players: Vec::new(),
            // One second of hitboxes: the longest rewind allowed.
            history: HitboxHistory::new(TICK_HZ as usize),
            tick: 0,
            expected,
            hashes: Vec::new(),
            shots: ShotStats::default(),
        }
    }

    fn started(&self) -> bool {
        self.players.len() >= self.expected
    }

    fn handle_events(&mut self) {
        for event in self.endpoint.take_events() {
            match event {
                Event::Connected(conn) => {
                    let name = self.endpoint.name(conn).unwrap_or_default();
                    let index: u32 = name.trim_start_matches("bot").parse().unwrap_or(0);
                    self.players.push(ServerPlayer {
                        conn,
                        index,
                        mover: Mover {
                            position: spawn_point(index),
                        },
                        // Every command is predicted, so none is left out.
                        line: InputLine::new(64),
                        missing: 0,
                        hits: 0,
                    });
                    self.players.sort_by_key(|p| p.index);
                }
                Event::Message {
                    connection,
                    payload,
                    ..
                } => {
                    let Some(p) = self.players.iter_mut().find(|p| p.conn == connection) else {
                        continue;
                    };
                    if let Some(inputs) = Inputs::read(&payload) {
                        p.line.hear(inputs);
                    }
                }
                _ => {}
            }
        }
    }

    /// One 60 Hz server tick: commands, movement, shots, hitboxes, snapshot.
    fn step(&mut self) {
        self.tick += 1;
        let mut model = Movement;
        let mut shots = Vec::new();
        for p in &mut self.players {
            // One command per tick, two to catch up after a burst.
            let budget = if p.line.waiting() > 2 { 2 } else { 1 };
            for _ in 0..budget {
                let before = p.line.used();
                let Some((seq, command)) = p.line.take() else {
                    break;
                };
                p.missing += seq - before - 1;
                model.step(&mut p.mover, &command);
                if let Some(aim) = command.shot {
                    shots.push((p.index, p.mover.position, aim, p.line.seen()));
                }
            }
        }
        // Shots are checked against the world before this tick's hitboxes
        // are recorded, as the shooter could not have seen them yet.
        for (shooter, origin, aim, seen) in shots {
            self.shots.shots += 1;
            let origin = Vec3::new(origin[0], 0.0, origin[1]);
            let aim = Vec3::new(aim[0], 0.0, aim[1]);
            if self.history.clamp(seen) != Some(seen) {
                self.shots.clamped += 1;
            }
            let rewound = self
                .history
                .raycast(seen, origin, aim, 100.0, Some(shooter));
            let (_, newest) = self.history.window().unwrap_or_default();
            let present =
                self.history
                    .raycast(f64::from(newest), origin, aim, 100.0, Some(shooter));
            if let Some(hit) = rewound {
                self.shots.rewound_hits += 1;
                if present.is_some_and(|p| p.key == hit.key) {
                    self.shots.present_hits += 1;
                }
                if let Some(victim) = self.players.iter_mut().find(|p| p.index == hit.key) {
                    victim.hits += 1;
                }
            }
        }
        self.history.record(
            self.tick,
            self.players
                .iter()
                .map(|p| {
                    let c = Vec3::new(p.mover.position[0], 0.0, p.mover.position[1]);
                    Hitbox::centered(p.index, c, HALF)
                })
                .collect(),
        );
        // Where everyone is; each client also gets its own last processed
        // command for reconciliation.
        let mut hash = 0xcbf2_9ce4_8422_2325u64;
        let mut everyone = MovedFrom::default();
        for p in &self.players {
            let [x, z] = p.mover.position;
            for b in [p.index, x.to_bits(), z.to_bits()]
                .iter()
                .flat_map(|v| v.to_le_bytes())
            {
                hash = (hash ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3);
            }
            everyone.moved.push(Moved {
                id: p.index,
                at: Place {
                    translation: Vec3::new(x, 0.0, z),
                    ..Place::default()
                },
                jumps: 0,
                ..Moved::default()
            });
        }
        self.hashes.push(hash);
        let mut moves = Moves {
            tick: self.tick,
            from: vec![everyone],
            ..Moves::default()
        };
        for p in &self.players {
            moves.used = p.line.used();
            for packet in moves.write(FRAGMENT) {
                self.endpoint.send(p.conn, Channel::Unreliable, &packet);
            }
        }
    }
}

// Clients -------------------------------------------------------------------

/// One bot client.
pub struct BotClient {
    endpoint: Client<MemoryTransport>,
    index: u32,
    prediction: Prediction<Movement>,
    seq: u32,
    clock: HostClock,
    /// The way of each player, and where they are drawn now.
    others: BTreeMap<u32, (Following, Option<DVec3>)>,
    /// Ticks heard of.
    pub received: u32,
    /// Shots fired.
    pub fired: u32,
    /// The last server tick heard.
    pub server_tick: u32,
}

impl BotClient {
    fn new(endpoint: Client<MemoryTransport>, index: u32) -> Self {
        Self {
            endpoint,
            index,
            prediction: Prediction::new(
                Movement,
                Mover {
                    position: spawn_point(index),
                },
                128,
            ),
            seq: 0,
            clock: HostClock::default(),
            others: BTreeMap::new(),
            received: 0,
            fired: 0,
            server_tick: 0,
        }
    }

    /// The predicted position.
    pub fn position(&self) -> [f32; 2] {
        self.prediction.state().position
    }

    /// Prediction counters.
    pub fn prediction(&self) -> quasar_replicate::PredictionStats {
        self.prediction.stats()
    }

    fn handle_events(&mut self) -> u32 {
        let mut corrections = 0;
        for event in self.endpoint.take_events() {
            let Event::Message { payload, .. } = event else {
                continue;
            };
            let Some(moves) = Moves::read(&payload) else {
                continue;
            };
            if moves.tick > self.server_tick {
                self.received += 1;
                self.server_tick = moves.tick;
            }
            self.clock.hear(moves.tick);
            for moved in moves.from.iter().flat_map(|from| &from.moved) {
                let at = moved.at.translation;
                if moved.id != self.index {
                    let (way, _) = self.others.entry(moved.id).or_default();
                    way.hear(moves.tick, at.as_dvec3(), moved);
                    continue;
                }
                let server = Mover {
                    position: [at.x, at.z],
                };
                if let Reconcile::Corrected { .. } = self.prediction.reconcile(moves.used, server) {
                    corrections += 1;
                }
            }
        }
        corrections
    }

    /// One client tick: predict, maybe shoot, send recent commands.
    fn step(&mut self) {
        if !self.endpoint.is_connected() || self.server_tick == 0 {
            return;
        }
        self.seq += 1;
        self.look();
        let mut command = Command {
            dir: bot_dir(self.index, self.seq),
            shot: None,
        };
        // Fire every half second at the nearest player on screen.
        if (self.seq + self.index * 5).is_multiple_of(30) {
            let me = self.position();
            let others = self.others.values().filter_map(|(_, at)| *at);
            if let Some(target) = others
                .map(|at| [at.x as f32, at.z as f32])
                .min_by(|a, b| dist2(*a, me).total_cmp(&dist2(*b, me)))
            {
                // Aim from where we will be after this tick's movement.
                let mut after = *self.prediction.state();
                Movement.step(&mut after, &command);
                let [x, z] = after.position;
                command.shot = Some([target[0] - x, target[1] - z]);
                self.fired += 1;
            }
        }
        self.prediction.predict(self.seq, command);
        self.resend();
    }

    /// Moves the others on.
    fn look(&mut self) {
        // At first the time shown is from before the match.
        if let Some(now) = self.clock.tick().filter(|now| *now >= 1.0) {
            for (way, at) in self.others.values_mut() {
                *at = way.at(now).map(|at| at.place);
            }
        }
    }

    /// Sends the newest unconfirmed commands (every tick while playing;
    /// after the match until the server has them all).
    fn resend(&mut self) {
        let waiting = self.prediction.unconfirmed().count();
        let recent = self.prediction.unconfirmed();
        let mut recent = recent.skip(waiting.saturating_sub(REDUNDANCY)).peekable();
        let Some((first, _)) = recent.peek().copied() else {
            return;
        };
        let inputs = Inputs {
            round: 0,
            seen: self.clock.shown().unwrap_or_default(),
            first,
            ticks: recent.map(|(_, command)| *command).collect(),
        };
        let packet = inputs.write(FRAGMENT);
        self.endpoint.send(Channel::Unreliable, &packet);
    }
}

fn dist2(a: [f32; 2], b: [f32; 2]) -> f32 {
    (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2)
}

// Running a match -------------------------------------------------------------

/// Match settings.
#[derive(Clone, Copy, Debug)]
pub struct ArenaConfig {
    /// Bot clients.
    pub bots: u32,
    /// Server ticks to play after everyone joined.
    pub ticks: u32,
    /// Simulated link.
    pub link: LinkConditions,
    /// Network random seed.
    pub seed: u64,
}

impl Default for ArenaConfig {
    fn default() -> Self {
        Self {
            bots: 64,
            ticks: 600,
            // 60 Hz steps: 3 ± 1 steps each way is about 50 ms, with loss.
            link: LinkConditions {
                latency: 3,
                jitter: 1,
                loss: 0.02,
                duplicate: 0.01,
            },
            seed: 0x5eed,
        }
    }
}

/// What a match measured.
#[derive(Clone, Debug, Default)]
pub struct ArenaReport {
    /// Bots that connected.
    pub connected: usize,
    /// Server ticks played.
    pub ticks: u32,
    /// Shot outcomes.
    pub shots: ShotStats,
    /// Shots the bots fired.
    pub fired: u32,
    /// Fewest server ticks any bot heard of.
    pub min_received: u32,
    /// Prediction corrections across all bots.
    pub corrections: u64,
    /// Commands that never reached the server.
    pub missing_inputs: u64,
    /// Bots whose final predicted position equals the server's.
    pub converged: usize,
    /// Hash of every tick's snapshot hash, in order.
    pub match_hash: u64,
    /// Mean server tick time (endpoint update and simulation), in ms.
    pub server_ms_mean: f64,
    /// Worst server tick time, in ms.
    pub server_ms_max: f64,
    /// Bytes the server sent per second per client.
    pub bytes_per_client_second: f64,
}

/// Plays a match over the simulated network, all in this process.
pub fn run_arena(config: ArenaConfig) -> ArenaReport {
    let network = MemoryNetwork::new(config.link, config.seed);
    let server_end = network.endpoint();
    let address = server_end.address();
    let endpoint_config = EndpointConfig::default();
    let mut server = ArenaServer::new(
        Server::new(server_end, endpoint_config.clone()),
        config.bots as usize,
    );
    let mut bots: Vec<BotClient> = (0..config.bots)
        .map(|i| {
            let name = format!("bot{i}");
            BotClient::new(
                Client::new(network.endpoint(), address, &name, endpoint_config.clone()),
                i,
            )
        })
        .collect();
    let mut server_ms = Vec::new();
    let mut corrections = 0u64;
    let mut frame = 0u64;
    let drain = 30; // ticks after the match for the last packets to land
    let mut after = 0;
    while after < drain {
        frame += 1;
        // 60 Hz: 16 or 17 ms steps.
        let now = frame * 1000 / u64::from(TICK_HZ);
        let started = std::time::Instant::now();
        server.endpoint.update(now).expect("memory transport");
        server.handle_events();
        let playing = server.started() && server.tick < config.ticks;
        if server.started() {
            // After the match the server keeps taking queued commands.
            server.step();
        }
        server_ms.push(started.elapsed().as_secs_f64() * 1e3);
        for bot in &mut bots {
            bot.endpoint.update(now).expect("memory transport");
            corrections += u64::from(bot.handle_events());
            if playing {
                bot.step();
            } else {
                bot.look();
                bot.resend();
            }
        }
        network.step();
        if server.tick > config.ticks {
            after += 1;
        }
        assert!(frame < 100_000, "match never started");
    }
    // Once traffic stops, a bot's last reconciled state is final: it has
    // converged when its prediction equals the server.
    let converged = bots
        .iter()
        .filter(|b| {
            server
                .players
                .iter()
                .find(|p| p.index == b.index)
                .is_some_and(|p| p.mover.position == b.position())
        })
        .count();
    let bytes: u64 = server
        .endpoint
        .connections()
        .iter()
        .filter_map(|c| server.endpoint.stats(*c))
        .map(|s| s.bytes_sent)
        .sum();
    let seconds = f64::from(server.tick) / f64::from(TICK_HZ);
    let played: Vec<f64> = server_ms
        .iter()
        .rev()
        .skip(drain as usize)
        .copied()
        .collect();
    ArenaReport {
        connected: server.players.len(),
        ticks: config.ticks,
        shots: server.shots,
        fired: bots.iter().map(|b| b.fired).sum(),
        min_received: bots.iter().map(|b| b.received).min().unwrap_or(0),
        corrections,
        missing_inputs: server.players.iter().map(|p| u64::from(p.missing)).sum(),
        converged,
        match_hash: server.hashes.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, v| {
            (h ^ v).wrapping_mul(0x0000_0100_0000_01b3)
        }),
        server_ms_mean: played.iter().sum::<f64>() / played.len().max(1) as f64,
        server_ms_max: played.iter().copied().fold(0.0, f64::max),
        bytes_per_client_second: bytes as f64 / seconds.max(1e-9) / f64::from(config.bots.max(1)),
    }
}
