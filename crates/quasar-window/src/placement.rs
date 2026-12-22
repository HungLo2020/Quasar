//! How a window was left, so that the next start can restore it.
use crate::WindowConfig;
use winit::dpi::PhysicalSize;

/// A window's size and state, for reopening it as it was left:
/// [`GameWindow::placement`](crate::GameWindow::placement) before closing,
/// [`WindowConfig::with_placement`] at the next start. Save it with the
/// program's other state (feature `serde`).
///
/// The position on the desktop is not part of it: Wayland does not tell
/// programs where their windows are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(default))]
pub struct WindowPlacement {
    /// Inner size in logical units while neither maximized nor fullscreen.
    pub size: (u32, u32),
    pub maximized: bool,
    pub fullscreen: bool,
}

impl Default for WindowPlacement {
    fn default() -> Self {
        let config = WindowConfig::default();
        Self {
            size: config.size,
            maximized: config.maximized,
            fullscreen: config.fullscreen,
        }
    }
}

impl WindowConfig {
    /// Opens the window as `placement` left it, but no smaller than
    /// [`WindowConfig::minimum_size`].
    #[must_use]
    pub fn with_placement(mut self, placement: &WindowPlacement) -> Self {
        self.size = (
            placement.size.0.max(self.minimum_size.0).max(1),
            placement.size.1.max(self.minimum_size.1).max(1),
        );
        self.maximized = placement.maximized;
        self.fullscreen = placement.fullscreen;
        self
    }
}

/// The window's last sizes while it was an ordinary window. Some platforms
/// report the maximized size before they say the window is maximized, so the
/// size before the last one is kept too.
#[derive(Clone, Copy, Debug)]
pub(crate) struct NormalSize {
    last: PhysicalSize<u32>,
    before: PhysicalSize<u32>,
}

impl NormalSize {
    pub fn new(size: PhysicalSize<u32>) -> Self {
        Self {
            last: size,
            before: size,
        }
    }

    /// The window has a new size and is neither maximized nor fullscreen, as
    /// far as the platform says.
    pub fn resized(&mut self, size: PhysicalSize<u32>) {
        if size.width > 0 && size.height > 0 && size != self.last {
            self.before = std::mem::replace(&mut self.last, size);
        }
    }

    /// The size to go back to. `filling`: the window is maximized or
    /// fullscreen at `current`.
    pub fn get(&self, filling: bool, current: PhysicalSize<u32>) -> PhysicalSize<u32> {
        if filling && self.last == current {
            self.before
        } else {
            self.last
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_maximized_size_reported_early_is_not_the_normal_size() {
        let s = PhysicalSize::new;
        let mut normal = NormalSize::new(s(800, 600));
        normal.resized(s(900, 700));
        assert_eq!(normal.get(false, s(900, 700)), s(900, 700));
        // Reported before the platform says "maximized".
        normal.resized(s(1920, 1080));
        assert_eq!(normal.get(true, s(1920, 1080)), s(900, 700));
        // Reported after.
        let mut normal = NormalSize::new(s(800, 600));
        normal.resized(s(0, 0));
        assert_eq!(normal.get(true, s(1920, 1080)), s(800, 600));
    }

    #[test]
    fn a_placement_restores_but_respects_the_minimum() {
        let placement = WindowPlacement {
            size: (10, 900),
            maximized: true,
            fullscreen: false,
        };
        let config = WindowConfig::default().with_placement(&placement);
        assert_eq!(config.size, (320, 900));
        assert!(config.maximized && !config.fullscreen);
    }
}
