//! Lockstep and rollback sessions driving a `quasar-sim` simulation.
use crate::{NetInput, Reader, Transport, Writer, transport::MAX_DATAGRAM};
use quasar_sim::{Journal, Simulation, SimulationConfig, StateHash, Tick, TickRecord};
use std::collections::BTreeMap;
use std::fmt;
use std::time::{Duration, Instant};

const MAGIC: [u8; 2] = *b"QN";
const VERSION: u8 = 1;
/// Finalized hashes repeated in every packet.
const HASHES_PER_PACKET: usize = 8;
/// A frame and its hash.
const HASH_SIZE: usize = 8 + 8;

/// How frames advance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncMode {
    /// Every frame waits for every player's input. Simple and exact; local
    /// input lag is `input_delay` frames.
    Lockstep,
    /// Runs ahead on predicted remote inputs (each player's last input) and
    /// rolls back to resimulate when a prediction was wrong. At most
    /// `max_prediction` frames run ahead of the confirmed inputs.
    Rollback { max_prediction: u32 },
}

#[derive(Clone, Debug)]
pub struct SessionConfig {
    pub players: u8,
    /// This machine's player index.
    pub local: u8,
    /// Frames between reading local input and simulating it. Hides latency;
    /// lockstep needs at least the round trip in frames to never wait.
    pub input_delay: u32,
    pub mode: SyncMode,
    /// A peer silent for this long is reported once as disconnected.
    pub timeout: Duration,
    /// Identifies the simulation in the confirmed-input [`Journal`].
    pub simulation: SimulationConfig,
    /// Keeps every confirmed frame for [`Session::journal`], which takes more
    /// memory the longer the session runs. Turn it off for one that runs for
    /// days.
    pub keep_journal: bool,
}

impl SessionConfig {
    pub fn new(players: u8, local: u8, mode: SyncMode, simulation: SimulationConfig) -> Self {
        Self {
            players,
            local,
            input_delay: 2,
            mode,
            timeout: Duration::from_secs(5),
            simulation,
            keep_journal: true,
        }
    }
}

/// Something a session noticed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NetEvent {
    /// A peer's state hash differs from ours on a confirmed frame. Once per
    /// frame; the frames after the first one usually differ too.
    Desync {
        tick: Tick,
        player: u8,
        local: StateHash,
        remote: StateHash,
    },
    Disconnected {
        player: u8,
    },
    /// A previously silent peer is heard again.
    Reconnected {
        player: u8,
    },
}

/// Result of one [`Session::advance`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Advance {
    /// The frame simulated, or `None` while waiting for inputs.
    pub tick: Option<Tick>,
    /// Frames rolled back and resimulated before it (rollback mode).
    pub resimulated: u32,
}

/// Running totals.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SessionStats {
    pub frames: u64,
    pub waits: u64,
    pub rollbacks: u64,
    pub resimulated: u64,
    pub packets_sent: u64,
    pub packets_received: u64,
    pub packets_rejected: u64,
}

#[derive(Debug)]
pub enum NetError<E> {
    Transport(std::io::Error),
    Simulation(E),
    Config(String),
}

impl<E: fmt::Display> fmt::Display for NetError<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Transport(e) => write!(f, "transport: {e}"),
            Self::Simulation(e) => write!(f, "simulation: {e}"),
            Self::Config(e) => write!(f, "configuration: {e}"),
        }
    }
}
impl<E: fmt::Debug + fmt::Display> std::error::Error for NetError<E> {}

struct Peer<A> {
    player: u8,
    addr: A,
    /// Highest of our local frames this peer has (contiguously).
    acked: u64,
    last_heard: Instant,
    connected: bool,
    /// Of frames that we have yet to confirm.
    remote_hashes: BTreeMap<u64, u64>,
    /// Hashes up to this frame were compared with ours.
    compared: u64,
}

/// Synchronises one simulation across peers. The simulation's input is
/// every player's input for the frame, indexed by player.
pub struct Session<I: NetInput, S: Simulation<Input = Vec<I>>, T: Transport> {
    config: SessionConfig,
    sim: S,
    transport: T,
    peers: Vec<Peer<T::Addr>>,
    /// Real inputs per player by frame.
    inputs: Vec<BTreeMap<u64, I>>,
    /// Highest frame up to which each player's inputs are all known.
    contiguous: Vec<u64>,
    local_next: u64,
    current: u64,
    used: BTreeMap<u64, Vec<I>>,
    snapshots: BTreeMap<u64, S::Snapshot>,
    hashes: BTreeMap<u64, StateHash>,
    finalized: u64,
    journal: Vec<TickRecord<Vec<I>>>,
    events: Vec<NetEvent>,
    stats: SessionStats,
    packet: Vec<u8>,
}

impl<I: NetInput, S: Simulation<Input = Vec<I>>, T: Transport> Session<I, S, T> {
    /// `peers` maps every remote player to its address.
    pub fn new(
        config: SessionConfig,
        simulation: S,
        transport: T,
        peers: Vec<(u8, T::Addr)>,
    ) -> Result<Self, NetError<S::Error>> {
        let players = usize::from(config.players);
        if players == 0 || config.local >= config.players {
            return Err(NetError::Config("local player must be < players".into()));
        }
        let mut remote: Vec<u8> = peers.iter().map(|(p, _)| *p).collect();
        remote.sort_unstable();
        let expected: Vec<u8> = (0..config.players).filter(|p| *p != config.local).collect();
        if remote != expected {
            return Err(NetError::Config(
                "peers must list every other player exactly once".into(),
            ));
        }
        if let SyncMode::Rollback { max_prediction } = config.mode
            && max_prediction == 0
        {
            return Err(NetError::Config(
                "rollback needs max_prediction >= 1".into(),
            ));
        }
        if I::SIZE == 0 || I::SIZE > 256 {
            return Err(NetError::Config(
                "inputs must encode to 1..=256 bytes".into(),
            ));
        }
        let delay = u64::from(config.input_delay);
        // Frames inside the input delay use the default input everywhere.
        let mut inputs = vec![BTreeMap::new(); players];
        for player in &mut inputs {
            for frame in 1..=delay {
                player.insert(frame, I::default());
            }
        }
        let now = Instant::now();
        let mut snapshots = BTreeMap::new();
        if matches!(config.mode, SyncMode::Rollback { .. }) {
            snapshots.insert(0, simulation.snapshot());
        }
        let mut hashes = BTreeMap::new();
        hashes.insert(0, simulation.state_hash());
        Ok(Self {
            peers: peers
                .into_iter()
                .map(|(player, addr)| Peer {
                    player,
                    addr,
                    acked: delay,
                    last_heard: now,
                    connected: true,
                    remote_hashes: BTreeMap::new(),
                    compared: 0,
                })
                .collect(),
            inputs,
            contiguous: vec![delay; players],
            local_next: delay + 1,
            current: 0,
            used: BTreeMap::new(),
            snapshots,
            hashes,
            finalized: 0,
            journal: Vec::new(),
            events: Vec::new(),
            stats: SessionStats::default(),
            packet: Vec::with_capacity(MAX_DATAGRAM),
            config,
            sim: simulation,
            transport,
        })
    }

    pub fn simulation(&self) -> &S {
        &self.sim
    }
    pub fn config(&self) -> &SessionConfig {
        &self.config
    }
    /// The last simulated frame (possibly predicted in rollback mode).
    pub fn current_tick(&self) -> Tick {
        Tick::new(self.current)
    }
    /// The last frame simulated with every player's real input.
    pub fn confirmed_tick(&self) -> Tick {
        Tick::new(self.finalized)
    }
    pub fn stats(&self) -> SessionStats {
        self.stats
    }
    pub fn take_events(&mut self) -> Vec<NetEvent> {
        std::mem::take(&mut self.events)
    }
    pub fn transport(&self) -> &T {
        &self.transport
    }
    /// Confirmed frames with their inputs and hashes, replayable with
    /// `quasar_sim::Replayer`. Empty without
    /// [`keep_journal`](SessionConfig::keep_journal).
    pub fn journal(&self) -> Journal<Vec<I>> {
        Journal::new(self.config.simulation.clone(), self.journal.clone())
            .expect("confirmed frames are consecutive")
    }

    /// Exchanges datagrams without advancing (call while paused or
    /// waiting to keep peers informed).
    pub fn poll(&mut self) -> Result<(), NetError<S::Error>> {
        self.receive()?;
        self.check_timeouts();
        self.send();
        Ok(())
    }

    /// Feeds this frame's local input and advances one frame when possible.
    /// Call once per fixed tick.
    pub fn advance(&mut self, local_input: I) -> Result<Advance, NetError<S::Error>> {
        self.receive()?;
        self.check_timeouts();
        let local = usize::from(self.config.local);
        let delay = u64::from(self.config.input_delay);
        // Queue the input unless we are already a full delay ahead (when
        // waiting, the input for that frame is already queued).
        if self.local_next <= self.current + 1 + delay {
            self.inputs[local].insert(self.local_next, local_input);
            self.local_next += 1;
            self.update_contiguous(local);
        }
        let mut result = Advance::default();
        match self.config.mode {
            SyncMode::Lockstep => {
                let next = self.current + 1;
                if self.contiguous.iter().all(|&c| c >= next) {
                    let inputs = self.real_inputs(next);
                    self.simulate(next, inputs, false)?;
                    self.current = next;
                    result.tick = Some(Tick::new(next));
                }
            }
            SyncMode::Rollback { max_prediction } => {
                result.resimulated = self.correct()?;
                let confirmed = self.contiguous.iter().copied().min().unwrap_or(0);
                let next = self.current + 1;
                if next <= confirmed + u64::from(max_prediction) {
                    let inputs = self.best_inputs(next);
                    self.simulate(next, inputs, true)?;
                    self.current = next;
                    result.tick = Some(Tick::new(next));
                }
            }
        }
        if result.tick.is_some() {
            self.stats.frames += 1;
        } else {
            self.stats.waits += 1;
        }
        self.finalize();
        self.prune();
        self.send();
        Ok(result)
    }

    fn update_contiguous(&mut self, player: usize) {
        let map = &self.inputs[player];
        let mut c = self.contiguous[player];
        while map.contains_key(&(c + 1)) {
            c += 1;
        }
        self.contiguous[player] = c;
    }

    fn real_inputs(&self, frame: u64) -> Vec<I> {
        self.inputs
            .iter()
            .map(|m| m.get(&frame).cloned().unwrap_or_default())
            .collect()
    }

    /// Real inputs where known, otherwise each player's latest known input.
    fn best_inputs(&self, frame: u64) -> Vec<I> {
        self.inputs
            .iter()
            .map(|m| {
                m.get(&frame)
                    .or_else(|| m.range(..frame).next_back().map(|(_, i)| i))
                    .cloned()
                    .unwrap_or_default()
            })
            .collect()
    }

    fn simulate(
        &mut self,
        frame: u64,
        inputs: Vec<I>,
        keep: bool,
    ) -> Result<(), NetError<S::Error>> {
        self.sim
            .update(Tick::new(frame), &inputs)
            .map_err(NetError::Simulation)?;
        self.hashes.insert(frame, self.sim.state_hash());
        if keep {
            self.snapshots.insert(frame, self.sim.snapshot());
        }
        self.used.insert(frame, inputs);
        Ok(())
    }

    /// Rolls back to the first frame whose used inputs differ from what is
    /// known now and resimulates up to the current frame.
    fn correct(&mut self) -> Result<u32, NetError<S::Error>> {
        let first_wrong = (self.finalized + 1..=self.current).find(|frame| {
            let used = &self.used[frame];
            self.inputs
                .iter()
                .zip(used)
                .any(|(m, u)| m.get(frame).is_some_and(|real| real != u))
        });
        let Some(start) = first_wrong else {
            return Ok(0);
        };
        let snapshot = self
            .snapshots
            .get(&(start - 1))
            .expect("snapshots kept since the last confirmed frame");
        self.sim.restore(snapshot).map_err(NetError::Simulation)?;
        let end = self.current;
        for frame in start..=end {
            let inputs = self.best_inputs(frame);
            self.simulate(frame, inputs, true)?;
        }
        let count = (end - start + 1) as u32;
        self.stats.rollbacks += 1;
        self.stats.resimulated += u64::from(count);
        Ok(count)
    }

    /// Moves frames simulated with all-real inputs into the journal and
    /// compares their hashes with peers'.
    fn finalize(&mut self) {
        let confirmed = self.contiguous.iter().copied().min().unwrap_or(0);
        while self.finalized < confirmed.min(self.current) {
            let frame = self.finalized + 1;
            debug_assert_eq!(self.used[&frame], self.real_inputs(frame));
            let hash = self.hashes[&frame];
            if self.config.keep_journal {
                let inputs = self.used[&frame].clone();
                self.journal
                    .push(TickRecord::new(Tick::new(frame), inputs, hash));
            }
            self.finalized = frame;
            for peer in &mut self.peers {
                if let Some(remote) = peer.remote_hashes.remove(&frame) {
                    self.events.extend(peer.compare(frame, hash, remote));
                }
            }
        }
    }

    fn prune(&mut self) {
        let keep_from = self.finalized.saturating_sub(1);
        self.snapshots = self.snapshots.split_off(&keep_from);
        self.used = self.used.split_off(&keep_from);
        // Hashes are resent for a while after finalizing, and compared with
        // those of peers. A peer's input that we have is at most this far
        // ahead of the last frame it could confirm.
        let ahead = match self.config.mode {
            SyncMode::Lockstep => 0,
            SyncMode::Rollback { max_prediction } => u64::from(max_prediction),
        };
        let behind = u64::from(self.config.input_delay) + 1 + ahead + HASHES_PER_PACKET as u64;
        let hashes_from = self.finalized.saturating_sub(behind);
        self.hashes = self.hashes.split_off(&hashes_from);
        let local = usize::from(self.config.local);
        let acked = self.peers.iter().map(|p| p.acked).min().unwrap_or(u64::MAX);
        for (player, map) in self.inputs.iter_mut().enumerate() {
            // Local inputs stay until every peer has them; keep the last
            // known input of each player for prediction.
            let limit = if player == local {
                acked.min(self.finalized)
            } else {
                self.finalized
            };
            let cut = limit.saturating_sub(1);
            *map = map.split_off(&cut);
        }
    }

    fn check_timeouts(&mut self) {
        let timeout = self.config.timeout;
        for peer in &mut self.peers {
            if peer.connected && peer.last_heard.elapsed() > timeout {
                peer.connected = false;
                self.events.push(NetEvent::Disconnected {
                    player: peer.player,
                });
            }
        }
    }

    /// Inputs that fit in one packet.
    fn room() -> u64 {
        ((MAX_DATAGRAM - 32 - HASHES_PER_PACKET * HASH_SIZE) / I::SIZE) as u64
    }

    /// Tells every peer. A datagram that can't be sent is a lost one: the next
    /// has all of it again.
    fn send(&mut self) {
        let local = usize::from(self.config.local);
        let latest = self.local_next - 1;
        for peer in &self.peers {
            let first = peer.acked + 1;
            let count = latest.saturating_sub(first - 1).min(Self::room());
            self.packet.clear();
            let mut w = Writer(&mut self.packet);
            w.bytes(&MAGIC);
            w.u8(VERSION);
            w.u8(self.config.local);
            w.u64(self.contiguous[usize::from(peer.player)]);
            w.u64(first);
            w.u16(count as u16);
            let mut buffer = [0u8; 256];
            for frame in first..first + count {
                let input = self.inputs[local].get(&frame).cloned().unwrap_or_default();
                input.write(&mut buffer[..I::SIZE]);
                w.bytes(&buffer[..I::SIZE]);
            }
            let recent = self.hashes.range(..=self.finalized).rev();
            let recent = recent.take(HASHES_PER_PACKET).filter(|(f, _)| **f > 0);
            w.u8(recent.clone().count() as u8);
            for (frame, hash) in recent {
                w.u64(*frame);
                w.u64(hash.value());
            }
            if self.transport.send(&peer.addr, &self.packet).is_ok() {
                self.stats.packets_sent += 1;
            }
        }
    }

    fn receive(&mut self) -> Result<(), NetError<S::Error>> {
        while let Some((from, bytes)) = self.transport.recv().map_err(NetError::Transport)? {
            if !self.accept(&from, &bytes) {
                self.stats.packets_rejected += 1;
            } else {
                self.stats.packets_received += 1;
            }
        }
        Ok(())
    }

    /// Takes in a packet; false if it is none of a peer's. Nothing is changed
    /// then.
    fn accept(&mut self, from: &T::Addr, bytes: &[u8]) -> bool {
        let read = || {
            let mut r = Reader(bytes);
            if r.take(2)? != MAGIC || r.u8()? != VERSION {
                return None;
            }
            let (player, ack, first, count) = (r.u8()?, r.u64()?, r.u64()?, r.u16()?);
            first.checked_add(count.into())?;
            let inputs = r.take(usize::from(count) * I::SIZE)?;
            let hashes = usize::from(r.u8()?);
            Some((player, ack, first, inputs, r.take(hashes * HASH_SIZE)?))
        };
        let Some((player, ack, first, inputs, hashes)) = read() else {
            return false;
        };
        let is_theirs = |p: &&mut Peer<T::Addr>| p.player == player && p.addr == *from;
        let Some(peer) = self.peers.iter_mut().find(is_theirs) else {
            return false;
        };
        let slot = usize::from(player);
        // A peer starts at the first frame that we don't have, or before it.
        let known = self.contiguous[slot];
        let wanted = known + 1..=known + Self::room();
        for (input, frame) in inputs.chunks_exact(I::SIZE).zip(first..) {
            if wanted.contains(&frame) {
                let read = || I::read(input);
                self.inputs[slot].entry(frame).or_insert_with(read);
            }
        }
        peer.acked = peer.acked.max(ack.min(self.local_next - 1));
        peer.last_heard = Instant::now();
        if !peer.connected {
            peer.connected = true;
            self.events.push(NetEvent::Reconnected { player });
        }
        // The newest comes first in the packet.
        for hash in hashes.rchunks_exact(HASH_SIZE) {
            let mut r = Reader(hash);
            let (Some(frame), Some(remote)) = (r.u64(), r.u64()) else {
                continue;
            };
            if frame > self.finalized {
                // Nobody can confirm a frame without our input for it.
                if frame < self.local_next {
                    peer.remote_hashes.insert(frame, remote);
                }
            } else if let Some(local) = self.hashes.get(&frame) {
                self.events.extend(peer.compare(frame, *local, remote));
            }
        }
        self.update_contiguous(slot);
        true
    }
}

impl<A> Peer<A> {
    /// Compares hashes of a frame that both have confirmed, once.
    fn compare(&mut self, frame: u64, local: StateHash, remote: u64) -> Option<NetEvent> {
        if frame <= self.compared {
            return None;
        }
        self.compared = frame;
        (remote != local.value()).then(|| NetEvent::Desync {
            tick: Tick::new(frame),
            player: self.player,
            local,
            remote: StateHash::new(remote),
        })
    }
}
