use quasar_core::FixedStepConfig;
use quasar_input::FrameInput;
use std::{error::Error, time::Duration};

/// Two errors: why the application ended, and what went wrong after that.
#[derive(Debug)]
pub(crate) struct CombinedError {
    pub primary: Box<dyn Error>,
    pub cleanup: Box<dyn Error>,
}
impl std::fmt::Display for CombinedError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "{}; cleanup also failed: {}",
            self.primary, self.cleanup
        )
    }
}
impl Error for CombinedError {}

/// Result of a frame update, fixed tick, or lifecycle request.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Flow {
    Continue,
    Exit,
    /// The callback deliberately did not consume simulation input (for example,
    /// a paused simulation). Fixed ticks returning this preserve pending input
    /// edges for a later frame and do not advance simulation time or tick
    /// indices. The desktop runner also discards that frame's accumulated clock
    /// backlog so resuming does not replay paused wall time.
    Deferred,
}

/// How the runner turns wall time into fixed simulation ticks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TimingConfig {
    /// A bounded fixed accumulator. `frame_update` runs every rendered frame;
    /// `tick` runs zero or more times per frame.
    Fixed(FixedStepConfig),
    /// No fixed ticks. `frame_update` runs every frame and owns any scheduling.
    Variable,
}
impl Default for TimingConfig {
    fn default() -> Self {
        Self::Fixed(FixedStepConfig::for_rate(60.0, 8))
    }
}

/// When the runner requests a native redraw after processing a frame.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum RenderPolicy {
    /// Request one redraw per application frame, including frames with zero ticks.
    #[default]
    EveryFrame,
    /// Request a redraw only when the fixed scheduler produced at least one tick.
    AfterTick,
    /// The application calls `AppContext::request_redraw` itself.
    Manual,
}

/// Current callback phase. The runner never calls frame update more than once
/// per frame and never runs rendering in the middle of a catch-up tick batch.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum AppPhase {
    #[default]
    Frame,
    Tick,
    Render,
    Suspended,
    Shutdown,
}

/// Timing and scheduler diagnostics for one callback.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TimingInfo {
    /// Wall time since the previous application frame.
    pub frame_elapsed: Duration,
    /// Exact fixed simulation step. Zero for [`TimingConfig::Variable`].
    pub fixed_step: Duration,
    /// Fraction into the next fixed step at the start of this callback.
    pub interpolation: f64,
    /// Monotonic 1-based application frame number.
    pub frame_index: u64,
    /// Monotonic 1-based simulation tick number.
    pub tick_index: u64,
    /// Number of fixed ticks scheduled for this frame. Tick callbacks see the
    /// frame's total, not the number remaining.
    pub ticks_this_frame: u32,
    /// Simulated time at the start of this callback.
    pub simulation_time: Duration,
    /// Elapsed time accepted by the scheduler.
    pub accepted_elapsed: Duration,
    /// Elapsed time removed by the configured clamp.
    pub clamped_elapsed: Duration,
    /// Backlog discarded by the catch-up policy.
    pub dropped_elapsed: Duration,
    /// Time retained for future ticks after advancement.
    pub backlog: Duration,
}

/// Read-only/mutable context passed to application callbacks.
///
/// `input` is a frame snapshot. It is the same snapshot for `frame_update`, all
/// fixed ticks in that frame, and `render`; transient edges are cleared after
/// the first tick so catch-up cannot deliver a press twice. `window` is present
/// only in desktop builds.
pub struct AppContext<'a> {
    /// The runner-owned window in desktop mode.
    #[cfg(feature = "desktop")]
    pub window: Option<&'a quasar_window::GameWindow>,
    /// Frame input snapshot. Use this instead of polling native edges.
    pub input: &'a mut FrameInput,
    /// Current inner size in physical pixels; `(0, 0)` before window creation.
    pub size: (u32, u32),
    pub scale_factor: f64,
    /// Wall time since the previous runner frame.
    pub elapsed: Duration,
    /// Monotonic 1-based frame number; 0 before the first frame.
    pub frame: u64,
    /// Monotonic 1-based simulation tick number; 0 before the first tick.
    pub tick: u64,
    /// Fraction into the next fixed step at the start of this callback.
    pub interpolation: f64,
    pub timing: TimingInfo,
    pub phase: AppPhase,
    pub focused: bool,
    /// `Some` on callbacks associated with a focus transition.
    pub focus_changed: Option<bool>,
    /// The runner's secondary windows (see [`crate::windows`]).
    #[cfg(feature = "desktop")]
    pub windows: Option<&'a crate::Windows>,
    pub(crate) wakes: &'a crate::wake::Wakes,
}

impl AppContext<'_> {
    /// A handle that runs a frame soon, from any thread: give a clone to
    /// background work so that its result shows while the application is idle
    /// (`FramePacing::Idle`).
    pub fn wake_handle(&self) -> crate::WakeHandle {
        self.wakes.handle.clone()
    }

    /// Asks for a frame no later than `delay` from now (a blinking caret, a
    /// message that disappears). The earliest request wins, and each request
    /// is for one frame.
    pub fn wake_after(&self, delay: Duration) {
        self.wakes.after(std::time::Instant::now(), delay);
    }

    /// Changes [`AppConfig::frame_interval`](crate::AppConfig::frame_interval)
    /// from the next frame on: the least time from the start of one frame to
    /// the start of the next. `None` or zero is no limit. For a frame rate
    /// option, or a lower rate while the window is in the background.
    pub fn set_frame_interval(&self, interval: Option<Duration>) {
        self.wakes.set_frame_interval(interval);
    }

    /// The least time between the starts of two frames now.
    pub fn frame_interval(&self) -> Option<Duration> {
        self.wakes.frame_interval()
    }

    #[cfg(feature = "desktop")]
    pub fn request_redraw(&self) {
        if let Some(window) = self.window
            && !self.wakes.redraw()
        {
            window.native().request_redraw();
        }
    }
    pub fn drawable(&self) -> bool {
        #[cfg(feature = "desktop")]
        if let Some(window) = self.window {
            return window.drawable();
        }
        true
    }
    pub fn focused(&self) -> bool {
        self.focused
    }

    /// Asks for another window; it opens at the start of the next frame
    /// ([`DesktopApplication::window_opened`]). `None` without a desktop
    /// runner.
    #[cfg(feature = "desktop")]
    pub fn open_window(&self, config: quasar_window::WindowConfig) -> Option<crate::WindowKey> {
        self.windows.map(|w| w.request_open(config))
    }

    /// Closes a secondary window at the start of the next frame (after
    /// [`DesktopApplication::window_closing`]).
    #[cfg(feature = "desktop")]
    pub fn close_window(&self, key: crate::WindowKey) {
        if let Some(w) = self.windows {
            w.request_close(key);
        }
    }

    /// A secondary window, while it is open.
    #[cfg(feature = "desktop")]
    pub fn secondary_window(&self, key: crate::WindowKey) -> Option<&quasar_window::GameWindow> {
        self.windows?.get(key)
    }

    /// A secondary window's input snapshot for this frame.
    #[cfg(feature = "desktop")]
    pub fn window_input(&self, key: crate::WindowKey) -> Option<&FrameInput> {
        self.windows?.input(key)
    }

    /// The open secondary windows.
    #[cfg(feature = "desktop")]
    pub fn secondary_windows(
        &self,
    ) -> impl Iterator<Item = (crate::WindowKey, &quasar_window::GameWindow)> {
        self.windows.into_iter().flat_map(|w| w.iter())
    }
}

/// Lifecycle and per-frame hooks.
///
/// `setup` runs exactly once, after the first window (desktop) or before the
/// first headless iteration. `frame_update` runs exactly once per application
/// frame, before fixed ticks.
/// `tick` runs for each fixed simulation step. `render` runs after the frame's
/// ticks only when a redraw was requested. All hooks are optional except the
/// associated error type, so a minimal application only implements the phases
/// it actually needs.
pub trait Application {
    type Error: Error + 'static;

    fn setup(&mut self, _context: &mut AppContext<'_>) -> Result<(), Self::Error> {
        Ok(())
    }

    /// Variable-rate work: UI, cameras, networking, input routing and visual
    /// state that must update even when no simulation tick is due.
    fn frame_update(&mut self, _context: &mut AppContext<'_>) -> Result<Flow, Self::Error> {
        Ok(Flow::Continue)
    }

    /// One deterministic fixed step. Called zero or more times per frame.
    fn tick(&mut self, _context: &mut AppContext<'_>) -> Result<Flow, Self::Error> {
        Ok(Flow::Continue)
    }

    /// Called after the frame's fixed ticks when a redraw is due.
    fn render(&mut self, _context: &mut AppContext<'_>) -> Result<Flow, Self::Error> {
        Ok(Flow::Continue)
    }

    /// Called before a window/surface is destroyed or recreated. Release
    /// graphics resources here.
    fn suspended(&mut self, _context: &mut AppContext<'_>) -> Result<(), Self::Error> {
        Ok(())
    }

    /// Called once at final teardown, after `suspended` if applicable.
    fn shutdown(&mut self, _context: &mut AppContext<'_>) -> Result<(), Self::Error> {
        Ok(())
    }
}

/// Desktop-only hooks layered on [`Application`].
#[cfg(feature = "desktop")]
pub trait DesktopApplication: Application {
    /// Called immediately after the runner creates or recreates the window and
    /// before [`Application::setup`]. Install serializable input bindings,
    /// cursor capture, or other window/input policy here.
    fn configure_window(
        &mut self,
        _window: &mut quasar_window::GameWindow,
    ) -> Result<(), Self::Error> {
        Ok(())
    }

    /// Bindings to install on the window's input state, polled after every
    /// frame update. Return `Some` once after a controls screen changed the
    /// bindings; the new actions apply from the next frame. The default
    /// never changes them after [`Self::configure_window`].
    fn take_bindings(&mut self) -> Option<quasar_input::Bindings> {
        None
    }

    /// The person asked to close the main window (its close button, Alt+F4,
    /// the system's Quit). Return false to keep it open, for example to ask
    /// about unsaved work first, and end later with [`Flow::Exit`]. The
    /// default closes. Not called when the application exits by itself.
    fn close_requested(&mut self, _context: &mut AppContext<'_>) -> Result<bool, Self::Error> {
        Ok(true)
    }

    /// Raw native window event hook. Input state is already forwarded to
    /// `window.input`; use `AppContext::input` in frame/tick callbacks for the
    /// deterministic frame snapshot.
    fn window_event(
        &mut self,
        _context: &mut AppContext<'_>,
        _event: &quasar_window::winit::event::WindowEvent,
    ) -> Result<(), Self::Error> {
        Ok(())
    }

    fn device_event(
        &mut self,
        _context: &mut AppContext<'_>,
        _event: &quasar_window::winit::event::DeviceEvent,
    ) -> Result<(), Self::Error> {
        Ok(())
    }

    /// Called after `setup` on the first window and after every recreation
    /// following a suspend. Create window/surface-bound graphics here.
    fn resumed(&mut self, _context: &mut AppContext<'_>) -> Result<(), Self::Error> {
        Ok(())
    }

    /// A secondary window asked for with [`AppContext::open_window`] is
    /// open ([`AppContext::secondary_window`]): create its surface here.
    fn window_opened(
        &mut self,
        _context: &mut AppContext<'_>,
        _key: crate::WindowKey,
    ) -> Result<(), Self::Error> {
        Ok(())
    }

    /// The person asked to close a secondary window. Return `Ok(false)` to
    /// keep it open, for example to ask about unsaved work first, and close it
    /// later with [`AppContext::close_window`]. Only the person closing the
    /// window asks: `close_window`, a suspend and the end of the program don't.
    fn window_close_requested(
        &mut self,
        _context: &mut AppContext<'_>,
        _key: crate::WindowKey,
    ) -> Result<bool, Self::Error> {
        Ok(true)
    }

    /// A secondary window closes now, whatever the reason: release its surface
    /// here. This can't be refused; see [`Self::window_close_requested`].
    fn window_closing(
        &mut self,
        _context: &mut AppContext<'_>,
        _key: crate::WindowKey,
    ) -> Result<(), Self::Error> {
        Ok(())
    }

    /// A native event for a secondary window (its input is already in
    /// [`AppContext::window_input`]).
    fn secondary_window_event(
        &mut self,
        _context: &mut AppContext<'_>,
        _key: crate::WindowKey,
        _event: &quasar_window::winit::event::WindowEvent,
    ) -> Result<(), Self::Error> {
        Ok(())
    }
}

/// A borrowed application runs like the application itself, so a host can
/// keep it and read its state after the run: `run(&mut game, config)`.
impl<A: Application + ?Sized> Application for &mut A {
    type Error = A::Error;

    fn setup(&mut self, context: &mut AppContext<'_>) -> Result<(), Self::Error> {
        (**self).setup(context)
    }
    fn frame_update(&mut self, context: &mut AppContext<'_>) -> Result<Flow, Self::Error> {
        (**self).frame_update(context)
    }
    fn tick(&mut self, context: &mut AppContext<'_>) -> Result<Flow, Self::Error> {
        (**self).tick(context)
    }
    fn render(&mut self, context: &mut AppContext<'_>) -> Result<Flow, Self::Error> {
        (**self).render(context)
    }
    fn suspended(&mut self, context: &mut AppContext<'_>) -> Result<(), Self::Error> {
        (**self).suspended(context)
    }
    fn shutdown(&mut self, context: &mut AppContext<'_>) -> Result<(), Self::Error> {
        (**self).shutdown(context)
    }
}

#[cfg(feature = "desktop")]
impl<A: DesktopApplication + ?Sized> DesktopApplication for &mut A {
    fn configure_window(
        &mut self,
        window: &mut quasar_window::GameWindow,
    ) -> Result<(), Self::Error> {
        (**self).configure_window(window)
    }
    fn take_bindings(&mut self) -> Option<quasar_input::Bindings> {
        (**self).take_bindings()
    }
    fn close_requested(&mut self, context: &mut AppContext<'_>) -> Result<bool, Self::Error> {
        (**self).close_requested(context)
    }
    fn window_event(
        &mut self,
        context: &mut AppContext<'_>,
        event: &quasar_window::winit::event::WindowEvent,
    ) -> Result<(), Self::Error> {
        (**self).window_event(context, event)
    }
    fn device_event(
        &mut self,
        context: &mut AppContext<'_>,
        event: &quasar_window::winit::event::DeviceEvent,
    ) -> Result<(), Self::Error> {
        (**self).device_event(context, event)
    }
    fn resumed(&mut self, context: &mut AppContext<'_>) -> Result<(), Self::Error> {
        (**self).resumed(context)
    }
    fn window_opened(
        &mut self,
        context: &mut AppContext<'_>,
        key: crate::WindowKey,
    ) -> Result<(), Self::Error> {
        (**self).window_opened(context, key)
    }
    fn window_close_requested(
        &mut self,
        context: &mut AppContext<'_>,
        key: crate::WindowKey,
    ) -> Result<bool, Self::Error> {
        (**self).window_close_requested(context, key)
    }
    fn window_closing(
        &mut self,
        context: &mut AppContext<'_>,
        key: crate::WindowKey,
    ) -> Result<(), Self::Error> {
        (**self).window_closing(context, key)
    }
    fn secondary_window_event(
        &mut self,
        context: &mut AppContext<'_>,
        key: crate::WindowKey,
        event: &quasar_window::winit::event::WindowEvent,
    ) -> Result<(), Self::Error> {
        (**self).secondary_window_event(context, key, event)
    }
}
