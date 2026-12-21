//! `DistanceGraph` against a hand-written min-fixed-point level graph.
//!
//! ```text
//! cargo run --release -p quasar-world --example graph_benchmark [-- --check]
//! ```
//!
//! One ticket moves one cell along a line 400 times (a player crossing
//! chunk borders), with all work run after each move and the write log on,
//! at max level 44 and ticket levels 22 (view about 12) and 2 (view about
//! 32). The reference is the classic incremental graph written directly
//! (fast-hashed level and pending maps, one insertion-ordered set per
//! level), so both must log exactly the same writes in the same order.
//! Prints JSON. With `--check`, exits non-zero when the writes differ or
//! `DistanceGraph` (deferred or immediate) is more than 1.25x slower than
//! the reference (best of 5 runs).
use quasar_world::{Cell, DistanceGraph, LevelChange, Neighborhood, TicketKind, UpdateMode};
use std::collections::HashMap;
use std::hash::{BuildHasherDefault, Hasher};
use std::time::Instant;

const MAX_LEVEL: u32 = 44;
const MOVES: i32 = 400;
const PLAYER: TicketKind = TicketKind::new("player");

/// rustc's Fx hash, as a game would pick.
#[derive(Default)]
struct Fx(u64);
impl Hasher for Fx {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for b in bytes {
            self.write_u64(u64::from(*b));
        }
    }
    fn write_u64(&mut self, v: u64) {
        self.0 = (self.0.rotate_left(5) ^ v).wrapping_mul(0x51_7c_c1_b7_27_22_0a_95);
    }
    fn write_i32(&mut self, v: i32) {
        self.write_u64(v as u32 as u64);
    }
}
type FxMap<K, V> = HashMap<K, V, BuildHasherDefault<Fx>>;

fn pack(x: i32, z: i32) -> u64 {
    (u64::from(x as u32) << 32) | u64::from(z as u32)
}
fn unpack(p: u64) -> (i32, i32) {
    ((p >> 32) as u32 as i32, p as u32 as i32)
}

/// An insertion-ordered set with O(1) removal (a linked hash set).
#[derive(Default)]
struct Ordered {
    links: FxMap<u64, (Option<u64>, Option<u64>)>,
    head: Option<u64>,
    tail: Option<u64>,
}
impl Ordered {
    fn add(&mut self, key: u64) {
        if self.links.contains_key(&key) {
            return;
        }
        self.links.insert(key, (self.tail, None));
        match self.tail {
            Some(t) => self.links.get_mut(&t).unwrap().1 = Some(key),
            None => self.head = Some(key),
        }
        self.tail = Some(key);
    }
    fn remove(&mut self, key: u64) {
        let Some((prev, next)) = self.links.remove(&key) else {
            return;
        };
        match prev {
            Some(p) => self.links.get_mut(&p).unwrap().1 = next,
            None => self.head = next,
        }
        match next {
            Some(n) => self.links.get_mut(&n).unwrap().0 = prev,
            None => self.tail = prev,
        }
    }
    fn pop(&mut self) -> Option<u64> {
        let head = self.head?;
        self.remove(head);
        Some(head)
    }
}

/// The hand-written graph: columns, one source cell.
struct Reference {
    levels: FxMap<u64, u8>,
    computed: FxMap<u64, u8>,
    queues: Vec<Ordered>,
    first: usize,
    source: Option<(u64, u8)>,
    writes: Vec<LevelChange>,
}

const NEIGHBORS: [(i32, i32); 8] = [
    (-1, -1),
    (-1, 0),
    (-1, 1),
    (0, -1),
    (0, 1),
    (1, -1),
    (1, 0),
    (1, 1),
];

impl Reference {
    fn new() -> Self {
        Self {
            levels: FxMap::default(),
            computed: FxMap::default(),
            queues: (0..=MAX_LEVEL + 1).map(|_| Ordered::default()).collect(),
            first: usize::MAX,
            source: None,
            writes: Vec::new(),
        }
    }
    fn top() -> u8 {
        MAX_LEVEL as u8 + 1
    }
    fn level(&self, p: u64) -> u8 {
        self.levels.get(&p).copied().unwrap_or(Self::top())
    }
    fn own(&self, p: u64) -> u8 {
        match self.source {
            Some((s, l)) if s == p => l,
            _ => Self::top(),
        }
    }
    fn set(&mut self, p: u64, level: u8) {
        let old = if level == Self::top() {
            self.levels.remove(&p)
        } else {
            self.levels.insert(p, level)
        };
        let (x, z) = unpack(p);
        self.writes.push(LevelChange {
            cell: Cell::column(x, z),
            old: old.map(u32::from),
            new: (level != Self::top()).then_some(u32::from(level)),
        });
    }
    fn computed_from_scratch(&self, p: u64) -> u8 {
        let mut best = self.own(p);
        let (x, z) = unpack(p);
        for (dx, dz) in NEIGHBORS {
            if best == 0 {
                break;
            }
            best = best.min(self.level(pack(x + dx, z + dz)).saturating_add(1));
        }
        best.min(Self::top())
    }
    fn recheck(&mut self, p: u64, computed: u8) {
        let level = self.level(p);
        let old = self.computed.get(&p).copied();
        let old_bucket = old.map(|c| level.min(c));
        if computed == level {
            if let Some(bucket) = old_bucket {
                self.queues[bucket as usize].remove(p);
                self.computed.remove(&p);
            }
            return;
        }
        let bucket = level.min(computed);
        if old_bucket.is_some_and(|b| b != bucket) {
            self.queues[old_bucket.unwrap() as usize].remove(p);
        }
        self.queues[bucket as usize].add(p);
        self.first = self.first.min(bucket as usize);
        self.computed.insert(p, computed);
    }
    fn check_source(&mut self, p: u64, lowered: bool) {
        let computed = if lowered {
            let pending = self.computed.get(&p).copied().unwrap_or(self.level(p));
            pending.min(self.own(p))
        } else {
            self.computed_from_scratch(p)
        };
        self.recheck(p, computed);
    }
    fn move_source(&mut self, p: u64, level: u8) {
        if let Some((old, _)) = self.source.take() {
            self.check_source(old, false);
        }
        self.source = Some((p, level));
        self.check_source(p, true);
    }
    fn run(&mut self) {
        loop {
            while self.first < self.queues.len() && self.queues[self.first].head.is_none() {
                self.first += 1;
            }
            if self.first >= self.queues.len() {
                self.first = usize::MAX;
                return;
            }
            let p = self.queues[self.first].pop().unwrap();
            let computed = self.computed.remove(&p).unwrap();
            let level = self.level(p);
            let (x, z) = unpack(p);
            if computed < level {
                self.set(p, computed);
                if computed < MAX_LEVEL as u8 {
                    for (dx, dz) in NEIGHBORS {
                        let n = pack(x + dx, z + dz);
                        let pending = self.computed.get(&n).copied().unwrap_or(self.level(n));
                        self.recheck(n, pending.min(computed + 1));
                    }
                }
            } else if computed > level {
                self.set(p, Self::top());
                if computed != Self::top() {
                    self.recheck(p, computed);
                }
                for (dx, dz) in NEIGHBORS {
                    let n = pack(x + dx, z + dz);
                    let c = self.computed_from_scratch(n);
                    self.recheck(n, c);
                }
            }
        }
    }
}

fn reference(level: u8) -> (f64, Vec<LevelChange>) {
    let mut g = Reference::new();
    let mut log = Vec::new();
    g.move_source(pack(0, 0), level);
    g.run();
    g.writes.clear();
    let start = Instant::now();
    for x in 1..=MOVES {
        g.move_source(pack(x, 0), level);
        g.run();
        log.append(&mut g.writes);
    }
    (start.elapsed().as_secs_f64() * 1e3, log)
}

fn quasar(level: u32, mode: UpdateMode) -> (f64, Vec<LevelChange>) {
    let mut g = DistanceGraph::with_mode(Neighborhood::Columns, MAX_LEVEL, mode);
    g.set_write_log(true);
    let id = g.add_ticket(PLAYER, Cell::column(0, 0), level);
    g.run(usize::MAX);
    g.drain_writes();
    g.drain_changes();
    let mut log = Vec::new();
    let start = Instant::now();
    for x in 1..=MOVES {
        g.move_ticket(id, Cell::column(x, 0), level);
        g.run(usize::MAX);
        log.append(&mut g.drain_writes());
    }
    let ms = start.elapsed().as_secs_f64() * 1e3;
    g.drain_changes();
    (ms, log)
}

fn best(mut f: impl FnMut() -> (f64, Vec<LevelChange>)) -> (f64, Vec<LevelChange>) {
    let (mut ms, log) = f();
    for _ in 0..4 {
        ms = ms.min(f().0);
    }
    (ms, log)
}

fn main() {
    let check = std::env::args().any(|a| a == "--check");
    let mut ok = true;
    let mut cases = Vec::new();
    for (name, level) in [("view_12", 22u32), ("view_32", 2)] {
        let (reference_ms, expected) = best(|| reference(level as u8));
        let (deferred_ms, writes) = best(|| quasar(level, UpdateMode::Deferred));
        let (immediate_ms, _) = best(|| quasar(level, UpdateMode::Immediate));
        let same = writes == expected;
        let ratio = deferred_ms / reference_ms;
        let immediate_ratio = immediate_ms / reference_ms;
        ok &= same && ratio <= 1.25 && immediate_ratio <= 1.25;
        cases.push(format!(
            "{{\"case\":\"{name}\",\"ticket_level\":{level},\"writes\":{},\"same_writes\":{same},\
             \"reference_ms\":{reference_ms:.1},\"deferred_ms\":{deferred_ms:.1},\
             \"immediate_ms\":{immediate_ms:.1},\"deferred_ratio\":{ratio:.2},\
             \"immediate_ratio\":{immediate_ratio:.2}}}",
            expected.len()
        ));
    }
    println!("[{}]", cases.join(",\n "));
    if check && !ok {
        eprintln!("graph benchmark: writes differ or DistanceGraph is over 1.25x the reference");
        std::process::exit(1);
    }
}
