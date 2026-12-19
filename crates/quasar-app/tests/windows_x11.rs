//! Secondary windows on a real X server (#43). Run under `xvfb-run` with
//! `QUASAR_X11_TESTS=1`; without it the test reports a skip so ordinary
//! headless `cargo test` stays green.

#[cfg(target_os = "linux")]
mod x11 {
    use quasar_app::{
        AppConfig, AppContext, Application, DesktopApplication, Flow, RenderPolicy, TimingConfig,
        WindowKey, run,
    };
    use quasar_window::WindowConfig;
    use std::time::Duration;

    #[derive(Default)]
    struct App {
        key: Option<WindowKey>,
        log: Vec<String>,
    }

    impl Application for App {
        type Error = std::convert::Infallible;

        fn frame_update(&mut self, context: &mut AppContext<'_>) -> Result<Flow, Self::Error> {
            match context.frame {
                2 => {
                    self.key = context.open_window(WindowConfig {
                        title: "Palette".into(),
                        application_id: "quasar-app-test-palette".into(),
                        size: (200, 150),
                        ..WindowConfig::default()
                    });
                }
                8 => {
                    let key = self.key.unwrap();
                    let window = context.secondary_window(key).expect("open by now");
                    assert_ne!(window.native().id(), context.window.unwrap().native().id());
                    assert!(context.window_input(key).is_some());
                    assert_eq!(context.secondary_windows().count(), 1);
                    // Accessibility builds give every window a screen reader bridge.
                    #[cfg(feature = "accesskit")]
                    assert!(!window.screen_reader().is_active());
                    context.close_window(key);
                    self.log.push("close asked".into());
                }
                12 => {
                    assert!(context.secondary_window(self.key.unwrap()).is_none());
                    assert_eq!(context.secondary_windows().count(), 0);
                    return Ok(Flow::Exit);
                }
                _ => {}
            }
            Ok(Flow::Continue)
        }

        fn shutdown(&mut self, _: &mut AppContext<'_>) -> Result<(), Self::Error> {
            assert_eq!(
                self.log,
                ["opened 1", "close asked", "closing 1"],
                "hooks ran in order"
            );
            self.log.push("shutdown".into());
            Ok(())
        }
    }

    impl DesktopApplication for App {
        fn window_opened(
            &mut self,
            context: &mut AppContext<'_>,
            key: WindowKey,
        ) -> Result<(), Self::Error> {
            assert!(context.secondary_window(key).is_some());
            self.log.push(format!("opened {}", key.index()));
            Ok(())
        }

        fn window_closing(
            &mut self,
            context: &mut AppContext<'_>,
            key: WindowKey,
        ) -> Result<(), Self::Error> {
            // Still there, so a surface can be released first.
            assert!(context.secondary_window(key).is_some());
            self.log.push(format!("closing {}", key.index()));
            Ok(())
        }
    }

    // winit wants its event loop on the main thread: this test has no harness.
    pub fn main() {
        if std::env::var_os("QUASAR_X11_TESTS").is_none() {
            eprintln!("skipped: set QUASAR_X11_TESTS=1 under an X server (xvfb-run)");
            return;
        }
        let mut config = AppConfig::for_window(WindowConfig {
            title: "Main".into(),
            application_id: "quasar-app-test".into(),
            size: (320, 240),
            ..WindowConfig::default()
        });
        config.timing = TimingConfig::Variable;
        config.render = RenderPolicy::Manual;
        config.max_frame_wait = Duration::from_millis(5);
        run(App::default(), config).expect("the run ends cleanly");
        println!("secondary windows: ok");
    }
}

fn main() {
    #[cfg(target_os = "linux")]
    x11::main();
    #[cfg(not(target_os = "linux"))]
    eprintln!("skipped: the secondary-window test runs on Linux/X11");
}
