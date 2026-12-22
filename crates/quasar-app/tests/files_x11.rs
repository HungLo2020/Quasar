//! Files dragged onto an idle program's window by another X11 program: they
//! are named while held, the cursor follows, and a drop says where. Run under
//! `xvfb-run` with `QUASAR_X11_TESTS=1`; without it the test reports a skip.

#[cfg(target_os = "linux")]
mod x11 {
    use quasar_app::{AppConfig, AppContext, Application, DesktopApplication, Flow, run};
    use quasar_window::WindowConfig;
    use quasar_window::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use std::path::PathBuf;
    use std::sync::mpsc::{Receiver, Sender, channel};
    use std::time::{Duration, Instant};
    use x11rb::connection::Connection;
    use x11rb::protocol::{Event, xproto::*};
    use x11rb::rust_connection::RustConnection;
    use x11rb::wrapper::ConnectionExt as _;

    const FILES: [&str; 3] = [
        "/tmp/quasar files.txt",
        "/tmp/quasar-\u{e9}.png",
        "/tmp/quasar-c",
    ];

    /// What the program being tried saw, for the program doing the dragging.
    #[derive(Debug, PartialEq)]
    enum Saw {
        Held(usize, Option<(f64, f64)>),
        Nothing,
        Dropped(usize, Option<(f64, f64)>),
    }

    struct App {
        start: Instant,
        window: Sender<u32>,
        told: bool,
        saw: Sender<Saw>,
        last: Option<(usize, Option<(f64, f64)>)>,
    }

    impl Application for App {
        type Error = std::convert::Infallible;

        fn frame_update(&mut self, context: &mut AppContext<'_>) -> Result<Flow, Self::Error> {
            assert!(self.start.elapsed() < Duration::from_secs(20), "timed out");
            if !self.told && self.start.elapsed() > Duration::from_millis(500) {
                let handle = context.window.unwrap().native().window_handle().unwrap();
                let id = match handle.as_raw() {
                    RawWindowHandle::Xlib(handle) => handle.window as u32,
                    RawWindowHandle::Xcb(handle) => handle.window.get(),
                    _ => panic!("not an X11 window"),
                };
                self.window.send(id).unwrap();
                self.told = true;
            }
            if !self.told {
                context.wake_after(Duration::from_millis(100));
            }
            let held = context.input.hovered_files().len();
            let now = (held > 0).then(|| (held, context.input.cursor_physical()));
            let drops = context.input.take_dropped_files();
            if now != self.last && drops.is_empty() {
                self.saw
                    .send(now.map_or(Saw::Nothing, |(count, at)| Saw::Held(count, at)))
                    .unwrap();
            }
            self.last = now;
            for drop in &drops {
                assert_eq!(drop.paths, FILES.map(PathBuf::from));
                self.saw
                    .send(Saw::Dropped(drop.paths.len(), drop.position))
                    .unwrap();
            }
            Ok(if drops.is_empty() {
                Flow::Continue
            } else {
                Flow::Exit
            })
        }
    }

    impl DesktopApplication for App {}

    /// The other program: just enough of the XDND protocol to drag files.
    struct Source {
        x: RustConnection,
        own: u32,
        target: u32,
        saw: Receiver<Saw>,
    }

    impl Source {
        fn atom(&self, name: &str) -> u32 {
            let cookie = self.x.intern_atom(false, name.as_bytes()).unwrap();
            cookie.reply().unwrap().atom
        }

        fn send(&self, name: &str, data: [u32; 5]) {
            let message = ClientMessageEvent::new(32, self.target, self.atom(name), data);
            self.x
                .send_event(false, self.target, EventMask::NO_EVENT, message)
                .unwrap()
                .check()
                .unwrap();
        }

        /// Puts the pointer over a point of the window.
        fn point(&self, x: i16, y: i16) {
            self.x
                .warp_pointer(0u32, self.target, 0, 0, 0, 0, x, y)
                .unwrap()
                .check()
                .unwrap();
        }

        fn enter(&self) {
            let uris = self.atom("text/uri-list");
            self.send("XdndEnter", [self.own, 5 << 24, uris, 0, 0]);
            let copy = self.atom("XdndActionCopy");
            self.send("XdndPosition", [self.own, 0, 0, 0, copy]);
            // The window asks for the list.
            let request = loop {
                if let Event::SelectionRequest(request) = self.x.wait_for_event().unwrap() {
                    break request;
                }
            };
            let list = "file:///tmp/quasar%20files.txt\r\n\
                file:///tmp/quasar-%C3%A9.png\r\nfile:///tmp/quasar-c\r\n";
            self.x
                .change_property8(
                    PropMode::REPLACE,
                    request.requestor,
                    request.property,
                    request.target,
                    list.as_bytes(),
                )
                .unwrap();
            let reply = SelectionNotifyEvent {
                response_type: SELECTION_NOTIFY_EVENT,
                sequence: 0,
                time: request.time,
                requestor: request.requestor,
                selection: request.selection,
                target: request.target,
                property: request.property,
            };
            self.x
                .send_event(false, request.requestor, EventMask::NO_EVENT, reply)
                .unwrap();
            self.x.flush().unwrap();
        }

        fn wait_for(&self, wanted: &Saw) {
            let mut seen = Vec::new();
            while seen.last() != Some(wanted) {
                match self.saw.recv_timeout(Duration::from_secs(5)) {
                    Ok(saw) => seen.push(saw),
                    Err(_) => panic!("no {wanted:?}, only {seen:?}"),
                }
            }
        }

        fn drag(&self) {
            self.point(40, 30);
            self.enter();
            self.wait_for(&Saw::Held(3, Some((40.0, 30.0))));
            // No events arrive for this; the window has to look.
            self.point(200, 120);
            self.wait_for(&Saw::Held(3, Some((200.0, 120.0))));
            self.send("XdndLeave", [self.own, 0, 0, 0, 0]);
            self.wait_for(&Saw::Nothing);

            self.point(60, 70);
            self.enter();
            self.wait_for(&Saw::Held(3, Some((60.0, 70.0))));
            self.send("XdndDrop", [self.own, 0, 0, 0, 0]);
            self.wait_for(&Saw::Dropped(3, Some((60.0, 70.0))));
        }
    }

    // winit wants its event loop on the main thread: this test has no harness.
    pub fn main() {
        if std::env::var_os("QUASAR_X11_TESTS").is_none() {
            eprintln!("skipped: set QUASAR_X11_TESTS=1 under an X server (xvfb-run)");
            return;
        }
        // winit names only files that exist.
        for file in FILES {
            std::fs::write(file, "").unwrap();
        }
        let (send_window, window) = channel();
        let (send_saw, saw) = channel();
        let source = std::thread::spawn(move || {
            let (x, screen) = x11rb::connect(None).unwrap();
            let root = x.setup().roots[screen].root;
            let own = x.generate_id().unwrap();
            let look = CreateWindowAux::new();
            x.create_window(
                0,
                own,
                root,
                0,
                0,
                1,
                1,
                0,
                WindowClass::INPUT_ONLY,
                0,
                &look,
            )
            .unwrap();
            let target = window.recv().unwrap();
            let source = Source {
                x,
                own,
                target,
                saw,
            };
            let selection = source.atom("XdndSelection");
            source.x.set_selection_owner(own, selection, 0u32).unwrap();
            source.drag();
        });
        let app = App {
            start: Instant::now(),
            window: send_window,
            told: false,
            saw: send_saw,
            last: None,
        };
        let config = AppConfig::for_program(WindowConfig {
            title: "Files".into(),
            application_id: "quasar-app-files-test".into(),
            size: (320, 240),
            ..WindowConfig::default()
        });
        run(app, config).expect("the run ends cleanly");
        source.join().expect("the drag went as planned");
        for file in FILES {
            let _ = std::fs::remove_file(file);
        }
        println!("dragged files: ok");
    }
}

fn main() {
    #[cfg(target_os = "linux")]
    x11::main();
    #[cfg(not(target_os = "linux"))]
    eprintln!("skipped: the dragged files test runs on Linux/X11");
}
