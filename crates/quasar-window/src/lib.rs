//! Standalone native windows and device input. Applications own the event loop.
//! `winit` is re-exported so callers can handle every native event and use its
//! ordinary `ApplicationHandler`, rather than entering a Quasar-specific runner.
//!
//! # Desktop identity and compositor hints
//!
//! [`GameWindow::create`] preserves the existing [`WindowConfig`] API and applies
//! an opaque desktop policy derived from `application_id`. Use
//! [`GameWindow::create_with_desktop`] when a game needs distinct X11
//! instance/class names or an actually transparent surface. On X11 the crate
//! writes `WM_CLASS` through winit before the window is mapped, then applies
//! `_NET_WM_PID`, `_NET_WM_WINDOW_TYPE_NORMAL`,
//! `_NET_WM_WINDOW_OPACITY` and the physical-size `_NET_WM_OPAQUE_REGION`
//! immediately after native creation. This happens before the caller creates a
//! graphics surface.
//!
//! Wayland uses winit's `xdg_toplevel.app_id`; Windows uses a Win32 class name;
//! macOS keeps bundle identity. X11-only properties are not set on those
//! platforms, and [`desktop_capabilities`] reports what is compiled. The default
//! `x11` feature is the only path that adds `x11rb`, and its dependencies are
//! target-gated to Linux.
//!
//! Resize, DPI and fullscreen updates are reconciled by [`GameWindow::process`]
//! from the current physical drawable size, so games do not poll or repair
//! compositor metadata themselves. [`GameWindow::sync_desktop`] provides the same
//! reconciliation immediately after caller-owned graphics initialization.
//!
//! The guide is `docs/windows.md` in the repository.
#[cfg(feature = "accesskit")]
pub mod access;
#[cfg(feature = "clipboard")]
pub mod clipboard;
pub mod cursor;
mod desktop;
mod files;
mod front;
mod fullscreen;
mod icon;
pub mod input;
mod placement;
#[cfg(all(target_os = "linux", feature = "wayland"))]
mod wayland;
#[cfg(all(target_os = "linux", feature = "x11"))]
mod x11_keymap;
#[cfg(feature = "accesskit")]
pub use access::ScreenReader;
#[cfg(feature = "clipboard")]
pub use clipboard::Clipboard;
pub use cursor::CursorShape;
pub use desktop::{
    DesktopCapabilities, DesktopConfig, DesktopError, OpaqueRegionPolicy, WindowTransparency,
    X11Identity, desktop_capabilities,
};
use desktop::{DesktopManager, validate_text};
pub use fullscreen::{
    FullscreenMode, FullscreenOutcome, VideoModeInfo, WindowPlatform, select_video_mode,
};
pub use icon::WindowIcon;
pub use placement::WindowPlacement;
#[cfg(feature = "diagnostics")]
use quasar_diagnostics::{Diagnostics, Field, Level};
pub use quasar_input::InputState;
use std::{
    error::Error,
    sync::Arc,
    time::{Duration, Instant},
};
pub use winit;
use winit::{
    dpi::{LogicalSize, PhysicalPosition, PhysicalSize},
    error::ExternalError,
    event::{DeviceEvent, WindowEvent},
    event_loop::ActiveEventLoop,
    window::{CursorGrabMode, Fullscreen, Window},
};

#[derive(Clone, Debug)]
pub struct WindowConfig {
    pub title: String,
    pub application_id: String,
    /// Initial size and minimum size are logical desktop units, not framebuffer pixels.
    pub size: (u32, u32),
    pub minimum_size: (u32, u32),
    /// Start maximized; `size` is then the size to go back to.
    pub maximized: bool,
    pub fullscreen: bool,
    pub resizable: bool,
    pub icon: Option<WindowIcon>,
}

impl Default for WindowConfig {
    fn default() -> Self {
        Self {
            title: "Quasar".into(),
            application_id: "quasar".into(),
            size: (960, 600),
            minimum_size: (320, 200),
            maximized: false,
            fullscreen: false,
            resizable: true,
            icon: None,
        }
    }
}

#[derive(Default, Debug)]
pub struct WindowUpdate {
    pub close_requested: bool,
    pub redraw_requested: bool,
    pub resized: Option<PhysicalSize<u32>>,
    pub focus_changed: Option<bool>,
}

/// Owns one window and its device state; no graphics dependency.
pub struct GameWindow {
    window: Arc<Window>,
    pub input: InputState,
    focused: bool,
    occluded: bool,
    /// Whether the window was minimized, and when the platform was asked.
    minimized: std::cell::Cell<Option<(bool, Instant)>>,
    desktop: DesktopManager,
    desktop_size: Option<(u32, u32)>,
    /// The inner size as last reported by the platform (creation,
    /// `Resized`, `ScaleFactorChanged`, [`GameWindow::refresh_size`]).
    /// Querying it is a synchronous server round trip on X11, so hot paths
    /// read this instead.
    size: std::cell::Cell<PhysicalSize<u32>>,
    /// The size while neither maximized nor fullscreen.
    normal_size: placement::NormalSize,
    desktop_error: Option<String>,
    platform: WindowPlatform,
    capture: std::cell::Cell<CursorCapture>,
    /// The pointer shape last set (so setting the same one is free).
    cursor_shape: std::cell::Cell<CursorShape>,
    ime_area: std::cell::Cell<Option<[f32; 4]>>,
    fullscreen_mode: std::cell::Cell<FullscreenMode>,
    windowed_geometry: std::cell::Cell<Option<WindowedGeometry>>,
    /// X11: the connection that reads the keymap and reports XKB group
    /// changes, opened on the first refresh.
    #[cfg(all(target_os = "linux", feature = "x11"))]
    keymap: Option<x11_keymap::X11Keymap>,
    #[cfg(all(target_os = "linux", feature = "wayland"))]
    wayland: Option<wayland::Wayland>,
    /// Files another program is dragging over the window.
    file_drag: Option<files::FileDrag>,
    #[cfg(feature = "diagnostics")]
    diagnostics: Option<Diagnostics>,
    #[cfg(feature = "accesskit")]
    screen_reader: access::ScreenReader,
}

/// Outer position (when the platform reports one) and inner size of a
/// window before it went fullscreen.
type WindowedGeometry = (Option<PhysicalPosition<i32>>, PhysicalSize<u32>);

/// How [`GameWindow::capture_cursor`] is holding the cursor.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum CursorCapture {
    /// The cursor is free and visible.
    #[default]
    None,
    /// The platform locks the cursor in place and reports raw motion
    /// (Wayland pointer lock, macOS).
    Locked,
    /// The cursor is confined to the window (the fallback where locking is
    /// unsupported, such as Windows).
    Confined,
    /// X11: the cursor is hidden and moved back to the window centre after
    /// raw motion, like GLFW's disabled cursor. X11 has no pointer lock, and
    /// a confining pointer grab makes winit report every raw motion twice.
    Emulated,
}

impl CursorCapture {
    /// Whether the cursor is captured in any way.
    pub const fn is_captured(self) -> bool {
        !matches!(self, Self::None)
    }
}

impl GameWindow {
    /// Creates a window with the default desktop policy derived from
    /// `application_id` and applies identity/compositor metadata before returning.
    pub fn create(
        event_loop: &ActiveEventLoop,
        config: &WindowConfig,
    ) -> Result<Self, Box<dyn Error>> {
        let desktop = DesktopConfig::for_application(config.application_id.clone());
        Self::create_with_desktop(event_loop, config, &desktop)
    }

    /// Creates a window with an explicit desktop identity and presentation policy.
    ///
    /// Metadata is applied immediately after native creation. Callers can create
    /// their graphics API after this returns; a resize that happens during that
    /// initialization is reconciled on the next [`Self::process`] call.
    pub fn create_with_desktop(
        event_loop: &ActiveEventLoop,
        config: &WindowConfig,
        desktop: &DesktopConfig,
    ) -> Result<Self, Box<dyn Error>> {
        validate_config(config)?;
        desktop.validate()?;
        let attributes = Window::default_attributes()
            .with_title(&config.title)
            .with_inner_size(LogicalSize::new(config.size.0, config.size.1))
            .with_min_inner_size(LogicalSize::new(
                config.minimum_size.0,
                config.minimum_size.1,
            ))
            .with_resizable(config.resizable)
            .with_maximized(config.maximized)
            .with_window_icon(config.icon.as_ref().and_then(WindowIcon::native))
            .with_transparent(desktop.transparency == WindowTransparency::Transparent)
            .with_fullscreen(config.fullscreen.then_some(Fullscreen::Borderless(None)));
        // The screen reader bridge must attach before the window is shown.
        #[cfg(feature = "accesskit")]
        let attributes = attributes.with_visible(false);
        #[cfg(target_os = "linux")]
        let attributes = {
            use raw_window_handle::{HasDisplayHandle, RawDisplayHandle};
            use winit::platform::{
                wayland::WindowAttributesExtWayland, x11::WindowAttributesExtX11, x11::WindowType,
            };
            // X11 and Wayland share one `ApplicationName` slot in winit, so the
            // identity that matches the actual display backend must be applied
            // last. Applying both would silently replace the X11 class names with
            // the Wayland application ID.
            match event_loop.display_handle().map(|handle| handle.as_raw()) {
                Ok(RawDisplayHandle::Wayland(_)) => WindowAttributesExtWayland::with_name(
                    attributes,
                    &config.application_id,
                    &config.application_id,
                ),
                Ok(RawDisplayHandle::Xlib(_) | RawDisplayHandle::Xcb(_)) => {
                    let (instance, class) = desktop
                        .x11
                        .as_ref()
                        .map(|identity| {
                            (
                                identity.instance_or(&config.application_id),
                                identity.class_or(&config.application_id),
                            )
                        })
                        .unwrap_or((&config.application_id, &config.application_id));
                    let attributes = WindowAttributesExtX11::with_name(attributes, class, instance);
                    if desktop
                        .x11
                        .as_ref()
                        .is_some_and(|identity| identity.normal_window_type)
                    {
                        WindowAttributesExtX11::with_x11_window_type(
                            attributes,
                            vec![WindowType::Normal],
                        )
                    } else {
                        attributes
                    }
                }
                _ => attributes,
            }
        };
        #[cfg(target_os = "windows")]
        let attributes = {
            use winit::platform::windows::WindowAttributesExtWindows;
            WindowAttributesExtWindows::with_class_name(attributes, config.application_id.clone())
        };
        // The token of the click that started the program ends the desktop's
        // "starting" sign and lets the first window take the focus.
        #[cfg(target_os = "linux")]
        let attributes = {
            use winit::platform::startup_notify::{
                EventLoopExtStartupNotify, WindowAttributesExtStartupNotify,
            };
            static USED: std::sync::Once = std::sync::Once::new();
            let mut token = None;
            USED.call_once(|| token = event_loop.read_token_from_env());
            match token {
                Some(token) => attributes.with_activation_token(token),
                None => attributes,
            }
        };
        let platform = fullscreen::detect_platform(event_loop);
        let window = Arc::new(event_loop.create_window(attributes)?);
        #[cfg(feature = "accesskit")]
        let screen_reader = access::ScreenReader::new(event_loop, &window);
        #[cfg(all(target_os = "linux", feature = "wayland"))]
        let wayland = wayland::Wayland::attach(&window);
        let mut desktop_manager = DesktopManager::new(&window, desktop)?;
        let size = window.inner_size();
        let mut desktop_size = None;
        if size.width > 0 && size.height > 0 {
            desktop_manager.update_size(size.width, size.height)?;
            desktop_size = Some((size.width, size.height));
        }
        let focused = window.has_focus();
        let fullscreen_mode = if config.fullscreen {
            FullscreenMode::Borderless
        } else {
            FullscreenMode::Windowed
        };
        let normal_size = placement::NormalSize::new(if config.maximized || config.fullscreen {
            LogicalSize::new(config.size.0, config.size.1).to_physical(window.scale_factor())
        } else {
            size
        });
        let mut game_window = Self {
            window,
            input: InputState::default(),
            focused,
            occluded: false,
            minimized: std::cell::Cell::new(None),
            desktop: desktop_manager,
            desktop_size,
            size: std::cell::Cell::new(size),
            normal_size,
            desktop_error: None,
            platform,
            capture: std::cell::Cell::new(CursorCapture::None),
            cursor_shape: std::cell::Cell::new(CursorShape::Default),
            ime_area: std::cell::Cell::new(None),
            fullscreen_mode: std::cell::Cell::new(fullscreen_mode),
            windowed_geometry: std::cell::Cell::new(None),
            #[cfg(all(target_os = "linux", feature = "x11"))]
            keymap: None,
            file_drag: None,
            #[cfg(all(target_os = "linux", feature = "wayland"))]
            wayland,
            #[cfg(feature = "diagnostics")]
            diagnostics: None,
            #[cfg(feature = "accesskit")]
            screen_reader,
        };
        #[cfg(feature = "accesskit")]
        game_window.window.set_visible(true);
        let _ = game_window.refresh_key_layout();
        Ok(game_window)
    }

    /// The windowing system this window runs on.
    pub fn platform(&self) -> WindowPlatform {
        self.platform
    }

    /// Reloads layout key names from the native keymap where the platform
    /// exposes one (X11), returning how many keys were named. Elsewhere the
    /// layout is learned from unmodified key presses and this returns 0.
    ///
    /// On X11 the names come from the active XKB group, so with several
    /// layouts (for example `us,de`) the keys are named for the layout the
    /// user has switched to, as `glfwGetKeyName` does. Called at creation
    /// and when the window regains focus; [`poll_key_layout`] picks up a
    /// group or keymap change while the window is open. Names are read
    /// through [`quasar_input::Key::display_name_for_layout`] with
    /// [`InputState::key_layout`].
    ///
    /// [`poll_key_layout`]: Self::poll_key_layout
    pub fn refresh_key_layout(&mut self) -> Result<usize, DesktopError> {
        #[cfg(all(target_os = "linux", feature = "x11"))]
        if self.platform == WindowPlatform::X11 {
            if self.keymap.is_none() {
                self.keymap = Some(x11_keymap::X11Keymap::connect()?);
            }
            let keymap = self.keymap.as_ref().expect("keymap connection");
            // Events up to now are covered by this read.
            keymap.changed();
            let layout = keymap.layout()?;
            let count = layout.len();
            self.input.key_layout_mut().merge(&layout);
            return Ok(count);
        }
        Ok(0)
    }

    /// Refreshes the layout when the X server reported an XKB group switch
    /// or a new keymap since the last check (`XkbStateNotify`,
    /// `XkbMapNotify`, `XkbNewKeyboardNotify`), returning whether it did.
    /// Cheap when nothing changed; call it once per frame. [`process`]
    /// also calls it for keyboard and focus events. Always false off X11.
    ///
    /// [`process`]: Self::process
    pub fn poll_key_layout(&mut self) -> bool {
        #[cfg(all(target_os = "linux", feature = "x11"))]
        if self
            .keymap
            .as_ref()
            .is_some_and(x11_keymap::X11Keymap::changed)
        {
            return self.refresh_key_layout().is_ok();
        }
        false
    }

    /// Attaches an explicit diagnostics handle. No global logger is required;
    /// pass `None` to disable window instrumentation.
    #[cfg(feature = "diagnostics")]
    pub fn set_diagnostics(&mut self, diagnostics: Option<Diagnostics>) {
        self.diagnostics = diagnostics;
        if let Some(diagnostics) = &self.diagnostics
            && diagnostics.is_enabled(Level::Info)
        {
            let size = self.window.inner_size();
            diagnostics.event_with(
                Level::Info,
                "quasar.window",
                "diagnostics_attached",
                [
                    Field::new("width", u64::from(size.width)),
                    Field::new("height", u64::from(size.height)),
                ],
            );
        }
    }
    #[cfg(feature = "diagnostics")]
    pub fn diagnostics(&self) -> Option<&Diagnostics> {
        self.diagnostics.as_ref()
    }

    /// The window's bridge to the platform screen reader.
    #[cfg(feature = "accesskit")]
    pub fn screen_reader(&self) -> &access::ScreenReader {
        &self.screen_reader
    }

    /// Whether the system draws windows dark. Known on Windows and macOS, and
    /// winit's `WindowEvent::ThemeChanged` reports a change. Linux desktops
    /// say it through their portal instead (`quasar_desktop::Appearance`), so
    /// this is `None` there.
    pub fn dark(&self) -> Option<bool> {
        self.window
            .theme()
            .map(|theme| theme == winit::window::Theme::Dark)
    }
    /// This window's name for the desktop portal, so that a file picker opens
    /// over it (`quasar_desktop::PickRequest::parent`). `None` on Wayland and
    /// where there is no portal.
    pub fn portal_parent(&self) -> Option<String> {
        #[cfg(target_os = "linux")]
        {
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
            match self.window.window_handle().ok()?.as_raw() {
                RawWindowHandle::Xlib(handle) => Some(format!("x11:{:x}", handle.window)),
                RawWindowHandle::Xcb(handle) => Some(format!("x11:{:x}", handle.window)),
                _ => None,
            }
        }
        #[cfg(not(target_os = "linux"))]
        None
    }
    pub fn native(&self) -> &Window {
        &self.window
    }
    /// Retain this Arc when creating graphics surfaces so the window outlives them.
    pub fn shared_native(&self) -> Arc<Window> {
        self.window.clone()
    }
    pub fn focused(&self) -> bool {
        self.focused
    }
    /// The window's inner size in physical pixels, as last reported by
    /// the platform. Cached: it is kept up to date from `Resized` and
    /// `ScaleFactorChanged` in [`process`](Self::process), so reading it
    /// costs nothing (unlike `native().inner_size()`, a server round trip
    /// on X11).
    pub fn inner_size(&self) -> PhysicalSize<u32> {
        self.size.get()
    }

    /// Queries the platform for the inner size and caches it. Call after
    /// resuming or changing the size outside the event stream; events keep
    /// it current otherwise.
    pub fn refresh_size(&self) -> PhysicalSize<u32> {
        let size = self.window.inner_size();
        self.size.set(size);
        size
    }

    pub fn drawable(&self) -> bool {
        let size = self.size.get();
        !self.occluded && size.width != 0 && size.height != 0
    }
    /// Whether the player minimized the window, for doing less meanwhile.
    ///
    /// Asking the platform is a server round trip on X11 and no event tells,
    /// so this asks four times a second at most, and not at all while the
    /// window has focus. Wayland doesn't say whether a window is minimized:
    /// there it is always false, and [`Self::drawable`] tells whether the
    /// window can be seen.
    pub fn minimized(&self) -> bool {
        const TRUSTED: Duration = Duration::from_millis(250);
        if self.focused {
            return false;
        }
        if let Some((minimized, asked)) = self.minimized.get()
            && asked.elapsed() < TRUSTED
        {
            return minimized;
        }
        let minimized = self.window.is_minimized() == Some(true);
        self.minimized.set(Some((minimized, Instant::now())));
        minimized
    }
    pub fn fullscreen(&self) -> bool {
        self.window.fullscreen().is_some()
    }
    /// Switches between borderless fullscreen and the windowed size and
    /// position the window had before. See [`Self::set_fullscreen_mode`] for
    /// exclusive video modes.
    pub fn set_fullscreen(&self, enabled: bool) {
        self.set_fullscreen_mode(if enabled {
            FullscreenMode::Borderless
        } else {
            FullscreenMode::Windowed
        });
    }
    pub fn toggle_fullscreen(&self) {
        self.set_fullscreen(!self.fullscreen());
    }

    pub fn maximized(&self) -> bool {
        self.window.is_maximized()
    }

    pub fn set_maximized(&self, maximized: bool) {
        self.window.set_maximized(maximized);
    }

    /// Replaces the window's icon (`None`: the platform's own). See
    /// [`WindowIcon`] for the platforms that show it.
    pub fn set_icon(&self, icon: Option<&WindowIcon>) {
        self.window
            .set_window_icon(icon.and_then(WindowIcon::native));
    }

    /// How the window is now, for reopening it the same way
    /// ([`WindowConfig::with_placement`]). While maximized or fullscreen,
    /// the size is the one it had before.
    pub fn placement(&self) -> WindowPlacement {
        let (maximized, fullscreen) = (self.maximized(), self.fullscreen());
        let size: LogicalSize<u32> = self
            .normal_size
            .get(maximized || fullscreen, self.inner_size())
            .to_logical(self.window.scale_factor());
        WindowPlacement {
            size: (size.width, size.height),
            maximized,
            fullscreen,
        }
    }

    /// Video modes of the monitor the window is on, largest and fastest
    /// first, without duplicates. Empty when the platform reports none.
    pub fn video_modes(&self) -> Vec<VideoModeInfo> {
        self.window
            .current_monitor()
            .map(|monitor| fullscreen::sorted_modes(monitor.video_modes().map(|mode| mode.into())))
            .unwrap_or_default()
    }

    /// The fullscreen mode last applied by [`Self::set_fullscreen_mode`].
    pub fn fullscreen_mode(&self) -> FullscreenMode {
        self.fullscreen_mode.get()
    }

    /// Applies a windowed, borderless or exclusive fullscreen mode.
    ///
    /// Leaving windowed mode remembers the window's size and position;
    /// returning to [`FullscreenMode::Windowed`] restores them. An exclusive
    /// mode is matched against [`Self::video_modes`] with
    /// [`select_video_mode`]. When no such mode exists, or the platform does
    /// not offer exclusive modes to Quasar (Wayland, macOS), the window uses
    /// borderless fullscreen and [`FullscreenOutcome::fallback`] says why.
    pub fn set_fullscreen_mode(&self, mode: FullscreenMode) -> FullscreenOutcome {
        if self.fullscreen_mode.get() == FullscreenMode::Windowed
            && mode != FullscreenMode::Windowed
        {
            self.windowed_geometry
                .set(Some((self.window.outer_position().ok(), self.size.get())));
        }
        let mut outcome = FullscreenOutcome {
            requested: mode,
            applied: mode,
            fallback: None,
        };
        match mode {
            FullscreenMode::Windowed => {
                self.window.set_fullscreen(None);
                if let Some((position, size)) = self.windowed_geometry.take() {
                    let _ = self.window.request_inner_size(size);
                    if let Some(position) = position {
                        self.window.set_outer_position(position);
                    }
                }
            }
            FullscreenMode::Borderless => {
                self.window
                    .set_fullscreen(Some(Fullscreen::Borderless(None)));
            }
            FullscreenMode::Exclusive(requested) => {
                let handle = if let Some(reason) = self.platform.exclusive_unsupported() {
                    Err(reason.to_owned())
                } else {
                    self.exclusive_handle(&requested)
                };
                match handle {
                    Ok((handle, info)) => {
                        outcome.applied = FullscreenMode::Exclusive(info);
                        self.window
                            .set_fullscreen(Some(Fullscreen::Exclusive(handle)));
                    }
                    Err(reason) => {
                        outcome.applied = FullscreenMode::Borderless;
                        outcome.fallback = Some(reason);
                        self.window
                            .set_fullscreen(Some(Fullscreen::Borderless(None)));
                    }
                }
            }
        }
        self.fullscreen_mode.set(outcome.applied);
        outcome
    }

    fn exclusive_handle(
        &self,
        requested: &VideoModeInfo,
    ) -> Result<(winit::monitor::VideoModeHandle, VideoModeInfo), String> {
        let monitor = self
            .window
            .current_monitor()
            .ok_or_else(|| "the window's monitor is unknown".to_owned())?;
        let handles: Vec<winit::monitor::VideoModeHandle> = monitor.video_modes().collect();
        let infos: Vec<VideoModeInfo> = handles.iter().cloned().map(Into::into).collect();
        let index = select_video_mode(requested, &infos)
            .ok_or_else(|| format!("the monitor does not offer {requested}"))?;
        Ok((handles[index].clone(), infos[index]))
    }

    /// Last error from an automatic opaque-region update, if any.
    ///
    /// `process` records this instead of making the event loop fail. A failed
    /// size is not retried until the size changes; a later successful update
    /// clears it.
    pub fn desktop_error(&self) -> Option<&str> {
        self.desktop_error.as_deref()
    }

    /// Re-applies desktop metadata from the current physical drawable size.
    ///
    /// `process` calls this automatically. It is also useful immediately after
    /// graphics initialization or after a caller-owned resize request.
    pub fn sync_desktop(&mut self) {
        self.reconcile_desktop();
        self.follow_files();
    }

    /// Whether files from another program are held over the window. The
    /// system sends no events for their movement, so keep running frames
    /// while this is true, and call [`Self::follow_files`] in each.
    pub fn files_over(&self) -> bool {
        !self.input.hovered_files().is_empty()
    }

    /// Moves the cursor in [`Self::input`] to where files are held over the
    /// window, and on Wayland collects the files themselves. The runner of
    /// `quasar-app` calls it through [`Self::sync_desktop`].
    pub fn follow_files(&mut self) {
        #[cfg(all(target_os = "linux", feature = "wayland"))]
        if let Some(wayland) = &mut self.wayland {
            wayland.follow_files(self.window.scale_factor(), &mut self.input);
            return;
        }
        if !self.files_over() {
            self.file_drag = None;
        } else if let Some(drag) = &self.file_drag {
            drag.follow(&self.window, &mut self.input);
        }
    }

    /// Un-minimizes the window and brings it to the front, for a program
    /// whose second launch handed its files to this one. `token` is what the
    /// desktop gave that launch (`XDG_ACTIVATION_TOKEN` or
    /// `DESKTOP_STARTUP_ID`); it proves the person asked. A desktop that
    /// refuses marks the window in its task bar instead.
    pub fn bring_forward(&self, token: Option<&str>) {
        #[cfg(all(target_os = "linux", feature = "wayland"))]
        if let (Some(wayland), Some(token)) = (&self.wayland, token)
            && wayland.activate(token)
        {
            return;
        }
        front::bring(&self.window, token);
    }

    fn reconcile_desktop(&mut self) {
        let size = self.size.get();
        if size.width == 0 || size.height == 0 {
            // Minimized/zero-sized surfaces keep their last valid opaque region;
            // the restore resize will replace it.
            return;
        }
        if self.desktop_size == Some((size.width, size.height)) {
            return;
        }
        match self.desktop.update_size(size.width, size.height) {
            Ok(()) => {
                self.desktop_size = Some((size.width, size.height));
                self.desktop_error = None;
            }
            Err(error) => {
                // Remember the size so a failing hint is not retried (and
                // reported) every frame; the next size change tries again.
                self.desktop_size = Some((size.width, size.height));
                self.desktop_error = Some(error.to_string());
                #[cfg(feature = "diagnostics")]
                if let Some(diagnostics) = &self.diagnostics {
                    diagnostics.event_with(
                        Level::Error,
                        "quasar.window",
                        "desktop_sync_failed",
                        [Field::new(
                            "error",
                            self.desktop_error.as_deref().unwrap_or(""),
                        )],
                    );
                }
            }
        }
    }

    /// Captures the cursor for mouse look, or releases it.
    ///
    /// Wayland and macOS lock the cursor; Windows confines it. X11 has no
    /// pointer lock, and a confining grab makes winit deliver each raw motion
    /// twice, so on X11 the cursor is hidden and moved back to the window
    /// centre after raw motion instead ([`CursorCapture::Emulated`]); one
    /// physical movement yields one [`InputState::relative_motion`] delta.
    /// [`Self::cursor_capture`] reports the mode in use.
    ///
    /// A released cursor appears in the middle of the window, ready for a
    /// menu. When the window loses focus it is released where it is.
    pub fn capture_cursor(&self, capture: bool) -> Result<(), ExternalError> {
        if capture {
            let mode = if self.platform == WindowPlatform::X11 {
                let _ = self.window.set_cursor_grab(CursorGrabMode::None);
                self.recenter_cursor();
                CursorCapture::Emulated
            } else {
                match self.window.set_cursor_grab(CursorGrabMode::Locked) {
                    Ok(()) => CursorCapture::Locked,
                    Err(_) => {
                        self.window.set_cursor_grab(CursorGrabMode::Confined)?;
                        CursorCapture::Confined
                    }
                }
            };
            self.capture.set(mode);
        } else {
            // Before the release, because Wayland only moves a locked cursor.
            if self.capture.get().is_captured() && self.focused {
                self.recenter_cursor();
            }
            self.window.set_cursor_grab(CursorGrabMode::None)?;
            self.capture.set(CursorCapture::None);
        }
        self.window.set_cursor_visible(!capture);
        Ok(())
    }

    /// Sets what the pointer looks like over this window. Setting the
    /// shape already shown does nothing, so a host can call this every
    /// frame with what is under the pointer.
    pub fn set_cursor_shape(&self, shape: CursorShape) {
        if self.cursor_shape.replace(shape) != shape {
            self.window.set_cursor(shape.icon());
        }
    }

    /// The pointer shape last set with [`Self::set_cursor_shape`].
    pub fn cursor_shape(&self) -> CursorShape {
        self.cursor_shape.get()
    }

    /// Says where text is being typed, as `[x, y, width, height]` in
    /// physical pixels, or `None` when nowhere. While it is set, input
    /// methods (for Chinese, Japanese, dead keys and more) work, with their
    /// window beside that place. What is being composed is in the input's
    /// `preedit`, and finished text comes like typed text. Call it every
    /// frame; the same place again costs nothing.
    pub fn set_ime_area(&self, area: Option<[f32; 4]>) {
        let before = self.ime_area.replace(area);
        if before == area {
            return;
        }
        if before.is_some() != area.is_some() {
            self.window.set_ime_allowed(area.is_some());
        }
        if let Some([x, y, width, height]) = area {
            self.window.set_ime_cursor_area(
                winit::dpi::PhysicalPosition::new(x, y),
                winit::dpi::PhysicalSize::new(width.max(1.0), height.max(1.0)),
            );
        }
    }

    /// The active cursor capture mode.
    pub fn cursor_capture(&self) -> CursorCapture {
        self.capture.get()
    }

    fn window_centre(&self) -> Option<(f64, f64)> {
        let size = self.size.get();
        (size.width > 0 && size.height > 0)
            .then(|| (f64::from(size.width / 2), f64::from(size.height / 2)))
    }

    fn recenter_cursor(&self) {
        // Raw motion and the pointer's own CursorMoved arrive in either
        // order, so the last reported position cannot tell whether the
        // pointer is still centred: warp after every raw motion, as GLFW does.
        if let Some((x, y)) = self.window_centre() {
            let _ = self.window.set_cursor_position(PhysicalPosition::new(x, y));
        }
    }

    pub fn process(&mut self, event: &WindowEvent) -> WindowUpdate {
        files::before_event(&mut self.file_drag, &self.window, &mut self.input, event);
        #[cfg(feature = "accesskit")]
        self.screen_reader.process_event(&self.window, event);
        input::process_window_event(&mut self.input, event);
        let mut update = WindowUpdate::default();
        match event {
            WindowEvent::CloseRequested => update.close_requested = true,
            WindowEvent::RedrawRequested => update.redraw_requested = true,
            WindowEvent::Resized(size) => {
                self.size.set(*size);
                if !self.fullscreen() && !self.maximized() {
                    self.normal_size.resized(*size);
                }
                update.resized = Some(*size);
            }
            WindowEvent::ScaleFactorChanged { .. } => update.resized = Some(self.refresh_size()),
            WindowEvent::Focused(focused) => {
                self.focused = *focused;
                self.minimized.set(None);
                update.focus_changed = Some(*focused);
                if *focused {
                    let _ = self.refresh_key_layout();
                } else {
                    let _ = self.capture_cursor(false);
                }
            }
            WindowEvent::Occluded(occluded) => self.occluded = *occluded,
            WindowEvent::KeyboardInput { .. } => {
                self.poll_key_layout();
            }
            _ => {}
        }
        self.reconcile_desktop();
        #[cfg(feature = "diagnostics")]
        if let Some(diagnostics) = &self.diagnostics
            && diagnostics.is_enabled(Level::Debug)
        {
            if let Some(size) = update.resized {
                diagnostics.event_with(
                    Level::Debug,
                    "quasar.window",
                    "resized",
                    [
                        Field::new("width", u64::from(size.width)),
                        Field::new("height", u64::from(size.height)),
                    ],
                );
            }
            if let Some(focused) = update.focus_changed {
                diagnostics.event_with(
                    Level::Debug,
                    "quasar.window",
                    "focus_changed",
                    [Field::new("focused", focused)],
                );
            }
            if update.close_requested {
                diagnostics.event(Level::Debug, "quasar.window", "close_requested");
            }
        }
        update
    }

    pub fn process_device(&mut self, event: &DeviceEvent) {
        input::process_device_event(&mut self.input, event, self.focused);
        if self.capture.get() == CursorCapture::Emulated
            && self.focused
            && matches!(event, DeviceEvent::MouseMotion { .. })
        {
            self.recenter_cursor();
        }
    }
}

fn validate_config(config: &WindowConfig) -> Result<(), DesktopError> {
    validate_text("application ID", &config.application_id)?;
    // An empty title is valid; only reject the NUL that would truncate winit's
    // native string conversion.
    if config.title.contains('\0') {
        return Err(DesktopError::new("window title must not contain NUL"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(all(target_os = "linux", feature = "x11"))]
    #[test]
    fn latin1_and_unicode_keysyms_map_to_characters() {
        use x11_keymap::keysym_char;
        assert_eq!(keysym_char(0x7a), Some('z'));
        assert_eq!(keysym_char(0xf6), Some('ö'));
        assert_eq!(keysym_char(0x0100_20ac), Some('€'));
        assert_eq!(keysym_char(0xff0d), None, "Return is not a character");
        assert_eq!(keysym_char(0xfe51), None, "dead keys are not characters");
    }

    #[test]
    fn empty_titles_remain_valid_but_nul_is_rejected() {
        let config = WindowConfig {
            title: String::new(),
            ..WindowConfig::default()
        };
        assert!(validate_config(&config).is_ok());
        let config = WindowConfig {
            title: "a\0b".into(),
            ..WindowConfig::default()
        };
        assert!(validate_config(&config).is_err());
    }

    #[test]
    fn the_desktop_class_comes_from_the_application_id() {
        let config = WindowConfig {
            title: "Pong".into(),
            application_id: "pong".into(),
            size: (640, 400),
            minimum_size: (320, 200),
            fullscreen: false,
            resizable: true,
            ..Default::default()
        };
        assert_eq!(config.application_id, "pong");
        assert_eq!(
            DesktopConfig::for_application("pong")
                .x11
                .unwrap()
                .class
                .as_deref(),
            Some("pong")
        );
    }
}
