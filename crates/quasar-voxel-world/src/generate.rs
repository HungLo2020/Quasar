//! A staged generation pipeline (Minecraft's chunk status pyramid).
//!
//! A [`Pipeline`] is a list of [`Stage`]s. Running stage `s` on a cell needs
//! every cell within the stage's radius to have finished `s` stages first,
//! so requesting a cell at a late stage requests a widening pyramid of
//! neighbors at earlier stages. Work runs in *waves*: every ready
//! `(cell, stage)` task in `(stage, cell)` order, on the job pool. Tasks
//! read a snapshot (their own cell and neighbors) and return their cell's
//! new data; results are applied in task order after the wave, so the
//! output never depends on the number of worker threads.
//!
//! Stages write only their own cell. Effects that cross cells (trees and
//! structures spilling into neighbors) are expressed by pulling: each cell
//! places the parts of nearby features that fall inside it, which keeps
//! every task independent.

use quasar_jobs::{JobError, JobPool};
use quasar_world::{Cell, Neighborhood};
use std::collections::BTreeMap;

/// One generation stage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stage {
    pub name: &'static str,
    /// Neighbors within this many steps must have finished the previous
    /// stages before this stage runs.
    pub radius: u32,
}

impl Stage {
    pub const fn new(name: &'static str, radius: u32) -> Self {
        Self { name, radius }
    }
}

/// What a task sees.
pub struct StageCtx<'a, T> {
    pub cell: Cell,
    /// Index of the stage being run.
    pub stage: usize,
    pub name: &'static str,
    data: &'a BTreeMap<Cell, T>,
}

impl<T> StageCtx<'_, T> {
    /// This cell's data from the previous stage (`None` before the first).
    pub fn own(&self) -> Option<&T> {
        self.data.get(&self.cell)
    }

    /// Another cell's data, if it has any.
    pub fn get(&self, cell: Cell) -> Option<&T> {
        self.data.get(&cell)
    }
}

/// Tracks each cell's progress through the stages.
#[derive(Debug, Clone)]
pub struct Pipeline {
    stages: Vec<Stage>,
    neighborhood: Neighborhood,
    /// Stages finished per cell.
    done: BTreeMap<Cell, usize>,
    /// Stages wanted per cell.
    wanted: BTreeMap<Cell, usize>,
}

impl Pipeline {
    pub fn new(neighborhood: Neighborhood, stages: impl IntoIterator<Item = Stage>) -> Self {
        Self {
            stages: stages.into_iter().collect(),
            neighborhood,
            done: BTreeMap::new(),
            wanted: BTreeMap::new(),
        }
    }

    pub fn stages(&self) -> &[Stage] {
        &self.stages
    }

    /// Stages finished by `cell`.
    pub fn done(&self, cell: Cell) -> usize {
        self.done.get(&cell).copied().unwrap_or(0)
    }

    /// Whether `cell` has finished every stage.
    pub fn is_complete(&self, cell: Cell) -> bool {
        self.done(cell) == self.stages.len()
    }

    /// Asks for `cell` to finish `stages` stages (all of them with
    /// `usize::MAX`), and for the neighbors that needs.
    pub fn request(&mut self, cell: Cell, stages: usize) {
        let cell = self.neighborhood.flatten(cell);
        let stages = stages.min(self.stages.len());
        let mut pending = vec![(cell, stages)];
        while let Some((cell, target)) = pending.pop() {
            let current = self.wanted.get(&cell).copied().unwrap_or(0);
            if target <= current {
                continue;
            }
            self.wanted.insert(cell, target);
            // Running stage s needs neighbors to have finished s stages.
            for s in current.max(1)..target {
                let radius = self.stages[s].radius;
                if radius == 0 {
                    continue;
                }
                for n in self.neighborhood.within(cell, radius) {
                    if n != cell {
                        pending.push((n, s));
                    }
                }
            }
        }
    }

    /// Forgets a cell (after it unloads). Neighbors keep their progress.
    pub fn forget(&mut self, cell: Cell) {
        self.done.remove(&cell);
        self.wanted.remove(&cell);
    }

    /// Tasks that can run now, in `(stage, cell)` order.
    pub fn ready(&self) -> Vec<(Cell, usize)> {
        let mut ready: Vec<(usize, Cell)> = self
            .wanted
            .iter()
            .filter_map(|(cell, wanted)| {
                let stage = self.done(*cell);
                (stage < *wanted).then_some((stage, *cell))
            })
            .filter(|(stage, cell)| {
                let radius = self.stages[*stage].radius;
                radius == 0
                    || self
                        .neighborhood
                        .within(*cell, radius)
                        .all(|n| self.done(n) >= *stage)
            })
            .collect();
        ready.sort_unstable();
        ready.into_iter().map(|(s, c)| (c, s)).collect()
    }

    /// Runs one wave: every ready task, on `pool` (inline without one).
    /// Returns the tasks run.
    pub fn run_wave<T, F>(
        &mut self,
        pool: Option<&JobPool>,
        data: &mut BTreeMap<Cell, T>,
        work: &F,
    ) -> Result<Vec<(Cell, usize)>, JobError>
    where
        T: Send + Sync,
        F: Fn(&StageCtx<'_, T>) -> T + Sync,
    {
        let tasks = self.ready();
        let snapshot: &BTreeMap<Cell, T> = data;
        let stages = &self.stages;
        let ctx = |cell: Cell, stage: usize| StageCtx {
            cell,
            stage,
            name: stages[stage].name,
            data: snapshot,
        };
        let results: Vec<T> = match pool {
            Some(pool) => pool.scope(|scope| {
                for &(cell, stage) in &tasks {
                    let ctx = ctx(cell, stage);
                    scope.spawn(move || work(&ctx));
                }
            })?,
            None => tasks.iter().map(|&(c, s)| work(&ctx(c, s))).collect(),
        };
        for (&(cell, stage), value) in tasks.iter().zip(results) {
            data.insert(cell, value);
            self.done.insert(cell, stage + 1);
        }
        Ok(tasks)
    }

    /// Runs waves until nothing is ready. Returns the number of waves.
    pub fn run<T, F>(
        &mut self,
        pool: Option<&JobPool>,
        data: &mut BTreeMap<Cell, T>,
        work: &F,
    ) -> Result<usize, JobError>
    where
        T: Send + Sync,
        F: Fn(&StageCtx<'_, T>) -> T + Sync,
    {
        let mut waves = 0;
        while !self.run_wave(pool, data, work)?.is_empty() {
            waves += 1;
        }
        Ok(waves)
    }
}

/// A Minecraft-shaped stage list: structure starts, structure references
/// (radius 8), biomes, noise, surface, carvers, features (radius 1),
/// initialize light, light (radius 1), spawn, full. A port supplies the
/// exact list and radii of the version it targets; only the radii matter
/// for scheduling, and the work is the game's.
pub fn minecraft_stages() -> Vec<Stage> {
    vec![
        Stage::new("structure_starts", 0),
        Stage::new("structure_references", 8),
        Stage::new("biomes", 0),
        Stage::new("noise", 0),
        Stage::new("surface", 0),
        Stage::new("carvers", 0),
        Stage::new("features", 1),
        Stage::new("initialize_light", 0),
        Stage::new("light", 1),
        Stage::new("spawn", 0),
        Stage::new("full", 0),
    ]
}
