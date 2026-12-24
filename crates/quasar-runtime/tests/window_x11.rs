//! A component game's video settings and key names on a real X server. Run
//! under `xvfb-run` with `QUASAR_X11_TESTS=1`; without it the test reports a
//! skip.

#[cfg(all(target_os = "linux", feature = "desktop"))]
mod x11 {
    use quasar_input::Key;
    use quasar_runtime::prelude::*;
    use quasar_window::WindowConfig;

    fn settings(
        time: Res<FrameTime>,
        mut counts: Local<(usize, usize)>,
        window: Res<WindowState>,
        screen: Res<FullscreenState>,
        layout: Res<KeyboardLayout>,
        mut requests: ResMut<WindowRequests>,
        mut exit: ResMut<AppExit>,
    ) {
        let (step, layouts) = &mut *counts;
        *layouts += usize::from(layout.is_changed());
        // The server answers in its own time.
        assert!(
            time.elapsed.as_secs() < 20,
            "step {step} never came: {screen:?}"
        );
        let absurd = VideoModeInfo::new(123, 45, 60_000, 32);
        match *step {
            0 => {
                assert_eq!(*screen, FullscreenState::default());
                assert_eq!(Key::KeyQ.display_name_for_layout(&layout.0), "Q");
                assert!(!layout.0.is_empty(), "the server's keymap is known");
                requests.list_video_modes();
            }
            1 => {
                assert_eq!(screen.exclusive_unsupported, None);
                println!("{} video modes", screen.video_modes.len());
                requests.set_fullscreen(false);
                requests.set_fullscreen_mode(FullscreenMode::Exclusive(absurd));
            }
            2 => {
                // The monitor has no such mode.
                assert_eq!(screen.mode, FullscreenMode::Borderless);
                assert!(screen.fallback.is_some());
                match screen.video_modes.first() {
                    Some(mode) => requests.set_fullscreen_mode(FullscreenMode::Exclusive(*mode)),
                    None => requests.set_fullscreen(true),
                }
            }
            3 => {
                assert_eq!(screen.fallback, None);
                let expected = match screen.video_modes.first() {
                    Some(mode) => FullscreenMode::Exclusive(*mode),
                    None => FullscreenMode::Borderless,
                };
                assert_eq!(screen.mode, expected);
                requests.set_fullscreen_mode(FullscreenMode::Windowed);
            }
            4 if window.fullscreen => return,
            4 => {
                assert_eq!(screen.mode, FullscreenMode::Windowed);
                requests.toggle_fullscreen();
            }
            5 => {
                assert_eq!(screen.mode, FullscreenMode::Borderless);
                requests.toggle_fullscreen();
            }
            _ => {
                assert_eq!(screen.mode, FullscreenMode::Windowed);
                assert_eq!(screen.fallback, None);
                assert!(*layouts <= 2, "the layout is copied when it changes");
                exit.request(0);
            }
        }
        *step += 1;
    }

    // winit wants its event loop on the main thread: this test has no harness.
    pub fn main() {
        if std::env::var_os("QUASAR_X11_TESTS").is_none() {
            eprintln!("skipped: set QUASAR_X11_TESTS=1 under an X server (xvfb-run)");
            return;
        }
        let mut app = App::new();
        app.add_systems(Frame, settings);
        let config = WindowedConfig::for_program(WindowConfig {
            title: "Settings".into(),
            application_id: "quasar-runtime-window-test".into(),
            size: (320, 240),
            ..WindowConfig::default()
        });
        run_windowed(app, config).expect("the run ends cleanly");
        println!("window settings: ok");
    }
}

fn main() {
    #[cfg(all(target_os = "linux", feature = "desktop"))]
    x11::main();
    #[cfg(not(all(target_os = "linux", feature = "desktop")))]
    eprintln!("skipped: this test runs on Linux/X11");
}
