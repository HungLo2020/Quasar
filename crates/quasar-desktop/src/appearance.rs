//! The look the person chose for their desktop.
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

/// How long [`AppearanceWatch::start`] waits for the first answer. Long
/// enough for a desktop that is running, short enough not to be noticed.
const FIRST_WAIT: Duration = Duration::from_millis(250);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorScheme {
    Light,
    Dark,
}

/// A font chosen in the desktop's settings.
#[derive(Clone, Debug, PartialEq)]
pub struct DesktopFont {
    pub family: String,
    /// In points (1/72 inch).
    pub size: f32,
}

/// The desktop's look. Whatever it does not say is `None`, and
/// `Appearance::default()` says nothing at all.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Appearance {
    pub scheme: Option<ColorScheme>,
    /// Red, green and blue.
    pub accent: Option<[u8; 3]>,
    pub high_contrast: bool,
    /// For ordinary text.
    pub font: Option<DesktopFont>,
    /// For code.
    pub monospace: Option<DesktopFont>,
}

impl Appearance {
    /// Asks the desktop. Everything is `None` when there is no portal to
    /// ask, and on Windows and macOS, where a window knows light from dark
    /// (`quasar_window::GameWindow::dark`).
    pub fn read() -> Self {
        #[cfg(all(unix, not(target_os = "macos")))]
        return crate::portal::read_appearance().unwrap_or_default();
        #[cfg(not(all(unix, not(target_os = "macos"))))]
        Self::default()
    }

    /// Whether to draw dark: what the desktop says, or else `otherwise`.
    pub fn dark_or(&self, otherwise: bool) -> bool {
        self.scheme
            .map_or(otherwise, |scheme| scheme == ColorScheme::Dark)
    }
}

/// Follows the desktop's look while the program runs.
///
/// It keeps the newest [`Appearance`] and calls `changed` from a background
/// thread for each change; a program that sleeps between events wakes itself
/// there. Dropping it stops the thread at the desktop's next message.
#[derive(Debug)]
pub struct AppearanceWatch {
    newest: Arc<Mutex<Appearance>>,
    changed: Arc<AtomicBool>,
    #[allow(dead_code)] // the thread stops when this is dropped
    alive: Arc<()>,
}

impl AppearanceWatch {
    /// Reads the look and follows it from then on. A desktop that is slow to
    /// answer does not hold the program up: its look arrives as a change.
    pub fn start(changed: impl Fn() + Send + 'static) -> Self {
        let watch = Self {
            newest: Arc::new(Mutex::new(Appearance::default())),
            changed: Arc::new(AtomicBool::new(false)),
            alive: Arc::new(()),
        };
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            let newest = watch.newest.clone();
            let flag = watch.changed.clone();
            let alive = Arc::downgrade(&watch.alive);
            let (first, arrived) = std::sync::mpsc::channel();
            // Without an answer the look stays the default.
            let started = std::thread::Builder::new()
                .name("appearance".into())
                .spawn(move || {
                    let mut first = Some(first);
                    let _ = crate::portal::follow_appearance(|look| {
                        if alive.strong_count() == 0 {
                            return false;
                        }
                        let mut newest = lock(&newest);
                        if *newest != look {
                            *newest = look;
                            flag.store(true, Ordering::Release);
                        }
                        drop(newest);
                        // `start` takes the first look unless it gave up.
                        let taken = first.take().is_some_and(|first| first.send(()).is_ok());
                        if !taken && flag.load(Ordering::Acquire) {
                            changed();
                        }
                        true
                    });
                });
            if started.is_ok() && arrived.recv_timeout(FIRST_WAIT).is_ok() {
                watch.changed.store(false, Ordering::Release);
            }
        }
        #[cfg(not(all(unix, not(target_os = "macos"))))]
        drop(changed);
        watch
    }

    /// The newest look.
    pub fn now(&self) -> Appearance {
        lock(&self.newest).clone()
    }

    /// The look, once after each change.
    pub fn take_change(&self) -> Option<Appearance> {
        self.changed
            .swap(false, Ordering::AcqRel)
            .then(|| self.now())
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Reads a font setting: GNOME writes `Cantarell Bold 11`, KDE writes
/// `Noto Sans,10,-1,5,50,0,0,0,0,0`.
#[cfg_attr(not(all(unix, not(target_os = "macos"))), allow(dead_code))]
pub(crate) fn parse_font(text: &str) -> Option<DesktopFont> {
    let (family, size) = if text.contains(',') {
        let mut parts = text.split(',');
        (parts.next()?, parts.next()?)
    } else {
        text.trim().rsplit_once(' ')?
    };
    let size: f32 = size.trim().parse().ok()?;
    // A style after the family is not part of its name.
    let mut family = family.trim();
    while let Some((rest, last)) = family.rsplit_once(' ') {
        const STYLES: [&str; 8] = [
            "Regular",
            "Bold",
            "Italic",
            "Oblique",
            "Medium",
            "Light",
            "Semi-Bold",
            "Book",
        ];
        if !STYLES.contains(&last) {
            break;
        }
        family = rest;
    }
    (!family.is_empty() && size.is_finite() && size > 0.0).then(|| DesktopFont {
        family: family.to_owned(),
        size,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn font_settings_of_both_desktops_are_read() {
        let font = |text| parse_font(text).map(|font| (font.family, font.size));
        assert_eq!(font("Cantarell 11"), Some(("Cantarell".into(), 11.0)));
        assert_eq!(
            font("Noto Sans Bold 10.5"),
            Some(("Noto Sans".into(), 10.5))
        );
        assert_eq!(
            font("Noto Sans,10,-1,5,50,0,0,0,0,0"),
            Some(("Noto Sans".into(), 10.0))
        );
        assert_eq!(font("Cantarell"), None);
        assert_eq!(font(""), None);
        assert_eq!(font("Sans 0"), None);
    }

    #[test]
    fn a_desktop_that_says_nothing_leaves_the_choice_open() {
        let look = Appearance::default();
        assert!(look.dark_or(true) && !look.dark_or(false));
        let light = Appearance {
            scheme: Some(ColorScheme::Light),
            ..look
        };
        assert!(!light.dark_or(true));
    }
}
