//! Secondary windows (desktop): tool palettes, a second monitor's view,
//! a torn-off editor panel. The runner's main window stays the one
//! [`crate::AppContext::window`] names; an application opens more with
//! [`crate::AppContext::open_window`] and draws them in its own
//! [`crate::Application::render`].
//!
//! A secondary window starts with the main window's input bindings, so
//! the same named actions work in it. Each secondary window has its own input ([`crate::AppContext::window_input`],
//! a per-frame snapshot like the main one) and its events reach
//! [`crate::DesktopApplication::secondary_window_event`]. A window opens at
//! the start of the next frame ([`crate::DesktopApplication::window_opened`]
//! is where to create its surface). When the person closes it, the application
//! may keep it open ([`crate::DesktopApplication::window_close_requested`]).
//! Closing it, also by [`crate::AppContext::close_window`], calls
//! [`crate::DesktopApplication::window_closing`] first so the application
//! can release the surface. Closing the main window still ends the
//! application.
use quasar_input::FrameInput;
use quasar_window::{GameWindow, WindowConfig};
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;

/// Names a secondary window.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct WindowKey(pub(crate) u64);

impl WindowKey {
    /// The number the runner gave the window (unique for the run).
    pub fn index(self) -> u64 {
        self.0
    }
}

pub(crate) struct Secondary {
    pub window: GameWindow,
    pub input: FrameInput,
}

pub(crate) enum Request {
    Open(WindowKey, WindowConfig),
    Close(WindowKey),
}

/// The runner's secondary windows and what the application asked for
/// this frame.
#[derive(Default)]
pub struct Windows {
    pub(crate) open: BTreeMap<WindowKey, Secondary>,
    pub(crate) requests: RefCell<Vec<Request>>,
    next: Cell<u64>,
}

impl std::fmt::Debug for Windows {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Windows")
            .field("open", &self.open.keys().collect::<Vec<_>>())
            .finish_non_exhaustive()
    }
}

impl Windows {
    pub(crate) fn request_open(&self, config: WindowConfig) -> WindowKey {
        let key = WindowKey(self.next.get() + 1);
        self.next.set(key.0);
        self.requests.borrow_mut().push(Request::Open(key, config));
        key
    }

    pub(crate) fn request_close(&self, key: WindowKey) {
        self.requests.borrow_mut().push(Request::Close(key));
    }

    pub fn get(&self, key: WindowKey) -> Option<&GameWindow> {
        self.open.get(&key).map(|s| &s.window)
    }

    pub fn input(&self, key: WindowKey) -> Option<&FrameInput> {
        self.open.get(&key).map(|s| &s.input)
    }

    /// Open secondary windows in the order they opened.
    pub fn iter(&self) -> impl Iterator<Item = (WindowKey, &GameWindow)> {
        self.open.iter().map(|(k, s)| (*k, &s.window))
    }

    pub(crate) fn key_of(&self, id: quasar_window::winit::window::WindowId) -> Option<WindowKey> {
        self.open
            .iter()
            .find(|(_, s)| s.window.native().id() == id)
            .map(|(k, _)| *k)
    }
}
