use crate::app::CombinedError;
use crate::wake::Wakes;
use crate::windows::{Request, Secondary, WindowKey, Windows};
use crate::{
    AppContext, AppPhase, DesktopApplication, Flow, RenderPolicy, TimingConfig, TimingInfo,
};
use quasar_core::FixedStep;
use quasar_input::FrameInput;
use quasar_window::{
    DesktopConfig, GameWindow, WindowConfig,
    winit::{
        application::ApplicationHandler,
        event::{DeviceEvent, WindowEvent},
        event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
        window::WindowId,
    },
};
use std::{
    error::Error,
    time::{Duration, Instant},
};

/// How the runner waits between frames.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FramePacing {
    /// Wait for native events, the next tick or `max_frame_wait`
    /// (`ControlFlow::WaitUntil`). Saves power; frames follow ticks, VSync
    /// and input.
    #[default]
    Wait,
    /// Sleep until something happens: a native event, a
    /// [`WakeHandle`](crate::WakeHandle), a time asked for with
    /// [`AppContext::wake_after`], or a redraw. An untouched window then runs
    /// no frames at all. For tools and other desktop programs; see
    /// [`AppConfig::for_program`]. `max_frame_wait` does not apply, fixed
    /// ticks (if any) still wake the loop, and
    /// [`RenderPolicy::EveryFrame`] is rejected because it would never sleep.
    Idle,
    /// Never wait: start the next frame as soon as this one ends
    /// (`ControlFlow::Poll`). For games that render as fast as they can
    /// (VSync off, their own frame limiter, benchmarks). A
    /// [`AppConfig::frame_interval`] still pads frames to that interval.
    Poll,
}

/// What the runner does when a desktop hint update fails after the window
/// exists (for example the X11 `_NET_WM_OPAQUE_REGION` after a resize).
///
/// These hints only help the compositor; the window still draws and takes
/// input without them. Window creation failures are always fatal.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DesktopErrorPolicy {
    /// Carry on silently (the error is still in `GameWindow::desktop_error`).
    Ignore,
    /// Print each new error to stderr once and carry on (the default).
    #[default]
    Log,
    /// End the application with the error.
    Fail,
}

#[derive(Clone, Debug)]
pub struct AppConfig {
    pub window: WindowConfig,
    pub desktop: DesktopConfig,
    pub timing: TimingConfig,
    pub render: RenderPolicy,
    /// Upper bound on a single wait; keeps the loop responsive to ticks and
    /// native events.
    pub max_frame_wait: Duration,
    /// Optional minimum interval between application frames. This paces frame
    /// updates without changing the fixed simulation rate. `None` lets winit
    /// and VSync determine cadence. [`AppContext::set_frame_interval`]
    /// changes it later.
    pub frame_interval: Option<Duration>,
    /// Wait between frames (the default) or poll for an uncapped loop.
    pub pacing: FramePacing,
    /// What a failed desktop hint update does (default: log and carry on).
    pub desktop_errors: DesktopErrorPolicy,
}
impl Default for AppConfig {
    fn default() -> Self {
        Self::for_window(WindowConfig {
            title: "Quasar App".into(),
            application_id: "quasar-app".into(),
            ..WindowConfig::default()
        })
    }
}
impl AppConfig {
    pub fn for_window(window: WindowConfig) -> Self {
        let desktop = DesktopConfig::for_application(window.application_id.clone());
        Self {
            window,
            desktop,
            timing: TimingConfig::default(),
            render: RenderPolicy::default(),
            max_frame_wait: Duration::from_millis(16),
            frame_interval: None,
            pacing: FramePacing::Wait,
            desktop_errors: DesktopErrorPolicy::Log,
        }
    }

    /// For a desktop program (a launcher, an editor) rather than a game: no
    /// fixed ticks, [`FramePacing::Idle`], and drawing only when the program
    /// calls [`AppContext::request_redraw`].
    pub fn for_program(window: WindowConfig) -> Self {
        Self {
            timing: TimingConfig::Variable,
            render: RenderPolicy::Manual,
            pacing: FramePacing::Idle,
            ..Self::for_window(window)
        }
    }
}

#[derive(Debug)]
enum Clock {
    Fixed(FixedStep),
    Variable,
}

/// Runs a desktop application using an ordinary winit event loop.
///
/// The runner owns one `GameWindow`; applications own their GAL, renderer,
/// audio and asset state. Native events are forwarded into `GameWindow` input,
/// one `FrameInput` snapshot is captured per application frame, and fixed ticks
/// consume the snapshot's transient edges exactly once. With
/// [`TimingConfig::Variable`] (no ticks) the edges last one frame instead.
///
/// To read the application's state after the run (an exit code, a fatal
/// render error kept outside the ECS), pass it by reference:
/// `run(&mut game, config)` (`&mut A` is an application too).
pub fn run<A: DesktopApplication>(application: A, config: AppConfig) -> Result<(), Box<dyn Error>> {
    if config.max_frame_wait.is_zero() {
        return Err("max_frame_wait must be nonzero".into());
    }
    if config
        .frame_interval
        .is_some_and(|interval| interval.is_zero())
    {
        return Err("frame_interval must be nonzero".into());
    }
    if config.pacing == FramePacing::Idle && config.render == RenderPolicy::EveryFrame {
        return Err("FramePacing::Idle needs RenderPolicy::Manual or AfterTick".into());
    }
    let clock = match config.timing {
        TimingConfig::Fixed(timing) => Clock::Fixed(FixedStep::with_config(timing).map_err(
            |error| -> Box<dyn Error> { format!("invalid application timing: {error}").into() },
        )?),
        TimingConfig::Variable => Clock::Variable,
    };
    let event_loop = EventLoop::new()?;
    let wakes = Wakes::new(event_loop.create_proxy(), config.frame_interval);
    let mut runner = Runner {
        application,
        config,
        clock,
        wakes,
        window: None,
        windows: Windows::default(),
        frame_input: FrameInput::default(),
        last_frame: None,
        last_elapsed: Duration::ZERO,
        desktop_error: None,
        frame: 0,
        tick: 0,
        simulated_time: Duration::ZERO,
        focus_changed: None,
        redraw_pending: false,
        setup_attempted: false,
        shut_down: false,
        error: None,
    };
    let event_loop_result = event_loop.run_app(&mut runner);
    let runner_error = runner.error.take();
    match (event_loop_result, runner_error) {
        (Ok(()), None) => Ok(()),
        (Ok(()), Some(error)) => Err(error),
        (Err(event_loop_error), None) => Err(Box::new(event_loop_error)),
        (Err(event_loop_error), Some(primary)) => Err(Box::new(CombinedError {
            primary,
            cleanup: Box::new(event_loop_error),
        })),
    }
}

struct Runner<A> {
    application: A,
    config: AppConfig,
    clock: Clock,
    wakes: Wakes,
    window: Option<GameWindow>,
    windows: Windows,
    frame_input: FrameInput,
    last_frame: Option<Instant>,
    last_elapsed: Duration,
    /// The desktop hint error last reported (so each one is reported once).
    desktop_error: Option<String>,
    frame: u64,
    tick: u64,
    simulated_time: Duration,
    focus_changed: Option<bool>,
    redraw_pending: bool,
    setup_attempted: bool,
    shut_down: bool,
    error: Option<Box<dyn Error>>,
}

impl<A: DesktopApplication> Runner<A> {
    fn fixed_step(&self) -> Duration {
        match &self.clock {
            Clock::Fixed(clock) => clock.step(),
            Clock::Variable => Duration::ZERO,
        }
    }

    fn interpolation(&self) -> f64 {
        match &self.clock {
            Clock::Fixed(clock) => clock.interpolation(),
            Clock::Variable => 0.0,
        }
    }

    fn backlog(&self) -> Duration {
        match &self.clock {
            Clock::Fixed(clock) => clock.backlog(),
            Clock::Variable => Duration::ZERO,
        }
    }

    fn timing(
        &self,
        ticks_this_frame: u32,
        report: Option<quasar_core::AdvanceReport>,
    ) -> TimingInfo {
        TimingInfo {
            frame_elapsed: self.last_elapsed,
            fixed_step: self.fixed_step(),
            interpolation: self.interpolation(),
            frame_index: self.frame,
            tick_index: self.tick,
            ticks_this_frame,
            simulation_time: self.simulated_time,
            accepted_elapsed: report.map_or(self.last_elapsed, |report| report.accepted),
            clamped_elapsed: report.map_or(Duration::ZERO, |report| report.clamped),
            dropped_elapsed: report.map_or(Duration::ZERO, |report| report.dropped),
            backlog: self.backlog(),
        }
    }

    fn fail(&mut self, event_loop: &ActiveEventLoop, error: impl Into<Box<dyn Error>>) {
        if self.error.is_none() {
            self.error = Some(error.into());
        }
        event_loop.exit();
    }

    /// Runs `f` on the application with a context for `phase`, built from the
    /// runner's window, input, focus change and secondary windows.
    fn with_context<R>(
        &mut self,
        timing: TimingInfo,
        phase: AppPhase,
        f: impl FnOnce(&mut A, &mut AppContext<'_>) -> R,
    ) -> R {
        let mut context = make_context(
            self.window.as_ref(),
            &mut self.frame_input,
            timing,
            phase,
            self.focus_changed,
            Some(&self.windows),
            &self.wakes,
        );
        f(&mut self.application, &mut context)
    }

    fn fail_application(&mut self, event_loop: &ActiveEventLoop, error: impl Error + 'static) {
        self.fail(event_loop, Box::new(error));
    }

    /// Tells the application a secondary window is closing, then drops it.
    fn close_secondary(&mut self, key: WindowKey) -> Result<(), A::Error> {
        if !self.windows.open.contains_key(&key) {
            return Ok(());
        }
        let timing = self.timing(0, None);
        let result = self.with_context(timing, AppPhase::Frame, |app, context| {
            app.window_closing(context, key)
        });
        self.windows.open.remove(&key);
        result
    }

    /// Opens and closes the secondary windows the application asked for.
    fn serve_window_requests(
        &mut self,
        event_loop: &ActiveEventLoop,
    ) -> Result<(), Box<dyn Error>> {
        let requests = std::mem::take(&mut *self.windows.requests.borrow_mut());
        for request in requests {
            match request {
                Request::Open(key, config) => {
                    let desktop = DesktopConfig::for_application(config.application_id.clone());
                    let mut window =
                        GameWindow::create_with_desktop(event_loop, &config, &desktop)?;
                    // The same named actions (menu keys, shortcuts) work
                    // in every window of the application.
                    if let Some(main) = &self.window {
                        let _ = window.input.set_bindings(main.input.bindings().clone());
                    }
                    self.windows.open.insert(
                        key,
                        Secondary {
                            window,
                            input: FrameInput::default(),
                        },
                    );
                    let timing = self.timing(0, None);
                    self.with_context(timing, AppPhase::Frame, |app, context| {
                        app.window_opened(context, key)
                    })
                    .map_err(|e| Box::new(e) as Box<dyn Error>)?;
                }
                Request::Close(key) => self
                    .close_secondary(key)
                    .map_err(|e| Box::new(e) as Box<dyn Error>)?,
            }
        }
        Ok(())
    }

    fn close_all_secondary(&mut self) -> Result<(), A::Error> {
        self.windows.requests.borrow_mut().clear();
        let keys: Vec<WindowKey> = self.windows.open.keys().copied().collect();
        let mut first = Ok(());
        for key in keys {
            let result = self.close_secondary(key);
            if first.is_ok() {
                first = result;
            }
        }
        first
    }

    fn secondary_window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        key: WindowKey,
        event: &WindowEvent,
    ) {
        let update = {
            let secondary = self.windows.open.get_mut(&key).expect("an open window");
            secondary.window.process(event)
        };
        if update.redraw_requested {
            self.redraw_pending = true;
        }
        let timing = self.timing(0, None);
        let result = self.with_context(timing, AppPhase::Frame, |app, context| {
            app.secondary_window_event(context, key, event)
        });
        if let Err(error) = result {
            self.fail_application(event_loop, error);
            return;
        }
        if update.close_requested {
            let timing = self.timing(0, None);
            let close = self.with_context(timing, AppPhase::Frame, |app, context| {
                app.window_close_requested(context, key)
            });
            let closed = match close {
                Ok(true) => self.close_secondary(key),
                Ok(false) => Ok(()),
                Err(error) => Err(error),
            };
            if let Err(error) = closed {
                self.fail_application(event_loop, error);
            }
        }
    }
}

/// Applies the [`DesktopErrorPolicy`] to the window's current desktop hint
/// error. Each distinct error is handled once; `Err` means the runner should
/// stop.
fn report_desktop_error(
    policy: DesktopErrorPolicy,
    last: &mut Option<String>,
    current: Option<&str>,
) -> Result<(), String> {
    if last.as_deref() == current {
        return Ok(());
    }
    *last = current.map(str::to_owned);
    let Some(error) = current else {
        return Ok(());
    };
    match policy {
        DesktopErrorPolicy::Ignore => Ok(()),
        DesktopErrorPolicy::Log => {
            eprintln!("quasar-app: a desktop hint update failed (continuing): {error}");
            Ok(())
        }
        DesktopErrorPolicy::Fail => Err(error.to_owned()),
    }
}

/// Advances the clock for one application frame and reports the bounded number
/// of fixed ticks that are due.
fn plan_frame(clock: &mut Clock, elapsed: Duration) -> (Option<quasar_core::AdvanceReport>, u32) {
    match clock {
        Clock::Fixed(clock) => {
            let report = clock.advance_with_report(elapsed);
            (Some(report), clock.pending_ticks())
        }
        Clock::Variable => (None, 0),
    }
}

/// Whether the fixed clock still has a tick due within this frame's budget.
fn tick_due(clock: &Clock) -> bool {
    match clock {
        Clock::Fixed(clock) => clock.pending_ticks() > 0,
        Clock::Variable => false,
    }
}

/// Commits one successful fixed tick to the accumulator.
fn complete_tick(clock: &mut Clock) {
    if let Clock::Fixed(clock) = clock {
        clock.take_tick();
    }
}

/// Handles a deferred tick by pausing the fixed schedule rather than replaying
/// the frame's backlog as a catch-up burst once the simulation resumes.
fn defer_tick(clock: &mut Clock) {
    if let Clock::Fixed(clock) = clock {
        clock.reset();
    }
}

/// Time between the frames of an idle application while files are dragged
/// over one of its windows.
const FILE_DRAG_FRAME: Duration = Duration::from_millis(16);

/// How long after the start of one frame the next one is due: at the next
/// tick/deadline, bounded by `max_frame_wait`, but not before the configured
/// minimum frame interval.
/// With [`FramePacing::Poll`] only the frame interval pads. `asked` is the time
/// until the frame the application asked for; `None` waits for an event.
fn next_wait(clock: &Clock, asked: Option<Duration>, config: &AppConfig) -> Option<Duration> {
    let wait = match (config.pacing, clock) {
        (FramePacing::Idle, Clock::Fixed(clock)) => clock.until_next_tick(),
        (FramePacing::Idle, Clock::Variable) => asked?,
        (FramePacing::Poll, _) => Duration::ZERO,
        (FramePacing::Wait, Clock::Fixed(clock)) => {
            clock.until_next_tick().min(config.max_frame_wait)
        }
        (FramePacing::Wait, Clock::Variable) => config.max_frame_wait,
    };
    let wait = asked.map_or(wait, |asked| wait.min(asked));
    Some(wait.max(config.frame_interval.unwrap_or_default()))
}

/// When the next frame may start, if an event came before that.
fn too_early(config: &AppConfig, last_frame: Option<Instant>, now: Instant) -> Option<Instant> {
    let next = last_frame?.checked_add(config.frame_interval?)?;
    (now < next).then_some(next)
}

impl<A: DesktopApplication> ApplicationHandler for Runner<A> {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let mut window = match GameWindow::create_with_desktop(
            event_loop,
            &self.config.window,
            &self.config.desktop,
        ) {
            Ok(window) => window,
            Err(error) => {
                self.fail(event_loop, error);
                return;
            }
        };
        if let Err(error) = self.application.configure_window(&mut window) {
            self.fail_application(event_loop, error);
            return;
        }
        let first_window = !self.setup_attempted;
        self.window = Some(window);
        self.frame_input
            .capture(&self.window.as_ref().unwrap().input, 0);
        let timing = self.timing(0, None);
        if first_window {
            self.setup_attempted = true;
            let setup_result =
                self.with_context(timing, AppPhase::Frame, |app, context| app.setup(context));
            if let Err(error) = setup_result {
                self.fail_application(event_loop, error);
                return;
            }
        }
        let resumed_result =
            self.with_context(timing, AppPhase::Frame, |app, context| app.resumed(context));
        if let Err(error) = resumed_result {
            self.fail_application(event_loop, error);
            return;
        }
        if let Clock::Fixed(clock) = &mut self.clock {
            clock.reset();
        }
        self.last_frame = Some(Instant::now());
        self.last_elapsed = Duration::ZERO;
        self.focus_changed = None;
        self.redraw_pending = false;
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        if let Some(key) = self.windows.key_of(id) {
            self.secondary_window_event(event_loop, key, &event);
            return;
        }
        let update = {
            let Some(window) = &mut self.window else {
                return;
            };
            if window.native().id() != id {
                return;
            }
            window.process(&event)
        };
        if let Some(focused) = update.focus_changed {
            self.focus_changed = Some(focused);
            if !focused {
                // `GameWindow` releases held input on focus loss; the runner
                // also discards accumulated time so background time is not
                // simulated.
                if let Clock::Fixed(clock) = &mut self.clock {
                    clock.reset();
                }
            }
        }
        if update.redraw_requested {
            self.redraw_pending = true;
        }
        let timing = self.timing(0, None);
        let hook_result = self.with_context(timing, AppPhase::Frame, |app, context| {
            app.window_event(context, &event)
        });
        if let Err(error) = hook_result {
            self.fail_application(event_loop, error);
            return;
        }
        if update.close_requested {
            let timing = self.timing(0, None);
            let close = self.with_context(timing, AppPhase::Frame, |app, context| {
                app.close_requested(context)
            });
            match close {
                Ok(true) => event_loop.exit(),
                Ok(false) => {}
                Err(error) => self.fail_application(event_loop, error),
            }
        }
    }

    fn device_event(
        &mut self,
        _: &ActiveEventLoop,
        _: quasar_window::winit::event::DeviceId,
        event: DeviceEvent,
    ) {
        let Some(window) = &mut self.window else {
            return;
        };
        window.process_device(&event);
        let timing = self.timing(0, None);
        let hook_result = self.with_context(timing, AppPhase::Frame, |app, context| {
            app.device_event(context, &event)
        });
        if let Err(error) = hook_result {
            self.error = Some(Box::new(error));
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if self.error.is_some() {
            event_loop.exit();
            return;
        }
        if self.window.is_some()
            && let Err(error) = self.serve_window_requests(event_loop)
        {
            self.fail(event_loop, error);
            return;
        }
        let Some(window) = &mut self.window else {
            return;
        };
        window.sync_desktop();
        if let Err(error) = report_desktop_error(
            self.config.desktop_errors,
            &mut self.desktop_error,
            window.desktop_error(),
        ) {
            self.fail(event_loop, std::io::Error::other(error));
            return;
        }

        let now = Instant::now();
        self.config.frame_interval = self.wakes.frame_interval();
        if let Some(next) = too_early(&self.config, self.last_frame, now) {
            event_loop.set_control_flow(ControlFlow::WaitUntil(next));
            return;
        }
        self.wakes.begin_frame(now);
        self.last_elapsed = self
            .last_frame
            .map_or(Duration::ZERO, |last| now.duration_since(last));
        self.last_frame = Some(now);
        self.frame = self.frame.wrapping_add(1);

        let (report, ticks_this_frame) = plan_frame(&mut self.clock, self.last_elapsed);

        self.frame_input.capture(&window.input, self.frame);
        for secondary in self.windows.open.values_mut() {
            secondary.window.follow_files();
            secondary.input.capture(&secondary.window.input, self.frame);
        }
        // UI/frame consumers may consume actions before fixed simulation.
        let frame_timing = self.timing(ticks_this_frame, report);
        let frame_flow = self.with_context(frame_timing, AppPhase::Frame, |app, context| {
            app.frame_update(context)
        });
        self.frame_input
            .apply_consumption(&mut self.window.as_mut().unwrap().input);
        // Secondary windows have no fixed ticks: their edges last one frame.
        for secondary in self.windows.open.values_mut() {
            secondary.window.input.consume_edges();
        }
        if let Some(bindings) = self.application.take_bindings()
            && let Err(error) = self.window.as_mut().unwrap().input.set_bindings(bindings)
        {
            self.fail(event_loop, std::io::Error::other(error.to_string()));
            return;
        }
        let frame_deferred = matches!(frame_flow, Ok(Flow::Deferred));
        match frame_flow {
            Ok(Flow::Continue | Flow::Deferred) => {}
            Ok(Flow::Exit) => {
                event_loop.exit();
                return;
            }
            Err(error) => {
                self.fail_application(event_loop, error);
                return;
            }
        }
        let mut ticks_run = 0u32;
        let mut tick_deferred = false;
        loop {
            if ticks_run >= ticks_this_frame {
                break;
            }
            if !tick_due(&self.clock) {
                break;
            }
            let next_tick = self.tick.wrapping_add(1);
            let tick_timing = TimingInfo {
                tick_index: next_tick,
                interpolation: self.interpolation(),
                simulation_time: self.simulated_time,
                ..frame_timing
            };
            let tick_flow = self.with_context(tick_timing, AppPhase::Tick, |app, context| {
                app.tick(context)
            });
            match tick_flow {
                Ok(Flow::Continue) => {
                    complete_tick(&mut self.clock);
                    self.tick = next_tick;
                    ticks_run += 1;
                    if ticks_run == 1 {
                        self.frame_input
                            .apply_consumption(&mut self.window.as_mut().unwrap().input);
                        self.frame_input.clear_transient();
                        self.window.as_mut().unwrap().input.consume_edges();
                    }
                    self.simulated_time = self.simulated_time.saturating_add(self.fixed_step());
                }
                Ok(Flow::Deferred) => {
                    // A deferred tick is a deliberate pause: keep transient
                    // edges pending, do not advance time, and discard the
                    // frame's accumulated backlog instead of replaying it as a
                    // catch-up burst after the simulation resumes.
                    defer_tick(&mut self.clock);
                    tick_deferred = true;
                    break;
                }
                Ok(Flow::Exit) => {
                    event_loop.exit();
                    return;
                }
                Err(error) => {
                    self.fail_application(event_loop, error);
                    return;
                }
            }
        }
        if ticks_run == 0 || tick_deferred {
            // Keep edges pending until a tick or an explicit consumer handles
            // them on a later frame.
            self.frame_input
                .apply_consumption(&mut self.window.as_mut().unwrap().input);
        }

        if self.redraw_pending {
            self.redraw_pending = false;
            if self.window.as_ref().is_some_and(GameWindow::drawable) {
                let render_timing = self.timing(ticks_run, report);
                let render_result =
                    self.with_context(render_timing, AppPhase::Render, |app, context| {
                        app.render(context)
                    });
                match render_result {
                    Ok(Flow::Continue | Flow::Deferred) => {}
                    Ok(Flow::Exit) => {
                        event_loop.exit();
                        return;
                    }
                    Err(error) => {
                        self.fail_application(event_loop, error);
                        return;
                    }
                }
            }
        }

        // Variable timing has no ticks to consume edges: a press is seen by
        // one frame (and its render), unless that frame deferred it.
        if matches!(self.clock, Clock::Variable) && !frame_deferred {
            self.frame_input.clear_transient();
            self.window.as_mut().unwrap().input.consume_edges();
        }

        let request_redraw = match self.config.render {
            RenderPolicy::EveryFrame => true,
            RenderPolicy::AfterTick => ticks_run > 0,
            RenderPolicy::Manual => false,
        };
        let asked = self.wakes.end_frame();
        if let Some(window) = &self.window
            && (asked || request_redraw && window.drawable())
        {
            window.native().request_redraw();
        }
        self.focus_changed = None;

        // Dragged files move without events.
        let files_over = self.window.as_ref().is_some_and(GameWindow::files_over)
            || self.windows.iter().any(|(_, window)| window.files_over());
        if files_over {
            self.wakes.after(now, FILE_DRAG_FRAME);
        }

        // The frame may have changed it.
        self.config.frame_interval = self.wakes.frame_interval();
        let wait = next_wait(&self.clock, self.wakes.until(now), &self.config);
        event_loop.set_control_flow(match wait {
            None => ControlFlow::Wait,
            Some(Duration::ZERO) => ControlFlow::Poll,
            Some(wait) => ControlFlow::WaitUntil(now + wait),
        });
    }

    fn suspended(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_none() {
            return;
        }
        if let Err(error) = self.close_all_secondary() {
            self.error = Some(Box::new(error));
            event_loop.exit();
        }
        let timing = self.timing(0, None);
        let suspend_result = self.with_context(timing, AppPhase::Suspended, |app, context| {
            app.suspended(context)
        });
        if let Err(error) = suspend_result {
            self.error = Some(Box::new(error));
            event_loop.exit();
        }
        self.window.take();
        self.frame_input = FrameInput::default();
        if let Clock::Fixed(clock) = &mut self.clock {
            clock.reset();
        }
        self.last_frame = None;
        self.last_elapsed = Duration::ZERO;
        self.redraw_pending = false;
    }

    fn exiting(&mut self, _: &ActiveEventLoop) {
        if let Err(error) = self.close_all_secondary()
            && self.error.is_none()
        {
            self.error = Some(Box::new(error));
        }
        if self.setup_attempted && !self.shut_down {
            let timing = self.timing(0, None);
            let shutdown_result = self.with_context(timing, AppPhase::Shutdown, |app, context| {
                app.shutdown(context)
            });
            if let Err(error) = shutdown_result {
                if let Some(primary) = self.error.take() {
                    self.error = Some(Box::new(CombinedError {
                        primary,
                        cleanup: Box::new(error),
                    }));
                } else {
                    self.error = Some(Box::new(error));
                }
            }
        }
        self.shut_down = true;
        self.window.take();
    }
}

fn make_context<'a>(
    window: Option<&'a GameWindow>,
    input: &'a mut FrameInput,
    timing: TimingInfo,
    phase: AppPhase,
    focus_changed: Option<bool>,
    windows: Option<&'a Windows>,
    wakes: &'a Wakes,
) -> AppContext<'a> {
    let (size, scale_factor, focused) = window.map_or(((0, 0), 1.0, false), |window| {
        let size = window.inner_size();
        (
            (size.width, size.height),
            window.native().scale_factor(),
            window.focused(),
        )
    });
    AppContext {
        window,
        input,
        size,
        scale_factor,
        elapsed: timing.frame_elapsed,
        frame: timing.frame_index,
        tick: timing.tick_index,
        interpolation: timing.interpolation,
        timing,
        phase,
        focused,
        focus_changed,
        windows,
        wakes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Application;
    use quasar_core::FixedStepConfig;

    struct Noop;
    impl Application for Noop {
        type Error = std::convert::Infallible;
    }
    impl DesktopApplication for Noop {}

    #[test]
    fn invalid_timing_is_rejected_before_an_event_loop_is_created() {
        let error = run(
            Noop,
            AppConfig {
                timing: TimingConfig::Fixed(FixedStepConfig {
                    hz: 0.0,
                    ..FixedStepConfig::default()
                }),
                ..AppConfig::default()
            },
        )
        .unwrap_err();
        assert!(error.to_string().contains("invalid application timing"));
    }

    #[test]
    fn zero_frame_wait_is_rejected() {
        let error = run(
            Noop,
            AppConfig {
                max_frame_wait: Duration::ZERO,
                ..AppConfig::default()
            },
        )
        .unwrap_err();
        assert!(error.to_string().contains("max_frame_wait"));
    }

    fn fixed(hz: f64, max: u32) -> Clock {
        Clock::Fixed(FixedStep::with_config(FixedStepConfig::for_rate(hz, max)).unwrap())
    }

    #[test]
    fn a_short_frame_schedules_zero_ticks() {
        let mut clock = fixed(60.0, 8);
        let step = match &clock {
            Clock::Fixed(clock) => clock.step(),
            Clock::Variable => unreachable!(),
        };
        let (report, due) = plan_frame(&mut clock, step / 4);
        assert_eq!(due, 0);
        assert!(!tick_due(&clock));
        assert_eq!(report.unwrap().backlog, step / 4);
    }

    #[test]
    fn one_and_many_ticks_are_bounded_by_the_catch_up_limit() {
        let mut clock = fixed(60.0, 8);
        let step = match &clock {
            Clock::Fixed(clock) => clock.step(),
            Clock::Variable => unreachable!(),
        };
        let (_, due) = plan_frame(&mut clock, step);
        assert_eq!(due, 1);
        assert!(tick_due(&clock));
        complete_tick(&mut clock);
        assert!(!tick_due(&clock));

        let mut clock = fixed(60.0, 8);
        let (_, due) = plan_frame(&mut clock, step * 3 + step / 2);
        assert_eq!(due, 3);
        for _ in 0..3 {
            assert!(tick_due(&clock));
            complete_tick(&mut clock);
        }
        assert!(!tick_due(&clock));
        assert!(
            (match &clock {
                Clock::Fixed(clock) => clock.interpolation(),
                Clock::Variable => unreachable!(),
            } - 0.5)
                .abs()
                < 1e-6
        );

        let mut clock = fixed(60.0, 2);
        let (report, due) = plan_frame(&mut clock, step * 10);
        assert_eq!(due, 2);
        assert!(report.unwrap().dropped > Duration::ZERO);
    }

    #[test]
    fn deferred_tick_pauses_the_schedule_without_replaying_backlog() {
        let mut clock = fixed(60.0, 8);
        let step = match &clock {
            Clock::Fixed(clock) => clock.step(),
            Clock::Variable => unreachable!(),
        };
        let (_, due) = plan_frame(&mut clock, step * 5);
        assert_eq!(due, 5);
        complete_tick(&mut clock);
        defer_tick(&mut clock);
        assert!(!tick_due(&clock));
        assert_eq!(
            match &clock {
                Clock::Fixed(clock) => clock.backlog(),
                Clock::Variable => unreachable!(),
            },
            Duration::ZERO
        );
        // The next frame starts from a clean accumulator: at most one step of
        // newly elapsed time can be simulated, never the paused backlog.
        let (_, due) = plan_frame(&mut clock, step);
        assert_eq!(due, 1);
        complete_tick(&mut clock);
        assert!(!tick_due(&clock));
    }

    #[test]
    fn poll_pacing_never_waits_but_keeps_the_frame_interval() {
        let clock = fixed(60.0, 8);
        let poll = AppConfig {
            pacing: FramePacing::Poll,
            ..AppConfig::default()
        };
        assert_eq!(next_wait(&clock, None, &poll), Some(Duration::ZERO));
        assert_eq!(
            next_wait(&Clock::Variable, None, &poll),
            Some(Duration::ZERO)
        );
        let limited = AppConfig {
            frame_interval: Some(Duration::from_millis(4)),
            ..poll
        };
        assert_eq!(
            next_wait(&clock, None, &limited),
            Some(Duration::from_millis(4))
        );
    }

    #[test]
    fn frame_interval_pads_and_max_frame_wait_bounds_the_next_wait() {
        let framed = AppConfig {
            max_frame_wait: Duration::from_millis(100),
            frame_interval: Some(Duration::from_millis(40)),
            ..AppConfig::default()
        };
        let clock = fixed(60.0, 8);
        let step = match &clock {
            Clock::Fixed(clock) => clock.step(),
            Clock::Variable => unreachable!(),
        };
        // A fresh accumulator would wait one step (16.6 ms).
        assert_eq!(
            next_wait(&clock, None, &framed),
            Some(Duration::from_millis(40))
        );
        // An interval shorter than that adds nothing.
        let faster = AppConfig {
            frame_interval: Some(Duration::from_millis(5)),
            ..framed
        };
        assert_eq!(next_wait(&clock, None, &faster), Some(step));
        let capped = AppConfig {
            max_frame_wait: Duration::from_millis(16),
            ..AppConfig::default()
        };
        assert_eq!(
            next_wait(&clock, None, &capped),
            Some(Duration::from_millis(16))
        );
        let variable = AppConfig {
            max_frame_wait: Duration::from_millis(4),
            ..AppConfig::default()
        };
        assert_eq!(
            next_wait(&Clock::Variable, None, &variable),
            Some(Duration::from_millis(4))
        );
    }

    #[test]
    fn an_event_does_not_start_a_frame_before_the_interval_is_over() {
        let now = Instant::now();
        let ms = Duration::from_millis;
        let limited = AppConfig {
            frame_interval: Some(ms(40)),
            ..AppConfig::default()
        };
        let last = Some(now);
        assert_eq!(too_early(&limited, last, now + ms(10)), Some(now + ms(40)));
        assert_eq!(too_early(&limited, last, now + ms(40)), None);
        assert_eq!(too_early(&limited, None, now), None);
        assert_eq!(too_early(&AppConfig::default(), last, now), None);
    }

    #[test]
    fn idle_pacing_sleeps_until_something_is_due() {
        let idle = AppConfig::for_program(WindowConfig::default());
        assert_eq!(next_wait(&Clock::Variable, None, &idle), None);
        let blink = Duration::from_millis(500);
        assert_eq!(next_wait(&Clock::Variable, Some(blink), &idle), Some(blink));
        // A game's timer also cuts an ordinary wait short.
        let soon = Duration::from_millis(1);
        assert_eq!(
            next_wait(&Clock::Variable, Some(soon), &AppConfig::default()),
            Some(soon)
        );
        let error = run(
            Noop,
            AppConfig {
                render: RenderPolicy::EveryFrame,
                ..idle
            },
        )
        .unwrap_err();
        assert!(error.to_string().contains("Idle"));
    }

    #[test]
    fn variable_timing_never_plans_fixed_ticks() {
        let mut clock = Clock::Variable;
        let (report, due) = plan_frame(&mut clock, Duration::from_secs(5));
        assert!(report.is_none());
        assert_eq!(due, 0);
        assert!(!tick_due(&clock));
        complete_tick(&mut clock);
        defer_tick(&mut clock);
        assert!(!tick_due(&clock));
    }

    #[test]
    fn zero_frame_interval_is_rejected() {
        let error = run(
            Noop,
            AppConfig {
                frame_interval: Some(Duration::ZERO),
                ..AppConfig::default()
            },
        )
        .unwrap_err();
        assert!(error.to_string().contains("frame_interval"));
    }

    #[test]
    fn desktop_hint_errors_follow_the_policy() {
        let mut last = None;
        assert_eq!(
            report_desktop_error(DesktopErrorPolicy::Log, &mut last, Some("opaque region")),
            Ok(())
        );
        assert_eq!(last.as_deref(), Some("opaque region"));
        // The same error again is not reported again.
        assert_eq!(
            report_desktop_error(DesktopErrorPolicy::Fail, &mut last, Some("opaque region")),
            Ok(())
        );
        assert_eq!(
            report_desktop_error(DesktopErrorPolicy::Fail, &mut last, None),
            Ok(())
        );
        assert_eq!(
            report_desktop_error(DesktopErrorPolicy::Fail, &mut last, Some("again")),
            Err("again".to_owned())
        );
        let mut last = None;
        assert_eq!(
            report_desktop_error(DesktopErrorPolicy::Ignore, &mut last, Some("x")),
            Ok(())
        );
        assert_eq!(AppConfig::default().desktop_errors, DesktopErrorPolicy::Log);
    }
}
