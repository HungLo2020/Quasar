//! Layout key names from the X server's keymap, following the active XKB
//! group (the layout the user has switched to), like GLFW's
//! `glfwGetKeyName` and winit's `key_without_modifiers`.

use crate::{DesktopError, input};
use winit::platform::scancode::PhysicalKeyExtScancode;
use x11rb::{
    connection::{Connection, RequestConnection},
    protocol::{
        Event,
        xkb::{
            self, ConnectionExt as _, EventType, MapPart, NKNDetail, SelectEventsAux,
            SelectEventsAuxNewKeyboardNotify, SelectEventsAuxStateNotify, StatePart,
        },
        xproto::ConnectionExt as _,
    },
    rust_connection::RustConnection,
};

/// A connection that reads the keymap and watches for group and keymap
/// changes.
pub(crate) struct X11Keymap {
    connection: RustConnection,
    xkb: bool,
}

fn error(what: &str, error: impl std::fmt::Display) -> DesktopError {
    DesktopError::new(format!("{what}: {error}"))
}

impl X11Keymap {
    pub(crate) fn connect() -> Result<Self, DesktopError> {
        let (connection, _) = x11rb::connect(None).map_err(|e| error("connect to X11", e))?;
        let xkb = connection
            .extension_information(xkb::X11_EXTENSION_NAME)
            .ok()
            .flatten()
            .is_some()
            && connection
                .xkb_use_extension(1, 0)
                .ok()
                .and_then(|cookie| cookie.reply().ok())
                .is_some_and(|reply| reply.supported);
        if xkb {
            let details = SelectEventsAux::new()
                .state_notify(SelectEventsAuxStateNotify {
                    affect_state: StatePart::GROUP_STATE,
                    state_details: StatePart::GROUP_STATE,
                })
                .new_keyboard_notify(SelectEventsAuxNewKeyboardNotify {
                    affect_new_keyboard: NKNDetail::KEYCODES,
                    new_keyboard_details: NKNDetail::KEYCODES,
                });
            connection
                .xkb_select_events(
                    xkb::ID::USE_CORE_KBD.into(),
                    EventType::from(0u16),
                    EventType::from(0u16),
                    MapPart::KEY_SYMS,
                    MapPart::KEY_SYMS,
                    &details,
                )
                .map_err(|e| error("select XKB events", e))?;
            connection.flush().map_err(|e| error("flush X11", e))?;
        }
        Ok(Self { connection, xkb })
    }

    /// Drains pending events; true when the active group or the keymap
    /// changed since the last call.
    pub(crate) fn changed(&self) -> bool {
        let mut changed = false;
        while let Ok(Some(event)) = self.connection.poll_for_event() {
            changed |= matches!(
                event,
                Event::XkbStateNotify(_) | Event::XkbMapNotify(_) | Event::XkbNewKeyboardNotify(_)
            );
        }
        changed
    }

    /// Names every character key by the symbol it types without modifiers
    /// in the active group. Without XKB, the core keymap's first group is
    /// used.
    pub(crate) fn layout(&self) -> Result<quasar_input::KeyLayout, DesktopError> {
        let lookup = if self.xkb {
            self.xkb_lookup()?
        } else {
            self.core_lookup()?
        };
        let mut layout = quasar_input::KeyLayout::new();
        for &key_code in input::MAPPED_KEY_CODES {
            let Some(key) = input::physical_key(key_code) else {
                continue;
            };
            let Some(scancode) = winit::keyboard::PhysicalKey::Code(key_code).to_scancode() else {
                continue;
            };
            // X11 keycodes are evdev scancodes offset by 8.
            let Some(x11_code) = scancode.checked_add(8).and_then(|c| u8::try_from(c).ok()) else {
                continue;
            };
            if let Some(text) = lookup.keysym(x11_code).and_then(keysym_char) {
                layout.observe(key, &text.to_string());
            }
        }
        Ok(layout)
    }

    fn xkb_lookup(&self) -> Result<Lookup, DesktopError> {
        let setup = self.connection.setup();
        let (min, max) = (setup.min_keycode, setup.max_keycode);
        let device = xkb::ID::USE_CORE_KBD.into();
        let state = self
            .connection
            .xkb_get_state(device)
            .map_err(|e| error("query XKB state", e))?
            .reply()
            .map_err(|e| error("read XKB state", e))?;
        let map = self
            .connection
            .xkb_get_map(
                device,
                MapPart::KEY_SYMS,
                MapPart::from(0u16),
                0,
                0,
                min,
                max - min + 1,
                0,
                0,
                0,
                0,
                xkb::VMod::from(0u16),
                0,
                0,
                0,
                0,
                0,
                0,
            )
            .map_err(|e| error("query XKB keymap", e))?
            .reply()
            .map_err(|e| error("read XKB keymap", e))?;
        let syms = map.map.syms_rtrn.unwrap_or_default();
        let group = u8::from(state.group);
        let first = map.first_key_sym;
        let symbols = syms
            .iter()
            .map(|sym| sym_for_group(sym.group_info, sym.width, &sym.syms, group).unwrap_or(0))
            .collect();
        Ok(Lookup { first, symbols })
    }

    fn core_lookup(&self) -> Result<Lookup, DesktopError> {
        let setup = self.connection.setup();
        let (min, max) = (setup.min_keycode, setup.max_keycode);
        let mapping = self
            .connection
            .get_keyboard_mapping(min, max - min + 1)
            .map_err(|e| error("query X11 keymap", e))?
            .reply()
            .map_err(|e| error("read X11 keymap", e))?;
        let per = usize::from(mapping.keysyms_per_keycode).max(1);
        let symbols = mapping.keysyms.chunks(per).map(|c| c[0]).collect();
        Ok(Lookup {
            first: min,
            symbols,
        })
    }
}

/// Level-one keysyms by keycode.
struct Lookup {
    first: u8,
    symbols: Vec<u32>,
}

impl Lookup {
    fn keysym(&self, code: u8) -> Option<u32> {
        let index = usize::from(code.checked_sub(self.first)?);
        self.symbols.get(index).copied().filter(|&s| s != 0)
    }
}

/// The level-one keysym of a key in `group`, bringing an out-of-range
/// group into range the way the key's `groupInfo` says (XKB protocol,
/// "Key Group Behavior": wrap, clamp or redirect).
pub(crate) fn sym_for_group(group_info: u8, width: u8, syms: &[u32], group: u8) -> Option<u32> {
    let groups = group_info & 0x0f;
    if groups == 0 || width == 0 {
        return None;
    }
    let group = if group < groups {
        group
    } else {
        match group_info & 0xc0 {
            // ClampIntoRange.
            0x40 => groups - 1,
            // RedirectIntoRange: the group in bits 4-5, or the first.
            0x80 => {
                let target = (group_info >> 4) & 0x03;
                if target < groups { target } else { 0 }
            }
            // WrapIntoRange (the default).
            _ => group % groups,
        }
    };
    syms.get(usize::from(group) * usize::from(width)).copied()
}

/// The character an X11 keysym types, for Latin-1 and Unicode keysyms.
pub(crate) fn keysym_char(keysym: u32) -> Option<char> {
    match keysym {
        0x20..=0x7e | 0xa0..=0xff => char::from_u32(keysym),
        0x0100_0100..=0x0110_ffff => char::from_u32(keysym - 0x0100_0000),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::sym_for_group;

    #[test]
    fn groups_pick_their_own_level_one_symbol() {
        // us,de on the Z key: group 1 types z, group 2 types y.
        let syms = [b'z' as u32, b'Z' as u32, b'y' as u32, b'Y' as u32];
        assert_eq!(sym_for_group(2, 2, &syms, 0), Some(u32::from(b'z')));
        assert_eq!(sym_for_group(2, 2, &syms, 1), Some(u32::from(b'y')));
    }

    #[test]
    fn out_of_range_groups_wrap_clamp_or_redirect() {
        let syms = [1, 0, 2, 0];
        // Two groups, active group 3 (index 2): wrap -> 0, clamp -> 1.
        assert_eq!(sym_for_group(0x02, 2, &syms, 2), Some(1));
        assert_eq!(sym_for_group(0x42, 2, &syms, 2), Some(2));
        // Redirect to group index 1.
        assert_eq!(sym_for_group(0x92, 2, &syms, 3), Some(2));
        // A key with one group types the same in every group.
        assert_eq!(sym_for_group(0x01, 2, &syms, 1), Some(1));
        assert_eq!(sym_for_group(0x00, 2, &syms, 0), None);
    }
}
