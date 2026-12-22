//! Keys, mouse and pasted text as terminal programs expect them.
use alacritty_terminal::term::TermMode;

/// A key press.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Key<'a> {
    /// `a` to `z`, `0` to `9`, `enter`, `tab`, `backspace`, `escape`, `space`,
    /// `up`, `down`, `left`, `right`, `home`, `end`, `pageup`, `pagedown`,
    /// `insert`, `delete`, `f1` to `f12`, or the sign itself (`/`, `[`).
    pub name: &'a str,
    /// The text it typed with the keyboard's layout.
    pub text: Option<&'a str>,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

/// What the mouse did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointerKind {
    Press,
    Release,
    /// Moved with a button held.
    Drag,
    /// Moved with none held.
    Move,
    /// Turned up by one step.
    WheelUp,
    WheelDown,
}

/// A mouse event over the terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pointer {
    pub kind: PointerKind,
    /// 0 is the left button, 1 the middle one, 2 the right one.
    pub button: u8,
    /// The cell, from 0.
    pub line: usize,
    pub col: usize,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

/// The bytes a key sends, as xterm does; `None` when it sends nothing.
pub(crate) fn encode_key(key: &Key<'_>, app_cursor: bool) -> Option<Vec<u8>> {
    let csi = |s: &str| format!("\x1b[{s}").into_bytes();
    let modifier = 1 + u8::from(key.shift) + 2 * u8::from(key.alt) + 4 * u8::from(key.ctrl);
    let arrow = |c: char| {
        if modifier > 1 {
            csi(&format!("1;{modifier}{c}"))
        } else if app_cursor {
            format!("\x1bO{c}").into_bytes()
        } else {
            csi(&c.to_string())
        }
    };
    let tilde = |n: u8| {
        if modifier > 1 {
            csi(&format!("{n};{modifier}~"))
        } else {
            csi(&format!("{n}~"))
        }
    };
    let function = |c: char| {
        if modifier > 1 {
            csi(&format!("1;{modifier}{c}"))
        } else {
            format!("\x1bO{c}").into_bytes()
        }
    };
    let alt = |byte: u8| {
        if key.alt {
            vec![0x1b, byte]
        } else {
            vec![byte]
        }
    };
    Some(match key.name {
        "enter" => alt(b'\r'),
        "backspace" => alt(if key.ctrl { 0x08 } else { 0x7f }),
        "tab" if key.shift => csi("Z"),
        "tab" => b"\t".to_vec(),
        "escape" => alt(0x1b),
        "up" => arrow('A'),
        "down" => arrow('B'),
        "right" => arrow('C'),
        "left" => arrow('D'),
        "home" => arrow('H'),
        "end" => arrow('F'),
        "insert" => tilde(2),
        "delete" => tilde(3),
        "pageup" => tilde(5),
        "pagedown" => tilde(6),
        "f1" => function('P'),
        "f2" => function('Q'),
        "f3" => function('R'),
        "f4" => function('S'),
        "f5" => tilde(15),
        "f6" => tilde(17),
        "f7" => tilde(18),
        "f8" => tilde(19),
        "f9" => tilde(20),
        "f10" => tilde(21),
        "f11" => tilde(23),
        "f12" => tilde(24),
        "space" if key.ctrl => alt(0),
        name if key.ctrl && name.chars().count() == 1 => {
            let c = name.chars().next()?.to_ascii_lowercase();
            alt(match c {
                'a'..='z' => c as u8 - b'a' + 1,
                '[' | '3' => 0x1b,
                '\\' | '4' => 0x1c,
                ']' | '5' => 0x1d,
                '6' => 0x1e,
                '/' | '7' | '-' => 0x1f,
                ' ' | '2' | '@' => 0,
                _ => return None,
            })
        }
        name => {
            let text = key.text.or((name == "space").then_some(" "))?;
            if text.chars().all(char::is_control) {
                return None;
            }
            let mut out = Vec::new();
            if key.alt {
                out.push(0x1b);
            }
            out.extend_from_slice(text.as_bytes());
            out
        }
    })
}

/// The bytes a mouse event sends to a program that asked for the mouse.
pub(crate) fn encode_pointer(p: &Pointer, mode: TermMode) -> Option<Vec<u8>> {
    let wanted = match p.kind {
        PointerKind::Drag => mode.intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION),
        PointerKind::Move => mode.contains(TermMode::MOUSE_MOTION),
        _ => true,
    };
    if !wanted {
        return None;
    }
    let release = p.kind == PointerKind::Release;
    let mut code = match p.kind {
        PointerKind::WheelUp => 64,
        PointerKind::WheelDown => 65,
        // No button.
        PointerKind::Move => 3 + 32,
        PointerKind::Drag => u32::from(p.button.min(2)) + 32,
        PointerKind::Press | PointerKind::Release => u32::from(p.button.min(2)),
    };
    let sgr = mode.contains(TermMode::SGR_MOUSE);
    if release && !sgr {
        code = 3;
    }
    code += u32::from(p.shift) * 4 + u32::from(p.alt) * 8 + u32::from(p.ctrl) * 16;
    let (x, y) = (p.col as u32 + 1, p.line as u32 + 1);
    if sgr {
        let end = if release { 'm' } else { 'M' };
        return Some(format!("\x1b[<{code};{x};{y}{end}").into_bytes());
    }
    let mut out = b"\x1b[M".to_vec();
    let utf8 = mode.contains(TermMode::UTF8_MOUSE);
    for n in [code, x, y] {
        if utf8 {
            // Two bytes reach column 2015.
            let c = char::from_u32(n.min(2015) + 32)?;
            out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
        } else {
            out.push(n.min(223) as u8 + 32);
        }
    }
    Some(out)
}

/// Pasted text as typed, without control characters that could act as keys.
pub(crate) fn encode_paste(text: &str, bracketed: bool) -> Vec<u8> {
    let mut out = String::with_capacity(text.len() + 12);
    if bracketed {
        out.push_str("\x1b[200~");
    }
    let mut last = ' ';
    for c in text.chars() {
        match c {
            '\n' if last == '\r' => {}
            '\n' | '\r' => out.push('\r'),
            '\t' => out.push('\t'),
            c if c.is_control() => {}
            c => out.push(c),
        }
        last = c;
    }
    if bracketed {
        out.push_str("\x1b[201~");
    }
    out.into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_encoded_like_xterm() {
        let encode = |name: &'static str, ctrl, shift, alt, app| {
            let text = (name.len() == 1).then_some(name);
            let key = Key {
                name,
                text,
                ctrl,
                shift,
                alt,
            };
            encode_key(&key, app).map(|b| String::from_utf8(b).unwrap())
        };
        let plain = |name| encode(name, false, false, false, false).unwrap();
        assert_eq!(plain("enter"), "\r");
        assert_eq!(plain("space"), " ");
        assert_eq!(plain("up"), "\x1b[A");
        assert_eq!(plain("f1"), "\x1bOP");
        assert_eq!(plain("a"), "a");
        assert_eq!(encode("up", false, false, false, true).unwrap(), "\x1bOA");
        assert_eq!(encode("up", true, false, false, true).unwrap(), "\x1b[1;5A");
        assert_eq!(encode("c", true, false, false, false).unwrap(), "\x03");
        assert_eq!(encode("space", true, false, false, false).unwrap(), "\0");
        assert_eq!(encode("b", false, false, true, false).unwrap(), "\x1bb");
        assert_eq!(
            encode("delete", false, true, false, false).unwrap(),
            "\x1b[3;2~"
        );
        assert_eq!(encode("tab", false, true, false, false).unwrap(), "\x1b[Z");
        assert_eq!(encode("shift", false, true, false, false), None);
    }

    #[test]
    fn the_mouse_in_each_encoding() {
        let mut p = Pointer {
            kind: PointerKind::Press,
            button: 0,
            line: 4,
            col: 299,
            ctrl: true,
            shift: false,
            alt: false,
        };
        let click = TermMode::MOUSE_REPORT_CLICK;
        assert_eq!(
            encode_pointer(&p, click | TermMode::SGR_MOUSE).unwrap(),
            b"\x1b[<16;300;5M"
        );
        assert_eq!(
            encode_pointer(&p, click).unwrap(),
            [27, b'[', b'M', 48, 255, 37]
        );
        let wide = encode_pointer(&p, click | TermMode::UTF8_MOUSE).unwrap();
        assert_eq!(String::from_utf8(wide).unwrap(), "\x1b[M0\u{14c}%");
        p.kind = PointerKind::Drag;
        assert_eq!(encode_pointer(&p, click), None);
        assert!(encode_pointer(&p, TermMode::MOUSE_DRAG).is_some());
        p.kind = PointerKind::Release;
        assert_eq!(
            encode_pointer(&p, click | TermMode::SGR_MOUSE).unwrap(),
            b"\x1b[<16;300;5m"
        );
    }

    #[test]
    fn a_paste_cannot_press_keys() {
        assert_eq!(encode_paste("a\r\nb\nc\td", false), b"a\rb\rc\td");
        // Without its escape character the end of the paste is plain text.
        assert_eq!(
            encode_paste("x\x1b[201~\x03rm\r\n", true),
            b"\x1b[200~x[201~rm\r\x1b[201~"
        );
    }
}
