//! Streaming: which cells to load and unload, in what order, under budgets.
//!
//! A [`Streamer`] owns a level's [`DistanceGraph`]. Cells at or below the
//! load level are *wanted*. Each [`Streamer::update`] returns a
//! [`StreamPlan`]: loads strongest first (lowest level, then cell order),
//! unloads weakest first (no level, then highest level, then cell order),
//! both capped per update. When the wanted set exceeds the memory budget the
//! weakest wanted cells are left out, or evicted if resident, so the budget
//! always keeps the cells nearest the sources.
//!
//! Loads may finish later (generation on worker threads, disk reads): a cell
//! is `Loading` until [`Streamer::complete`] reports its actual cost.

use crate::cell::{Cell, Neighborhood};
use crate::graph::{DistanceGraph, LevelChange, Ticket, TicketId, TicketKind};
use serde::{Deserialize, Serialize};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

/// Limits that keep streaming smooth and memory bounded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Budget {
    /// Loads started per update.
    pub loads_per_update: usize,
    /// Unloads per update. Evictions needed to stay within the resident
    /// limits count against this too.
    pub unloads_per_update: usize,
    /// Loads that may be in flight (started but not completed) at once.
    pub max_in_flight: usize,
    /// Most cells resident (loading or loaded) at once.
    pub max_cells: Option<usize>,
    /// Most bytes resident at once, from reported cell costs.
    pub max_bytes: Option<u64>,
    /// Cost assumed for a cell that is not loaded yet.
    pub estimated_cell_bytes: u64,
}

impl Default for Budget {
    fn default() -> Self {
        Self {
            loads_per_update: usize::MAX,
            unloads_per_update: usize::MAX,
            max_in_flight: usize::MAX,
            max_cells: None,
            max_bytes: None,
            estimated_cell_bytes: 0,
        }
    }
}

/// How a level streams.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamConfig {
    pub neighborhood: Neighborhood,
    /// Levels above this are dropped from the graph.
    pub max_level: u32,
    /// Cells at or below this level are wanted.
    pub load_level: u32,
    pub budget: Budget,
}

impl StreamConfig {
    /// Minecraft-style column streaming: full chunks at level 33 and below,
    /// propagation dropped past level 44 (border and generation levels sit
    /// between). Pair with [`minecraft_statuses`].
    pub fn minecraft() -> Self {
        Self {
            neighborhood: Neighborhood::Columns,
            max_level: 44,
            load_level: 33,
            budget: Budget::default(),
        }
    }

    /// Ticket level for a source that wants cells within `radius` steps
    /// loaded.
    pub fn source_level(&self, radius: u32) -> u32 {
        self.load_level.saturating_sub(radius)
    }
}

/// Maps levels to a game's load statuses. Thresholds ascend; a cell's
/// status is the first entry whose threshold its level does not exceed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StatusLadder {
    pub statuses: Vec<(u32, String)>,
}

impl StatusLadder {
    pub fn new(statuses: impl IntoIterator<Item = (u32, impl Into<String>)>) -> Self {
        let mut statuses: Vec<_> = statuses.into_iter().map(|(l, s)| (l, s.into())).collect();
        statuses.sort_by_key(|(l, _)| *l);
        Self { statuses }
    }

    /// The status name for a level, or `None` past the last threshold.
    pub fn status(&self, level: Option<u32>) -> Option<&str> {
        let level = level?;
        self.statuses
            .iter()
            .find(|(t, _)| level <= *t)
            .map(|(_, s)| s.as_str())
    }
}

/// Minecraft's chunk levels: entity ticking at 31 and below, block ticking
/// at 32, full at 33, and inaccessible (border and generation) above.
pub fn minecraft_statuses() -> StatusLadder {
    StatusLadder::new([
        (31, "entity_ticking"),
        (32, "block_ticking"),
        (33, "full"),
        (44, "inaccessible"),
    ])
}

/// Where a resident cell is in its life.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Residency {
    Loading,
    Loaded { bytes: u64 },
}

/// One update's work, in the order to do it: unloads first, then loads.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct StreamPlan {
    pub unload: Vec<Cell>,
    pub load: Vec<Cell>,
    /// Level changes since the last update, in cell order.
    pub changes: Vec<LevelChange>,
    /// Tickets that expired this update, in id order.
    pub expired: Vec<TicketId>,
}

impl StreamPlan {
    pub fn is_empty(&self) -> bool {
        self.unload.is_empty() && self.load.is_empty() && self.changes.is_empty()
    }
}

/// Counters for diagnostics and tests.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct StreamStats {
    pub wanted: usize,
    pub resident: usize,
    pub loading: usize,
    pub resident_bytes: u64,
    /// Wanted cells left out by the memory budget.
    pub over_budget: usize,
}

/// Streams one level.
#[derive(Debug, Clone)]
pub struct Streamer {
    config: StreamConfig,
    graph: DistanceGraph,
    /// Wanted cells by `(level, cell)`, and the level of each.
    wanted: BTreeSet<(u32, Cell)>,
    wanted_level: BTreeMap<Cell, u32>,
    resident: BTreeMap<Cell, Residency>,
    over_budget: usize,
}

impl Streamer {
    pub fn new(config: StreamConfig) -> Self {
        Self {
            graph: DistanceGraph::new(config.neighborhood, config.max_level),
            config,
            wanted: BTreeSet::new(),
            wanted_level: BTreeMap::new(),
            resident: BTreeMap::new(),
            over_budget: 0,
        }
    }

    pub fn config(&self) -> &StreamConfig {
        &self.config
    }

    /// Changes the budget; takes effect at the next update.
    pub fn set_budget(&mut self, budget: Budget) {
        self.config.budget = budget;
    }

    pub fn graph(&self) -> &DistanceGraph {
        &self.graph
    }

    pub fn add_ticket(&mut self, kind: TicketKind, cell: Cell, level: u32) -> TicketId {
        self.graph.add_ticket(kind, cell, level)
    }

    pub fn remove_ticket(&mut self, id: TicketId) -> Option<Ticket> {
        self.graph.remove_ticket(id)
    }

    pub fn move_ticket(&mut self, id: TicketId, cell: Cell, level: u32) -> bool {
        self.graph.move_ticket(id, cell, level)
    }

    /// A ticket that keeps cells within `radius` steps of `cell` wanted.
    pub fn add_source(&mut self, kind: TicketKind, cell: Cell, radius: u32) -> TicketId {
        let level = self.config.source_level(radius);
        self.graph.add_ticket(kind, cell, level)
    }

    pub fn level(&self, cell: Cell) -> Option<u32> {
        self.graph.level(cell)
    }

    pub fn is_wanted(&self, cell: Cell) -> bool {
        self.wanted_level.contains_key(&cell)
    }

    pub fn residency(&self, cell: Cell) -> Option<Residency> {
        self.resident.get(&cell).copied()
    }

    /// Resident cells in cell order.
    pub fn resident(&self) -> impl Iterator<Item = (Cell, Residency)> + '_ {
        self.resident.iter().map(|(c, r)| (*c, *r))
    }

    /// Reports that a load finished and what the cell costs in memory.
    /// Ignored if the cell was unloaded meanwhile.
    pub fn complete(&mut self, cell: Cell, bytes: u64) -> bool {
        match self.resident.get_mut(&cell) {
            Some(r) => {
                *r = Residency::Loaded { bytes };
                true
            }
            None => false,
        }
    }

    /// Reports that a load failed. The cell stops being resident; it is
    /// retried at the next update if still wanted.
    pub fn fail(&mut self, cell: Cell) {
        self.resident.remove(&cell);
    }

    pub fn stats(&self) -> StreamStats {
        StreamStats {
            wanted: self.wanted.len(),
            resident: self.resident.len(),
            loading: self
                .resident
                .values()
                .filter(|r| matches!(r, Residency::Loading))
                .count(),
            resident_bytes: self.resident.values().map(|r| self.cost(*r)).sum(),
            over_budget: self.over_budget,
        }
    }

    fn cost(&self, residency: Residency) -> u64 {
        match residency {
            Residency::Loading => self.config.budget.estimated_cell_bytes,
            Residency::Loaded { bytes } => bytes,
        }
    }

    fn cell_cost(&self, cell: Cell) -> u64 {
        self.resident
            .get(&cell)
            .map(|r| self.cost(*r))
            .unwrap_or(self.config.budget.estimated_cell_bytes)
    }

    /// Advances to tick `now` (expiring tickets) and plans this update's
    /// unloads and loads. The returned loads are already marked `Loading`
    /// and the unloads are no longer resident.
    pub fn update(&mut self, now: u64) -> StreamPlan {
        let expired = self
            .graph
            .advance(now)
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        let changes = self.graph.drain_changes();
        for change in &changes {
            if let Some(old) = self.wanted_level.remove(&change.cell) {
                self.wanted.remove(&(old, change.cell));
            }
            if let Some(new) = change.new.filter(|l| *l <= self.config.load_level) {
                self.wanted_level.insert(change.cell, new);
                self.wanted.insert((new, change.cell));
            }
        }

        // The budgeted target: wanted cells, strongest first, until a limit.
        let budget = self.config.budget;
        let mut target = BTreeSet::new();
        let mut bytes = 0u64;
        self.over_budget = 0;
        // A strict prefix: a cheap weak cell never displaces a costly
        // strong one.
        for &(_, cell) in &self.wanted {
            let cost = self.cell_cost(cell);
            let fits_cells = budget.max_cells.is_none_or(|m| target.len() < m);
            let fits_bytes = budget.max_bytes.is_none_or(|m| bytes + cost <= m);
            if !(fits_cells && fits_bytes) {
                self.over_budget = self.wanted.len() - target.len();
                break;
            }
            target.insert(cell);
            bytes += cost;
        }

        // Unloads: resident cells outside the target, weakest first.
        let mut leaving: Vec<(Reverse<u32>, Cell)> = self
            .resident
            .keys()
            .filter(|c| !target.contains(*c))
            .map(|c| {
                let level = self.graph.level(*c).unwrap_or(u32::MAX);
                (Reverse(level), *c)
            })
            .collect();
        leaving.sort_unstable();
        leaving.truncate(budget.unloads_per_update);
        let unload: Vec<Cell> = leaving.into_iter().map(|(_, c)| c).collect();
        for cell in &unload {
            self.resident.remove(cell);
        }

        // Loads: target cells not resident, strongest first, within the
        // per-update, in-flight and resident limits.
        let in_flight = self
            .resident
            .values()
            .filter(|r| matches!(r, Residency::Loading))
            .count();
        let mut slots = budget
            .loads_per_update
            .min(budget.max_in_flight.saturating_sub(in_flight));
        let mut resident_cells = self.resident.len();
        let mut resident_bytes: u64 = self.resident.values().map(|r| self.cost(*r)).sum();
        let mut load = Vec::new();
        for &(_, cell) in &self.wanted {
            if slots == 0 {
                break;
            }
            if !target.contains(&cell) || self.resident.contains_key(&cell) {
                continue;
            }
            let cost = budget.estimated_cell_bytes;
            if budget.max_cells.is_some_and(|m| resident_cells >= m)
                || budget.max_bytes.is_some_and(|m| resident_bytes + cost > m)
            {
                // Waiting for evictions that did not fit this update.
                break;
            }
            load.push(cell);
            resident_cells += 1;
            resident_bytes += cost;
            slots -= 1;
        }
        for cell in &load {
            self.resident.insert(*cell, Residency::Loading);
        }

        StreamPlan {
            unload,
            load,
            changes,
            expired,
        }
    }
}
