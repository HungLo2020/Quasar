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
        if level <= self.max_level && self.level(cell).is_none_or(|current| level < current) {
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
        if level <= self.max_level && self.level(cell).is_none_or(|current| level < current) {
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
