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
pub use desktop::{PrimaryWindow, WindowSize, run_windowed};

#[cfg(feature = "desktop")]
mod desktop {
    use super::*;
    use crate::input::Input;
    use quasar_app::{AppConfig, AppContext, Application, DesktopApplication, Flow, TimingConfig};
    use quasar_ecs::prelude::*;
    use quasar_window::winit::window::Window;
    use std::convert::Infallible;
    use std::sync::Arc;

    /// The native window of a windowed app (a resource), for creating GPU
    /// surfaces in `Startup` or `Render` systems. Replaced when the window is
    /// recreated after a suspend.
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

    struct Windowed {
        app: App,
    }

    impl Windowed {
        fn sync(&mut self, context: &mut AppContext<'_>) {
            if let Some(window) = context.window {
                let world = self.app.world_mut();
                let replace = world
                    .get_resource::<PrimaryWindow>()
                    .is_none_or(|w| w.0.id() != window.native().id());
                if replace {
                    world.insert_resource(PrimaryWindow(window.shared_native()));
                }
            }
            self.app.world_mut().insert_resource(WindowSize {
                width: context.size.0,
                height: context.size.1,
                scale_factor: context.scale_factor,
            });
        }

        fn flow(&self) -> Flow {
            if self.app.exit_requested().is_some() {
                Flow::Exit
            } else {
                Flow::Continue
            }
        }
    }

    impl Application for Windowed {
        type Error = Infallible;

        fn setup(&mut self, context: &mut AppContext<'_>) -> Result<(), Infallible> {
            self.sync(context);
            self.app.startup();
            Ok(())
        }

        fn frame_update(&mut self, context: &mut AppContext<'_>) -> Result<Flow, Infallible> {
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
            context.request_redraw();
            Ok(self.flow())
        }

        fn render(&mut self, context: &mut AppContext<'_>) -> Result<Flow, Infallible> {
            self.sync(context);
            self.app.render();
            Ok(self.flow())
        }

        fn shutdown(&mut self, _context: &mut AppContext<'_>) -> Result<(), Infallible> {
            self.app.shutdown();
            Ok(())
        }
    }

    impl DesktopApplication for Windowed {
        fn resumed(&mut self, context: &mut AppContext<'_>) -> Result<(), Infallible> {
            self.sync(context);
            Ok(())
        }
    }

    /// Runs the app in a native window through `quasar-app`'s desktop
    /// runner. The runtime's [`Clock`](crate::clock::Clock) schedules ticks
    /// (the runner's own fixed timing is turned off). Returns the exit code
    /// requested by a system, or 0.
    pub fn run_windowed(
        mut app: App,
        mut config: AppConfig,
    ) -> Result<i32, Box<dyn std::error::Error>> {
        config.timing = TimingConfig::Variable;
        app.init_resource::<Input>();
        let windowed = Windowed { app };
        let code = std::sync::Arc::new(std::sync::atomic::AtomicI32::new(0));
        let shared = code.clone();
        struct Report<A>(A, Arc<std::sync::atomic::AtomicI32>);
        impl Application for Report<Windowed> {
            type Error = Infallible;
            fn setup(&mut self, c: &mut AppContext<'_>) -> Result<(), Infallible> {
                self.0.setup(c)
            }
            fn frame_update(&mut self, c: &mut AppContext<'_>) -> Result<Flow, Infallible> {
                let flow = self.0.frame_update(c);
                if let Some(code) = self.0.app.exit_requested() {
                    self.1.store(code, std::sync::atomic::Ordering::Relaxed);
                }
                flow
            }
            fn render(&mut self, c: &mut AppContext<'_>) -> Result<Flow, Infallible> {
                self.0.render(c)
            }
            fn shutdown(&mut self, c: &mut AppContext<'_>) -> Result<(), Infallible> {
                self.0.shutdown(c)
            }
        }
        impl DesktopApplication for Report<Windowed> {
            fn resumed(&mut self, c: &mut AppContext<'_>) -> Result<(), Infallible> {
                self.0.resumed(c)
            }
        }
        quasar_app::run(Report(windowed, shared), config)?;
        Ok(code.load(std::sync::atomic::Ordering::Relaxed))
    }
}
