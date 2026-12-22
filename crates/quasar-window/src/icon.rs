//! The window's icon.
use crate::DesktopError;
use std::sync::Arc;

/// A square or other RGBA image shown for the window in the taskbar and the
/// title bar. 64 to 256 pixels a side is a good size.
///
/// X11 and Windows show it. Wayland and macOS take the icon from the
/// installed program instead: on Wayland, the desktop entry whose name is
/// [`WindowConfig::application_id`](crate::WindowConfig::application_id).
#[derive(Clone, PartialEq, Eq)]
pub struct WindowIcon {
    width: u32,
    height: u32,
    rgba: Arc<[u8]>,
}

impl std::fmt::Debug for WindowIcon {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "WindowIcon({}x{})", self.width, self.height)
    }
}

impl WindowIcon {
    /// `rgba` holds `width * height` pixels, four bytes each, top row first,
    /// alpha not multiplied in.
    pub fn from_rgba(
        width: u32,
        height: u32,
        rgba: impl Into<Arc<[u8]>>,
    ) -> Result<Self, DesktopError> {
        let rgba = rgba.into();
        let expected = u64::from(width) * u64::from(height) * 4;
        if expected == 0 || rgba.len() as u64 != expected {
            return Err(DesktopError::new(format!(
                "a {width}x{height} window icon needs {expected} bytes, not {}",
                rgba.len()
            )));
        }
        Ok(Self {
            width,
            height,
            rgba,
        })
    }

    pub(crate) fn native(&self) -> Option<winit::window::Icon> {
        winit::window::Icon::from_rgba(self.rgba.to_vec(), self.width, self.height).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_icon_checks_its_size() {
        assert!(WindowIcon::from_rgba(2, 2, vec![0; 16]).is_ok());
        assert!(WindowIcon::from_rgba(2, 2, vec![0; 12]).is_err());
        assert!(WindowIcon::from_rgba(0, 2, vec![]).is_err());
    }
}
