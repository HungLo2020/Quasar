//! The window as systems see it, whoever provides it: the windowed runner,
//! or a host that shows the game in a view of its own.

use crate::App;
use quasar_ecs::prelude::*;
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
    /// The surface can be drawn (not minimized or zero-sized).
    pub drawable: bool,
}

/// Window changes requested by systems (a resource). Applied after the
/// `Frame` schedule and after `Render`.
#[derive(Resource, Clone, Debug, Default, PartialEq, Eq)]
pub struct WindowRequests {
    /// Capture (hide and lock) or release the cursor. Failures are logged
    /// to stderr and leave [`WindowState::cursor_captured`] unchanged.
    pub cursor_capture: Option<bool>,
    /// Allow or forbid IME (composed text) input.
    pub ime_allowed: Option<bool>,
    /// Switch fullscreen on or off.
    pub fullscreen: Option<bool>,
    /// Toggle fullscreen (applied after `fullscreen`).
    pub toggle_fullscreen: bool,
    /// Request a logical inner size.
    pub size: Option<(u32, u32)>,
    /// Change the least time between two frames (`Some(None)`: no limit).
    pub frame_interval: Option<Option<Duration>>,
}

impl WindowRequests {
    /// Requests fullscreen on or off.
    pub fn set_fullscreen(&mut self, enabled: bool) {
        self.fullscreen = Some(enabled);
        self.toggle_fullscreen = false;
    }

    /// Requests a fullscreen toggle.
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
/// ([`WindowSize`], [`WindowState`], [`WindowRequests`] and the event
/// lists), where missing. `run_windowed` does it itself; a host that
/// shows the game in a view of its own (the editor's play mode) calls
/// this and keeps [`WindowSize`] and [`WindowState`] up to date.
pub fn init_window_resources(app: &mut App) {
    app.init_resource::<WindowSize>()
        .init_resource::<WindowState>()
        .init_resource::<WindowRequests>();
    #[cfg(feature = "desktop")]
    app.init_resource::<crate::run::WindowEvents>()
        .init_resource::<crate::run::DeviceEvents>();
}
