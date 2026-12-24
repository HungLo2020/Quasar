//! Native X11 metadata tests.
//!
//! These tests need a real X server. Run them under `xvfb-run`, a nested
//! `Xephyr`, or an XWayland session with `QUASAR_X11_TESTS=1`. Without that
//! variable they report a skip so ordinary headless `cargo test` stays green.
//!
//! winit permits one event loop per process, so all scenarios share one loop and
//! create/close windows sequentially, which also exercises window recreation.
#![cfg(all(target_os = "linux", feature = "x11"))]

#[cfg(feature = "diagnostics")]
use quasar_diagnostics::{Diagnostics, DiagnosticsConfig, Level, MemorySink};
use quasar_window::{
    CursorCapture, DesktopConfig, FullscreenMode, GameWindow, VideoModeInfo, WindowConfig,
    WindowIcon, WindowPlatform, X11Identity,
    winit::{
        application::ApplicationHandler,
        dpi::PhysicalSize,
        event::{DeviceEvent, DeviceId, WindowEvent},
        event_loop::{ActiveEventLoop, EventLoop},
        platform::{pump_events::EventLoopExtPumpEvents, x11::EventLoopBuilderExtX11},
        window::{Window, WindowId},
    },
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::time::{Duration, Instant};
use x11rb::{
    connection::Connection,
    protocol::xproto::{AtomEnum, ConfigureWindowAux, ConnectionExt as _, GetPropertyReply},
    rust_connection::RustConnection,
};

const POLL: Duration = Duration::from_millis(10);
const TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Default)]
struct App {
    window: Option<GameWindow>,
    pending: Option<(WindowConfig, DesktopConfig)>,
    create_error: Option<String>,
    last_resized: Option<PhysicalSize<u32>>,
}

impl ApplicationHandler for App {
    fn resumed(&mut self, _: &ActiveEventLoop) {}

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        let Some((config, desktop)) = self.pending.take() else {
            return;
        };
        match GameWindow::create_with_desktop(event_loop, &config, &desktop) {
            Ok(window) => self.window = Some(window),
            Err(error) => self.create_error = Some(error.to_string()),
        }
    }

    fn device_event(&mut self, _: &ActiveEventLoop, _: DeviceId, event: DeviceEvent) {
        if let Some(window) = &mut self.window {
            window.process_device(&event);
        }
    }

    fn window_event(&mut self, _: &ActiveEventLoop, id: WindowId, event: WindowEvent) {
        let Some(window) = &mut self.window else {
            return;
        };
        if window.native().id() != id {
            return;
        }
        let update = window.process(&event);
        if let Some(size) = update.resized {
            self.last_resized = Some(size);
        }
    }
}

struct Harness {
    event_loop: EventLoop<()>,
    app: App,
    connection: RustConnection,
    window: u32,
}

impl Harness {
    fn new() -> Self {
        let mut builder = EventLoop::<()>::builder();
        builder.with_x11().with_any_thread(true);
        let event_loop = builder.build().expect("build forced-X11 event loop");
        let (connection, _) = x11rb::connect(None).expect("connect to X11");
        Self {
            event_loop,
            app: App::default(),
            connection,
            window: 0,
        }
    }

    fn pump(&mut self) {
        let _ = self.event_loop.pump_app_events(Some(POLL), &mut self.app);
    }

    fn pump_until(&mut self, mut condition: impl FnMut(&App) -> bool) -> bool {
        let deadline = Instant::now() + TIMEOUT;
        while Instant::now() < deadline {
            self.pump();
            if condition(&self.app) {
                return true;
            }
        }
        false
    }

    fn open(&mut self, config: WindowConfig, desktop: DesktopConfig) -> Result<(), String> {
        assert!(self.app.window.is_none(), "close the previous test window");
        self.app.pending = Some((config, desktop));
        let deadline = Instant::now() + TIMEOUT;
        loop {
            self.pump();
            if let Some(error) = self.app.create_error.take() {
                return Err(error);
            }
            if let Some(window) = &self.app.window {
                self.window = x11_window_id(window.native())
                    .ok_or_else(|| "winit did not expose an Xlib/XCB window".to_string())?;
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err("timed out waiting for the native X11 window".into());
            }
        }
    }

    fn close(&mut self) {
        self.app.window.take();
        self.pump();
    }

    fn surface_size(&self) -> PhysicalSize<u32> {
        self.app
            .window
            .as_ref()
            .expect("window exists")
            .native()
            .inner_size()
    }

    fn atom(&self, name: &str) -> u32 {
        self.connection
            .intern_atom(false, name.as_bytes())
            .expect("intern atom")
            .reply()
            .expect("atom reply")
            .atom
    }

    fn property(&self, name: &str) -> GetPropertyReply {
        self.connection
            .get_property(
                false,
                self.window,
                self.atom(name),
                AtomEnum::ANY,
                0,
                u32::MAX,
            )
            .expect("get property")
            .reply()
            .expect("property reply")
    }

    fn property_u32(&self, name: &str) -> Option<Vec<u32>> {
        let reply = self.property(name);
        reply.value32().map(|values| values.collect())
    }

    fn wait_for_absent(&mut self, name: &str) {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            let reply = self.property(name);
            if reply.type_ == 0 {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "{name} should not be present, found type {}",
                reply.type_
            );
            self.pump();
            std::thread::sleep(POLL);
        }
    }

    fn resize(&mut self, width: u32, height: u32) {
        self.connection
            .configure_window(
                self.window,
                &ConfigureWindowAux::new().width(width).height(height),
            )
            .expect("configure window");
        self.connection.flush().expect("flush resize");
        // Round-trip so the request is processed before winit is pumped.
        self.connection
            .get_geometry(self.window)
            .expect("get geometry")
            .reply()
            .expect("geometry reply");
    }

    fn assert_full_opacity(&self) {
        let opacity = self.property("_NET_WM_WINDOW_OPACITY");
        assert_eq!(
            opacity.type_,
            u32::from(AtomEnum::CARDINAL),
            "_NET_WM_WINDOW_OPACITY must be CARDINAL"
        );
        assert_eq!(opacity.format, 32);
        assert_eq!(
            self.property_u32("_NET_WM_WINDOW_OPACITY"),
            Some(vec![u32::MAX])
        );
    }

    fn assert_normal_window(&self) {
        let expected = self.atom("_NET_WM_WINDOW_TYPE_NORMAL");
        let property = self.property("_NET_WM_WINDOW_TYPE");
        assert_eq!(property.type_, u32::from(AtomEnum::ATOM));
        assert_eq!(property.format, 32);
        assert_eq!(
            self.property_u32("_NET_WM_WINDOW_TYPE"),
            Some(vec![expected])
        );
    }

    fn assert_class(&self, instance: &str, class: &str) {
        let property = self.property("WM_CLASS");
        assert_eq!(property.type_, u32::from(AtomEnum::STRING));
        assert_eq!(property.format, 8);
        assert_eq!(
            property.value,
            format!("{instance}\0{class}\0").into_bytes()
        );
    }

    fn assert_pid(&self) {
        let property = self.property("_NET_WM_PID");
        assert_eq!(property.type_, u32::from(AtomEnum::CARDINAL));
        assert_eq!(property.format, 32);
        assert_eq!(
            self.property_u32("_NET_WM_PID"),
            Some(vec![std::process::id()])
        );
    }

    /// Waits until the opaque region covers the window's current size. With a
    /// window manager the size changes before the resize event arrives.
    fn wait_opaque_region_fits(&mut self) {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            let size = self.surface_size();
            let region = self.property_u32("_NET_WM_OPAQUE_REGION");
            if region == Some(vec![0, 0, size.width, size.height]) {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "opaque region {region:?} does not cover {size:?}"
            );
            self.pump();
        }
    }

    fn assert_opaque_region(&self, width: u32, height: u32) {
        let property = self.property("_NET_WM_OPAQUE_REGION");
        assert_eq!(property.type_, u32::from(AtomEnum::CARDINAL));
        assert_eq!(property.format, 32);
        assert_eq!(
            self.property_u32("_NET_WM_OPAQUE_REGION"),
            Some(vec![0, 0, width, height])
        );
    }
}

fn x11_window_id(window: &Window) -> Option<u32> {
    match window.window_handle().ok()?.as_raw() {
        RawWindowHandle::Xlib(handle) => u32::try_from(handle.window).ok(),
        RawWindowHandle::Xcb(handle) => Some(handle.window.into()),
        _ => None,
    }
}

fn reference_config(title: &str, application_id: &str) -> WindowConfig {
    WindowConfig {
        title: title.into(),
        application_id: application_id.into(),
        size: (640, 480),
        minimum_size: (320, 200),
        fullscreen: false,
        resizable: true,
        ..Default::default()
    }
}

/// The size to go back to survives maximizing, and a window can start
/// maximized. Needs a window manager; without one the platform cannot
/// maximize and only the plain size and the icon are checked.
fn placement(harness: &mut Harness) {
    let config = WindowConfig {
        icon: Some(WindowIcon::from_rgba(16, 16, vec![200; 16 * 16 * 4]).unwrap()),
        ..reference_config("Placement", "quasar-placement")
    };
    let open = |harness: &mut Harness, config: &WindowConfig| {
        let desktop = DesktopConfig::for_application("quasar-placement");
        harness.open(config.clone(), desktop).expect("open");
    };
    open(harness, &config);
    let icon = harness.property_u32("_NET_WM_ICON").expect("an icon");
    assert_eq!(icon[..2], [16, 16]);
    let window = |app: &App| app.window.as_ref().unwrap().placement();
    assert!(!window(&harness.app).maximized);
    let normal = window(&harness.app).size;
    harness.app.window.as_ref().unwrap().set_maximized(true);
    if !harness.pump_until(|app| window(app).maximized && app.last_resized.is_some()) {
        println!("no window manager: maximizing was not checked");
        harness.close();
        return;
    }
    let left = window(&harness.app);
    assert_eq!(left.size, normal, "the size before maximizing is kept");
    harness.close();
    open(harness, &config.with_placement(&left));
    assert!(harness.pump_until(|app| window(app).maximized));
    assert_eq!(window(&harness.app), left);
    harness.close();
    println!("placement: maximized and restored {left:?}");
}

fn native_x11_metadata() {
    let mut harness = Harness::new();
    placement(&mut harness);

    // MissileCommand's actual identity and resize-aware opaque region.
    let desktop = DesktopConfig {
        x11: Some(X11Identity::with_names("missile-command", "MissileCommand")),
        ..DesktopConfig::for_application("missile-command")
    };
    harness
        .open(
            reference_config("Missile Command", "missile-command"),
            desktop,
        )
        .expect("create MissileCommand-equivalent window");
    #[cfg(feature = "diagnostics")]
    let diagnostics_sink = {
        use std::sync::Arc;
        let sink = Arc::new(MemorySink::new(32));
        harness
            .app
            .window
            .as_mut()
            .expect("window")
            .set_diagnostics(Some(Diagnostics::with_config(
                sink.clone(),
                DiagnosticsConfig {
                    min_level: Level::Debug,
                    ..DiagnosticsConfig::default()
                },
            )));
        sink
    };
    harness.assert_class("missile-command", "MissileCommand");
    harness.assert_pid();
    harness.assert_normal_window();
    harness.assert_full_opacity();
    let initial = harness.surface_size();
    assert!(initial.width > 0 && initial.height > 0);
    harness.assert_opaque_region(initial.width, initial.height);

    // Resizes that become visible while graphics initialization is running must
    // be reconciled by the next process() call, without game code.
    for (width, height) in [(800, 600), (1100, 650), (440, 700)] {
        harness.resize(width, height);
        assert!(
            harness.pump_until(|app| app.window.as_ref().is_some_and(|window| {
                window.native().inner_size() == PhysicalSize::new(width, height)
            })),
            "winit did not observe the external resize to {width}x{height}"
        );
        harness.pump_until(|app| app.last_resized == Some(PhysicalSize::new(width, height)));
        let resized = harness.surface_size();
        harness.assert_opaque_region(resized.width, resized.height);
        assert_eq!(
            harness.property_u32("_NET_WM_OPAQUE_REGION"),
            Some(vec![0, 0, width, height])
        );
    }
    #[cfg(feature = "diagnostics")]
    {
        assert!(
            diagnostics_sink
                .records()
                .iter()
                .any(|record| record.name == "resized"),
            "window diagnostics did not receive resize events"
        );
    }
    harness.close();

    // BlackOps and Jackal use distinct X11 instance and class values.
    for (application_id, instance, class) in [
        ("blackops-native", "blackops-native", "BlackOpsNative"),
        ("jackal-native", "jackal-native", "JackalNative"),
    ] {
        let desktop = DesktopConfig {
            x11: Some(X11Identity::with_names(instance, class)),
            ..DesktopConfig::for_application(application_id)
        };
        harness
            .open(reference_config(class, application_id), desktop)
            .unwrap_or_else(|error| panic!("create {class} window: {error}"));
        harness.assert_class(instance, class);
        harness.assert_pid();
        harness.assert_normal_window();
        harness.assert_full_opacity();
        let size = harness.surface_size();
        harness.assert_opaque_region(size.width, size.height);
        harness.close();
    }

    // Genuinely transparent windows must not claim full opacity or opaque area.
    let transparent = DesktopConfig {
        x11: Some(X11Identity::with_names(
            "quasar-transparent",
            "QuasarTransparent",
        )),
        ..DesktopConfig::for_application("quasar-transparent")
    }
    .transparent();
    match harness.open(
        reference_config("Quasar transparent", "quasar-transparent"),
        transparent,
    ) {
        Ok(()) => {
            harness.assert_class("quasar-transparent", "QuasarTransparent");
            harness.wait_for_absent("_NET_WM_WINDOW_OPACITY");
            harness.wait_for_absent("_NET_WM_OPAQUE_REGION");
            harness.close();
        }
        Err(error) => {
            eprintln!("skipping transparency check; no ARGB visual available: {error}");
        }
    }

    // Fullscreen transitions must track the actual physical drawable size.
    harness
        .open(
            reference_config("Quasar fullscreen", "quasar-fullscreen"),
            DesktopConfig::for_application("quasar-fullscreen"),
        )
        .expect("create fullscreen test window");
    harness
        .app
        .window
        .as_mut()
        .expect("window")
        .set_fullscreen(true);
    assert!(harness.pump_until(|app| app.window.as_ref().is_some_and(GameWindow::fullscreen)));
    harness.wait_opaque_region_fits();
    harness
        .app
        .window
        .as_mut()
        .expect("window")
        .set_fullscreen(false);
    assert!(harness.pump_until(|app| {
        app.window
            .as_ref()
            .is_some_and(|window| !window.fullscreen())
    }));
    harness.wait_opaque_region_fits();
    harness.close();

    exclusive_fullscreen(&mut harness);
    emulated_cursor_capture(&mut harness);
    layout_key_names(&mut harness);
    active_group_key_names(&mut harness);
}

fn window(harness: &mut Harness) -> &mut GameWindow {
    harness.app.window.as_mut().expect("window")
}

/// Exclusive modes come from the monitor; a missing mode falls back to
/// borderless with a reason, and leaving fullscreen restores the window.
fn exclusive_fullscreen(harness: &mut Harness) {
    harness
        .open(
            reference_config("Quasar video modes", "quasar-modes"),
            DesktopConfig::for_application("quasar-modes"),
        )
        .expect("create video-mode window");
    assert!(harness.pump_until(|app| {
        app.window
            .as_ref()
            .is_some_and(|window| window.native().inner_size().width > 0)
    }));
    let before = harness.surface_size();
    assert_eq!(window(harness).platform(), WindowPlatform::X11);
    let modes = window(harness).video_modes();
    assert!(!modes.is_empty(), "the X server reports no video modes");
    eprintln!("monitor modes: {modes:?}");

    let missing = VideoModeInfo::new(123, 45, 60_000, 32);
    let outcome = window(harness).set_fullscreen_mode(FullscreenMode::Exclusive(missing));
    assert_eq!(outcome.applied, FullscreenMode::Borderless);
    assert!(outcome.fallback.is_some());
    assert!(harness.pump_until(|app| app.window.as_ref().is_some_and(GameWindow::fullscreen)));

    let outcome = window(harness).set_fullscreen_mode(FullscreenMode::Exclusive(modes[0]));
    assert_eq!(outcome.applied, FullscreenMode::Exclusive(modes[0]));
    assert_eq!(outcome.fallback, None);
    assert!(harness.pump_until(|app| app.window.as_ref().is_some_and(GameWindow::fullscreen)));

    window(harness).set_fullscreen_mode(FullscreenMode::Windowed);
    assert!(harness.pump_until(|app| {
        app.window
            .as_ref()
            .is_some_and(|window| !window.fullscreen() && window.native().inner_size() == before)
    }));
    assert_eq!(window(harness).fullscreen_mode(), FullscreenMode::Windowed);
    harness.close();
}

/// One synthetic pointer movement yields one relative-motion delta of the
/// same size while the cursor is captured, and the cursor is re-centred.
fn emulated_cursor_capture(harness: &mut Harness) {
    use x11rb::protocol::xproto::{InputFocus, Time};
    use x11rb::protocol::xtest::ConnectionExt as _;
    harness
        .open(
            reference_config("Quasar capture", "quasar-capture"),
            DesktopConfig::for_application("quasar-capture"),
        )
        .expect("create capture window");
    let target = harness.window;
    // Xvfb has no window manager to hand out focus.
    harness
        .connection
        .set_input_focus(InputFocus::PARENT, target, Time::CURRENT_TIME)
        .expect("focus window");
    harness.connection.flush().expect("flush focus");
    assert!(
        harness.pump_until(|app| app.window.as_ref().is_some_and(GameWindow::focused)),
        "the capture window never received focus"
    );
    window(harness)
        .capture_cursor(true)
        .expect("capture cursor");
    assert_eq!(window(harness).cursor_capture(), CursorCapture::Emulated);
    // Let the initial warp settle, then start from a clean slate.
    for _ in 0..10 {
        harness.pump();
    }
    window(harness).input.consume_edges();

    for step in 0..3 {
        // XTEST relative motion (detail 1) of 10 px to the right.
        harness
            .connection
            .xtest_fake_input(6, 1, 0, x11rb::NONE, 10, 0, 0)
            .expect("fake motion");
        harness.connection.flush().expect("flush motion");
        assert!(
            harness.pump_until(|app| app
                .window
                .as_ref()
                .is_some_and(|window| window.input.relative_motion != (0.0, 0.0))),
            "no raw motion arrived for movement {step}"
        );
        for _ in 0..10 {
            harness.pump();
        }
        let motion = window(harness).input.relative_motion;
        assert_eq!(
            motion,
            (10.0, 0.0),
            "movement {step} was reported as {motion:?}"
        );
        window(harness).input.consume_edges();
    }
    let pointer = harness
        .connection
        .query_pointer(target)
        .expect("query pointer")
        .reply()
        .expect("pointer reply");
    let size = harness.surface_size();
    assert_eq!(
        (pointer.win_x as u32, pointer.win_y as u32),
        (size.width / 2, size.height / 2),
        "the cursor was not re-centred"
    );
    // Away from the middle, before the window hears of it.
    let pointer_at = |harness: &Harness| {
        let pointer = harness.connection.query_pointer(target);
        let pointer = pointer.expect("query pointer").reply();
        let pointer = pointer.expect("pointer reply");
        (pointer.win_x as u32, pointer.win_y as u32)
    };
    harness
        .connection
        .warp_pointer(x11rb::NONE, target, 0, 0, 0, 0, 5, 5)
        .expect("move pointer");
    assert_eq!(pointer_at(harness), (5, 5));
    window(harness)
        .capture_cursor(false)
        .expect("release cursor");
    assert_eq!(window(harness).cursor_capture(), CursorCapture::None);
    for _ in 0..10 {
        harness.pump();
    }
    assert_eq!(
        pointer_at(harness),
        (size.width / 2, size.height / 2),
        "a released cursor is in the middle"
    );
    minimized(harness);
    harness.close();
}

/// Plays the window manager, which marks minimized windows. The window has
/// focus at first.
fn minimized(harness: &mut Harness) {
    use x11rb::protocol::xproto::{AtomEnum, InputFocus, PropMode, Time};
    use x11rb::wrapper::ConnectionExt as _;
    let target = harness.window;
    let atom = |harness: &Harness, name: &str| {
        let atom = harness.connection.intern_atom(false, name.as_bytes());
        atom.expect("ask for atom").reply().expect("atom").atom
    };
    let state = atom(harness, "_NET_WM_STATE");
    let hidden = atom(harness, "_NET_WM_STATE_HIDDEN");
    let mark = |harness: &Harness, atoms: &[u32]| {
        harness
            .connection
            .change_property32(PropMode::REPLACE, target, state, AtomEnum::ATOM, atoms)
            .expect("mark window")
            .check()
            .expect("window marked");
    };
    let is_minimized = |app: &App| app.window.as_ref().is_some_and(GameWindow::minimized);
    assert!(!window(harness).minimized());
    mark(harness, &[hidden]);
    harness
        .connection
        .set_input_focus(InputFocus::PARENT, x11rb::NONE, Time::CURRENT_TIME)
        .expect("take focus")
        .check()
        .expect("focus taken");
    assert!(harness.pump_until(is_minimized), "never minimized");
    mark(harness, &[]);
    assert!(
        harness.pump_until(|app| !is_minimized(app)),
        "never restored"
    );
}

/// Layout names follow the X keymap: on a German layout the key right of the
/// left Shift types and shows "Y".
fn layout_key_names(harness: &mut Harness) {
    let set_layout = |layout: &str| {
        std::process::Command::new("setxkbmap")
            .arg(layout)
            .status()
            .is_ok_and(|status| status.success())
    };
    if !set_layout("de") {
        eprintln!("skipping layout check; setxkbmap is unavailable");
        return;
    }
    harness
        .open(
            reference_config("Quasar layout", "quasar-layout"),
            DesktopConfig::for_application("quasar-layout"),
        )
        .expect("create layout window");
    let named = window(harness).refresh_key_layout().expect("read keymap");
    let layout = window(harness).input.key_layout().clone();
    set_layout("us");
    assert!(named > 40, "only {named} keys were named");
    use quasar_input::Key;
    assert_eq!(Key::KeyZ.display_name_for_layout(&layout), "Y");
    assert_eq!(Key::KeyY.display_name_for_layout(&layout), "Z");
    assert_eq!(Key::Semicolon.display_name_for_layout(&layout), "Ö");
    assert_eq!(Key::Enter.display_name_for_layout(&layout), "Enter");
    let named = window(harness).refresh_key_layout().expect("read keymap");
    assert!(named > 40);
    assert_eq!(
        Key::KeyZ.display_name_for_layout(window(harness).input.key_layout()),
        "Z"
    );
    harness.close();
}

/// Locks the XKB group (0-based) on the core keyboard, as a layout switch
/// shortcut does.
fn lock_group(connection: &RustConnection, group: u8) {
    use x11rb::protocol::xkb::{ConnectionExt as _, Group, ID};
    connection.xkb_use_extension(1, 0).unwrap().reply().unwrap();
    connection
        .xkb_latch_lock_state(
            ID::USE_CORE_KBD.into(),
            0u16.into(),
            0u16.into(),
            true,
            Group::from(group),
            0u16.into(),
            false,
            0,
        )
        .unwrap();
    connection.flush().unwrap();
}

/// With two layouts (`us,de`), keys are named for the active group, and a
/// group switch while the window is open is picked up without a focus
/// change (#66).
fn active_group_key_names(harness: &mut Harness) {
    use quasar_input::Key;
    let set = |args: &[&str]| {
        std::process::Command::new("setxkbmap")
            .args(args)
            .status()
            .is_ok_and(|status| status.success())
    };
    if !set(&["-layout", "us,de"]) {
        eprintln!("skipping group check; setxkbmap is unavailable");
        return;
    }
    lock_group(&harness.connection, 1);
    harness
        .open(
            reference_config("Quasar groups", "quasar-groups"),
            DesktopConfig::for_application("quasar-groups"),
        )
        .expect("create group window");
    let named = window(harness).refresh_key_layout().expect("read keymap");
    assert!(named > 40, "only {named} keys were named");
    let name = |harness: &mut Harness, key: Key| {
        key.display_name_for_layout(window(harness).input.key_layout())
    };
    assert_eq!(name(harness, Key::KeyZ), "Y", "second group (de) is active");
    assert_eq!(name(harness, Key::Semicolon), "Ö");

    // Switch back to the first group while the window stays open; the
    // per-frame poll sees XkbStateNotify and refreshes.
    lock_group(&harness.connection, 0);
    let deadline = Instant::now() + TIMEOUT;
    while !window(harness).poll_key_layout() {
        assert!(Instant::now() < deadline, "group switch was not reported");
        harness.pump();
    }
    assert_eq!(name(harness, Key::KeyZ), "Z", "first group (us) is active");
    assert_eq!(name(harness, Key::Semicolon), ";");
    set(&["-layout", "us"]);
    harness.close();
}

#[test]
fn x11_native_metadata() {
    if std::env::var_os("QUASAR_X11_TESTS").is_none() {
        eprintln!("skipping native X11 test; set QUASAR_X11_TESTS=1 with DISPLAY available");
        return;
    }
    if std::env::var_os("DISPLAY").is_none() {
        eprintln!("skipping native X11 test; DISPLAY is not set");
        return;
    }
    native_x11_metadata();
}
