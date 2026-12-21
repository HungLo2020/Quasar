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

/// Tickets plus the propagated level of every cell within reach.
#[derive(Debug, Clone)]
pub struct DistanceGraph {
    neighborhood: Neighborhood,
    max_level: u32,
    levels: HashMap<Cell, u32>,
    tickets: BTreeMap<TicketId, Ticket>,
    by_cell: BTreeMap<Cell, BTreeMap<TicketId, u32>>,
    next_id: u64,
    now: u64,
    /// Original level of every cell touched since the last drain.
    changed: BTreeMap<Cell, Option<u32>>,
    mode: UpdateMode,
    /// Deferred mode: buckets of waiting cells (with their queue stamp).
    buckets: BTreeMap<u32, VecDeque<(Cell, u64)>>,
    /// Deferred mode: each waiting cell's bucket, stamp and computed level.
    waiting: HashMap<Cell, (u32, u64, u32)>,
    stamp: u64,
    /// Every level write in order, when enabled.
    writes: Option<Vec<LevelChange>>,
}

impl DistanceGraph {
    /// A graph in which levels above `max_level` are dropped.
    pub fn new(neighborhood: Neighborhood, max_level: u32) -> Self {
        Self {
            neighborhood,
            max_level,
            levels: HashMap::new(),
            tickets: BTreeMap::new(),
            by_cell: BTreeMap::new(),
            next_id: 0,
            now: 0,
            changed: BTreeMap::new(),
            mode: UpdateMode::Immediate,
            buckets: BTreeMap::new(),
            waiting: HashMap::new(),
            stamp: 0,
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
            let Some(cell) = self.pop_waiting() else {
                break;
            };
            budget -= 1;
            let (_, _, computed) = self.waiting.remove(&cell).expect("waiting cell");
            let level = self.raw_level(cell);
            let top = self.top();
            if computed < level {
                self.set(cell, Some(computed));
                self.check_neighbors(cell, computed, true);
            } else if computed > level {
                self.set(cell, None);
                if computed != top {
                    self.enqueue(cell, computed, computed);
                }
                self.check_neighbors(cell, level, false);
            }
        }
        budget
    }

    /// Whether deferred work is queued.
    pub fn has_work(&self) -> bool {
        !self.waiting.is_empty()
    }

    /// Number of cells waiting in deferred mode.
    pub fn pending(&self) -> usize {
        self.waiting.len()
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
        self.levels.get(&cell).copied()
    }

    /// Number of cells that have a level.
    pub fn len(&self) -> usize {
        self.levels.len()
    }

    pub fn is_empty(&self) -> bool {
        self.levels.is_empty()
    }

    /// Every cell with a level, in cell order.
    pub fn cells(&self) -> Vec<(Cell, u32)> {
        let mut cells: Vec<_> = self.levels.iter().map(|(c, l)| (*c, *l)).collect();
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
        self.by_cell.entry(cell).or_default().insert(id, level);
        if self.mode == UpdateMode::Deferred {
            self.check_source(cell, true);
        } else if level <= self.max_level && self.level(cell).is_none_or(|current| level < current)
        {
            self.set(cell, Some(level));
            self.lower([(level, cell)]);
        }
        id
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
        self.by_cell.entry(cell).or_default().insert(id, level);
        if self.mode == UpdateMode::Deferred {
            self.check_source(cell, true);
        } else if level <= self.max_level && self.level(cell).is_none_or(|current| level < current)
        {
            self.set(cell, Some(level));
            self.lower([(level, cell)]);
        }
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
    pub fn drain_changes(&mut self) -> Vec<LevelChange> {
        let changed = std::mem::take(&mut self.changed);
        changed
            .into_iter()
            .filter_map(|(cell, old)| {
                let new = self.level(cell);
                (old != new).then_some(LevelChange { cell, old, new })
            })
            .collect()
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

    fn own_level(&self, cell: Cell) -> Option<u32> {
        self.by_cell
            .get(&cell)
            .and_then(|t| t.values().copied().min())
            .filter(|l| *l <= self.max_level)
    }

    fn set(&mut self, cell: Cell, level: Option<u32>) {
        let old = match level {
            Some(level) => self.levels.insert(cell, level),
            None => self.levels.remove(&cell),
        };
        self.changed.entry(cell).or_insert(old);
        if let Some(writes) = &mut self.writes {
            writes.push(LevelChange {
                cell,
                old,
                new: level,
            });
        }
    }

    /// The "no level" level of deferred mode.
    fn top(&self) -> u32 {
        self.max_level.saturating_add(1)
    }

    fn raw_level(&self, cell: Cell) -> u32 {
        self.level(cell).unwrap_or(self.top())
    }

    /// Deferred mode: the minimum of the cell's own ticket level and each
    /// neighbor's level + 1.
    fn computed(&self, cell: Cell) -> u32 {
        let top = self.top();
        let mut best = self.own_level(cell).unwrap_or(top);
        for n in self.neighborhood.neighbors(cell) {
            if best == 0 {
                break;
            }
            best = best.min(self.raw_level(n).saturating_add(1));
        }
        best.min(top)
    }

    fn pop_waiting(&mut self) -> Option<Cell> {
        loop {
            let mut entry = self.buckets.first_entry()?;
            let bucket = *entry.key();
            let popped = entry.get_mut().pop_front();
            if entry.get().is_empty() {
                entry.remove();
            }
            let Some((cell, stamp)) = popped else {
                continue;
            };
            if self
                .waiting
                .get(&cell)
                .is_some_and(|w| w.0 == bucket && w.1 == stamp)
            {
                return Some(cell);
            }
        }
    }

    /// Queues `cell` with `computed` in `bucket`. A cell already waiting in
    /// that bucket keeps its place.
    fn enqueue(&mut self, cell: Cell, bucket: u32, computed: u32) {
        if let Some(waiting) = self.waiting.get_mut(&cell)
            && waiting.0 == bucket
        {
            waiting.2 = computed;
            return;
        }
        let stamp = self.stamp;
        self.stamp += 1;
        self.waiting.insert(cell, (bucket, stamp, computed));
        self.buckets
            .entry(bucket)
            .or_default()
            .push_back((cell, stamp));
    }

    /// Deferred mode: records `cell`'s new computed level (dequeues it when
    /// that equals its level).
    fn recheck(&mut self, cell: Cell, computed: u32) {
        let level = self.raw_level(cell);
        if computed == level {
            self.waiting.remove(&cell);
        } else {
            self.enqueue(cell, level.min(computed), computed);
        }
    }

    fn check_source(&mut self, cell: Cell, lowered: bool) {
        let computed = if lowered {
            let pending = self.waiting.get(&cell).map(|w| w.2);
            let own = self.own_level(cell).unwrap_or(self.top());
            pending.unwrap_or(self.raw_level(cell)).min(own)
        } else {
            self.computed(cell)
        };
        self.recheck(cell, computed);
    }

    fn check_neighbors(&mut self, cell: Cell, level: u32, lowered: bool) {
        if lowered && level.saturating_add(1) > self.max_level {
            return;
        }
        for n in self.neighborhood.neighbors(cell) {
            let computed = if lowered {
                let pending = self.waiting.get(&n).map(|w| w.2);
                pending.unwrap_or(self.raw_level(n)).min(level + 1)
            } else {
                self.computed(n)
            };
            self.recheck(n, computed);
        }
    }

    /// Propagates lower levels outward from seeds already set in the graph.
    fn lower(&mut self, seeds: impl IntoIterator<Item = (u32, Cell)>) {
        let mut queue: BinaryHeap<Reverse<(u32, Cell)>> = seeds.into_iter().map(Reverse).collect();
        while let Some(Reverse((level, cell))) = queue.pop() {
            if self.level(cell) != Some(level) {
                continue;
            }
            let next = level + 1;
            if next > self.max_level {
                continue;
            }
            for n in self.neighborhood.neighbors(cell) {
                if self.level(n).is_none_or(|l| next < l) {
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
            for n in self.neighborhood.neighbors(cell) {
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
