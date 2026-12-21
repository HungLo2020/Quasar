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

/// Verify mode without an ECS schedule: call [`step`](Self::step) at the
/// call site where a game computes a result, for example in its own server
/// loop while it migrates. [`VerifyExt::add_verified`] is built on the same
/// comparison.
///
/// ```
/// use quasar_test::{Authority, Verifier, VerifySettings};
///
/// let mut verify = Verifier::new(VerifySettings::default());
/// let sum = verify.step("sum", 7, || 2 + 2, || 4);
/// assert_eq!(sum, 4);
/// assert!(verify.report().mismatches.is_empty());
/// // Off: only the authoritative side runs, so the check costs nothing.
/// let mut off = Verifier::off(Authority::New);
/// assert_eq!(off.step("sum", 8, || unreachable!(), || 5), 5);
/// ```
#[derive(Clone, Debug, Default)]
pub struct Verifier {
    settings: VerifySettings,
    report: VerifyReport,
}

impl Verifier {
    pub fn new(settings: VerifySettings) -> Self {
        Self {
            settings,
            report: VerifyReport::default(),
        }
    }

    /// Only `authority` runs; nothing is compared.
    pub fn off(authority: Authority) -> Self {
        Self::new(VerifySettings {
            compare: false,
            authority,
            fail_fast: false,
        })
    }

    /// Compares when the environment variable `var` is set to anything but
    /// empty or `0` (and panics on the first mismatch when it is `fail`);
    /// otherwise only `authority` runs.
    pub fn from_env(var: &str, authority: Authority) -> Self {
        let value = std::env::var(var).unwrap_or_default();
        let compare = !value.is_empty() && value != "0";
        Self::new(VerifySettings {
            compare,
            authority,
            fail_fast: value == "fail",
        })
    }

    /// Whether steps compare both sides (a cheap check before building
    /// inputs only the comparison needs).
    pub fn is_on(&self) -> bool {
        self.settings.compare
    }

    pub fn settings(&self) -> VerifySettings {
        self.settings
    }

    pub fn set_settings(&mut self, settings: VerifySettings) {
        self.settings = settings;
    }

    pub fn report(&self) -> &VerifyReport {
        &self.report
    }

    /// Takes the report, leaving an empty one.
    pub fn take_report(&mut self) -> VerifyReport {
        std::mem::take(&mut self.report)
    }

    /// Runs `old` and `new` (only the authoritative one when comparing is
    /// off), records a mismatch with `tick`, and returns the authoritative
    /// result. Panics on a mismatch with `fail_fast`.
    pub fn step<O: PartialEq + Debug>(
        &mut self,
        name: &'static str,
        tick: u64,
        old: impl FnOnce() -> O,
        new: impl FnOnce() -> O,
    ) -> O {
        if !self.settings.compare {
            return match self.settings.authority {
                Authority::Old => old(),
                Authority::New => new(),
            };
        }
        let a = old();
        let b = new();
        compare(&self.settings, &mut self.report, name, tick, a, b)
    }
}

/// Records the comparison of `a` (old) and `b` (new) and returns the
/// authoritative one.
fn compare<O: PartialEq + Debug>(
    settings: &VerifySettings,
    report: &mut VerifyReport,
    name: &'static str,
    tick: u64,
    a: O,
    b: O,
) -> O {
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
                compare(&settings, &mut report, name, tick, a, b)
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
