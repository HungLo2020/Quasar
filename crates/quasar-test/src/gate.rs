//! Capture gates: run until the world has settled.

use quasar_runtime::prelude::*;
use std::fmt;

/// The condition did not hold within the tick budget.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GateTimeout {
    /// Ticks run before giving up.
    pub ticks: u64,
}

impl fmt::Display for GateTimeout {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "capture gate did not open within {} ticks", self.ticks)
    }
}

impl std::error::Error for GateTimeout {}

/// Runs fixed ticks until `settled(world)` holds for `stable_ticks`
/// consecutive ticks (so a world that is still streaming or lighting does
/// not pass on a lucky tick), up to `max_ticks`. Returns the ticks run.
pub fn run_until(
    app: &mut App,
    stable_ticks: u64,
    max_ticks: u64,
    mut settled: impl FnMut(&mut World) -> bool,
) -> Result<u64, GateTimeout> {
    let mut streak = 0;
    for ran in 1..=max_ticks {
        app.fixed_tick();
        if settled(app.world_mut()) {
            streak += 1;
            if streak >= stable_ticks.max(1) {
                return Ok(ran);
            }
        } else {
            streak = 0;
        }
    }
    Err(GateTimeout { ticks: max_ticks })
}
