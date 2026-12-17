//! Verify mode.
//!
//! Migrating a subsystem (for example from a game's own code to a Quasar
//! system) happens behind a switch: both implementations compute their
//! result from the same world state every tick, the results are compared,
//! and only the authoritative one is applied. Mismatches are recorded with
//! the tick and both values, so the first divergence is easy to find.

use quasar_ecs::schedule::ScheduleLabel;
use quasar_runtime::prelude::*;
use std::fmt::Debug;

/// Which implementation's result is applied.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Authority {
    /// The existing implementation (the default while migrating).
    #[default]
    Old,
    /// The new implementation.
    New,
}

/// Verify-mode switches (a resource).
#[derive(Resource, Clone, Copy, Debug)]
pub struct VerifySettings {
    /// Run both implementations and compare (otherwise only the
    /// authoritative one runs).
    pub compare: bool,
    /// Whose result is applied.
    pub authority: Authority,
    /// Panic on the first mismatch instead of recording it.
    pub fail_fast: bool,
}

impl Default for VerifySettings {
    fn default() -> Self {
        Self {
            compare: true,
            authority: Authority::Old,
            fail_fast: false,
        }
    }
}

/// One mismatch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifyMismatch {
    /// The verified step's name.
    pub name: &'static str,
    /// The tick it happened in.
    pub tick: u64,
    /// The old result, debug-printed.
    pub old: String,
    /// The new result, debug-printed.
    pub new: String,
}

/// All comparisons and mismatches (a resource).
#[derive(Resource, Clone, Debug, Default)]
pub struct VerifyReport {
    /// Comparisons made, per step name.
    pub compared: Vec<(&'static str, u64)>,
    /// Mismatches, oldest first.
    pub mismatches: Vec<VerifyMismatch>,
}

impl VerifyReport {
    /// The first mismatch.
    pub fn first(&self) -> Option<&VerifyMismatch> {
        self.mismatches.first()
    }

    /// Comparisons made for `name`.
    pub fn compared(&self, name: &str) -> u64 {
        self.compared
            .iter()
            .find(|(n, _)| *n == name)
            .map_or(0, |(_, c)| *c)
    }

    fn count(&mut self, name: &'static str) {
        match self.compared.iter_mut().find(|(n, _)| *n == name) {
            Some((_, c)) => *c += 1,
            None => self.compared.push((name, 1)),
        }
    }
}

type Compute<O> = Box<dyn FnMut(&mut World) -> O + Send + Sync>;

/// Adds verified steps to an app.
pub trait VerifyExt {
    /// Adds a step to `schedule` that computes its result with `old` and/or
    /// `new` (from the same world state, before anything is applied) and
    /// applies the authoritative result with `apply`.
    fn add_verified<O: PartialEq + Debug + Send + 'static>(
        &mut self,
        schedule: impl ScheduleLabel,
        name: &'static str,
        old: impl FnMut(&mut World) -> O + Send + Sync + 'static,
        new: impl FnMut(&mut World) -> O + Send + Sync + 'static,
        apply: impl FnMut(&mut World, O) + Send + Sync + 'static,
    ) -> &mut Self;
}

impl VerifyExt for App {
    fn add_verified<O: PartialEq + Debug + Send + 'static>(
        &mut self,
        schedule: impl ScheduleLabel,
        name: &'static str,
        old: impl FnMut(&mut World) -> O + Send + Sync + 'static,
        new: impl FnMut(&mut World) -> O + Send + Sync + 'static,
        mut apply: impl FnMut(&mut World, O) + Send + Sync + 'static,
    ) -> &mut Self {
        self.init_resource::<VerifySettings>()
            .init_resource::<VerifyReport>();
        let mut old: Compute<O> = Box::new(old);
        let mut new: Compute<O> = Box::new(new);
        self.add_systems(schedule, move |world: &mut World| {
            let settings = *world.resource::<VerifySettings>();
            let result = if settings.compare {
                let a = old(world);
                let b = new(world);
                let tick = world.resource::<Clock>().tick();
                let mut report = world.resource_mut::<VerifyReport>();
                report.count(name);
                if a != b {
                    let mismatch = VerifyMismatch {
                        name,
                        tick,
                        old: format!("{a:?}"),
                        new: format!("{b:?}"),
                    };
                    assert!(
                        !settings.fail_fast,
                        "verify mismatch in {name} at tick {tick}: old {} new {}",
                        mismatch.old, mismatch.new
                    );
                    report.mismatches.push(mismatch);
                }
                match settings.authority {
                    Authority::Old => a,
                    Authority::New => b,
                }
            } else {
                match settings.authority {
                    Authority::Old => old(world),
                    Authority::New => new(world),
                }
            };
            apply(world, result);
        })
    }
}
