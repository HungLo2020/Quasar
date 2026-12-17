//! System clipboard tests (`clipboard` feature).
//!
//! Without a display the clipboard must fall back to an in-process one. With
//! `QUASAR_X11_TESTS=1` under an X server (`xvfb-run`), text set through one
//! connection must be readable through another, as another program would.
#![cfg(feature = "clipboard")]

use quasar_window::Clipboard;
use std::time::{Duration, Instant};

#[test]
fn falls_back_to_an_in_process_clipboard_without_a_display() {
    if std::env::var_os("DISPLAY").is_some() || std::env::var_os("WAYLAND_DISPLAY").is_some() {
        eprintln!("skipping no-display fallback check; a display is available");
        return;
    }
    let mut clipboard = Clipboard::new();
    assert!(!clipboard.is_system());
    assert!(
        clipboard.error().is_some(),
        "the fallback reason is reported"
    );
    assert_eq!(clipboard.get_text(), None);
    assert!(clipboard.set_text("copied without a display"));
    assert_eq!(
        clipboard.get_text().as_deref(),
        Some("copied without a display")
    );
}

#[cfg(target_os = "linux")]
#[test]
fn x11_clipboard_round_trips_between_connections() {
    if std::env::var_os("QUASAR_X11_TESTS").is_none() || std::env::var_os("DISPLAY").is_none() {
        eprintln!("skipping X11 clipboard test; set QUASAR_X11_TESTS=1 with DISPLAY available");
        return;
    }
    let mut owner = Clipboard::new();
    assert!(owner.is_system(), "{:?}", owner.error());
    let text = "Quasar clipboard: ünïcödé ✓";
    assert!(owner.set_text(text), "{:?}", owner.error());
    // A second connection reads the CLIPBOARD selection from the owner, as
    // another program pasting would.
    let mut reader = Clipboard::new();
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut seen = None;
    while Instant::now() < deadline {
        seen = reader.get_text();
        if seen.as_deref() == Some(text) {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(seen.as_deref(), Some(text));
    // And the other direction.
    assert!(reader.set_text("back again"));
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline && owner.get_text().as_deref() != Some("back again") {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(owner.get_text().as_deref(), Some("back again"));
}
