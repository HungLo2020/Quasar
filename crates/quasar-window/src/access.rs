//! Screen readers (feature `accesskit`): every [`crate::GameWindow`] gets
//! a [`ScreenReader`], an AccessKit bridge to the platform's accessibility
//! API (UI Automation on Windows, NSAccessibility on macOS, AT-SPI on
//! Linux). The window is created hidden, the bridge attached, and then
//! the window shown, as AccessKit requires.
//!
//! The application sends what it shows as AccessKit tree updates (a
//! `quasar-ui` interface converts with `AccessTree::to_accesskit` and
//! `accesskit_changes`) and reads back what the screen reader asks for
//! with [`ScreenReader::take_requests`]. Nothing is built or sent while no
//! assistive technology is listening ([`ScreenReader::is_active`]).
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use winit::{event::WindowEvent, event_loop::ActiveEventLoop, window::Window};

pub use accesskit;

struct Shared {
    active: AtomicBool,
    /// Assistive technology connected and wants the whole tree next.
    wants_full: AtomicBool,
    requests: Mutex<Vec<accesskit::ActionRequest>>,
}

struct Activation(Arc<Shared>);
impl accesskit::ActivationHandler for Activation {
    fn request_initial_tree(&mut self) -> Option<accesskit::TreeUpdate> {
        self.0.active.store(true, Ordering::Release);
        self.0.wants_full.store(true, Ordering::Release);
        // The tree is built on the next frame, on the UI's own thread.
        None
    }
}

struct Actions(Arc<Shared>);
impl accesskit::ActionHandler for Actions {
    fn do_action(&mut self, request: accesskit::ActionRequest) {
        if let Ok(mut q) = self.0.requests.lock() {
            q.push(request);
        }
    }
}

struct Deactivation(Arc<Shared>);
impl accesskit::DeactivationHandler for Deactivation {
    fn deactivate_accessibility(&mut self) {
        self.0.active.store(false, Ordering::Release);
    }
}

/// A window's bridge to the platform screen reader (see the module docs).
pub struct ScreenReader {
    adapter: std::cell::RefCell<accesskit_winit::Adapter>,
    shared: Arc<Shared>,
}

impl std::fmt::Debug for ScreenReader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ScreenReader")
            .field("active", &self.is_active())
            .finish_non_exhaustive()
    }
}

impl ScreenReader {
    /// Attaches to `window`, which must not have been shown yet.
    pub fn new(event_loop: &ActiveEventLoop, window: &Window) -> Self {
        let shared = Arc::new(Shared {
            active: AtomicBool::new(false),
            wants_full: AtomicBool::new(false),
            requests: Mutex::new(Vec::new()),
        });
        let adapter = accesskit_winit::Adapter::with_direct_handlers(
            event_loop,
            window,
            Activation(shared.clone()),
            Actions(shared.clone()),
            Deactivation(shared.clone()),
        );
        Self {
            adapter: std::cell::RefCell::new(adapter),
            shared,
        }
    }

    /// Whether assistive technology is listening.
    pub fn is_active(&self) -> bool {
        self.shared.active.load(Ordering::Acquire)
    }

    /// True once after assistive technology connects: send the whole tree
    /// (`to_accesskit`) rather than changes.
    pub fn take_full_tree_request(&self) -> bool {
        self.shared.wants_full.swap(false, Ordering::AcqRel)
    }

    /// Sends a tree update, built only if assistive technology listens.
    pub fn update(&self, update: impl FnOnce() -> accesskit::TreeUpdate) {
        self.adapter.borrow_mut().update_if_active(update);
    }

    /// What assistive technology asked for since the last call.
    pub fn take_requests(&self) -> Vec<accesskit::ActionRequest> {
        self.shared
            .requests
            .lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default()
    }

    pub(crate) fn process_event(&self, window: &Window, event: &WindowEvent) {
        self.adapter.borrow_mut().process_event(window, event);
    }
}
