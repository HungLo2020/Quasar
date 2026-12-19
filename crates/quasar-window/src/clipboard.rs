//! Optional system clipboard (`clipboard` feature).
//!
//! Text only, through [`arboard`]: the X11 CLIPBOARD selection with
//! `UTF8_STRING`, the Wayland data-control protocol, Windows and macOS. When
//! no display or clipboard service is available it keeps text in process, so
//! copy and paste still work inside the game and headless tests.
//!
//! On X11 the clipboard owner must stay alive to answer paste requests from
//! other programs, so keep one `Clipboard` for the life of the game.
//!
//! Wire it into `quasar-ui` text fields with `quasar_ui::FnClipboard`:
//!
//! ```ignore
//! let clipboard = std::sync::Arc::new(std::sync::Mutex::new(quasar_window::Clipboard::new()));
//! let (get, set) = (clipboard.clone(), clipboard.clone());
//! ui.set_clipboard(Box::new(quasar_ui::FnClipboard::new(
//!     move || get.lock().unwrap().get_text(),
//!     move |text| { set.lock().unwrap().set_text(text); },
//! )));
//! ```

/// A text clipboard with an in-process fallback.
pub struct Clipboard {
    system: Option<arboard::Clipboard>,
    local: String,
    error: Option<String>,
}

impl std::fmt::Debug for Clipboard {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Clipboard")
            .field("system", &self.system.is_some())
            .field("error", &self.error)
            .finish()
    }
}

impl Default for Clipboard {
    fn default() -> Self {
        Self::new()
    }
}

impl Clipboard {
    /// Connects to the system clipboard, or falls back to an in-process one.
    pub fn new() -> Self {
        match arboard::Clipboard::new() {
            Ok(system) => Self {
                system: Some(system),
                local: String::new(),
                error: None,
            },
            Err(error) => Self {
                system: None,
                local: String::new(),
                error: Some(error.to_string()),
            },
        }
    }

    /// An in-process clipboard that never touches the system.
    pub fn in_process() -> Self {
        Self {
            system: None,
            local: String::new(),
            error: None,
        }
    }

    /// Whether the system clipboard is connected.
    pub fn is_system(&self) -> bool {
        self.system.is_some()
    }

    /// Why the system clipboard is unavailable, or the last access error.
    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// The clipboard's text, or `None` when it is empty or holds no text.
    pub fn get_text(&mut self) -> Option<String> {
        match &mut self.system {
            Some(system) => match system.get_text() {
                Ok(text) => {
                    self.error = None;
                    Some(text)
                }
                Err(arboard::Error::ContentNotAvailable) => None,
                Err(error) => {
                    self.error = Some(error.to_string());
                    None
                }
            },
            None => (!self.local.is_empty()).then(|| self.local.clone()),
        }
    }

    /// Replaces the clipboard's text. Returns `false` when the system
    /// clipboard refused it (the error is kept in [`Self::error`]).
    pub fn set_text(&mut self, text: impl Into<String>) -> bool {
        let text = text.into();
        match &mut self.system {
            Some(system) => match system.set_text(text) {
                Ok(()) => {
                    self.error = None;
                    true
                }
                Err(error) => {
                    self.error = Some(error.to_string());
                    false
                }
            },
            None => {
                self.local = text;
                true
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn in_process_clipboard_round_trips_text() {
        let mut clipboard = Clipboard::in_process();
        assert!(!clipboard.is_system());
        assert_eq!(clipboard.get_text(), None);
        assert!(clipboard.set_text("héllo"));
        assert_eq!(clipboard.get_text().as_deref(), Some("héllo"));
    }
}
