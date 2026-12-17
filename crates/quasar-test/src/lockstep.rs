//! Lock-step stepping of several apps.

use quasar_runtime::App;

/// Several apps (for example a server and its bots) advanced one fixed tick
/// at a time in a fixed order, with an exchange step after each tick where
/// the caller moves messages between them. Nothing runs on wall-clock time,
/// so sessions are reproducible.
pub struct LockStep {
    apps: Vec<(String, App)>,
    tick: u64,
}

impl Default for LockStep {
    fn default() -> Self {
        Self::new()
    }
}

impl LockStep {
    /// No apps yet.
    pub fn new() -> Self {
        Self {
            apps: Vec::new(),
            tick: 0,
        }
    }

    /// Adds an app; apps tick in the order they were added.
    pub fn add(&mut self, name: impl Into<String>, app: App) -> &mut Self {
        self.apps.push((name.into(), app));
        self
    }

    /// The app called `name`.
    pub fn app(&mut self, name: &str) -> Option<&mut App> {
        self.apps
            .iter_mut()
            .find(|(n, _)| n == name)
            .map(|(_, a)| a)
    }

    /// All apps in tick order.
    pub fn apps(&mut self) -> impl Iterator<Item = (&str, &mut App)> {
        self.apps.iter_mut().map(|(n, a)| (n.as_str(), a))
    }

    /// Lock-step ticks run so far.
    pub fn tick(&self) -> u64 {
        self.tick
    }

    /// Runs `ticks` ticks. After every tick, `exchange(tick, apps)` runs with
    /// all apps in order. Stops early (returning the ticks run) once any app
    /// requests exit.
    pub fn run(&mut self, ticks: u64, mut exchange: impl FnMut(u64, &mut [(String, App)])) -> u64 {
        for ran in 0..ticks {
            self.tick += 1;
            for (_, app) in &mut self.apps {
                app.fixed_tick();
            }
            exchange(self.tick, &mut self.apps);
            if self.apps.iter().any(|(_, a)| a.exit_requested().is_some()) {
                return ran + 1;
            }
        }
        ticks
    }
}
