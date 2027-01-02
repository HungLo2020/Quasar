//! Secondary windows on a real X server. Run under `xvfb-run` with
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
    use x11rb::protocol::xproto::{ClientMessageEvent, ConnectionExt, EventMask};
    use x11rb::wrapper::ConnectionExt as _;

    #[derive(Default)]
    struct App {
        keys: Vec<WindowKey>,
        /// Whether the person may close windows.
        may_close: bool,
        step: usize,
        log: Vec<String>,
    }

    /// Clicks the close button of a window, as a window manager says it.
    fn click_close(window: &quasar_window::GameWindow) {
        let id = u32::try_from(u64::from(window.native().id())).unwrap();
        let (x11, _) = x11rb::connect(None).unwrap();
        let atom = |name: &[u8]| {
            let cookie = x11.intern_atom(false, name).unwrap();
            cookie.reply().unwrap().atom
        };
        let data = [atom(b"WM_DELETE_WINDOW"), 0, 0, 0, 0];
        let event = ClientMessageEvent::new(32, id, atom(b"WM_PROTOCOLS"), data);
        x11.send_event(false, id, EventMask::NO_EVENT, event)
            .unwrap();
        x11.sync().unwrap();
    }

    impl App {
        fn open(&mut self, context: &AppContext<'_>, title: &str) {
            let config = WindowConfig {
                title: title.into(),
                application_id: "quasar-app-test-palette".into(),
                size: (200, 150),
                ..WindowConfig::default()
            };
            self.keys.push(context.open_window(config).unwrap());
        }
    }

    impl Application for App {
        type Error = std::convert::Infallible;

        fn frame_update(&mut self, context: &mut AppContext<'_>) -> Result<Flow, Self::Error> {
            assert!(context.frame < 5000, "stuck after {:?}", self.log);
            // Each step begins when the one before it has had its effect.
            let ready = match self.step {
                0 => true,
                step => self.log.len() >= [0, 1, 2, 4, 5, 7][step],
            };
            if !ready {
                return Ok(Flow::Continue);
            }
            let x11 = context.window.unwrap().portal_parent();
            assert!(x11.is_some(), "the window is not on X11");
            self.step += 1;
            let first = self.keys.first().copied();
            let window = first.and_then(|key| context.secondary_window(key));
            match self.step - 1 {
                0 => self.open(context, "Palette"),
                1 => {
                    let window = window.expect("open by now");
                    assert_ne!(window.native().id(), context.window.unwrap().native().id());
                    assert!(context.window_input(first.unwrap()).is_some());
                    assert_eq!(context.secondary_windows().count(), 1);
                    // Accessibility builds give every window a screen reader bridge.
                    #[cfg(feature = "accesskit")]
                    assert!(!window.screen_reader().is_active());
                    click_close(window);
                }
                2 => {
                    // Refused: the same window with the same key goes on.
                    let window = window.expect("kept open");
                    assert!(context.window_input(first.unwrap()).is_some());
                    self.may_close = true;
                    click_close(window);
                }
                3 => {
                    assert!(window.is_none());
                    assert_eq!(context.secondary_windows().count(), 0);
                    // The rest closes without asking.
                    self.may_close = false;
                    self.open(context, "Second");
                }
                4 => {
                    context.close_window(self.keys[1]);
                    self.open(context, "Third");
                }
                _ => return Ok(Flow::Exit),
            }
            Ok(Flow::Continue)
        }

        fn shutdown(&mut self, _: &mut AppContext<'_>) -> Result<(), Self::Error> {
            let wanted = [
                "opened 1",
                "asked 1",
                "asked 1",
                "closing 1",
                "opened 2",
                "closing 2",
                "opened 3",
                "closing 3",
            ];
            assert_eq!(self.log, wanted, "hooks ran in order");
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

        fn window_close_requested(
            &mut self,
            context: &mut AppContext<'_>,
            key: WindowKey,
        ) -> Result<bool, Self::Error> {
            assert!(context.secondary_window(key).is_some());
            self.log.push(format!("asked {}", key.index()));
            Ok(self.may_close)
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
