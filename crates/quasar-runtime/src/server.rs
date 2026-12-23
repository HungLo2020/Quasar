//! Server loops: [`run_server`] for dedicated servers and [`ListenServer`],
//! the same loop on its own thread next to a client app (an integrated
//! server, as in singleplayer).
//!
//! A client frame loop asks the [`Clock`] how many ticks a frame owes. A
//! server has no frames: each iteration runs a configurable order of
//! [`LoopStage`]s (by default `Input`, then the due ticks, then
//! `BetweenTicks` background work until a deadline) and then waits for the
//! next tick. A [`PacingPolicy`] decides when ticks run, how a server that
//! fell behind recovers and how long background work may run.

use crate::app::{App, BetweenTicks, Input, Plugin, Shutdown};
use crate::clock::{Backlog, Clock, FrameTime, SprintReport};
use quasar_ecs::prelude::*;
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::{self, JoinHandle, Thread};
use std::time::{Duration, Instant};

/// One stage of a server-loop iteration ([`ServerRun::order`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoopStage {
    /// The `Input` schedule: network receive and other work before the
    /// ticks. It also rotates message buffers, so keep it in the order.
    Input,
    /// The ticks that are due, as the [`PacingPolicy`] decides: none, one,
    /// or several when catching up. While the clock is frozen each due step
    /// runs `FrozenTick` instead (or a full tick for a requested step).
    Ticks,
    /// The `BetweenTicks` schedule, again and again while it reports more
    /// work ([`BetweenTicksWork::more`]) until the [`TickDeadline`].
    BetweenTicks,
}

/// What the pacing policy sees.
#[derive(Debug)]
pub struct PacingContext<'a> {
    /// Now.
    pub now: Instant,
    /// When the next tick is due.
    pub next_tick: Instant,
    /// The clock (time between ticks, tick count, frozen, catch-up cap, backlog).
    pub clock: &'a Clock,
    /// Ticks already run in this iteration's `Ticks` stage.
    pub ticks_this_iteration: u32,
}

impl PacingContext<'_> {
    /// How far behind schedule the server is (zero when on time).
    pub fn behind(&self) -> Duration {
        self.now.saturating_duration_since(self.next_tick)
    }
}

/// What the server loop does next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PacingDecision {
    /// Run one tick now; the next one is then due one
    /// [`tick_interval`](Clock::tick_interval) later.
    Tick,
    /// No tick now: end the `Ticks` stage. The loop runs the other stages
    /// and waits until this time at the latest before asking again.
    WaitUntil(Instant),
    /// Move the next tick's due time (for example to now, after falling
    /// too far behind, instead of replaying the backlog) and ask again.
    SkipTo(Instant),
}

/// Decides when a server loop ticks and how long its background work runs.
/// The default is [`FixedRate`]. A game keeps its own rules (thresholds, log
/// lines) in its own policy.
pub trait PacingPolicy: Send + Sync + 'static {
    /// Called in the `Ticks` stage until it returns
    /// [`PacingDecision::WaitUntil`].
    fn decide(&mut self, ctx: &PacingContext) -> PacingDecision;

    /// The deadline for this iteration's `BetweenTicks` work. The default
    /// is the next tick's due time; `max(now + interval, next_tick)` gives a
    /// tick that overran a full step of background work anyway.
    fn between_ticks_deadline(&mut self, ctx: &PacingContext) -> Instant {
        ctx.next_tick
    }

    /// Called after a [`PacingDecision::SkipTo`] took effect, with how far
    /// behind the server was (for a "can't keep up" log line).
    fn skipped(&mut self, _behind: Duration) {}
}

/// The built-in fixed-rate policy: tick whenever the next tick is due, at
/// most the clock's catch-up cap per iteration. With [`Backlog::Drop`] a
/// server more than the cap behind skips ahead instead of replaying; with
/// [`Backlog::DropWhole`] it skips the whole ticks past the cap, runs the
/// cap and keeps its phase; with [`Backlog::Keep`] it catches up over later
/// iterations.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FixedRate {
    /// Background work always gets at least this long after the ticks,
    /// even when the next tick is already due (deadline
    /// `max(now + min_background, next_tick)`). Zero by default.
    pub min_background: Duration,
}

impl PacingPolicy for FixedRate {
    fn decide(&mut self, ctx: &PacingContext) -> PacingDecision {
        if ctx.now < ctx.next_tick {
            return PacingDecision::WaitUntil(ctx.next_tick);
        }
        let step = ctx.clock.tick_interval();
        let cap = ctx.clock.max_catch_up();
        match ctx.clock.backlog() {
            Backlog::Drop if ctx.behind() >= step * cap => {
                return PacingDecision::SkipTo(ctx.now);
            }
            Backlog::DropWhole if ctx.ticks_this_iteration == 0 => {
                // Due now: the tick at `next_tick` plus every whole step
                // behind it. Skip all but the cap, keeping the phase.
                let step_ns = step.as_nanos().max(1);
                let due = ctx.behind().as_nanos() / step_ns + 1;
                if due > u128::from(cap) {
                    let skip = (due - u128::from(cap)) * step_ns;
                    return PacingDecision::SkipTo(
                        ctx.next_tick + Duration::from_nanos(skip as u64),
                    );
                }
            }
            _ => {}
        }
        if ctx.ticks_this_iteration >= cap {
            return PacingDecision::WaitUntil(ctx.now);
        }
        PacingDecision::Tick
    }

    fn between_ticks_deadline(&mut self, ctx: &PacingContext) -> Instant {
        (ctx.now + self.min_background).max(ctx.next_tick)
    }
}

/// The pacing policy of a server app (a resource; [`FixedRate`] if absent).
#[derive(Resource)]
pub struct ServerPacing(pub Box<dyn PacingPolicy>);

impl ServerPacing {
    /// Wraps a policy.
    pub fn new(policy: impl PacingPolicy) -> Self {
        Self(Box::new(policy))
    }
}

impl Default for ServerPacing {
    fn default() -> Self {
        Self::new(FixedRate::default())
    }
}

/// The deadline of the current `BetweenTicks` work (a resource).
#[derive(Resource, Clone, Copy, Debug, PartialEq, Eq)]
pub struct TickDeadline {
    /// Background work should stop by this time.
    pub deadline: Instant,
    /// When the next tick is due.
    pub next_tick: Instant,
    /// A sprint is running: do not block (no socket or poll timeouts).
    pub sprinting: bool,
}

impl TickDeadline {
    /// Time left until the deadline.
    pub fn remaining(&self) -> Duration {
        self.deadline.saturating_duration_since(Instant::now())
    }

    /// Whether there is time left.
    pub fn has_time(&self) -> bool {
        Instant::now() < self.deadline
    }
}

/// Reports from `BetweenTicks` systems (a resource). The loop runs
/// `BetweenTicks` again while some system called [`more`](Self::more) and
/// time is left; otherwise it sleeps until the next tick or new control
/// input.
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BetweenTicksWork {
    more: bool,
    /// `BetweenTicks` passes since the server started.
    pub passes: u64,
}

impl BetweenTicksWork {
    /// Says this pass did work and more is waiting.
    pub fn more(&mut self) {
        self.more = true;
    }

    /// Whether a system reported more work in this pass.
    pub fn has_more(&self) -> bool {
        self.more
    }
}

/// Set by the game when the server has nothing to simulate (for example no
/// players connected); with [`ServerRun::idle_pause_after`] the loop stops
/// ticking after that long idle. `BetweenTicks` work keeps running.
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ServerIdle(pub bool);

/// Counters of a server loop (a resource).
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ServerLoopStats {
    /// Loop iterations.
    pub iterations: u64,
    /// Full ticks run by the loop.
    pub ticks: u64,
    /// `FrozenTick` runs.
    pub frozen_ticks: u64,
    /// Times the pacing policy skipped ahead.
    pub skips: u64,
    /// Whether ticking is paused because the game reported idle.
    pub idle_paused: bool,
    /// Whether ticking is paused through the [`ServerHandle`].
    pub paused: bool,
    /// Wall time of the last full tick.
    pub last_tick_time: Duration,
    /// The last finished sprint.
    pub last_sprint: Option<SprintReport>,
}

/// Settings for [`run_server`] and [`ListenServer`].
#[derive(Clone, Debug, PartialEq)]
pub struct ServerRun {
    /// The stages of each iteration, in order. Stages may repeat.
    pub order: Vec<LoopStage>,
    /// Stop ticking once [`ServerIdle`] has been set for this long.
    pub idle_pause_after: Option<Duration>,
    /// Stop after this many ticks (tests, benchmarks).
    pub max_ticks: Option<u64>,
}

impl Default for ServerRun {
    /// `Input`, `Ticks`, `BetweenTicks`; no idle pause; unbounded.
    fn default() -> Self {
        Self {
            order: vec![LoopStage::Input, LoopStage::Ticks, LoopStage::BetweenTicks],
            idle_pause_after: None,
            max_ticks: None,
        }
    }
}

/// The state of a server loop as its [`ServerHandle`] reports it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ServerStatus {
    /// Building the app and running `Startup`.
    Starting,
    /// Ticking.
    Running,
    /// Paused through [`ServerHandle::pause`]: no ticks, background work
    /// continues.
    Paused,
    /// Running `Shutdown` (saving).
    Stopping,
    /// Stopped with this exit code.
    Stopped(i32),
    /// Failed: a panic, or an error passed to `AppExit::fail`.
    Failed(String),
}

impl ServerStatus {
    /// Whether the server has stopped or failed.
    pub fn is_finished(&self) -> bool {
        matches!(self, ServerStatus::Stopped(_) | ServerStatus::Failed(_))
    }
}

/// Progress of a stopping server, reported by its `Shutdown` systems with
/// [`ServerHandle::report_progress`] (a "Saving world" screen).
#[derive(Clone, Debug, PartialEq)]
pub struct ServerProgress {
    /// 0 to 1.
    pub fraction: f32,
    /// What is happening, for display.
    pub stage: String,
}

struct HandleState {
    status: ServerStatus,
    pause: bool,
    stop: bool,
    tick: u64,
    progress: Option<ServerProgress>,
    version: u64,
}

struct Shared {
    state: Mutex<HandleState>,
    changed: Condvar,
    thread: Mutex<Option<Thread>>,
}

/// Controls a server loop from another thread, and lets the server's own
/// systems report shutdown progress (a resource in the server app).
/// Cloning shares the same server.
#[derive(Resource, Clone)]
pub struct ServerHandle(Arc<Shared>);

impl Default for ServerHandle {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for ServerHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ServerHandle")
            .field("status", &self.status())
            .field("tick", &self.tick())
            .finish()
    }
}

impl ServerHandle {
    /// A handle for a server that has not started.
    pub fn new() -> Self {
        Self(Arc::new(Shared {
            state: Mutex::new(HandleState {
                status: ServerStatus::Starting,
                pause: false,
                stop: false,
                tick: 0,
                progress: None,
                version: 0,
            }),
            changed: Condvar::new(),
            thread: Mutex::new(None),
        }))
    }

    fn lock(&self) -> MutexGuard<'_, HandleState> {
        self.0
            .state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    fn update(&self, change: impl FnOnce(&mut HandleState)) {
        {
            let mut state = self.lock();
            change(&mut state);
            state.version += 1;
        }
        self.0.changed.notify_all();
        let thread = self
            .0
            .thread
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        if let Some(thread) = thread.as_ref() {
            thread.unpark();
        }
    }

    /// Pauses ticking (singleplayer pause). Background work continues;
    /// [`resume`](Self::resume) does not replay the paused time.
    pub fn pause(&self) {
        self.set_paused(true);
    }

    /// Resumes ticking.
    pub fn resume(&self) {
        self.set_paused(false);
    }

    /// Pauses or resumes ticking.
    pub fn set_paused(&self, paused: bool) {
        self.update(|s| s.pause = paused);
    }

    /// Whether a pause was requested.
    pub fn is_paused(&self) -> bool {
        self.lock().pause
    }

    /// Asks the server to stop: it finishes the stage it is in, runs
    /// `Shutdown` (where it saves) and ends.
    pub fn request_stop(&self) {
        self.update(|s| s.stop = true);
    }

    /// Whether a stop was requested.
    pub fn is_stop_requested(&self) -> bool {
        self.lock().stop
    }

    /// The server's state.
    pub fn status(&self) -> ServerStatus {
        self.lock().status.clone()
    }

    /// The server clock's tick count, updated every iteration.
    pub fn tick(&self) -> u64 {
        self.lock().tick
    }

    /// Reports shutdown progress (from the server's `Shutdown` systems).
    pub fn report_progress(&self, fraction: f32, stage: impl Into<String>) {
        let progress = ServerProgress {
            fraction: fraction.clamp(0.0, 1.0),
            stage: stage.into(),
        };
        self.update(|s| s.progress = Some(progress));
    }

    /// The last reported shutdown progress.
    pub fn progress(&self) -> Option<ServerProgress> {
        self.lock().progress.clone()
    }

    /// Waits until the state changes after `seen` (a version from an earlier
    /// call; pass 0 the first time) or `timeout` passes. Returns the current
    /// version.
    pub fn wait_for_change(&self, seen: u64, timeout: Duration) -> u64 {
        let state = self.lock();
        let (state, _) = self
            .0
            .changed
            .wait_timeout_while(state, timeout, |s| s.version == seen)
            .unwrap_or_else(|poison| poison.into_inner());
        state.version
    }

    fn set_status(&self, status: ServerStatus) {
        self.update(|s| s.status = status);
    }

    fn set_tick(&self, tick: u64) {
        // No notification: ticks are polled, not waited for.
        self.lock().tick = tick;
    }

    fn attach(&self, thread: Thread) {
        *self
            .0
            .thread
            .lock()
            .unwrap_or_else(|poison| poison.into_inner()) = Some(thread);
    }
}

struct Loop<'a> {
    app: &'a mut App,
    handle: ServerHandle,
    next_tick: Instant,
    /// The time between ticks that `next_tick` was found with.
    interval: Duration,
    idle_since: Option<Instant>,
    last_iteration: Instant,
}

impl Loop<'_> {
    fn ticking_paused(&self) -> bool {
        let stats = self.app.world().resource::<ServerLoopStats>();
        stats.paused || stats.idle_paused
    }

    fn sprinting(&self) -> bool {
        self.app.world().resource::<Clock>().is_sprinting()
    }

    fn stop(&self, run: &ServerRun) -> bool {
        self.handle.is_stop_requested()
            || self.app.exit_requested().is_some()
            || run
                .max_ticks
                .is_some_and(|max| self.app.world().resource::<ServerLoopStats>().ticks >= max)
    }

    fn full_tick(&mut self) {
        let start = Instant::now();
        self.app.fixed_tick();
        let mut stats = self.app.world_mut().resource_mut::<ServerLoopStats>();
        stats.ticks += 1;
        stats.last_tick_time = start.elapsed();
    }

    /// After a change of the clock's rate or speed, the next tick comes no
    /// later than the new time between ticks says.
    fn keep_pace(&mut self) -> Duration {
        let interval = self.app.world().resource::<Clock>().tick_interval();
        if interval < self.interval {
            self.next_tick = self.next_tick.min(Instant::now() + interval);
        }
        self.interval = interval;
        interval
    }

    fn ticks(&mut self, run: &ServerRun) {
        let step = self.keep_pace();
        if self.ticking_paused() {
            // No ticks, and no backlog to replay on resume.
            self.next_tick = self.next_tick.max(Instant::now() + step);
            return;
        }
        if self.sprinting() {
            // Back to back, without waits, until the sprint budget is spent;
            // then the other stages get a turn.
            let start = Instant::now();
            let budget = self.app.world().resource::<Clock>().sprint_budget();
            while start.elapsed() < budget
                && self
                    .app
                    .world_mut()
                    .resource_mut::<Clock>()
                    .take_sprint_tick()
            {
                self.full_tick();
                if self.stop(run) {
                    break;
                }
            }
            if !self.sprinting() {
                let report = {
                    let mut clock = self.app.world_mut().resource_mut::<Clock>();
                    clock.take_sprint_tick();
                    clock.last_sprint()
                };
                self.app
                    .world_mut()
                    .resource_mut::<ServerLoopStats>()
                    .last_sprint = report;
                self.next_tick = Instant::now() + step;
            }
            return;
        }
        let mut policy = self
            .app
            .world_mut()
            .remove_resource::<ServerPacing>()
            .unwrap_or_default();
        let mut ran = 0u32;
        // Bounds a policy that keeps skipping.
        for _ in 0..10_000 {
            let decision = {
                let clock = self.app.world().resource::<Clock>();
                policy.0.decide(&PacingContext {
                    now: Instant::now(),
                    next_tick: self.next_tick,
                    clock,
                    ticks_this_iteration: ran,
                })
            };
            match decision {
                PacingDecision::Tick => {
                    let (frozen, stepped) = {
                        let mut clock = self.app.world_mut().resource_mut::<Clock>();
                        let frozen = clock.is_frozen();
                        (frozen, frozen && clock.take_step())
                    };
                    if frozen && !stepped {
                        self.app.frozen_tick();
                        self.app
                            .world_mut()
                            .resource_mut::<ServerLoopStats>()
                            .frozen_ticks += 1;
                    } else {
                        self.full_tick();
                    }
                    self.interval = self.app.world().resource::<Clock>().tick_interval();
                    self.next_tick += self.interval;
                    ran += 1;
                    if self.stop(run) || self.sprinting() {
                        break;
                    }
                }
                PacingDecision::SkipTo(at) => {
                    let behind = Instant::now().saturating_duration_since(self.next_tick);
                    self.next_tick = at;
                    policy.0.skipped(behind);
                    self.app.world_mut().resource_mut::<ServerLoopStats>().skips += 1;
                }
                PacingDecision::WaitUntil(_) => break,
            }
        }
        self.app.world_mut().insert_resource(policy);
    }

    fn between_ticks(&mut self) {
        let now = Instant::now();
        let sprinting = self.sprinting();
        let deadline = if sprinting {
            now
        } else if self.ticking_paused() {
            self.next_tick.max(now)
        } else {
            let mut policy = self
                .app
                .world_mut()
                .remove_resource::<ServerPacing>()
                .unwrap_or_default();
            let deadline = {
                let clock = self.app.world().resource::<Clock>();
                policy.0.between_ticks_deadline(&PacingContext {
                    now,
                    next_tick: self.next_tick,
                    clock,
                    ticks_this_iteration: 0,
                })
            };
            self.app.world_mut().insert_resource(policy);
            deadline
        };
        self.app.world_mut().insert_resource(TickDeadline {
            deadline,
            next_tick: self.next_tick,
            sprinting,
        });
        loop {
            {
                let mut work = self.app.world_mut().resource_mut::<BetweenTicksWork>();
                work.more = false;
                work.passes += 1;
            }
            self.app.world_mut().run_schedule(BetweenTicks);
            let more = self.app.world().resource::<BetweenTicksWork>().more;
            let planned = self.next_tick;
            self.keep_pace();
            let now = Instant::now();
            if sprinting
                || now >= deadline
                || self.next_tick < planned
                || self.handle.is_stop_requested()
                || self.app.exit_requested().is_some()
            {
                break;
            }
            if !more {
                if now >= self.next_tick && !self.ticking_paused() {
                    break;
                }
                // Nothing to do: wait for the next tick, the deadline or
                // control input, then look for new work.
                let wake = deadline.min(self.next_tick.max(now));
                thread::park_timeout(wake.saturating_duration_since(now));
            }
        }
    }

    fn iteration(&mut self, run: &ServerRun) {
        let now = Instant::now();
        let paused = self.handle.is_paused();
        let idle = self
            .app
            .world()
            .get_resource::<ServerIdle>()
            .is_some_and(|idle| idle.0);
        self.idle_since = if idle {
            Some(self.idle_since.unwrap_or(now))
        } else {
            None
        };
        let idle_paused = run
            .idle_pause_after
            .zip(self.idle_since)
            .is_some_and(|(after, since)| now.duration_since(since) >= after);
        {
            let mut stats = self.app.world_mut().resource_mut::<ServerLoopStats>();
            stats.iterations += 1;
            if stats.paused != paused {
                self.handle.set_status(if paused {
                    ServerStatus::Paused
                } else {
                    ServerStatus::Running
                });
            }
            stats.paused = paused;
            stats.idle_paused = idle_paused;
        }
        {
            let delta = now.duration_since(self.last_iteration);
            self.last_iteration = now;
            let mut time = self.app.world_mut().resource_mut::<FrameTime>();
            time.frame += 1;
            time.delta = delta;
            time.elapsed += delta;
        }
        for stage in &run.order {
            if self.stop(run) {
                break;
            }
            match stage {
                LoopStage::Input => {
                    self.app.world_mut().run_schedule(Input);
                    quasar_ecs::states::apply(self.app.world_mut());
                }
                LoopStage::Ticks => self.ticks(run),
                LoopStage::BetweenTicks => self.between_ticks(),
            }
        }
        self.app.world_mut().clear_trackers();
        self.handle
            .set_tick(self.app.world().resource::<Clock>().tick());
    }

    fn wait(&mut self) {
        self.keep_pace();
        if self.sprinting() {
            return;
        }
        let now = Instant::now();
        if now < self.next_tick {
            thread::park_timeout(self.next_tick - now);
        }
    }
}

/// Runs a server app until a system requests exit, its [`ServerHandle`]
/// asks it to stop or [`ServerRun::max_ticks`] ticks ran, then runs
/// `Shutdown`. Returns the exit code; an error passed to `AppExit::fail` is
/// printed to standard error.
///
/// Each iteration runs [`ServerRun::order`] (by default `Input`, the due
/// ticks, then `BetweenTicks` until the [`TickDeadline`]) and then sleeps
/// until the next tick is due. Ticks follow the app's [`ServerPacing`]
/// policy ([`FixedRate`] by default) and the [`Clock`]: its rate, freeze
/// (`FrozenTick` runs instead of ticks), requested steps and sprints (ticks
/// back to back with no waits, then the clock's previous state and a
/// [`SprintReport`] in [`ServerLoopStats::last_sprint`]).
///
/// The app's [`ServerHandle`] resource is used if present (insert one to
/// control the server from another thread); otherwise one is added.
pub fn run_server(mut app: App, run: ServerRun) -> i32 {
    let handle = match app.world().get_resource::<ServerHandle>() {
        Some(handle) => handle.clone(),
        None => {
            let handle = ServerHandle::new();
            app.insert_resource(handle.clone());
            handle
        }
    };
    handle.attach(thread::current());
    app.init_resource::<ServerPacing>()
        .init_resource::<BetweenTicksWork>()
        .init_resource::<ServerIdle>()
        .init_resource::<ServerLoopStats>();
    let now = Instant::now();
    app.insert_resource(TickDeadline {
        deadline: now,
        next_tick: now,
        sprinting: false,
    });
    app.startup();
    handle.set_status(if handle.is_paused() {
        ServerStatus::Paused
    } else {
        ServerStatus::Running
    });
    if handle.is_paused() {
        app.world_mut().resource_mut::<ServerLoopStats>().paused = true;
    }
    let mut server = Loop {
        app: &mut app,
        handle: handle.clone(),
        next_tick: Instant::now(),
        interval: Duration::ZERO,
        idle_since: None,
        last_iteration: Instant::now(),
    };
    while !server.stop(&run) {
        server.iteration(&run);
        if server.stop(&run) {
            break;
        }
        server.wait();
    }
    handle.set_status(ServerStatus::Stopping);
    app.shutdown();
    crate::run::print_error(&app);
    let code = app.exit_requested().unwrap_or(0);
    handle.set_status(match app.exit_error() {
        Some(error) => ServerStatus::Failed(error.to_owned()),
        None => ServerStatus::Stopped(code),
    });
    code
}

/// A server app running [`run_server`] on its own thread, with its own
/// world, schedules and clock: an integrated server next to a client app
/// (singleplayer). The client's frame rate never slows the server's ticks,
/// and server ticks never wait for frames.
///
/// Join the two with an in-memory transport whose ends each side updates
/// from its own loop (`quasar-replicate`'s `ListenLink::threaded`). Build the
/// server with the same plugins as a dedicated server ([`Role::Server`](crate::Role)),
/// so both share one code path.
///
/// Dropping it stops the server and waits for it.
#[derive(Resource)]
pub struct ListenServer {
    handle: ServerHandle,
    thread: Option<JoinHandle<()>>,
    reported: bool,
}

impl ListenServer {
    /// Starts a thread that builds the server app with `build` and runs it
    /// with `run`. A panic while building or running, and an error passed to
    /// `AppExit::fail`, end the server with [`ServerStatus::Failed`].
    pub fn spawn<F>(build: F, run: ServerRun) -> io::Result<Self>
    where
        F: FnOnce() -> App + Send + 'static,
    {
        Self::spawn_with(ServerHandle::new(), build, run)
    }

    /// Like [`spawn`](Self::spawn) with a handle made beforehand (for
    /// example to start paused).
    pub fn spawn_with<F>(handle: ServerHandle, build: F, run: ServerRun) -> io::Result<Self>
    where
        F: FnOnce() -> App + Send + 'static,
    {
        Self::builder().handle(handle).spawn(build, run)
    }

    /// Configures the server thread (name, stack size, handle) before
    /// spawning it.
    ///
    /// ```no_run
    /// # use quasar_runtime::prelude::*;
    /// let server = ListenServer::builder()
    ///     .thread_name("game-server")
    ///     .stack_size(8 << 20)
    ///     .spawn(App::new, ServerRun::default())?;
    /// # Ok::<(), std::io::Error>(())
    /// ```
    pub fn builder() -> ListenServerBuilder {
        ListenServerBuilder::default()
    }

    /// The server's control handle.
    pub fn handle(&self) -> &ServerHandle {
        &self.handle
    }

    /// The server's state.
    pub fn status(&self) -> ServerStatus {
        self.handle.status()
    }

    /// Asks the server to stop and waits until it has: it finishes its
    /// current stage, runs `Shutdown` (saving) and ends. `on_progress` runs
    /// whenever the state or the reported progress changes, and at least
    /// every 50 ms (draw a "Saving world" screen there). Returns the final
    /// state.
    pub fn stop(
        &mut self,
        mut on_progress: impl FnMut(&ServerStatus, Option<&ServerProgress>),
    ) -> ServerStatus {
        self.handle.request_stop();
        let mut seen = 0;
        loop {
            let status = self.handle.status();
            on_progress(&status, self.handle.progress().as_ref());
            let thread_done = self.thread.as_ref().is_none_or(JoinHandle::is_finished);
            if status.is_finished() || thread_done {
                break;
            }
            seen = self.handle.wait_for_change(seen, Duration::from_millis(50));
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
        self.handle.status()
    }

    /// Whether the server thread has ended.
    pub fn is_finished(&self) -> bool {
        self.thread.as_ref().is_none_or(JoinHandle::is_finished)
    }
}

impl Drop for ListenServer {
    fn drop(&mut self) {
        if self.thread.is_some() {
            self.stop(|_, _| {});
        }
    }
}

/// Sent once in the client app when its [`ListenServer`] stops or fails
/// (a message).
#[derive(Message, Clone, Debug, PartialEq, Eq)]
pub enum ServerEvent {
    /// The server stopped with this exit code.
    Stopped(i32),
    /// The server failed: a panic or an `AppExit::fail` error.
    Failed(String),
}

/// Settings for the [`ListenServer`] thread ([`ListenServer::builder`]).
///
/// Defaults: thread name `quasar-server`, the platform's default stack size
/// for spawned threads (2 MiB on Linux; a dedicated server on the process
/// main thread usually has 8 MiB), and a new [`ServerHandle`].
#[derive(Default)]
pub struct ListenServerBuilder {
    name: Option<String>,
    stack_size: Option<usize>,
    handle: Option<ServerHandle>,
}

impl ListenServerBuilder {
    /// Names the server thread (profilers, crash reports and logs show it).
    pub fn thread_name(mut self, name: impl Into<String>) -> Self {
        self.name = Some(name.into());
        self
    }

    /// Sets the server thread's stack size in bytes.
    pub fn stack_size(mut self, bytes: usize) -> Self {
        self.stack_size = Some(bytes);
        self
    }

    /// Uses a handle made beforehand (for example to start paused).
    pub fn handle(mut self, handle: ServerHandle) -> Self {
        self.handle = Some(handle);
        self
    }

    /// Starts the thread: it builds the server app with `build` and runs it
    /// with `run` (see [`ListenServer::spawn`]).
    pub fn spawn<F>(self, build: F, run: ServerRun) -> io::Result<ListenServer>
    where
        F: FnOnce() -> App + Send + 'static,
    {
        let handle = self.handle.unwrap_or_default();
        let server = handle.clone();
        let mut builder =
            thread::Builder::new().name(self.name.unwrap_or_else(|| "quasar-server".into()));
        if let Some(bytes) = self.stack_size {
            builder = builder.stack_size(bytes);
        }
        let thread = builder.spawn(move || {
            let result = catch_unwind(AssertUnwindSafe(|| {
                let mut app = build();
                app.insert_resource(server.clone());
                run_server(app, run)
            }));
            if let Err(panic) = result {
                let message = panic
                    .downcast_ref::<&str>()
                    .map(|s| (*s).to_owned())
                    .or_else(|| panic.downcast_ref::<String>().cloned())
                    .unwrap_or_else(|| "server thread panicked".to_owned());
                server.set_status(ServerStatus::Failed(message));
            }
        })?;
        Ok(ListenServer {
            handle,
            thread: Some(thread),
            reported: false,
        })
    }
}

/// Adds a [`ListenServer`] to a client app: the server becomes a resource,
/// its end is reported once as a [`ServerEvent`] in `Input`, and the client's
/// `Shutdown` stops it and waits for it to save.
pub struct ListenServerPlugin(Mutex<Option<ListenServer>>);

impl ListenServerPlugin {
    /// Wraps a running server.
    pub fn new(server: ListenServer) -> Self {
        Self(Mutex::new(Some(server)))
    }
}

impl Plugin for ListenServerPlugin {
    fn build(&self, app: &mut App) {
        let server = self
            .0
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .take();
        if let Some(server) = server {
            app.insert_resource(server);
        }
        app.add_message::<ServerEvent>()
            .add_systems(Input, report_server_end)
            .add_systems(Shutdown, stop_listen_server);
    }
}

fn report_server_end(server: Option<ResMut<ListenServer>>, mut events: MessageWriter<ServerEvent>) {
    let Some(mut server) = server else {
        return;
    };
    if server.reported {
        return;
    }
    match server.status() {
        ServerStatus::Stopped(code) => events.write(ServerEvent::Stopped(code)),
        ServerStatus::Failed(error) => events.write(ServerEvent::Failed(error)),
        _ => return,
    };
    server.reported = true;
}

fn stop_listen_server(server: Option<ResMut<ListenServer>>) {
    if let Some(mut server) = server {
        server.stop(|_, _| {});
    }
}
