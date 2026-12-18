//! Run modes: the owned loop (headless or windowed).

use crate::app::App;
use crate::clock::TimeSource;
use std::time::Duration;

/// Settings for [`run_headless`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HeadlessRun {
    /// Stop after this many frames (`None`: until a system requests exit).
    pub frames: Option<u64>,
    /// Time per frame. With [`TimeSource::Fixed`] runs are reproducible.
    pub time: TimeSource,
}

impl Default for HeadlessRun {
    /// Unbounded, real time.
    fn default() -> Self {
        Self {
            frames: None,
            time: TimeSource::Real,
        }
    }
}

impl HeadlessRun {
    /// `frames` frames of exactly `dt` each.
    pub fn fixed(frames: u64, dt: Duration) -> Self {
        Self {
            frames: Some(frames),
            time: TimeSource::Fixed(dt),
        }
    }
}

/// Runs the app without a window or GPU (dedicated servers, bots, CI).
/// Returns the exit code requested by a system, or 0. With real time the loop
/// sleeps until the next tick is due instead of spinning.
pub fn run_headless(mut app: App, run: HeadlessRun) -> i32 {
    app.set_time_source(run.time);
    let mut frames = 0;
    let code = loop {
        if run.frames.is_some_and(|n| frames >= n) {
            break 0;
        }
        app.update();
        frames += 1;
        if let Some(code) = app.exit_requested() {
            break code;
        }
        if run.time == TimeSource::Real {
            let clock = app.world().resource::<crate::clock::Clock>();
            if clock.sprint_remaining() == 0 {
                let wait = clock
                    .step_duration()
                    .mul_f64((1.0 - clock.interpolation()).clamp(0.0, 1.0));
                std::thread::sleep(wait.max(Duration::from_micros(100)));
            }
        }
    };
    app.shutdown();
    code
}

#[cfg(feature = "desktop")]
pub use desktop::{
    ActionBindings, PrimaryWindow, WindowEvents, WindowRequests, WindowSize, WindowState,
    run_windowed,
};

#[cfg(feature = "desktop")]
mod desktop {
    use super::*;
    use crate::app::Suspend;
    use crate::input::Input;
    use quasar_app::{AppConfig, AppContext, Application, DesktopApplication, Flow, TimingConfig};
    use quasar_ecs::prelude::*;
    use quasar_input::Bindings;
    use quasar_window::GameWindow;
    use quasar_window::winit::event::WindowEvent;
    use quasar_window::winit::window::Window;
    use std::sync::Arc;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicI32, Ordering};

    /// The native window of a windowed app (a resource), for creating GPU
    /// surfaces in `Render` systems. Removed after `Suspend` and replaced when
    /// the window is recreated, so create surfaces lazily.
    #[derive(Resource, Clone)]
    pub struct PrimaryWindow(pub Arc<Window>);

    /// Inner window size in physical pixels and the scale factor (a resource).
    #[derive(Resource, Clone, Copy, Debug, Default, PartialEq)]
    pub struct WindowSize {
        /// Width in physical pixels.
        pub width: u32,
        /// Height in physical pixels.
        pub height: u32,
        /// DPI scale factor.
        pub scale_factor: f64,
    }

    /// Window state that systems read (a resource).
    #[derive(Resource, Clone, Copy, Debug, Default, PartialEq, Eq)]
    pub struct WindowState {
        /// The cursor is captured (hidden and locked to the window).
        pub cursor_captured: bool,
        /// The window has keyboard focus.
        pub focused: bool,
        /// `Some(focused)` during the first frame after focus changed.
        pub focus_changed: Option<bool>,
        /// The window is fullscreen.
        pub fullscreen: bool,
        /// The surface can be drawn (not minimized or zero-sized).
        pub drawable: bool,
    }

    /// Window changes requested by systems (a resource). Applied after the
    /// `Frame` schedule and after `Render`.
    #[derive(Resource, Clone, Debug, Default, PartialEq, Eq)]
    pub struct WindowRequests {
        /// Capture (hide and lock) or release the cursor. Failures are logged
        /// to stderr and leave [`WindowState::cursor_captured`] unchanged.
        pub cursor_capture: Option<bool>,
        /// Allow or forbid IME (composed text) input.
        pub ime_allowed: Option<bool>,
        /// Switch fullscreen on or off.
        pub fullscreen: Option<bool>,
        /// Toggle fullscreen (applied after `fullscreen`).
        pub toggle_fullscreen: bool,
        /// Request a logical inner size.
        pub size: Option<(u32, u32)>,
    }

    impl WindowRequests {
        /// Requests fullscreen on or off.
        pub fn set_fullscreen(&mut self, enabled: bool) {
            self.fullscreen = Some(enabled);
            self.toggle_fullscreen = false;
        }

        /// Requests a fullscreen toggle.
        pub fn toggle_fullscreen(&mut self) {
            self.toggle_fullscreen = !self.toggle_fullscreen;
        }

        /// Requests a logical inner size.
        pub fn set_size(&mut self, width: u32, height: u32) {
            self.size = Some((width, height));
        }

        /// Requests cursor capture on or off.
        pub fn capture_cursor(&mut self, capture: bool) {
            self.cursor_capture = Some(capture);
        }
    }

    /// Raw native window events since the previous frame (a resource), for
    /// the rare cases the frame's input snapshot does not cover (resize
    /// notifications, keys that must work while menus consume input).
    #[derive(Resource, Clone, Debug, Default)]
    pub struct WindowEvents(pub Vec<WindowEvent>);

    /// Action bindings for the window's input (a resource). Installed when the
    /// window is created; [`ActionBindings::set`] installs new bindings from
    /// the next frame (for a controls screen).
    #[derive(Resource, Clone, Debug)]
    pub struct ActionBindings {
        bindings: Bindings,
        generation: u64,
    }

    impl ActionBindings {
        /// Wraps bindings.
        pub fn new(bindings: Bindings) -> Self {
            Self {
                bindings,
                generation: 1,
            }
        }

        /// The current bindings.
        pub fn get(&self) -> &Bindings {
            &self.bindings
        }

        /// Replaces the bindings.
        pub fn set(&mut self, bindings: Bindings) {
            self.bindings = bindings;
            self.generation += 1;
        }
    }

    /// An error from the windowed runner (invalid bindings).
    #[derive(Debug)]
    pub struct WindowedError(String);

    impl std::fmt::Display for WindowedError {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str(&self.0)
        }
    }

    impl std::error::Error for WindowedError {}

    struct Windowed {
        app: App,
        bindings_generation: u64,
        code: Arc<AtomicI32>,
        error: Arc<Mutex<Option<String>>>,
    }

    impl Windowed {
        fn sync(&mut self, context: &mut AppContext<'_>) {
            let world = self.app.world_mut();
            if let Some(window) = context.window {
                let replace = world
                    .get_resource::<PrimaryWindow>()
                    .is_none_or(|w| w.0.id() != window.native().id());
                if replace {
                    world.insert_resource(PrimaryWindow(window.shared_native()));
                }
            }
            world.insert_resource(WindowSize {
                width: context.size.0,
                height: context.size.1,
                scale_factor: context.scale_factor,
            });
            let mut state = world
                .get_resource::<WindowState>()
                .copied()
                .unwrap_or_default();
            state.focused = context.focused;
            if context.focus_changed.is_some() {
                state.focus_changed = context.focus_changed;
            }
            state.fullscreen = context.window.is_some_and(GameWindow::fullscreen);
            state.drawable = context.drawable();
            world.insert_resource(state);
        }

        fn apply_requests(&mut self, context: &AppContext<'_>) {
            let world = self.app.world_mut();
            let requests = std::mem::take(&mut *world.resource_mut::<WindowRequests>());
            let Some(window) = context.window else {
                return;
            };
            if let Some(allowed) = requests.ime_allowed {
                window.native().set_ime_allowed(allowed);
            }
            if let Some(capture) = requests.cursor_capture {
                match window.capture_cursor(capture) {
                    Ok(()) => world.resource_mut::<WindowState>().cursor_captured = capture,
                    Err(error) => eprintln!("quasar-runtime: cursor capture unavailable: {error}"),
                }
            }
            if let Some(enabled) = requests.fullscreen {
                window.set_fullscreen(enabled);
            }
            if requests.toggle_fullscreen {
                window.toggle_fullscreen();
            }
            if let Some((width, height)) = requests.size {
                let _ = window
                    .native()
                    .request_inner_size(quasar_window::winit::dpi::LogicalSize::new(width, height));
            }
            world.resource_mut::<WindowState>().fullscreen = window.fullscreen();
        }

        fn flow(&self) -> Flow {
            if let Some(code) = self.app.exit_requested() {
                self.code.store(code, Ordering::Relaxed);
                if let Some(error) = self.app.exit_error() {
                    self.error
                        .lock()
                        .unwrap()
                        .get_or_insert_with(|| error.to_owned());
                }
                Flow::Exit
            } else {
                Flow::Continue
            }
        }
    }

    impl Application for Windowed {
        type Error = WindowedError;

        fn setup(&mut self, context: &mut AppContext<'_>) -> Result<(), WindowedError> {
            self.sync(context);
            self.app.startup();
            Ok(())
        }

        fn frame_update(&mut self, context: &mut AppContext<'_>) -> Result<Flow, WindowedError> {
            self.sync(context);
            // Swap the runner's snapshot in and out: no per-frame copies.
            std::mem::swap(
                &mut self.app.world_mut().resource_mut::<Input>().0,
                context.input,
            );
            self.app.begin_frame(context.elapsed);
            self.app.end_frame_without_render();
            std::mem::swap(
                &mut self.app.world_mut().resource_mut::<Input>().0,
                context.input,
            );
            self.app
                .world_mut()
                .resource_mut::<WindowState>()
                .focus_changed = None;
            self.app
                .world_mut()
                .resource_mut::<WindowEvents>()
                .0
                .clear();
            self.apply_requests(context);
            context.request_redraw();
            Ok(self.flow())
        }

        fn render(&mut self, context: &mut AppContext<'_>) -> Result<Flow, WindowedError> {
            self.sync(context);
            self.app.render();
            self.apply_requests(context);
            Ok(self.flow())
        }

        fn suspended(&mut self, _context: &mut AppContext<'_>) -> Result<(), WindowedError> {
            let world = self.app.world_mut();
            world.run_schedule(Suspend);
            world.remove_resource::<PrimaryWindow>();
            Ok(())
        }

        fn shutdown(&mut self, _context: &mut AppContext<'_>) -> Result<(), WindowedError> {
            self.app.shutdown();
            self.flow();
            Ok(())
        }
    }

    impl DesktopApplication for Windowed {
        fn configure_window(&mut self, window: &mut GameWindow) -> Result<(), WindowedError> {
            if let Some(bindings) = self.app.world().get_resource::<ActionBindings>() {
                window
                    .input
                    .set_bindings(bindings.bindings.clone())
                    .map_err(|e| WindowedError(format!("invalid action bindings: {e}")))?;
                self.bindings_generation = bindings.generation;
            }
            Ok(())
        }

        fn take_bindings(&mut self) -> Option<Bindings> {
            let bindings = self.app.world().get_resource::<ActionBindings>()?;
            if bindings.generation == self.bindings_generation {
                return None;
            }
            self.bindings_generation = bindings.generation;
            Some(bindings.bindings.clone())
        }

        fn resumed(&mut self, context: &mut AppContext<'_>) -> Result<(), WindowedError> {
            self.sync(context);
            Ok(())
        }

        fn window_event(
            &mut self,
            _context: &mut AppContext<'_>,
            event: &WindowEvent,
        ) -> Result<(), WindowedError> {
            if matches!(event, WindowEvent::RedrawRequested) {
                return Ok(());
            }
            self.app
                .world_mut()
                .resource_mut::<WindowEvents>()
                .0
                .push(event.clone());
            Ok(())
        }
    }

    /// Runs the app in a native window through `quasar-app`'s desktop
    /// runner. The runtime's [`Clock`](crate::clock::Clock) schedules ticks
    /// (the runner's own fixed timing is turned off). Insert
    /// [`ActionBindings`] before calling to install input bindings. Returns
    /// the exit code requested by a system, or 0, and the error passed to
    /// [`AppExit::fail`](crate::AppExit::fail) as `Err`.
    pub fn run_windowed(
        mut app: App,
        mut config: AppConfig,
    ) -> Result<i32, Box<dyn std::error::Error>> {
        config.timing = TimingConfig::Variable;
        app.init_resource::<Input>();
        app.init_resource::<WindowState>();
        app.init_resource::<WindowRequests>();
        app.init_resource::<WindowEvents>();
        let code = Arc::new(AtomicI32::new(0));
        let error = Arc::new(Mutex::new(None));
        let windowed = Windowed {
            app,
            bindings_generation: 0,
            code: code.clone(),
            error: error.clone(),
        };
        quasar_app::run(windowed, config)?;
        if let Some(error) = error.lock().unwrap().take() {
            return Err(error.into());
        }
        Ok(code.load(Ordering::Relaxed))
    }
}
