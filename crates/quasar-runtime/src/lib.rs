//! Quasar's integrated runtime.
//!
//! An [`App`] owns one ECS world (from `quasar-ecs`), the schedules that run
//! on it and the loop that drives them. Games build an app from
//! [`Plugin`]s and run it with [`run_headless`] or `run_windowed`, or drive
//! it from their own loop with [`App::frame`] and [`App::fixed_tick`]
//! (host-driven mode).
//!
//! # Frame order
//!
//! `Startup` runs once. Each frame then runs:
//!
//! 1. `Input`
//! 2. For every due tick: `PreTick`, `FixedTick`, `PostTick`, then the
//!    engine's `TickEnd` (state hashing in deterministic mode); while the
//!    clock is frozen, `FrozenTick` once per step instead
//! 3. `PreFrame` (engine bookkeeping), `Frame`, `Extract`, `Render`
//!
//! The [`Clock`] decides how many ticks are due: fixed rate (20 Hz by
//! default) with a catch-up cap, plus freeze, single-step and sprint. A game
//! can plan the ticks itself with a [`FramePlanner`] resource (a
//! [`TickPlanner`]), for example to tick on exactly the frames a reference
//! implementation's timer does.
//!
//! # Input and files
//!
//! Every app has an [`Input`] resource, in a window or not.
//! [`VirtualInput`] plays the game from code; a key pressed between two
//! ticks reaches exactly one tick. [`game_dir`] finds the game's files in a
//! finished build and in its source project.
//!
//! # Server loops
//!
//! [`run_server`] is the loop for servers: instead of frames it runs a
//! configurable order of stages per iteration (`Input`, due ticks,
//! `BetweenTicks` background work until a deadline), paced by a
//! [`PacingPolicy`]. It supports idle pause and sprints without waits.
//! [`ListenServer`] runs the same loop on its own thread with its own world
//! and clock, for singleplayer (an integrated server) next to a client app.
//!
//! # Executors
//!
//! Every schedule has a [`ScheduleMode`]. `Parallel` (the default) runs
//! non-conflicting systems at the same time. `Ordered` runs systems one at a
//! time in exactly the order they were added, which parity simulations need.
//! Exclusive systems (`fn(&mut World)`) take the whole world in any mode.
//!
//! `Startup`, `Shutdown`, `TickEnd`, `PreFrame`, `OnEnter` and `OnExit` are
//! ordered; `Render` is single-threaded.
//!
//! # Deterministic mode
//!
//! The [`determinism::Determinism`] plugin makes the tick schedules ordered,
//! adds seeded RNG streams, and hashes registered state
//! after every tick into a [`determinism::TickJournal`] whose
//! `first_divergence` names the first differing tick and part.
//!
//! Every lower Quasar crate stays usable without this runtime.

mod app;
mod clock;
pub mod determinism;
mod files;
mod gamepads;
mod input;
mod jobs;
mod run;
mod server;
mod window;

pub use app::{
    AfterTick, App, AppExit, BetweenTicks, Extract, FixedTick, Frame, FrozenTick,
    Input as InputSchedule, Plugin, Plugins, PostTick, PreFrame, PreTick, Render, Role,
    ScheduleMode, Shutdown, Startup, Suspend, TickEnd,
};
pub use clock::{
    Backlog, Clock, ClockMode, FramePlanner, FrameTime, SprintReport, TickPlan, TickPlanner,
    TimeSource,
};
pub use files::{game_dir, main_scene};
pub use gamepads::Gamepads;
pub use input::{ActionBindings, Input, KeyboardLayout, VirtualInput};
pub use jobs::{EngineJobs, JobWorkers, JobsPlugin, split_workers};
#[cfg(feature = "desktop")]
pub use quasar_app::{AppConfig as WindowedConfig, DesktopErrorPolicy, FramePacing};
#[cfg(feature = "desktop")]
pub use quasar_window::{FullscreenMode, VideoModeInfo};
#[cfg(feature = "desktop")]
pub use run::{DeviceEvents, PrimaryWindow, WindowEvents, run_windowed};
pub use run::{HeadlessRun, run_headless};
pub use server::{
    BetweenTicksWork, FixedRate, ListenServer, ListenServerBuilder, ListenServerPlugin, LoopStage,
    PacingContext, PacingDecision, PacingPolicy, ServerEvent, ServerHandle, ServerIdle,
    ServerLoopStats, ServerPacing, ServerProgress, ServerRun, ServerStatus, TickDeadline,
    run_server,
};

#[cfg(feature = "desktop")]
pub use window::FullscreenState;
pub use window::{WindowRequests, WindowSize, WindowState, init_window_resources};

pub use quasar_ecs as ecs;

/// Sets the number of worker threads for parallel schedules. Call it before
/// the first frame of the first app; the pool is process-wide and later calls
/// have no effect. Returns `false` if the pool already existed.
pub fn init_worker_pool(threads: usize) -> bool {
    use quasar_ecs::tasks::{ComputeTaskPool, TaskPoolBuilder};
    let mut created = false;
    ComputeTaskPool::get_or_init(|| {
        created = true;
        TaskPoolBuilder::new()
            .num_threads(threads.max(1))
            .thread_name("quasar-worker".into())
            .build()
    });
    created
}

/// The runtime's prelude, which includes the ECS prelude.
pub mod prelude {
    pub use crate::determinism::{
        Determinism, DeterminismExt, EntityRng, RngStreams, StableHash, TickJournal, entity_seed,
    };
    pub use crate::{
        ActionBindings, AfterTick, App, AppExit, Backlog, BetweenTicks, BetweenTicksWork, Clock,
        ClockMode, EngineJobs, Extract, FixedRate, FixedTick, Frame, FramePlanner, FrameTime,
        FrozenTick, Gamepads, HeadlessRun, Input, InputSchedule, JobWorkers, JobsPlugin,
        KeyboardLayout, ListenServer, ListenServerBuilder, ListenServerPlugin, LoopStage,
        PacingContext, PacingDecision, PacingPolicy, Plugin, PostTick, PreFrame, PreTick, Render,
        Role, ScheduleMode, ServerEvent, ServerHandle, ServerIdle, ServerLoopStats, ServerPacing,
        ServerProgress, ServerRun, ServerStatus, Shutdown, SprintReport, Startup, Suspend,
        TickDeadline, TickEnd, TickPlan, TickPlanner, TimeSource, VirtualInput, WindowRequests,
        WindowSize, WindowState, run_headless, run_server,
    };
    #[cfg(feature = "desktop")]
    pub use crate::{
        DesktopErrorPolicy, DeviceEvents, FramePacing, FullscreenMode, FullscreenState,
        PrimaryWindow, VideoModeInfo, WindowEvents, WindowedConfig, run_windowed,
    };
    pub use quasar_ecs::prelude::*;
}
