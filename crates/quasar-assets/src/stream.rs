//! Prioritized streaming within memory and I/O budgets.
//!
//! A [`Streamer`] keeps the assets a game currently wants resident. Each
//! update it loads the most important missing assets that fit the per-update
//! I/O budget, and evicts the least important resident ones when the memory
//! budget would be exceeded. Priorities are plain numbers (higher first), so
//! a game can use distance, screen size or gameplay importance; ties break by
//! path, so every run streams in the same order. Pinned assets are never
//! evicted.
//!
//! The streamer holds bytes; decode them through an
//! [`AssetServer`](crate::AssetServer) loader or any game code.

use std::collections::BTreeMap;
use std::sync::Arc;

use crate::{AssetError, AssetPath};

/// Streaming budgets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StreamBudget {
    /// Most bytes resident at once.
    pub memory_bytes: u64,
    /// Most bytes read per update.
    pub io_bytes_per_update: u64,
    /// Most loads per update.
    pub loads_per_update: u32,
}

impl Default for StreamBudget {
    fn default() -> Self {
        Self {
            memory_bytes: 256 << 20,
            io_bytes_per_update: 8 << 20,
            loads_per_update: 16,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Want {
    priority: f32,
    pinned: bool,
}

struct Resident {
    bytes: Arc<Vec<u8>>,
    /// Update in which it was last requested.
    seen: u64,
}

/// What one update did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StreamReport {
    /// Loaded this update, in load order.
    pub loaded: Vec<AssetPath>,
    /// Evicted this update, in eviction order.
    pub evicted: Vec<AssetPath>,
    /// Wanted but not loaded (out of budget, or no room).
    pub deferred: usize,
    /// Failed reads, with their errors.
    pub failed: Vec<(AssetPath, String)>,
}

/// Running totals.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StreamStats {
    /// Bytes resident now.
    pub resident_bytes: u64,
    /// Assets resident now.
    pub resident: usize,
    /// Loads so far.
    pub loads: u64,
    /// Evictions so far.
    pub evictions: u64,
    /// Bytes read so far.
    pub bytes_read: u64,
}

/// Keeps wanted assets resident by priority within budgets.
pub struct Streamer {
    budget: StreamBudget,
    wanted: BTreeMap<AssetPath, Want>,
    resident: BTreeMap<AssetPath, Resident>,
    sizes: BTreeMap<AssetPath, u64>,
    update: u64,
    stats: StreamStats,
}

impl Streamer {
    /// A streamer with `budget`.
    pub fn new(budget: StreamBudget) -> Self {
        Self {
            budget,
            wanted: BTreeMap::new(),
            resident: BTreeMap::new(),
            sizes: BTreeMap::new(),
            update: 0,
            stats: StreamStats::default(),
        }
    }

    /// The budget.
    pub fn budget(&self) -> StreamBudget {
        self.budget
    }

    /// Changes the budget; the next update evicts down to it.
    pub fn set_budget(&mut self, budget: StreamBudget) {
        self.budget = budget;
    }

    /// Wants `path` at `priority` (higher loads first and is evicted last).
    /// Requesting again changes the priority.
    pub fn request(&mut self, path: AssetPath, priority: f32) {
        let pinned = self.wanted.get(&path).is_some_and(|w| w.pinned);
        self.wanted.insert(path, Want { priority, pinned });
    }

    /// Records a known size so the streamer can plan before reading (from a
    /// bundle index, for example). Unknown sizes are learned on first load.
    pub fn set_size(&mut self, path: AssetPath, bytes: u64) {
        self.sizes.insert(path, bytes);
    }

    /// Pins a wanted asset: it is loaded first and never evicted.
    pub fn pin(&mut self, path: AssetPath) {
        let want = self.wanted.entry(path).or_insert(Want {
            priority: f32::INFINITY,
            pinned: true,
        });
        want.pinned = true;
    }

    /// Unpins an asset (it stays wanted at its priority).
    pub fn unpin(&mut self, path: &AssetPath) {
        if let Some(w) = self.wanted.get_mut(path) {
            w.pinned = false;
        }
    }

    /// No longer wants `path`. It stays resident until memory is needed.
    pub fn release(&mut self, path: &AssetPath) {
        self.wanted.remove(path);
    }

    /// Releases everything not requested since `keep` updates ago.
    pub fn release_stale(&mut self, keep: u64) {
        let cutoff = self.update.saturating_sub(keep);
        let stale: Vec<AssetPath> = self
            .wanted
            .iter()
            .filter(|(p, w)| !w.pinned && self.resident.get(*p).is_some_and(|r| r.seen < cutoff))
            .map(|(p, _)| p.clone())
            .collect();
        for p in stale {
            self.wanted.remove(&p);
        }
    }

    /// The bytes of a resident asset.
    pub fn get(&mut self, path: &AssetPath) -> Option<Arc<Vec<u8>>> {
        let update = self.update;
        self.resident.get_mut(path).map(|r| {
            r.seen = update;
            r.bytes.clone()
        })
    }

    /// Whether `path` is resident.
    pub fn is_resident(&self, path: &AssetPath) -> bool {
        self.resident.contains_key(path)
    }

    /// Running totals.
    pub fn stats(&self) -> StreamStats {
        self.stats
    }

    fn rank(&self, path: &AssetPath) -> (bool, f32) {
        match self.wanted.get(path) {
            // Unwanted residents go first, then by priority.
            None => (false, f32::NEG_INFINITY),
            Some(w) => (true, if w.pinned { f32::INFINITY } else { w.priority }),
        }
    }

    /// Evicts the lowest-ranked unpinned resident ranked below `than`.
    fn evict_one(&mut self, than: (bool, f32), report: &mut StreamReport) -> bool {
        let victim = self
            .resident
            .keys()
            .filter(|p| !self.wanted.get(*p).is_some_and(|w| w.pinned))
            .map(|p| (self.rank(p), p))
            .filter(|(r, _)| (r.0, r.1) < than)
            .min_by(|a, b| {
                a.0.0
                    .cmp(&b.0.0)
                    .then(a.0.1.total_cmp(&b.0.1))
                    // Among equals, evict the later path first.
                    .then(b.1.cmp(a.1))
            })
            .map(|(_, p)| p.clone());
        let Some(victim) = victim else {
            return false;
        };
        let r = self.resident.remove(&victim).unwrap();
        self.stats.resident_bytes -= r.bytes.len() as u64;
        self.stats.resident -= 1;
        self.stats.evictions += 1;
        report.evicted.push(victim);
        true
    }

    /// One streaming update: evicts down to the memory budget, then loads
    /// the highest-priority missing assets that fit, reading with `read`.
    pub fn update(
        &mut self,
        mut read: impl FnMut(&AssetPath) -> Result<Vec<u8>, AssetError>,
    ) -> StreamReport {
        self.update += 1;
        let mut report = StreamReport::default();
        for (p, r) in self.resident.iter_mut() {
            if self.wanted.contains_key(p) {
                r.seen = self.update;
            }
        }
        // Shrink to budget (after a budget change).
        while self.stats.resident_bytes > self.budget.memory_bytes
            && self.evict_one((true, f32::INFINITY), &mut report)
        {}
        let mut missing: Vec<(AssetPath, (bool, f32))> = self
            .wanted
            .keys()
            .filter(|p| !self.resident.contains_key(*p))
            .map(|p| (p.clone(), self.rank(p)))
            .collect();
        missing.sort_by(|a, b| b.1.1.total_cmp(&a.1.1).then(a.0.cmp(&b.0)));
        let (mut io, mut loads) = (0u64, 0u32);
        for (path, rank) in missing {
            if loads >= self.budget.loads_per_update || io >= self.budget.io_bytes_per_update {
                report.deferred += 1;
                continue;
            }
            let known = self.sizes.get(&path).copied();
            if let Some(size) = known {
                if io > 0 && io + size > self.budget.io_bytes_per_update {
                    report.deferred += 1;
                    continue;
                }
                if !self.make_room(size, rank, &mut report) {
                    report.deferred += 1;
                    continue;
                }
            }
            let bytes = match read(&path) {
                Ok(b) => b,
                Err(e) => {
                    report.failed.push((path, e.to_string()));
                    continue;
                }
            };
            let size = bytes.len() as u64;
            self.sizes.insert(path.clone(), size);
            io += size;
            loads += 1;
            self.stats.bytes_read += size;
            if known.is_none() && !self.make_room(size, rank, &mut report) {
                // Learned its size too late: it does not fit.
                report.deferred += 1;
                continue;
            }
            self.stats.resident_bytes += size;
            self.stats.resident += 1;
            self.stats.loads += 1;
            self.resident.insert(
                path.clone(),
                Resident {
                    bytes: Arc::new(bytes),
                    seen: self.update,
                },
            );
            report.loaded.push(path);
        }
        report
    }

    fn make_room(&mut self, size: u64, rank: (bool, f32), report: &mut StreamReport) -> bool {
        if size > self.budget.memory_bytes {
            return false;
        }
        while self.stats.resident_bytes + size > self.budget.memory_bytes {
            if !self.evict_one(rank, report) {
                return false;
            }
        }
        true
    }
}
