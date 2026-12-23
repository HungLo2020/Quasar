//! Bringing a window to the front when another launch of the program asks.
use winit::window::{UserAttentionType, Window};

/// The X server time inside a startup ID (`..._TIME1234`), which tells the
/// window manager how recent the person's click was.
#[cfg(any(all(target_os = "linux", feature = "x11"), test))]
fn startup_time(token: &str) -> Option<u32> {
    let (_, time) = token.rsplit_once("_TIME")?;
    // Some launchers write the 32-bit time as a negative number.
    let time: i64 = time.parse().ok()?;
    (time != 0).then_some(time as u32)
}

/// Asks the X11 window manager to activate the window for a click at `time`.
#[cfg(all(target_os = "linux", feature = "x11"))]
fn activate_x11(window: &Window, time: u32) -> Option<()> {
    use raw_window_handle::HasWindowHandle;
    use x11rb::{
        connection::Connection,
        protocol::xproto::{ClientMessageEvent, ConnectionExt as _, EventMask},
    };
    let id = crate::desktop::x11_window_id(window.window_handle().ok()?.as_raw()).ok()??;
    let (connection, screen) = x11rb::connect(None).ok()?;
    let root = connection.setup().roots.get(screen)?.root;
    let kind = connection
        .intern_atom(false, b"_NET_ACTIVE_WINDOW")
        .ok()?
        .reply()
        .ok()?
        .atom;
    // 1: the request comes from an ordinary program.
    let message = ClientMessageEvent::new(32, id, kind, [1, time, 0, 0, 0]);
    connection
        .send_event(
            false,
            root,
            EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
            message,
        )
        .ok()?
        .check()
        .ok()
}

pub(crate) fn bring(window: &Window, token: Option<&str>) {
    if window.is_minimized() == Some(true) {
        window.set_minimized(false);
    }
    #[cfg(all(target_os = "linux", feature = "x11"))]
    if token
        .and_then(startup_time)
        .is_some_and(|time| activate_x11(window, time).is_some())
    {
        return;
    }
    let _ = token;
    window.focus_window();
    if !window.has_focus() {
        // Where a program may not take the focus, the desktop marks it.
        window.request_user_attention(Some(UserAttentionType::Informational));
    }
}

#[cfg(test)]
mod tests {
    use super::startup_time;

    #[test]
    fn the_click_time_is_read_from_a_startup_id() {
        assert_eq!(startup_time("dolphin-1-2-host_TIME4021"), Some(4021));
        assert_eq!(startup_time("kde;_TIME-2"), Some(u32::MAX - 1));
        assert_eq!(startup_time("host_TIME0"), None);
        assert_eq!(startup_time("a3f0-wayland-token"), None);
    }
}
