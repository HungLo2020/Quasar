//! The simulation clock.

use quasar_ecs::prelude::*;
use std::time::{Duration, Instant};

/// How the clock turns frame time into fixed ticks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClockMode {
    /// Ticks follow elapsed time at the fixed rate.
    Running,
    /// No ticks run except those requested with [`Clock::step`].
    Frozen,
}

/// What happens to elapsed time that exceeds the catch-up cap.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Backlog {
    /// Discard it (a server that fell behind skips ahead).
    #[default]
    Drop,
    /// Keep it and run it in later frames.
    Keep,
    /// Discard the whole ticks past the cap but keep the fraction into the
    /// next tick, so [`Clock::interpolation`] and the next tick's phase stay
    /// continuous with wall time after a stall.
    DropWhole,
}

/// The fixed-rate simulation clock (a resource).
///
/// Each frame the runtime asks the clock how many fixed ticks are due
/// ([`Clock::plan`]) and runs `PreTick`, `FixedTick` and `PostTick` that many
/// times. The clock supports the controls parity runs need: freeze,
/// single-step, sprint (run ticks as fast as possible) and a wall-clock
/// independent time source.
#[derive(Resource, Debug, Clone)]
pub struct Clock {
    step: Duration,
    speed: f64,
    /// Real time between ticks: the step by the speed.
    interval: Duration,
    tick: u64,
    sim_time: Duration,
    accumulator: Duration,
    mode: ClockMode,
    pending_steps: u64,
    sprint_remaining: u64,
    sprint_budget: Duration,
    max_catch_up: u32,
    backlog: Backlog,
    interpolation: f64,
    ticks_this_frame: u32,
    frozen_ticks_this_frame: u32,
    sprint_start: Option<SprintStart>,
    last_sprint: Option<SprintReport>,
}

#[derive(Debug, Clone, Copy)]
struct SprintStart {
    at: Instant,
    tick: u64,
    mode: ClockMode,
}

/// What a finished sprint did ([`Clock::last_sprint`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SprintReport {
    /// Ticks run by the sprint.
    pub ticks: u64,
    /// Wall time from [`Clock::sprint`] until the last sprint tick was taken.
    pub elapsed: Duration,
    /// Whether [`Clock::stop_sprint`] ended it before every tick ran.
    pub stopped: bool,
}

impl Clock {
    /// A clock ticking `rate_hz` times per second, catching up at most
    /// `max_catch_up` ticks per frame.
    ///
    /// # Panics
    /// If `rate_hz` is not positive and finite or `max_catch_up` is zero.
    pub fn new(rate_hz: f64, max_catch_up: u32) -> Self {
        assert!(
            rate_hz.is_finite() && rate_hz > 0.0,
            "tick rate must be positive"
        );
        assert!(max_catch_up > 0, "max_catch_up must be at least 1");
        let step = Duration::from_secs_f64(1.0 / rate_hz);
        Self {
            step,
            speed: 1.0,
            interval: step,
            tick: 0,
            sim_time: Duration::ZERO,
            accumulator: Duration::ZERO,
            mode: ClockMode::Running,
            pending_steps: 0,
            sprint_remaining: 0,
            sprint_budget: Duration::from_millis(50),
            max_catch_up,
            backlog: Backlog::Drop,
            interpolation: 0.0,
            ticks_this_frame: 0,
            frozen_ticks_this_frame: 0,
            sprint_start: None,
            last_sprint: None,
        }
    }

    /// The fixed step: how much game time one tick is, whatever the
    /// [`speed`](Self::speed).
    pub fn step_duration(&self) -> Duration {
        self.step
    }

    /// Ticks per second of game time.
    pub fn rate(&self) -> f64 {
        1.0 / self.step.as_secs_f64()
    }

    /// Changes the tick rate, and with it how much game time one tick is.
    /// Keeps the tick count, simulated time and speed. To run the same ticks
    /// slower or faster, use [`set_speed`](Self::set_speed).
    pub fn set_rate(&mut self, rate_hz: f64) {
        assert!(
            rate_hz.is_finite() && rate_hz > 0.0,
            "tick rate must be positive"
        );
        self.step = Duration::from_secs_f64(1.0 / rate_hz);
        self.set_interval();
    }

    /// How fast the game runs; 1 is normal.
    pub fn speed(&self) -> f64 {
        self.speed
    }

    /// Runs the game slower or faster: at 0.5, ticks come half as often. Each
    /// tick is as before, with the same [`step_duration`](Self::step_duration),
    /// so the simulation goes the same way. A frame still runs at most
    /// [`max_catch_up`](Self::max_catch_up) ticks, which limits high speeds.
    ///
    /// # Panics
    /// If `speed` is not positive and finite. [`freeze`](Self::freeze) stops
    /// the game.
    pub fn set_speed(&mut self, speed: f64) {
        assert!(speed.is_finite() && speed > 0.0, "speed must be positive");
        // The part of a tick that has passed stays the same part.
        let passed = self.accumulator.as_secs_f64() * self.speed / speed;
        self.accumulator = to_duration(passed);
        self.speed = speed;
        self.set_interval();
    }

    /// Real time from one tick to the next: the step divided by the
    /// [`speed`](Self::speed).
    pub fn tick_interval(&self) -> Duration {
        self.interval
    }

    fn set_interval(&mut self) {
        self.interval = if self.speed == 1.0 {
            self.step
        } else {
            to_duration(self.step.as_secs_f64() / self.speed).max(Duration::from_nanos(1))
        };
    }

    /// The number of the tick that is running, or of the last tick that ran
    /// (1-based; 0 before the first tick).
    pub fn tick(&self) -> u64 {
        self.tick
    }

    /// Simulated time: ticks run times the step.
    pub fn elapsed(&self) -> Duration {
        self.sim_time
    }

    /// Goes on from this simulated time, as when a saved game is loaded.
    pub fn set_elapsed(&mut self, elapsed: Duration) {
        self.sim_time = elapsed;
    }

    /// Fraction into the next tick, for interpolated rendering.
    pub fn interpolation(&self) -> f64 {
        self.interpolation
    }

    /// The time in seconds of what is drawn, which is between the last two
    /// ticks.
    pub fn drawn_time(&self) -> f64 {
        let behind = self.step.as_secs_f64() * (1.0 - self.interpolation);
        (self.sim_time.as_secs_f64() - behind).max(0.0)
    }

    /// Ticks scheduled in the current frame.
    pub fn ticks_this_frame(&self) -> u32 {
        self.ticks_this_frame
    }

    /// How much of the game went by in a frame that took `delta`, for what
    /// moves between ticks, such as animations: `delta` at the clock's
    /// [`speed`](Self::speed), and nothing while the clock is frozen, except
    /// for the ticks of a [`step`](Self::step).
    pub fn shown(&self, delta: Duration) -> Duration {
        if self.is_frozen() {
            self.step * self.ticks_this_frame
        } else if self.speed == 1.0 {
            delta
        } else {
            to_duration(delta.as_secs_f64() * self.speed)
        }
    }

    /// Frozen ticks scheduled in the current frame: while the clock is
    /// frozen, each step of elapsed time runs the `FrozenTick` schedule once
    /// (connection upkeep and other work that must not stop) instead of a
    /// full tick.
    pub fn frozen_ticks_this_frame(&self) -> u32 {
        self.frozen_ticks_this_frame
    }

    /// Running or frozen.
    pub fn mode(&self) -> ClockMode {
        self.mode
    }

    /// Stops ticking until [`unfreeze`](Self::unfreeze). Requested steps
    /// still run.
    pub fn freeze(&mut self) {
        self.mode = ClockMode::Frozen;
        self.accumulator = Duration::ZERO;
    }

    /// Resumes ticking without replaying the time spent frozen.
    pub fn unfreeze(&mut self) {
        self.mode = ClockMode::Running;
        self.accumulator = Duration::ZERO;
    }

    /// Whether the clock is frozen.
    pub fn is_frozen(&self) -> bool {
        self.mode == ClockMode::Frozen
    }

    /// Requests `ticks` extra ticks on the next frames (the usual way to step
    /// a frozen clock).
    pub fn step(&mut self, ticks: u64) {
        self.pending_steps += ticks;
    }

    /// Runs `ticks` ticks as fast as the frame budget allows, ignoring the
    /// tick rate and freeze. When the sprint
    /// ends the clock returns to the mode it had before, without replaying
    /// the time the sprint took, and [`last_sprint`](Self::last_sprint)
    /// reports the ticks run and the time taken.
    pub fn sprint(&mut self, ticks: u64) {
        if ticks == 0 {
            self.stop_sprint();
            return;
        }
        if self.sprint_start.is_none() {
            self.sprint_start = Some(SprintStart {
                at: Instant::now(),
                tick: self.tick,
                mode: self.mode,
            });
        }
        self.sprint_remaining = ticks;
    }

    /// Ends the current sprint early (its report has `stopped` set).
    pub fn stop_sprint(&mut self) {
        let stopped = self.sprint_remaining > 0;
        self.sprint_remaining = 0;
        self.finish_sprint(stopped);
    }

    /// Whether a sprint is running.
    pub fn is_sprinting(&self) -> bool {
        self.sprint_remaining > 0
    }

    /// The report of the last finished sprint.
    pub fn last_sprint(&self) -> Option<SprintReport> {
        self.last_sprint
    }

    /// Takes the report of the last finished sprint, so it is seen once.
    pub fn take_sprint_report(&mut self) -> Option<SprintReport> {
        self.last_sprint.take()
    }

    fn finish_sprint(&mut self, stopped: bool) {
        if let Some(start) = self.sprint_start.take() {
            self.mode = start.mode;
            self.accumulator = Duration::ZERO;
            self.last_sprint = Some(SprintReport {
                ticks: self.tick - start.tick,
                elapsed: start.at.elapsed(),
                stopped,
            });
        }
    }

    /// Ticks of the current sprint still to run.
    pub fn sprint_remaining(&self) -> u64 {
        self.sprint_remaining
    }

    /// Wall time a sprinting frame may spend on ticks before it yields to
    /// rendering and input (default 50 ms).
    pub fn set_sprint_budget(&mut self, budget: Duration) {
        self.sprint_budget = budget;
    }

    /// The sprint frame budget.
    pub fn sprint_budget(&self) -> Duration {
        self.sprint_budget
    }

    /// Catch-up cap per frame.
    pub fn max_catch_up(&self) -> u32 {
        self.max_catch_up
    }

    /// The backlog policy.
    pub fn backlog(&self) -> Backlog {
        self.backlog
    }

    /// Sets the backlog policy.
    pub fn set_backlog(&mut self, backlog: Backlog) {
        self.backlog = backlog;
    }

    /// Plans the frame: returns how many ticks are due for `elapsed` frame
    /// time. While sprinting this returns 0; the runtime then runs sprint
    /// ticks until the budget is spent (see [`take_sprint_tick`](Self::take_sprint_tick)).
    pub fn plan(&mut self, elapsed: Duration) -> u32 {
        self.plan_inner(elapsed, None)
    }

    /// Plans the frame with a game-defined [`TickPlanner`] in place of the
    /// clock's own accumulator. The planner decides the ticks and the
    /// interpolation while the clock is running; freeze, requested steps and
    /// sprints work as with [`plan`](Self::plan) (a frozen or sprinting clock
    /// does not ask the planner). [`ticks_this_frame`](Self::ticks_this_frame)
    /// and [`interpolation`](Self::interpolation) report what it decided.
    pub fn plan_with(&mut self, elapsed: Duration, planner: &mut dyn TickPlanner) -> u32 {
        self.plan_inner(elapsed, Some(planner))
    }

    fn plan_inner(&mut self, elapsed: Duration, planner: Option<&mut dyn TickPlanner>) -> u32 {
        if self.sprint_remaining == 0 {
            self.finish_sprint(false);
        }
        let mut due = 0u32;
        let mut planned_interpolation = None;
        self.frozen_ticks_this_frame = 0;
        if self.sprint_remaining == 0 && self.mode == ClockMode::Frozen {
            // Frozen time still paces the frozen ticks; requested steps
            // take the place of frozen ticks.
            self.accumulator += elapsed;
            let ready = (self.accumulator.as_nanos() / self.interval.as_nanos().max(1)) as u64;
            let take = ready.min(u64::from(self.max_catch_up));
            self.accumulator -= self.interval * take as u32;
            if ready > take {
                self.drop_backlog();
            }
            let steps = take.min(self.pending_steps);
            self.frozen_ticks_this_frame = (take - steps) as u32;
        }
        if self.sprint_remaining == 0 && self.mode == ClockMode::Running {
            if let Some(planner) = planner {
                let plan = planner.plan(self, elapsed);
                due = plan.ticks;
                planned_interpolation = Some(if plan.interpolation.is_finite() {
                    plan.interpolation.clamp(0.0, 1.0)
                } else {
                    0.0
                });
            } else {
                self.accumulator += elapsed;
                let ready = (self.accumulator.as_nanos() / self.interval.as_nanos().max(1)) as u64;
                let take = ready.min(u64::from(self.max_catch_up));
                self.accumulator -= self.interval * take as u32;
                if ready > take && self.backlog != Backlog::Keep {
                    self.drop_backlog();
                }
                due = take as u32;
            }
        }
        let steps = self
            .pending_steps
            .min(u64::from(self.max_catch_up.saturating_sub(due)));
        self.pending_steps -= steps;
        due += steps as u32;
        self.ticks_this_frame = due;
        self.interpolation = if self.mode == ClockMode::Running && self.sprint_remaining == 0 {
            planned_interpolation
                .unwrap_or(self.accumulator.as_secs_f64() / self.interval.as_secs_f64())
        } else {
            0.0
        };
        due
    }

    /// Discards the backlog past the catch-up cap as the policy says
    /// (frozen ticks are never kept: they are upkeep, not simulation).
    fn drop_backlog(&mut self) {
        self.accumulator = match self.backlog {
            Backlog::DropWhole => Duration::from_nanos(
                (self.accumulator.as_nanos() % self.interval.as_nanos().max(1)) as u64,
            ),
            Backlog::Drop | Backlog::Keep => Duration::ZERO,
        };
    }

    /// Consumes one sprint tick if any remain. Once none remain the sprint
    /// is finished and reported.
    pub fn take_sprint_tick(&mut self) -> bool {
        if self.sprint_remaining == 0 {
            self.finish_sprint(false);
            return false;
        }
        self.sprint_remaining -= 1;
        self.ticks_this_frame += 1;
        true
    }

    /// Consumes one requested step ([`Clock::step`]) if any remain.
    pub fn take_step(&mut self) -> bool {
        if self.pending_steps == 0 {
            return false;
        }
        self.pending_steps -= 1;
        true
    }

    /// Requested steps not yet run.
    pub fn pending_steps(&self) -> u64 {
        self.pending_steps
    }

    /// Advances the tick counter and simulated time (called by the runtime
    /// at the start of each tick).
    pub(crate) fn begin_tick(&mut self) {
        self.tick += 1;
        self.sim_time += self.step;
    }
}

/// At most a year, so that adding it to a time doesn't overflow.
fn to_duration(seconds: f64) -> Duration {
    Duration::from_secs_f64(seconds.min(365.0 * 86_400.0))
}

impl Default for Clock {
    /// 20 ticks per second, catching up at most 10 ticks per frame.
    fn default() -> Self {
        Self::new(20.0, 10)
    }
}

/// What a [`TickPlanner`] decided for one frame.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TickPlan {
    /// Fixed ticks to run this frame.
    pub ticks: u32,
    /// Fraction into the next tick to render with (clamped to `0..=1`).
    pub interpolation: f64,
}

/// Game-defined tick planning for the frame clock: how many fixed ticks a
/// frame runs and the interpolation it renders with, in place of the
/// [`Clock`]'s own nanosecond accumulator.
///
/// Install one with the [`FramePlanner`] resource. Use it to copy a
/// reference implementation's timer exactly (a port that must tick on the
/// same frames as the original), or to take ticks from something other than
/// local time (a network-authoritative tick count, lock-step input, a replay
/// that recorded each frame's ticks). The server loop's counterpart is
/// [`PacingPolicy`](crate::PacingPolicy).
///
/// The planner is asked only while the clock is running and not sprinting;
/// [`Clock::freeze`], [`Clock::step`] and [`Clock::sprint`] keep working
/// around it. Closures `FnMut(&Clock, Duration) -> TickPlan` are planners.
pub trait TickPlanner: Send + Sync + 'static {
    /// Ticks to run for `elapsed` frame time and the interpolation to render
    /// with. `clock` gives the time between ticks
    /// ([`Clock::tick_interval`]), tick count and backlog settings.
    fn plan(&mut self, clock: &Clock, elapsed: Duration) -> TickPlan;
}

impl<F> TickPlanner for F
where
    F: FnMut(&Clock, Duration) -> TickPlan + Send + Sync + 'static,
{
    fn plan(&mut self, clock: &Clock, elapsed: Duration) -> TickPlan {
        self(clock, elapsed)
    }
}

/// The frame clock's [`TickPlanner`] (a resource). Without it,
/// `App::begin_frame` uses [`Clock::plan`].
#[derive(Resource)]
pub struct FramePlanner(pub Box<dyn TickPlanner>);

impl FramePlanner {
    /// Wraps a planner.
    pub fn new(planner: impl TickPlanner) -> Self {
        Self(Box::new(planner))
    }
}

impl std::fmt::Debug for FramePlanner {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FramePlanner(..)")
    }
}

/// Per-frame timing (a resource).
#[derive(Resource, Debug, Clone, Copy, Default)]
pub struct FrameTime {
    /// 1-based frame number; 0 before the first frame.
    pub frame: u64,
    /// Time accepted for this frame.
    pub delta: Duration,
    /// Total frame time accepted since start.
    pub elapsed: Duration,
}

/// Where frame time comes from when the runtime drives itself.
#[derive(Resource, Debug, Clone, Copy, PartialEq)]
pub enum TimeSource {
    /// Measured wall-clock time.
    Real,
    /// Every frame advances by exactly this much, independent of the wall
    /// clock (headless tests, replays, lock-step bots).
    Fixed(Duration),
}
