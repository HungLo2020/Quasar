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
/// Returns the exit code requested by a system, or 0; an error passed to
/// [`AppExit::fail`](crate::AppExit::fail) is printed to standard error. With
/// real time the loop sleeps until the next tick is due instead of spinning.
pub fn run_headless(mut app: App, run: HeadlessRun) -> i32 {
    app.set_time_source(run.time);
    let mut frames = 0;
    let code = loop {
        if run.frames.is_some_and(|n| frames >= n) {
            break 0;
        }
        crate::input::VirtualInput::fill(app.world_mut());
        app.update();
        frames += 1;
        if let Some(code) = app.exit_requested() {
            break code;
        }
        if run.time == TimeSource::Real {
            let clock = app.world().resource::<crate::clock::Clock>();
            if clock.sprint_remaining() == 0 {
                let wait = clock
                    .tick_interval()
                    .mul_f64((1.0 - clock.interpolation()).clamp(0.0, 1.0));
                std::thread::sleep(wait.max(Duration::from_micros(100)));
            }
        }
    };
    app.shutdown();
    print_error(&app);
    code
}

/// Prints why the app ended, for a runner that returns only a code.
pub(crate) fn print_error(app: &App) {
    if let Some(error) = app.exit_error() {
        eprintln!("quasar-runtime: {error}");
    }
}

#[cfg(feature = "desktop")]
pub use desktop::{DeviceEvents, PrimaryWindow, WindowEvents, run_windowed};

#[cfg(feature = "desktop")]
mod desktop {
    use super::*;
    use crate::app::Suspend;
    use crate::input::{ActionBindings, Input, KeyboardLayout, VirtualInput};
    use crate::window::{
        FullscreenState, WindowRequests, WindowSize, WindowState, init_window_resources,
    };
    use quasar_app::{AppConfig, AppContext, Application, DesktopApplication, Flow, TimingConfig};
    use quasar_ecs::prelude::*;
    use quasar_input::Bindings;
    use quasar_window::winit::event::{DeviceEvent, WindowEvent};
    use quasar_window::winit::window::Window;
    use quasar_window::{FullscreenMode, GameWindow};
    use std::sync::Arc;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicI32, Ordering};

    /// The native window of a windowed app (a resource), for creating GPU
    /// surfaces in `Render` systems. Removed after `Suspend` and replaced when
    /// the window is recreated, so create surfaces lazily.
    #[derive(Resource, Clone)]
    pub struct PrimaryWindow(pub Arc<Window>);

    /// Raw native window events since the previous frame (a resource), for
    /// the rare cases the frame's input snapshot does not cover (resize
    /// notifications, keys that must work while menus consume input).
    #[derive(Resource, Clone, Debug, Default)]
    pub struct WindowEvents(pub Vec<WindowEvent>);

    /// Raw device events since the previous frame (a resource): raw mouse
    /// motion (`DeviceEvent::MouseMotion`, the usual first-person look input
    /// while the cursor is captured), raw buttons and wheel. Device events
    /// arrive whether or not the window has focus; check
    /// [`WindowState::focused`].
    #[derive(Resource, Clone, Debug, Default)]
    pub struct DeviceEvents(pub Vec<DeviceEvent>);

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
        #[cfg(feature = "gamepads")]
        gamepads: Option<crate::gamepads::NativeGamepads>,
        bindings_generation: u64,
        /// Something came that can change the keyboard's layout.
        check_layout: bool,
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
            // All of these are written only when they change, for systems that
            // look for changes.
            let size = WindowSize {
                width: context.size.0,
                height: context.size.1,
                scale_factor: context.scale_factor,
            };
            world.get_resource_or_init::<WindowSize>().set_if_neq(size);
            let mut state = world
                .get_resource::<WindowState>()
                .copied()
                .unwrap_or_default();
            state.focused = context.focused;
            // The window lets go of the cursor by itself when it loses focus.
            state.cursor_captured = context
                .window
                .is_some_and(|window| window.cursor_capture().is_captured());
            state.fullscreen = context.window.is_some_and(GameWindow::fullscreen);
            state.drawable = context.drawable();
            state.minimized = context.window.is_some_and(GameWindow::minimized);
            world
                .get_resource_or_init::<WindowState>()
                .set_if_neq(state);
            if let Some(window) = context.window {
                let mut screen = world.resource_mut::<FullscreenState>();
                let mode = window.fullscreen_mode();
                let unsupported = window.platform().exclusive_unsupported();
                if (screen.mode, screen.exclusive_unsupported) != (mode, unsupported) {
                    screen.mode = mode;
                    screen.exclusive_unsupported = unsupported;
                }
                if std::mem::take(&mut self.check_layout) {
                    let layout = window.input.key_layout();
                    let mut known = world.resource_mut::<KeyboardLayout>();
                    if known.0 != *layout {
                        known.0.clone_from(layout);
                    }
                }
            }
        }

        fn apply_requests(&mut self, context: &AppContext<'_>) {
            let world = self.app.world_mut();
            if *world.resource::<WindowRequests>() == WindowRequests::default() {
                return;
            }
            let requests = std::mem::take(&mut *world.resource_mut::<WindowRequests>());
            if let Some(interval) = requests.frame_interval {
                context.set_frame_interval(interval);
            }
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
            let covering = |fullscreen| match fullscreen {
                true => FullscreenMode::Borderless,
                false => FullscreenMode::Windowed,
            };
            let mut screen = world.resource_mut::<FullscreenState>();
            for mode in [requests.fullscreen.map(covering), requests.fullscreen_mode]
                .into_iter()
                .flatten()
            {
                let outcome = window.set_fullscreen_mode(mode);
                screen.mode = outcome.applied;
                screen.fallback = outcome.fallback;
            }
            if requests.toggle_fullscreen {
                screen.mode = window
                    .set_fullscreen_mode(covering(!window.fullscreen()))
                    .applied;
                screen.fallback = None;
            }
            if requests.video_modes {
                screen.video_modes = window.video_modes();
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
            let world = self.app.world_mut();
            let mut state = world.resource_mut::<WindowState>();
            if state.focus_changed != context.focus_changed {
                state.focus_changed = context.focus_changed;
            }
            // Swap the runner's snapshot in and out: no per-frame copies.
            std::mem::swap(
                &mut self.app.world_mut().resource_mut::<Input>().0,
                context.input,
            );
            #[cfg(feature = "gamepads")]
            if let Some(gamepads) = &mut self.gamepads {
                gamepads.read(self.app.world_mut());
            }
            VirtualInput::merge(self.app.world_mut());
            self.app.begin_frame(context.elapsed);
            self.app.end_frame_without_render();
            #[cfg(feature = "gamepads")]
            if let Some(gamepads) = &mut self.gamepads {
                gamepads.vibrate(self.app.world_mut());
            }
            std::mem::swap(
                &mut self.app.world_mut().resource_mut::<Input>().0,
                context.input,
            );
            let world = self.app.world_mut();
            if !world.resource::<WindowEvents>().0.is_empty() {
                world.resource_mut::<WindowEvents>().0.clear();
            }
            if !world.resource::<DeviceEvents>().0.is_empty() {
                world.resource_mut::<DeviceEvents>().0.clear();
            }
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
            self.app.run_schedule(Suspend);
            let world = self.app.world_mut();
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
            self.check_layout |= matches!(
                event,
                WindowEvent::KeyboardInput { .. } | WindowEvent::Focused(_)
            );
            let world = self.app.world_mut();
            world.resource_mut::<WindowEvents>().0.push(event.clone());
            Ok(())
        }

        fn device_event(
            &mut self,
            _context: &mut AppContext<'_>,
            event: &DeviceEvent,
        ) -> Result<(), WindowedError> {
            let world = self.app.world_mut();
            world.resource_mut::<DeviceEvents>().0.push(event.clone());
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
        init_window_resources(&mut app);
        let code = Arc::new(AtomicI32::new(0));
        let error = Arc::new(Mutex::new(None));
        let windowed = Windowed {
            app,
            #[cfg(feature = "gamepads")]
            gamepads: crate::gamepads::NativeGamepads::open(),
            bindings_generation: 0,
            check_layout: true,
            code: code.clone(),
            error: error.clone(),
        };
        quasar_app::run(windowed, config)?;
        if let Some(error) = error.lock().unwrap().take() {
            return Err(error.into());
        }
        Ok(code.load(Ordering::Relaxed))
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::app::Frame;
        use quasar_app::{HeadlessConfig, run_headless};

        #[derive(Resource, Default)]
        struct Seen(Vec<Option<bool>>);

        /// Gives a windowed app the contexts of a window that lost its focus
        /// before the first frame.
        struct Unfocused(Windowed);

        impl Application for Unfocused {
            type Error = WindowedError;

            fn setup(&mut self, context: &mut AppContext<'_>) -> Result<(), WindowedError> {
                self.0.setup(context)
            }

            fn frame_update(
                &mut self,
                context: &mut AppContext<'_>,
            ) -> Result<Flow, WindowedError> {
                context.focus_changed = (context.frame == 1).then_some(false);
                self.0.frame_update(context)?;
                self.0.render(context)
            }

            fn shutdown(&mut self, _: &mut AppContext<'_>) -> Result<(), WindowedError> {
                let seen = &self.0.app.world().resource::<Seen>().0;
                assert_eq!(seen[..], [Some(false), None, None]);
                Ok(())
            }
        }

        #[test]
        fn a_change_of_focus_is_seen_in_one_frame() {
            let mut app = App::new();
            init_window_resources(&mut app);
            app.init_resource::<Seen>().add_systems(
                Frame,
                |window: Res<WindowState>, mut seen: ResMut<Seen>| {
                    seen.0.push(window.focus_changed)
                },
            );
            run(app);
        }

        #[test]
        fn what_stays_the_same_does_not_count_as_changed() {
            #[derive(Resource, Default)]
            struct Changes([Vec<bool>; 5]);

            let mut app = App::new();
            init_window_resources(&mut app);
            app.init_resource::<Seen>()
                .init_resource::<Changes>()
                .add_systems(
                    Frame,
                    |size: Res<WindowSize>,
                     state: Res<WindowState>,
                     requests: Res<WindowRequests>,
                     events: Res<WindowEvents>,
                     device: Res<DeviceEvents>,
                     mut seen: ResMut<Seen>,
                     mut changes: ResMut<Changes>| {
                        seen.0.push(state.focus_changed);
                        let changed = [
                            size.is_changed(),
                            state.is_changed(),
                            requests.is_changed(),
                            events.is_changed(),
                            device.is_changed(),
                        ];
                        for (all, changed) in changes.0.iter_mut().zip(changed) {
                            all.push(changed);
                        }
                        // The change of focus lasts a frame, so it ends in the next.
                        if seen.0.len() == 3 {
                            let state = [true, true, false];
                            assert_eq!(changes.0[1], state);
                            for i in [0, 2, 3, 4] {
                                assert_eq!(changes.0[i], [true, false, false], "{i}");
                            }
                        }
                    },
                );
            run(app);
        }

        /// Runs three frames.
        fn run(app: App) {
            let windowed = Windowed {
                app,
                #[cfg(feature = "gamepads")]
                gamepads: None,
                bindings_generation: 0,
                check_layout: true,
                code: Arc::default(),
                error: Arc::default(),
            };
            let config = HeadlessConfig {
                ticks: 3,
                ..HeadlessConfig::default()
            };
            run_headless(Unfocused(windowed), config).unwrap();
        }
    }
}
