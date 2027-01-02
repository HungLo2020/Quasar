//! The frame interval changes while an application runs on a real X server,
//! and events during the wait don't start a frame early. Run under
//! `xvfb-run` with `QUASAR_X11_TESTS=1`; without it the test reports a skip.

#[cfg(target_os = "linux")]
mod x11 {
    use quasar_app::{
        AppConfig, AppContext, Application, DesktopApplication, Flow, FramePacing, run,
    };
    use quasar_window::WindowConfig;
    use std::time::{Duration, Instant};

    const MS: Duration = Duration::from_millis(1);

    /// The limit, and the frames that keep it.
    const STAGES: [(Option<Duration>, usize); 5] = [
        (None, 30),
        (Some(Duration::from_micros(16_667)), 15),
        (Some(Duration::from_millis(100)), 5),
        (None, 30),
        // As good as none.
        (Some(Duration::ZERO), 30),
    ];

    struct App {
        stage: usize,
        /// Starts of the frames since the stage's limit was set.
        starts: Vec<Instant>,
    }

    impl Application for App {
        type Error = std::convert::Infallible;

        fn setup(&mut self, context: &mut AppContext<'_>) -> Result<(), Self::Error> {
            let x11 = context.window.unwrap().portal_parent();
            assert!(x11.is_some(), "the window is not on X11");
            // Something happens all the time.
            let handle = context.wake_handle();
            std::thread::spawn(move || {
                loop {
                    std::thread::sleep(3 * MS);
                    handle.wake();
                }
            });
            Ok(())
        }

        fn frame_update(&mut self, context: &mut AppContext<'_>) -> Result<Flow, Self::Error> {
            self.starts.push(Instant::now());
            let (limit, frames) = STAGES[self.stage];
            if self.starts.len() <= frames {
                return Ok(Flow::Continue);
            }
            let gaps = self.starts.windows(2).map(|pair| pair[1] - pair[0]);
            let limit = limit.unwrap_or_default();
            let (shortest, total) = (gaps.clone().min().unwrap(), gaps.sum::<Duration>());
            println!("{limit:?}: {frames} frames in {total:?}, the shortest {shortest:?}");
            // This callback runs a moment after the frame starts.
            assert!(shortest + 2 * MS >= limit, "a frame came early");
            // Without a limit a frame takes well below 10 ms here.
            let slow = (limit + 10 * MS) * frames as u32;
            assert!(total < slow, "frames came late");
            self.stage += 1;
            let Some((next, _)) = STAGES.get(self.stage) else {
                return Ok(Flow::Exit);
            };
            context.set_frame_interval(*next);
            assert_eq!(context.frame_interval(), next.filter(|n| !n.is_zero()));
            // The next frame keeps the new limit already.
            self.starts = vec![Instant::now()];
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
            stage: 0,
            starts: Vec::new(),
        };
        let config = AppConfig {
            pacing: FramePacing::Poll,
            ..AppConfig::for_window(WindowConfig {
                title: "Pacing".into(),
                application_id: "quasar-app-pacing-test".into(),
                size: (320, 240),
                ..WindowConfig::default()
            })
        };
        run(app, config).expect("the run ends cleanly");
        println!("frame pacing: ok");
    }
}

fn main() {
    #[cfg(target_os = "linux")]
    x11::main();
    #[cfg(not(target_os = "linux"))]
    eprintln!("skipped: the pacing test runs on Linux/X11");
}
