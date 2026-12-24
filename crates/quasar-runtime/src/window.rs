//! The window as systems see it, whoever provides it: the windowed runner,
//! or a host that shows the game in a view of its own.

use crate::App;
use quasar_ecs::prelude::*;
#[cfg(feature = "desktop")]
use quasar_window::{FullscreenMode, VideoModeInfo};
use std::time::Duration;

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

/// Window state that systems read (a resource).
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WindowState {
    /// The cursor is captured (hidden and locked to the window). A window
    /// that loses focus lets go of it.
    pub cursor_captured: bool,
    /// The window has keyboard focus.
    pub focused: bool,
    /// `Some(focused)` during the first frame after focus changed.
    pub focus_changed: Option<bool>,
    /// The window is fullscreen.
    pub fullscreen: bool,
    /// The surface can be drawn: the window isn't zero-sized, and the system
    /// doesn't report it as wholly covered or otherwise out of sight.
    pub drawable: bool,
    /// The window is minimized, noticed within a quarter of a second. Always
    /// false on Wayland, which doesn't say; see [`Self::drawable`].
    pub minimized: bool,
}

/// How the window covers the screen, and what the monitor offers (a
/// resource), for a video settings screen. Ask for changes with
/// [`WindowRequests::set_fullscreen_mode`].
#[cfg(feature = "desktop")]
#[derive(Resource, Clone, Debug, Default, PartialEq, Eq)]
pub struct FullscreenState {
    /// The mode in effect. For an exclusive one, the monitor's mode that
    /// was closest to the requested one.
    pub mode: FullscreenMode,
    /// Why the last request for an exclusive mode ended in borderless
    /// fullscreen. `None` when it didn't.
    pub fallback: Option<String>,
    /// Why exclusive fullscreen is never available here, such as on Wayland
    /// and macOS. `None` where it can be asked for.
    pub exclusive_unsupported: Option<&'static str>,
    /// The modes of the window's monitor, largest and fastest first. Empty
    /// until [`WindowRequests::list_video_modes`] asks for them.
    pub video_modes: Vec<VideoModeInfo>,
}

/// Window changes requested by systems (a resource). Applied after the
/// `Frame` schedule and after `Render`.
#[derive(Resource, Clone, Debug, Default, PartialEq, Eq)]
pub struct WindowRequests {
    /// Capture (hide and lock) or release the cursor. A released cursor
    /// appears in the middle of the window. Failures are logged
    /// to stderr and leave [`WindowState::cursor_captured`] unchanged.
    pub cursor_capture: Option<bool>,
    /// Allow or forbid IME (composed text) input.
    pub ime_allowed: Option<bool>,
    /// Switch fullscreen on or off.
    pub fullscreen: Option<bool>,
    /// Switch to this fullscreen mode (applied after `fullscreen`).
    #[cfg(feature = "desktop")]
    pub fullscreen_mode: Option<FullscreenMode>,
    /// Fill [`FullscreenState::video_modes`] anew.
    #[cfg(feature = "desktop")]
    pub video_modes: bool,
    /// Toggle fullscreen (applied after the two above).
    pub toggle_fullscreen: bool,
    /// Request a logical inner size.
    pub size: Option<(u32, u32)>,
    /// Change the least time between two frames (`Some(None)`: no limit).
    pub frame_interval: Option<Option<Duration>>,
}

impl WindowRequests {
    /// Requests borderless fullscreen on or off.
    pub fn set_fullscreen(&mut self, enabled: bool) {
        self.fullscreen = Some(enabled);
        self.toggle_fullscreen = false;
        #[cfg(feature = "desktop")]
        {
            self.fullscreen_mode = None;
        }
    }

    /// Requests a window, borderless fullscreen or a video mode of the
    /// monitor. [`FullscreenState`] says from the next frame what came of it.
    #[cfg(feature = "desktop")]
    pub fn set_fullscreen_mode(&mut self, mode: FullscreenMode) {
        self.fullscreen_mode = Some(mode);
        self.fullscreen = None;
        self.toggle_fullscreen = false;
    }

    /// Asks for the video modes of the monitor that the window is on. They are
    /// in [`FullscreenState::video_modes`] from the next frame. Asking takes
    /// the system a moment, so do it when a settings screen opens.
    #[cfg(feature = "desktop")]
    pub fn list_video_modes(&mut self) {
        self.video_modes = true;
    }

    /// Requests a switch between a window and borderless fullscreen.
    pub fn toggle_fullscreen(&mut self) {
        self.toggle_fullscreen = !self.toggle_fullscreen;
    }

    /// Requests a logical inner size.
    pub fn set_size(&mut self, width: u32, height: u32) {
        self.size = Some((width, height));
    }

    /// Requests a least time from the start of one frame to the next, for a
    /// frame rate option or a lower rate in the background. `None` is no
    /// limit. Ticks keep their rate.
    pub fn set_frame_interval(&mut self, interval: Option<Duration>) {
        self.frame_interval = Some(interval);
    }

    /// Requests cursor capture on or off.
    pub fn capture_cursor(&mut self, capture: bool) {
        self.cursor_capture = Some(capture);
    }
}

/// Adds the resources systems of a windowed app read and write
/// ([`WindowSize`], [`WindowState`], [`WindowRequests`],
/// [`KeyboardLayout`](crate::KeyboardLayout), the event lists and so on),
/// where missing. `run_windowed` does it itself; a host that
/// shows the game in a view of its own (the editor's play mode) calls
/// this and keeps [`WindowSize`] and [`WindowState`] up to date.
pub fn init_window_resources(app: &mut App) {
    app.init_resource::<WindowSize>()
        .init_resource::<WindowState>()
        .init_resource::<WindowRequests>()
        .init_resource::<crate::KeyboardLayout>();
    #[cfg(feature = "desktop")]
    app.init_resource::<FullscreenState>()
        .init_resource::<crate::run::WindowEvents>()
        .init_resource::<crate::run::DeviceEvents>();
}
