//! Fullscreen modes and monitor video-mode selection.
//!
//! The selection rules are plain functions over [`VideoModeInfo`] so they can
//! be tested without a display; [`crate::GameWindow::set_fullscreen_mode`]
//! applies the result to the native window.
use std::fmt;
use winit::event_loop::ActiveEventLoop;

/// One video mode of a monitor.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct VideoModeInfo {
    /// Width and height in physical pixels.
    pub size: (u32, u32),
    /// Refresh rate in millihertz (59 940 for 59.94 Hz).
    pub refresh_millihertz: u32,
    /// Colour depth in bits per pixel.
    pub bit_depth: u16,
}

impl VideoModeInfo {
    pub const fn new(width: u32, height: u32, refresh_millihertz: u32, bit_depth: u16) -> Self {
        Self {
            size: (width, height),
            refresh_millihertz,
            bit_depth,
        }
    }

    /// Refresh rate in hertz.
    pub fn refresh_hz(&self) -> f64 {
        f64::from(self.refresh_millihertz) / 1000.0
    }

    /// Refresh rate rounded to whole hertz, as games usually display it.
    pub fn rounded_hz(&self) -> u32 {
        (self.refresh_millihertz + 500) / 1000
    }
}

impl fmt::Display for VideoModeInfo {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "{}x{} @ {} Hz, {}-bit",
            self.size.0,
            self.size.1,
            self.rounded_hz(),
            self.bit_depth
        )
    }
}

impl From<winit::monitor::VideoModeHandle> for VideoModeInfo {
    fn from(mode: winit::monitor::VideoModeHandle) -> Self {
        let size = mode.size();
        Self::new(
            size.width,
            size.height,
            mode.refresh_rate_millihertz(),
            mode.bit_depth(),
        )
    }
}

/// How the window covers the screen.
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub enum FullscreenMode {
    /// A normal window at its remembered size and position.
    #[default]
    Windowed,
    /// A borderless window covering the monitor at the desktop's mode.
    Borderless,
    /// The monitor switches to this video mode.
    Exclusive(VideoModeInfo),
}

/// What [`crate::GameWindow::set_fullscreen_mode`] did.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FullscreenOutcome {
    pub requested: FullscreenMode,
    /// The mode in effect: the requested one, the closest matching exclusive
    /// mode, or borderless after a fallback.
    pub applied: FullscreenMode,
    /// Why an exclusive request fell back to borderless.
    pub fallback: Option<String>,
}

/// The windowing system a window runs on.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum WindowPlatform {
    X11,
    Wayland,
    Windows,
    MacOs,
    Other,
}

impl WindowPlatform {
    /// Why exclusive fullscreen is not offered on this platform, if it is not.
    pub const fn exclusive_unsupported(self) -> Option<&'static str> {
        match self {
            Self::Wayland => Some("Wayland compositors do not let clients change video modes"),
            Self::MacOs => Some("Quasar uses borderless fullscreen on macOS"),
            Self::Other => Some("exclusive fullscreen is not supported on this platform"),
            Self::X11 | Self::Windows => None,
        }
    }
}

pub(crate) fn detect_platform(event_loop: &ActiveEventLoop) -> WindowPlatform {
    #[cfg(target_os = "linux")]
    {
        use raw_window_handle::{HasDisplayHandle, RawDisplayHandle};
        match event_loop.display_handle().map(|handle| handle.as_raw()) {
            Ok(RawDisplayHandle::Wayland(_)) => WindowPlatform::Wayland,
            Ok(RawDisplayHandle::Xlib(_) | RawDisplayHandle::Xcb(_)) => WindowPlatform::X11,
            _ => WindowPlatform::Other,
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = event_loop;
        if cfg!(target_os = "windows") {
            WindowPlatform::Windows
        } else if cfg!(target_os = "macos") {
            WindowPlatform::MacOs
        } else {
            WindowPlatform::Other
        }
    }
}

/// Sorts modes largest, fastest and deepest first and drops duplicates.
pub(crate) fn sorted_modes(modes: impl Iterator<Item = VideoModeInfo>) -> Vec<VideoModeInfo> {
    let mut modes: Vec<VideoModeInfo> = modes.collect();
    modes.sort_by(|a, b| {
        (
            b.size.0 * b.size.1,
            b.size,
            b.refresh_millihertz,
            b.bit_depth,
        )
            .cmp(&(
                a.size.0 * a.size.1,
                a.size,
                a.refresh_millihertz,
                a.bit_depth,
            ))
    });
    modes.dedup();
    modes
}

/// Picks the available mode for a requested one.
///
/// An exact match wins. Otherwise the mode must have the requested size; among
/// those the refresh rate closest to the request wins (a rate saved as
/// 60 Hz still matches 59.94 Hz), then the bit depth closest to the request,
/// then the deeper one. Returns `None` when the size is not offered, so the
/// caller can fall back to borderless fullscreen.
pub fn select_video_mode(requested: &VideoModeInfo, available: &[VideoModeInfo]) -> Option<usize> {
    if let Some(index) = available.iter().position(|mode| mode == requested) {
        return Some(index);
    }
    available
        .iter()
        .enumerate()
        .filter(|(_, mode)| mode.size == requested.size)
        .min_by_key(|(_, mode)| {
            (
                mode.refresh_millihertz
                    .abs_diff(requested.refresh_millihertz),
                mode.bit_depth.abs_diff(requested.bit_depth),
                u16::MAX - mode.bit_depth,
            )
        })
        .map(|(index, _)| index)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn modes() -> Vec<VideoModeInfo> {
        vec![
            VideoModeInfo::new(1920, 1080, 60_000, 32),
            VideoModeInfo::new(1920, 1080, 59_940, 32),
            VideoModeInfo::new(1920, 1080, 144_000, 32),
            VideoModeInfo::new(1280, 720, 60_000, 24),
            VideoModeInfo::new(1280, 720, 60_000, 32),
        ]
    }

    #[test]
    fn exact_modes_win() {
        let modes = modes();
        assert_eq!(select_video_mode(&modes[1], &modes), Some(1));
        assert_eq!(select_video_mode(&modes[3], &modes), Some(3));
    }

    #[test]
    fn nearest_refresh_and_depth_of_the_same_size_are_chosen() {
        let modes = modes();
        // 59 Hz is closest to 59.94 Hz.
        let request = VideoModeInfo::new(1920, 1080, 59_000, 32);
        assert_eq!(select_video_mode(&request, &modes), Some(1));
        // 120 Hz is closer to 144 Hz than to 60 Hz.
        let request = VideoModeInfo::new(1920, 1080, 120_000, 32);
        assert_eq!(select_video_mode(&request, &modes), Some(2));
        // A depth the monitor lacks picks the nearest, then the deeper one.
        let request = VideoModeInfo::new(1280, 720, 60_000, 30);
        assert_eq!(select_video_mode(&request, &modes), Some(4));
        let request = VideoModeInfo::new(1280, 720, 60_000, 16);
        assert_eq!(select_video_mode(&request, &modes), Some(3));
    }

    #[test]
    fn a_size_the_monitor_lacks_has_no_mode() {
        let request = VideoModeInfo::new(2560, 1440, 60_000, 32);
        assert_eq!(select_video_mode(&request, &modes()), None);
        assert_eq!(select_video_mode(&request, &[]), None);
    }

    #[test]
    fn modes_sort_largest_and_fastest_first_without_duplicates() {
        let mut list = modes();
        list.push(list[0]);
        let sorted = sorted_modes(list.into_iter());
        assert_eq!(sorted.len(), 5);
        assert_eq!(sorted[0], VideoModeInfo::new(1920, 1080, 144_000, 32));
        assert_eq!(sorted[1], VideoModeInfo::new(1920, 1080, 60_000, 32));
        assert_eq!(sorted[4], VideoModeInfo::new(1280, 720, 60_000, 24));
        assert_eq!(sorted[0].rounded_hz(), 144);
        assert_eq!(
            VideoModeInfo::new(1920, 1080, 59_940, 32).to_string(),
            "1920x1080 @ 60 Hz, 32-bit"
        );
    }

    #[test]
    fn only_x11_and_windows_offer_exclusive_modes() {
        assert!(WindowPlatform::X11.exclusive_unsupported().is_none());
        assert!(WindowPlatform::Windows.exclusive_unsupported().is_none());
        assert!(WindowPlatform::Wayland.exclusive_unsupported().is_some());
        assert!(WindowPlatform::MacOs.exclusive_unsupported().is_some());
    }
}
