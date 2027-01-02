//! An idle program on a real X server: no frames while nothing happens, and
//! a frame when another thread or a timer asks. Run under `xvfb-run` with
//! `QUASAR_X11_TESTS=1`; without it the test reports a skip.

#[cfg(target_os = "linux")]
mod x11 {
    use quasar_app::{AppConfig, AppContext, Application, DesktopApplication, Flow, run};
    use quasar_window::WindowConfig;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    /// Long enough for the window manager's start-up events to be over.
    const SETTLE: Duration = Duration::from_millis(500);
    const QUIET: Duration = Duration::from_millis(1500);

    enum Step {
        Settling,
        /// Nothing may run until the background thread's burst of wake-ups.
        Quiet(mpsc::Receiver<Instant>),
        /// Waiting for a timer asked for at this time.
        Timer(Instant),
        /// Asked for one redraw.
        Redraw,
    }

    struct App {
        start: Instant,
        step: Step,
        frames: u32,
        renders: u32,
    }

    impl Application for App {
        type Error = std::convert::Infallible;

        fn frame_update(&mut self, context: &mut AppContext<'_>) -> Result<Flow, Self::Error> {
            self.frames += 1;
            match &self.step {
                Step::Settling => {
                    if self.start.elapsed() < SETTLE {
                        context.wake_after(SETTLE.saturating_sub(self.start.elapsed()));
                        return Ok(Flow::Continue);
                    }
                    let (send, receive) = mpsc::channel();
                    let handle = context.wake_handle();
                    std::thread::spawn(move || {
                        std::thread::sleep(QUIET);
                        for _ in 0..100 {
                            let _ = send.send(Instant::now());
                            handle.wake();
                        }
                    });
                    let x11 = context.window.unwrap().portal_parent();
                    assert!(x11.is_some(), "the window is not on X11");
                    self.frames = 0;
                    self.renders = 0;
                    self.step = Step::Quiet(receive);
                }
                Step::Quiet(results) => {
                    let Ok(sent) = results.try_recv() else {
                        return Ok(Flow::Continue);
                    };
                    println!(
                        "{} frames in {QUIET:?} of quiet, woke in {:?}",
                        self.frames - 1,
                        sent.elapsed()
                    );
                    // A stray X event is fine; a running loop is about 90.
                    assert!(self.frames <= 4, "{} frames while idle", self.frames);
                    assert_eq!(self.renders, 0, "nothing asked for a redraw");
                    assert!(sent.elapsed() < Duration::from_millis(250));
                    context.wake_after(Duration::from_millis(300));
                    self.step = Step::Timer(Instant::now());
                }
                Step::Timer(asked) => {
                    if asked.elapsed() < Duration::from_millis(300) {
                        return Ok(Flow::Continue); // the rest of the burst
                    }
                    println!("{} frames for 100 wake-ups and a timer", self.frames);
                    assert!(self.frames <= 20, "{} frames", self.frames);
                    context.request_redraw();
                    self.step = Step::Redraw;
                }
                Step::Redraw => {
                    if self.renders > 0 {
                        assert_eq!(self.renders, 1);
                        return Ok(Flow::Exit);
                    }
                }
            }
            Ok(Flow::Continue)
        }

        fn render(&mut self, context: &mut AppContext<'_>) -> Result<Flow, Self::Error> {
            self.renders += 1;
            context.wake_after(Duration::from_millis(50));
            Ok(Flow::Continue)
        }
    }

    impl DesktopApplication for App {}

    // winit wants its event loop on the main thread: this test has no harness.
    pub fn main() {
        if std::env::var_os("QUASAR_X11_TESTS").is_none() {
            eprintln!("skipped: set QUASAR_X11_TESTS=1 under an X server (xvfb-run)");
            return;
        }
        let app = App {
            start: Instant::now(),
            step: Step::Settling,
            frames: 0,
            renders: 0,
        };
        let config = AppConfig::for_program(WindowConfig {
            title: "Idle".into(),
            application_id: "quasar-app-idle-test".into(),
            size: (320, 240),
            ..WindowConfig::default()
        });
        run(app, config).expect("the run ends cleanly");
        println!("idle program: ok");
    }
}

fn main() {
    #[cfg(target_os = "linux")]
    x11::main();
    #[cfg(not(target_os = "linux"))]
    eprintln!("skipped: the idle test runs on Linux/X11");
}
