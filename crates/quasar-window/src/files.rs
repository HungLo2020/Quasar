//! Files dragged onto a window: where the pointer is during the drag.
//!
//! The pointer belongs to the program the files come from until they are let
//! go, so the window gets no pointer events. winit names the files but not
//! the place, so the position is asked for here.
use quasar_input::InputState;
use winit::{event::WindowEvent, window::Window};

/// One drag being followed, from the first file held over the window.
pub(crate) struct FileDrag {
    #[cfg(all(target_os = "linux", feature = "x11"))]
    x11: Option<(x11rb::rust_connection::RustConnection, u32)>,
}

impl FileDrag {
    pub fn start(window: &Window) -> Self {
        #[cfg(all(target_os = "linux", feature = "x11"))]
        {
            use raw_window_handle::HasWindowHandle;
            let x11 = window
                .window_handle()
                .ok()
                .and_then(|handle| {
                    crate::desktop::x11_window_id(handle.as_raw())
                        .ok()
                        .flatten()
                })
                .and_then(|id| Some((x11rb::connect(None).ok()?.0, id)));
            Self { x11 }
        }
        #[cfg(not(all(target_os = "linux", feature = "x11")))]
        {
            let _ = window;
            Self {}
        }
    }

    /// The pointer in physical pixels of the window, where the system says.
    #[cfg(all(target_os = "linux", feature = "x11"))]
    fn position(&self, _window: &Window) -> Option<(f64, f64)> {
        use x11rb::protocol::xproto::ConnectionExt as _;
        let (connection, id) = self.x11.as_ref()?;
        let at = connection.query_pointer(*id).ok()?.reply().ok()?;
        Some((f64::from(at.win_x), f64::from(at.win_y)))
    }

    #[cfg(target_os = "windows")]
    fn position(&self, window: &Window) -> Option<(f64, f64)> {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        use windows_sys::Win32::{
            Foundation::POINT, Graphics::Gdi::ScreenToClient, UI::WindowsAndMessaging::GetCursorPos,
        };
        let RawWindowHandle::Win32(handle) = window.window_handle().ok()?.as_raw() else {
            return None;
        };
        let mut at = POINT { x: 0, y: 0 };
        // SAFETY: `at` outlives both calls and the handle is this window's.
        let known = unsafe {
            GetCursorPos(&mut at) != 0 && ScreenToClient(handle.hwnd.get() as _, &mut at) != 0
        };
        known.then(|| (f64::from(at.x), f64::from(at.y)))
    }

    #[cfg(target_os = "macos")]
    fn position(&self, window: &Window) -> Option<(f64, f64)> {
        use objc2_app_kit::NSView;
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        let RawWindowHandle::AppKit(handle) = window.window_handle().ok()?.as_raw() else {
            return None;
        };
        // SAFETY: winit's view lives as long as `window`, and the event loop
        // that calls this is on the main thread.
        let view = unsafe { handle.ns_view.cast::<NSView>().as_ref() };
        let native = view.window()?;
        // SAFETY: a plain query of a live window.
        let at = unsafe { native.mouseLocationOutsideOfEventStream() };
        // winit's view is flipped, so this counts from the top like the rest.
        let at = view.convertPoint_fromView(at, None);
        let scale = window.scale_factor();
        Some((at.x * scale, at.y * scale))
    }

    #[cfg(not(any(
        all(target_os = "linux", feature = "x11"),
        target_os = "windows",
        target_os = "macos"
    )))]
    fn position(&self, _window: &Window) -> Option<(f64, f64)> {
        None
    }

    /// Moves the cursor of `input` to where the files are held.
    pub fn follow(&self, window: &Window, input: &mut InputState) {
        if let Some((x, y)) = self.position(window) {
            input.cursor_moved(x, y);
        }
    }
}

/// Follows a drag through one native event, before `input` gets it.
pub(crate) fn before_event(
    drag: &mut Option<FileDrag>,
    window: &Window,
    input: &mut InputState,
    event: &WindowEvent,
) {
    match event {
        WindowEvent::HoveredFile(_) | WindowEvent::DroppedFile(_) => {
            drag.get_or_insert_with(|| FileDrag::start(window))
                .follow(window, input);
        }
        WindowEvent::HoveredFileCancelled => *drag = None,
        _ => {}
    }
}

/// The paths in a `text/uri-list`; addresses of other computers and other
/// kinds of address are left out.
#[cfg(any(all(target_os = "linux", feature = "wayland"), test))]
pub(crate) fn paths_in(list: &[u8]) -> Vec<std::path::PathBuf> {
    list.split(|byte| matches!(byte, b'\r' | b'\n' | 0))
        .filter_map(path_of)
        .collect()
}

#[cfg(any(all(target_os = "linux", feature = "wayland"), test))]
fn path_of(address: &[u8]) -> Option<std::path::PathBuf> {
    let rest = address.strip_prefix(b"file://")?;
    let start = rest.iter().position(|byte| *byte == b'/')?;
    if !matches!(&rest[..start], b"" | b"localhost") {
        return None;
    }
    let mut path = Vec::with_capacity(rest.len());
    let mut bytes = rest[start..].iter();
    while let Some(byte) = bytes.next() {
        if *byte != b'%' {
            path.push(*byte);
            continue;
        }
        let mut digit = || char::from(*bytes.next()?).to_digit(16);
        path.push(u8::try_from(digit()? * 16 + digit()?).ok()?);
    }
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        Some(std::ffi::OsString::from_vec(path).into())
    }
    #[cfg(not(unix))]
    String::from_utf8(path).ok().map(Into::into)
}

#[cfg(test)]
mod tests {
    use super::paths_in;
    use std::path::Path;

    #[test]
    fn a_list_of_addresses_becomes_paths() {
        let list = b"# from a file manager\r\nfile:///home/a%20b/%C3%A9.txt\r\n\
            file://localhost/tmp/x\nfile://elsewhere/y\r\nhttps://example.org/z\r\nfile:///bad%2\r\n";
        assert_eq!(
            paths_in(list),
            [Path::new("/home/a b/é.txt"), Path::new("/tmp/x")]
        );
    }
}
