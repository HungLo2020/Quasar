//! Tickets and the level-based distance graph.
//!
//! A ticket asks for a cell to be kept at a *level*: lower is stronger. Each
//! cell's level is the minimum over all tickets of `ticket level + steps`,
//! where steps are Chebyshev distance through the neighborhood. Cells whose
//! level would exceed [`DistanceGraph::max_level`] have no level. This is
//! the shape of Minecraft's chunk ticket system (player tickets, forced
//! chunks, portal tickets with timeouts), kept generic so any game can map
//! level thresholds to its own load statuses.
//!
//! Updates are incremental: adding a ticket lowers levels outward from it;
//! removing one clears the cells that depended on it and re-propagates from
//! the surviving border, like light removal. Results never depend on hash
//! order, so the same ticket operations give the same levels and the same
//! change lists on every run.
//!
//! [`UpdateMode::Deferred`] queues ticket edits instead and propagates them
//! when the game calls [`DistanceGraph::run`], with a work budget, so
//! several edits share one run and a large update can be spread over
//! frames. Its processing order is defined (see [`UpdateMode::Deferred`]),
//! and [`DistanceGraph::set_write_log`] records every level write in that
//! order, intermediate ones included.

use crate::cell::{Cell, Neighborhood};
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BinaryHeap, HashMap, VecDeque};
use std::hash::{BuildHasherDefault, Hasher};

/// A kind of ticket. Kinds with a lifetime expire that many ticks after they
/// were added (Minecraft's portal and post-teleport tickets).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
pub struct TicketKind {
    pub name: &'static str,
    pub lifetime: Option<u64>,
}

impl TicketKind {
    pub const fn new(name: &'static str) -> Self {
        Self {
            name,
            lifetime: None,
        }
    }

    pub const fn expiring(name: &'static str, lifetime: u64) -> Self {
        Self {
            name,
            lifetime: Some(lifetime),
        }
    }
}

/// Handle for removing a ticket. Ids are never reused.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
pub struct TicketId(pub u64);

/// One ticket.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Ticket {
    pub kind: TicketKind,
    pub cell: Cell,
    pub level: u32,
    /// The tick at which the ticket expires, from the kind's lifetime.
    pub expires_at: Option<u64>,
}

/// A cell whose level changed. `None` means the cell has no level.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct LevelChange {
    pub cell: Cell,
    pub old: Option<u32>,
    pub new: Option<u32>,
}

/// When a [`DistanceGraph`] propagates ticket edits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UpdateMode {
    /// Every ticket edit propagates at once and completely (the default).
    #[default]
    Immediate,
    /// Ticket edits only queue work; [`DistanceGraph::run`] does it. This is
    /// the classic incremental min-fixed-point level graph, and its order is
    /// part of the contract:
    ///
    /// * Levels run from 0 to `max_level + 1`, where the top level means
    ///   "no level". A cell's *computed* level is the minimum of its own
    ///   ticket level and each neighbor's level + 1, capped at the top.
    /// * A cell whose computed level differs from its level waits in bucket
    ///   `min(level, computed)`. Buckets are processed lowest first, FIFO
    ///   inside a bucket; a cell already waiting in the right bucket keeps
    ///   its place, and one whose bucket changes moves to the end of the
    ///   new one.
    /// * A ticket edit re-checks the ticket's cell. Lowering a cell to
    ///   `level` checks each neighbor (in [`Neighborhood::neighbors`]
    ///   order) with `min(its pending computed level, level + 1)`, unless
    ///   `level + 1` is above `max_level`.
    /// * Raising a cell first writes the top level, re-queues the cell with
    ///   its computed level (in bucket `computed`) unless that is the top,
    ///   and re-checks each neighbor from scratch.
    ///
    /// Each processed cell costs one unit of [`DistanceGraph::run`]'s
    /// budget. Levels converge to the same values as
    /// [`Immediate`](Self::Immediate).
    Deferred,
}

/// rustc's Fx hash: cells are small integers, so a cryptographic hash
/// only costs time. Nothing iterates the maps in hash order.
#[derive(Default, Clone, Copy)]
struct FxHasher(u64);

impl Hasher for FxHasher {
    fn finish(&self) -> u64 {
        self.0
    }
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.add(u64::from(b));
        }
    }
    fn write_u32(&mut self, v: u32) {
        self.add(u64::from(v));
    }
    fn write_i32(&mut self, v: i32) {
        self.add(u64::from(v as u32));
    }
    fn write_u64(&mut self, v: u64) {
        self.add(v);
    }
}

impl FxHasher {
    #[inline]
    fn add(&mut self, v: u64) {
        self.0 = (self.0.rotate_left(5) ^ v).wrapping_mul(0x51_7c_c1_b7_27_22_0a_95);
    }
}

type FxMap<K, V> = HashMap<K, V, BuildHasherDefault<FxHasher>>;

/// "No slot" in the bucket lists.
const NIL: u32 = u32::MAX;
/// A slot's `computed` while the cell is not waiting.
const IDLE: u32 = u32::MAX;

/// Everything the graph keeps about one cell, in one place: its level, its
/// strongest ticket and, while it waits in deferred mode, its computed
/// level and links in its bucket's list.
#[derive(Debug, Clone, Copy)]
struct Slot {
    cell: Cell,
    /// `top` for "no level".
    level: u32,
    /// Strongest ticket level here (`top` for none or too weak).
    own: u32,
    /// Pending computed level, or [`IDLE`].
    computed: u32,
    bucket: u32,
    prev: u32,
    next: u32,
}

/// Neighbor offsets in [`Neighborhood::neighbors`] order.
fn offsets(neighborhood: Neighborhood) -> &'static [(i32, i32, i32)] {
    const COLUMNS: [(i32, i32, i32); 8] = [
        (-1, 0, -1),
        (-1, 0, 0),
        (-1, 0, 1),
        (0, 0, -1),
        (0, 0, 1),
        (1, 0, -1),
        (1, 0, 0),
        (1, 0, 1),
    ];
    const PLANE: [(i32, i32, i32); 8] = [
        (-1, -1, 0),
        (-1, 0, 0),
        (-1, 1, 0),
        (0, -1, 0),
        (0, 1, 0),
        (1, -1, 0),
        (1, 0, 0),
        (1, 1, 0),
    ];
    const VOLUME: [(i32, i32, i32); 26] = {
        let mut out = [(0, 0, 0); 26];
        let mut i = 0;
        let mut dx = -1;
        while dx <= 1 {
            let mut dy = -1;
            while dy <= 1 {
                let mut dz = -1;
                while dz <= 1 {
                    if dx != 0 || dy != 0 || dz != 0 {
                        out[i] = (dx, dy, dz);
                        i += 1;
                    }
                    dz += 1;
                }
                dy += 1;
            }
            dx += 1;
        }
        out
    };
    match neighborhood {
        Neighborhood::Columns => &COLUMNS,
        Neighborhood::Plane => &PLANE,
        Neighborhood::Volume => &VOLUME,
    }
}

/// Tickets plus the propagated level of every cell within reach.
///
/// Cells live in one slot table keyed by a fast hash, and deferred-mode
/// buckets are intrusive lists through the slots, so queueing, moving and
/// dequeuing a cell never allocates or leaves stale entries behind.
#[derive(Debug, Clone)]
pub struct DistanceGraph {
    neighborhood: Neighborhood,
    offsets: &'static [(i32, i32, i32)],
    max_level: u32,
    /// `max_level + 1`: "no level".
    top: u32,
    index: FxMap<Cell, u32>,
    slots: Vec<Slot>,
    free: Vec<u32>,
    /// Cells with a level.
    len: usize,
    tickets: BTreeMap<TicketId, Ticket>,
    by_cell: BTreeMap<Cell, BTreeMap<TicketId, u32>>,
    next_id: u64,
    now: u64,
    /// Original level of every cell touched since the last drain.
    changed: FxMap<Cell, Option<u32>>,
    track_changes: bool,
    mode: UpdateMode,
    /// Deferred mode: head and tail slot of each bucket, grown on demand.
    heads: Vec<u32>,
    tails: Vec<u32>,
    /// No bucket below this one holds a cell.
    lowest: usize,
    waiting: usize,
    /// Every level write in order, when enabled.
    writes: Option<Vec<LevelChange>>,
}

impl DistanceGraph {
    /// A graph in which levels above `max_level` are dropped.
    pub fn new(neighborhood: Neighborhood, max_level: u32) -> Self {
        let top = max_level.saturating_add(1);
        Self {
            neighborhood,
            offsets: offsets(neighborhood),
            max_level,
            top,
            index: FxMap::default(),
            slots: Vec::new(),
            free: Vec::new(),
            len: 0,
            tickets: BTreeMap::new(),
            by_cell: BTreeMap::new(),
            next_id: 0,
            now: 0,
            changed: FxMap::default(),
            track_changes: true,
            mode: UpdateMode::Immediate,
            heads: Vec::new(),
            tails: Vec::new(),
            lowest: usize::MAX,
            waiting: 0,
            writes: None,
        }
    }

    /// Like [`new`](Self::new) with an [`UpdateMode`].
    pub fn with_mode(neighborhood: Neighborhood, max_level: u32, mode: UpdateMode) -> Self {
        Self {
            mode,
            ..Self::new(neighborhood, max_level)
        }
    }

    pub fn mode(&self) -> UpdateMode {
        self.mode
    }

    /// Switches mode. Work still queued from deferred mode is finished
    /// first.
    pub fn set_mode(&mut self, mode: UpdateMode) {
        self.run(usize::MAX);
        self.mode = mode;
    }

    /// Deferred mode: processes up to `budget` queued cells (see
    /// [`UpdateMode::Deferred`] for the order) and returns the unused
    /// budget. Levels are final once [`has_work`](Self::has_work) is false.
    /// In immediate mode there is never work and this returns `budget`.
    pub fn run(&mut self, mut budget: usize) -> usize {
        while budget > 0 {
            let Some(slot) = self.pop_waiting() else {
                break;
            };
            budget -= 1;
            let Slot {
                cell,
                level,
                computed,
                ..
            } = self.slots[slot as usize];
            self.slots[slot as usize].computed = IDLE;
            if computed < level {
                self.write(slot, computed);
                self.check_neighbors(cell, computed, true);
            } else if computed > level {
                self.write(slot, self.top);
                if computed != self.top {
                    self.enqueue(slot, computed, computed);
                }
                self.check_neighbors(cell, level, false);
            }
            self.release(slot);
        }
        budget
    }

    /// Whether deferred work is queued.
    pub fn has_work(&self) -> bool {
        self.waiting > 0
    }

    /// Number of cells waiting in deferred mode.
    pub fn pending(&self) -> usize {
        self.waiting
    }

    /// Starts or stops recording every level write in order
    /// ([`drain_writes`](Self::drain_writes)). Stopping drops the log.
    pub fn set_write_log(&mut self, on: bool) {
        match (on, self.writes.is_some()) {
            (true, false) => self.writes = Some(Vec::new()),
            (false, true) => self.writes = None,
            _ => {}
        }
    }

    /// Returns and clears the write log: every level write since the last
    /// call, in the order it happened, including cells written several
    /// times (a raise writes "no level" before the cell is lowered again).
    /// Empty while the log is off.
    pub fn drain_writes(&mut self) -> Vec<LevelChange> {
        self.writes.as_mut().map(std::mem::take).unwrap_or_default()
    }

    /// Turns the net change set read by
    /// [`drain_changes`](Self::drain_changes) on (the default) or off. A
    /// game that reads only the write log turns it off and saves its
    /// bookkeeping on every write; turning it off drops what was recorded.
    pub fn set_change_tracking(&mut self, on: bool) {
        self.track_changes = on;
        if !on {
            self.changed = FxMap::default();
        }
    }

    pub fn neighborhood(&self) -> Neighborhood {
        self.neighborhood
    }

    pub fn max_level(&self) -> u32 {
        self.max_level
    }

    /// The current tick, as last passed to [`DistanceGraph::advance`].
    pub fn now(&self) -> u64 {
        self.now
    }

    /// The level of a cell, if it has one.
    pub fn level(&self, cell: Cell) -> Option<u32> {
        let level = self.raw_level(cell);
        (level != self.top).then_some(level)
    }

    /// Number of cells that have a level.
    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Every cell with a level, in cell order.
    pub fn cells(&self) -> Vec<(Cell, u32)> {
        let mut cells: Vec<_> = self
            .index
            .values()
            .map(|&i| &self.slots[i as usize])
            .filter(|s| s.level != self.top)
            .map(|s| (s.cell, s.level))
            .collect();
        cells.sort_unstable();
        cells
    }

    /// Every ticket, in id order.
    pub fn tickets(&self) -> impl Iterator<Item = (TicketId, &Ticket)> {
        self.tickets.iter().map(|(id, t)| (*id, t))
    }

    pub fn ticket(&self, id: TicketId) -> Option<&Ticket> {
        self.tickets.get(&id)
    }

    /// Adds a ticket and propagates its level. A ticket above the graph's
    /// maximum level is kept but affects nothing.
    pub fn add_ticket(&mut self, kind: TicketKind, cell: Cell, level: u32) -> TicketId {
        let cell = self.neighborhood.flatten(cell);
        let id = TicketId(self.next_id);
        self.next_id += 1;
        let expires_at = kind.lifetime.map(|l| self.now + l);
        self.tickets.insert(
            id,
            Ticket {
                kind,
                cell,
                level,
                expires_at,
            },
        );
        self.place(id, cell, level);
        id
    }

    /// Indexes a ticket at `cell` and propagates it.
    fn place(&mut self, id: TicketId, cell: Cell, level: u32) {
        self.by_cell.entry(cell).or_default().insert(id, level);
        self.refresh_own(cell);
        if self.mode == UpdateMode::Deferred {
            self.check_source(cell, true);
        } else if level <= self.max_level && self.level(cell).is_none_or(|current| level < current)
        {
            self.set(cell, Some(level));
            self.lower([(level, cell)]);
        }
    }

    /// Removes a ticket and re-propagates. Returns the removed ticket.
    pub fn remove_ticket(&mut self, id: TicketId) -> Option<Ticket> {
        let ticket = self.tickets.remove(&id)?;
        let at = self.by_cell.get_mut(&ticket.cell).expect("ticket index");
        at.remove(&id);
        let remaining = at.values().copied().min();
        if at.is_empty() {
            self.by_cell.remove(&ticket.cell);
        }
        self.refresh_own(ticket.cell);
        if self.mode == UpdateMode::Deferred {
            self.check_source(ticket.cell, false);
            return Some(ticket);
        }
        let stronger_or_equal = remaining.is_some_and(|r| r <= ticket.level);
        if self.level(ticket.cell) == Some(ticket.level) && !stronger_or_equal {
            self.raise(ticket.cell);
        }
        Some(ticket)
    }

    /// Moves a ticket to another cell or level, keeping its id and expiry.
    /// Equivalent to removing and re-adding it.
    pub fn move_ticket(&mut self, id: TicketId, cell: Cell, level: u32) -> bool {
        let Some(old) = self.remove_ticket(id) else {
            return false;
        };
        let cell = self.neighborhood.flatten(cell);
        self.tickets.insert(id, Ticket { cell, level, ..old });
        self.place(id, cell, level);
        true
    }

    /// Advances the clock to `now` and removes expired tickets in id order.
    /// Returns the removed tickets.
    pub fn advance(&mut self, now: u64) -> Vec<(TicketId, Ticket)> {
        self.now = now;
        let expired: Vec<TicketId> = self
            .tickets
            .iter()
            .filter(|(_, t)| t.expires_at.is_some_and(|e| e <= now))
            .map(|(id, _)| *id)
            .collect();
        expired
            .into_iter()
            .filter_map(|id| self.remove_ticket(id).map(|t| (id, t)))
            .collect()
    }

    /// Returns and clears the cells whose level changed since the last call,
    /// in cell order. Cells that changed and changed back are left out.
    /// Empty while change tracking is off
    /// ([`set_change_tracking`](Self::set_change_tracking)).
    pub fn drain_changes(&mut self) -> Vec<LevelChange> {
        let changed = std::mem::take(&mut self.changed);
        let mut out: Vec<LevelChange> = changed
            .into_iter()
            .filter_map(|(cell, old)| {
                let new = self.level(cell);
                (old != new).then_some(LevelChange { cell, old, new })
            })
            .collect();
        out.sort_unstable_by_key(|c| c.cell);
        out
    }

    /// Recomputes every level from scratch. Used by tests to check the
    /// incremental updates; games never need it.
    pub fn recompute(&self) -> Vec<(Cell, u32)> {
        let mut scratch = DistanceGraph::new(self.neighborhood, self.max_level);
        for ticket in self.tickets.values() {
            scratch.add_ticket(ticket.kind, ticket.cell, ticket.level);
        }
        scratch.cells()
    }

    #[inline]
    fn slot(&self, cell: Cell) -> Option<u32> {
        self.index.get(&cell).copied()
    }

    fn slot_or_insert(&mut self, cell: Cell) -> u32 {
        if let Some(&slot) = self.index.get(&cell) {
            return slot;
        }
        let fresh = Slot {
            cell,
            level: self.top,
            own: self.top,
            computed: IDLE,
            bucket: 0,
            prev: NIL,
            next: NIL,
        };
        let slot = match self.free.pop() {
            Some(slot) => {
                self.slots[slot as usize] = fresh;
                slot
            }
            None => {
                self.slots.push(fresh);
                (self.slots.len() - 1) as u32
            }
        };
        self.index.insert(cell, slot);
        slot
    }

    /// Frees a slot that holds nothing: no level, no ticket, not waiting.
    fn release(&mut self, slot: u32) {
        let s = &self.slots[slot as usize];
        if s.level == self.top && s.own == self.top && s.computed == IDLE {
            self.index.remove(&s.cell);
            self.free.push(slot);
        }
    }

    fn refresh_own(&mut self, cell: Cell) {
        let own = self.own_level(cell).unwrap_or(self.top);
        match self.slot(cell) {
            Some(slot) => {
                self.slots[slot as usize].own = own;
                self.release(slot);
            }
            None if own != self.top => {
                let slot = self.slot_or_insert(cell);
                self.slots[slot as usize].own = own;
            }
            None => {}
        }
    }

    fn own_level(&self, cell: Cell) -> Option<u32> {
        self.by_cell
            .get(&cell)
            .and_then(|t| t.values().copied().min())
            .filter(|l| *l <= self.max_level)
    }

    /// Writes `level` (`top`: none) into a slot, recording the change.
    #[inline]
    fn write(&mut self, slot: u32, level: u32) {
        let top = self.top;
        let s = &mut self.slots[slot as usize];
        let old = s.level;
        s.level = level;
        let cell = s.cell;
        match (old == top, level == top) {
            (true, false) => self.len += 1,
            (false, true) => self.len -= 1,
            _ => {}
        }
        let old = (old != top).then_some(old);
        if self.track_changes {
            self.changed.entry(cell).or_insert(old);
        }
        if let Some(writes) = &mut self.writes {
            writes.push(LevelChange {
                cell,
                old,
                new: (level != top).then_some(level),
            });
        }
    }

    fn set(&mut self, cell: Cell, level: Option<u32>) {
        let level = level.unwrap_or(self.top);
        let slot = match self.slot(cell) {
            Some(slot) => slot,
            None if level == self.top => return,
            None => self.slot_or_insert(cell),
        };
        self.write(slot, level);
        self.release(slot);
    }

    #[inline]
    fn raw_level(&self, cell: Cell) -> u32 {
        match self.index.get(&cell) {
            Some(&slot) => self.slots[slot as usize].level,
            None => self.top,
        }
    }

    #[inline]
    fn offset(cell: Cell, (dx, dy, dz): (i32, i32, i32)) -> Cell {
        Cell::new(cell.x + dx, cell.y + dy, cell.z + dz)
    }

    /// Deferred mode: the minimum of the cell's own ticket level and each
    /// neighbor's level + 1.
    fn computed(&self, cell: Cell, own: u32) -> u32 {
        let top = self.top;
        let mut best = own;
        for &o in self.offsets {
            if best == 0 {
                break;
            }
            best = best.min(self.raw_level(Self::offset(cell, o)).saturating_add(1));
        }
        best.min(top)
    }

    fn pop_waiting(&mut self) -> Option<u32> {
        while self.lowest < self.heads.len() {
            let head = self.heads[self.lowest];
            if head != NIL {
                self.unlink(head);
                return Some(head);
            }
            self.lowest += 1;
        }
        None
    }

    fn unlink(&mut self, slot: u32) {
        let Slot {
            prev, next, bucket, ..
        } = self.slots[slot as usize];
        match prev {
            NIL => self.heads[bucket as usize] = next,
            p => self.slots[p as usize].next = next,
        }
        match next {
            NIL => self.tails[bucket as usize] = prev,
            n => self.slots[n as usize].prev = prev,
        }
        self.waiting -= 1;
    }

    /// Queues a slot with `computed` in `bucket`. A cell already waiting in
    /// that bucket keeps its place; one waiting in another moves to the end
    /// of this one.
    fn enqueue(&mut self, slot: u32, bucket: u32, computed: u32) {
        let s = self.slots[slot as usize];
        if s.computed != IDLE {
            if s.bucket == bucket {
                self.slots[slot as usize].computed = computed;
                return;
            }
            self.unlink(slot);
        }
        if bucket as usize >= self.heads.len() {
            self.heads.resize(bucket as usize + 1, NIL);
            self.tails.resize(bucket as usize + 1, NIL);
        }
        let tail = self.tails[bucket as usize];
        {
            let s = &mut self.slots[slot as usize];
            s.computed = computed;
            s.bucket = bucket;
            s.prev = tail;
            s.next = NIL;
        }
        match tail {
            NIL => self.heads[bucket as usize] = slot,
            t => self.slots[t as usize].next = slot,
        }
        self.tails[bucket as usize] = slot;
        self.lowest = self.lowest.min(bucket as usize);
        self.waiting += 1;
    }

    /// Deferred mode: records a cell's new computed level (dequeues it when
    /// that equals its level).
    #[inline]
    fn recheck(&mut self, cell: Cell, slot: Option<u32>, computed: u32) {
        let level = match slot {
            Some(slot) => self.slots[slot as usize].level,
            None => self.top,
        };
        if computed == level {
            if let Some(slot) = slot
                && self.slots[slot as usize].computed != IDLE
            {
                self.unlink(slot);
                self.slots[slot as usize].computed = IDLE;
                self.release(slot);
            }
        } else {
            let slot = match slot {
                Some(slot) => slot,
                None => self.slot_or_insert(cell),
            };
            self.enqueue(slot, level.min(computed), computed);
        }
    }

    fn check_source(&mut self, cell: Cell, lowered: bool) {
        let slot = self.slot(cell);
        let (level, own, pending) = match slot {
            Some(slot) => {
                let s = self.slots[slot as usize];
                (s.level, s.own, (s.computed != IDLE).then_some(s.computed))
            }
            None => (self.top, self.top, None),
        };
        let computed = if lowered {
            pending.unwrap_or(level).min(own)
        } else {
            self.computed(cell, own)
        };
        self.recheck(cell, slot, computed);
    }

    fn check_neighbors(&mut self, cell: Cell, level: u32, lowered: bool) {
        if lowered && level.saturating_add(1) > self.max_level {
            return;
        }
        for &o in self.offsets {
            let n = Self::offset(cell, o);
            let slot = self.slot(n);
            let computed = if lowered {
                let current = match slot {
                    Some(slot) => {
                        let s = &self.slots[slot as usize];
                        if s.computed != IDLE {
                            s.computed
                        } else {
                            s.level
                        }
                    }
                    None => self.top,
                };
                current.min(level + 1)
            } else {
                let own = slot.map_or(self.top, |s| self.slots[s as usize].own);
                self.computed(n, own)
            };
            self.recheck(n, slot, computed);
        }
    }

    /// Propagates lower levels outward from seeds already set in the graph.
    fn lower(&mut self, seeds: impl IntoIterator<Item = (u32, Cell)>) {
        let mut queue: BinaryHeap<Reverse<(u32, Cell)>> = seeds.into_iter().map(Reverse).collect();
        while let Some(Reverse((level, cell))) = queue.pop() {
            if self.raw_level(cell) != level {
                continue;
            }
            let next = level + 1;
            if next > self.max_level {
                continue;
            }
            for &o in self.offsets {
                let n = Self::offset(cell, o);
                if next < self.raw_level(n) {
                    self.set(n, Some(next));
                    queue.push(Reverse((next, n)));
                }
            }
        }
    }

    /// Clears every cell that may have depended on `start`'s level, then
    /// re-propagates from the cells around them that kept their levels and
    /// from tickets inside the cleared region.
    fn raise(&mut self, start: Cell) {
        let Some(old) = self.level(start) else {
            return;
        };
        self.set(start, None);
        let mut cleared = vec![start];
        let mut queue = VecDeque::from([(start, old)]);
        let mut border = Vec::new();
        while let Some((cell, old)) = queue.pop_front() {
            for &o in self.offsets {
                let n = Self::offset(cell, o);
                match self.level(n) {
                    Some(level) if level > old => {
                        self.set(n, None);
                        cleared.push(n);
                        queue.push_back((n, level));
                    }
                    Some(level) => border.push((level, n)),
                    None => {}
                }
            }
        }
        for cell in cleared {
            if let Some(own) = self.own_level(cell)
                && self.level(cell).is_none_or(|l| own < l)
            {
                self.set(cell, Some(own));
                border.push((own, cell));
            }
        }
        // Border cells may have been cleared after they were recorded.
        border.retain(|(level, cell)| self.level(*cell) == Some(*level));
        border.sort_unstable();
        border.dedup();
        self.lower(border);
    }
}
