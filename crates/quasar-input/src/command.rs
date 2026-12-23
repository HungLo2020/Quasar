//! Input written as text: one [`InputCommand`] per line, for scripts,
//! command lines and remote control.
use crate::{GamepadAxis, GamepadButton, InputState, Key, MouseButton};
use serde::de::IntoDeserializer;
use serde::{Deserialize, Serialize};
use std::fmt;
use std::path::PathBuf;
use std::str::FromStr;

/// One thing a player does, as a short line of text.
///
/// | Line | Meaning |
/// |---|---|
/// | `press KeyW` / `release KeyW` | a key goes down / up |
/// | `tap Space` | down and up again |
/// | `repeat KeyA` | the key auto-repeats (text editing) |
/// | `mousedown Left` / `mouseup Left` | a mouse button goes down / up |
/// | `click Left` | down and up again |
/// | `cursor 640 360` / `cursorleave` | the pointer, in window pixels |
/// | `motion 4 -2` | relative mouse motion (mouse look) |
/// | `scroll 0 1` | the wheel, in lines |
/// | `text hello` | typed text: everything after the first space |
/// | `padpress south` / `padrelease south` | a gamepad button |
/// | `padaxis left_stick_x 0.5` | a gamepad stick or trigger |
/// | `hoverfile /a.txt` / `filesleave` | a file dragged over the window / out of it |
/// | `dropfile /a.txt` | a file let go at the pointer |
/// | `releaseall` | lets go of everything |
///
/// Keys use [`Key::from_name`]'s names; single letters and digits are
/// shorthand (`press W`, `tap 5`). In JSON a command is that line as a
/// string.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
#[non_exhaustive]
pub enum InputCommand {
    /// Key down.
    Press(Key),
    /// Key up.
    Release(Key),
    /// Key down, then up.
    Tap(Key),
    /// Key auto-repeat.
    Repeat(Key),
    /// Mouse button down.
    MouseDown(MouseButton),
    /// Mouse button up.
    MouseUp(MouseButton),
    /// Mouse button down, then up.
    Click(MouseButton),
    /// Pointer position in physical window pixels.
    Cursor(f64, f64),
    /// The pointer left the window.
    CursorLeave,
    /// Relative mouse motion.
    Motion(f64, f64),
    /// Wheel scrolling in lines.
    Scroll(f64, f64),
    /// Committed text.
    Text(String),
    /// Gamepad button down.
    PadPress(GamepadButton),
    /// Gamepad button up.
    PadRelease(GamepadButton),
    /// Gamepad stick or trigger position.
    PadAxis(GamepadAxis, f32),
    /// A dragged file is over the window.
    HoverFile(PathBuf),
    /// The dragged files left the window.
    FilesLeave,
    /// A dragged file is let go at the pointer.
    DropFile(PathBuf),
    /// Releases every held key, button and axis.
    ReleaseAll,
}

/// A line that is no [`InputCommand`], and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InputCommandError(pub String);

impl fmt::Display for InputCommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for InputCommandError {}

fn key(name: &str) -> Option<Key> {
    Key::from_name(name).or_else(|| {
        let mut chars = name.chars();
        match (chars.next(), chars.next()) {
            (Some(c), None) if c.is_ascii_alphabetic() => {
                Key::from_name(&format!("Key{}", c.to_ascii_uppercase()))
            }
            (Some(c), None) if c.is_ascii_digit() => Key::from_name(&format!("Digit{c}")),
            _ => None,
        }
    })
}

fn mouse(name: &str) -> Option<MouseButton> {
    Some(match name {
        "Left" | "left" => MouseButton::Left,
        "Right" | "right" => MouseButton::Right,
        "Middle" | "middle" => MouseButton::Middle,
        "Back" | "back" => MouseButton::Back,
        "Forward" | "forward" => MouseButton::Forward,
        other => MouseButton::Other(other.parse().ok()?),
    })
}

fn mouse_name(button: MouseButton) -> String {
    match button {
        MouseButton::Other(n) => n.to_string(),
        named => format!("{named:?}"),
    }
}

/// A unit enum variant by its serde name.
fn named<'de, T: Deserialize<'de>>(name: &'de str) -> Option<T> {
    let name: serde::de::value::StrDeserializer<'de, serde::de::value::Error> =
        name.into_deserializer();
    T::deserialize(name).ok()
}

/// The serde name of a unit enum variant with `rename_all = "snake_case"`.
fn snake(value: impl fmt::Debug) -> String {
    let mut out = String::new();
    for c in format!("{value:?}").chars() {
        if c.is_ascii_uppercase() && !out.is_empty() {
            out.push('_');
        }
        out.push(c.to_ascii_lowercase());
    }
    out
}

impl FromStr for InputCommand {
    type Err = InputCommandError;

    fn from_str(line: &str) -> Result<Self, Self::Err> {
        let error = |message: String| InputCommandError(message);
        let line = line.trim_start();
        // Typed text keeps the spaces at its ends.
        if let Some(text) = line.strip_prefix("text ") {
            return Ok(Self::Text(text.to_owned()));
        }
        let line = line.trim_end();
        let (verb, rest) = line
            .split_once(char::is_whitespace)
            .map_or((line, ""), |(verb, rest)| (verb, rest.trim()));
        let key = || key(rest).ok_or_else(|| error(format!("unknown key '{rest}'")));
        let button = || mouse(rest).ok_or_else(|| error(format!("unknown mouse button '{rest}'")));
        let pad = || {
            named::<GamepadButton>(rest)
                .ok_or_else(|| error(format!("unknown gamepad button '{rest}'")))
        };
        let pair = || {
            let mut numbers = rest.split_whitespace().map(str::parse::<f64>);
            match (numbers.next(), numbers.next(), numbers.next()) {
                (Some(Ok(x)), Some(Ok(y)), None) if x.is_finite() && y.is_finite() => Ok((x, y)),
                _ => Err(error(format!("{verb} needs x and y"))),
            }
        };
        Ok(match verb {
            "press" => Self::Press(key()?),
            "release" => Self::Release(key()?),
            "tap" => Self::Tap(key()?),
            "repeat" => Self::Repeat(key()?),
            "mousedown" => Self::MouseDown(button()?),
            "mouseup" => Self::MouseUp(button()?),
            "click" => Self::Click(button()?),
            "cursor" => pair().map(|(x, y)| Self::Cursor(x, y))?,
            "cursorleave" => Self::CursorLeave,
            "motion" => pair().map(|(x, y)| Self::Motion(x, y))?,
            "scroll" => pair().map(|(x, y)| Self::Scroll(x, y))?,
            "text" => Self::Text(rest.to_owned()),
            "padpress" => Self::PadPress(pad()?),
            "padrelease" => Self::PadRelease(pad()?),
            "padaxis" => {
                let (axis, value) = rest
                    .split_once(char::is_whitespace)
                    .ok_or_else(|| error("padaxis needs an axis and a value".into()))?;
                Self::PadAxis(
                    named(axis).ok_or_else(|| error(format!("unknown gamepad axis '{axis}'")))?,
                    value
                        .trim()
                        .parse()
                        .ok()
                        .filter(|v: &f32| v.is_finite())
                        .ok_or_else(|| error(format!("'{value}' is not a number")))?,
                )
            }
            "hoverfile" | "dropfile" if rest.is_empty() => {
                return Err(error(format!("{verb} needs a path")));
            }
            "hoverfile" => Self::HoverFile(rest.into()),
            "dropfile" => Self::DropFile(rest.into()),
            "filesleave" => Self::FilesLeave,
            "releaseall" => Self::ReleaseAll,
            other => return Err(error(format!("unknown input '{other}'"))),
        })
    }
}

impl fmt::Display for InputCommand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Press(k) => write!(f, "press {}", k.name()),
            Self::Release(k) => write!(f, "release {}", k.name()),
            Self::Tap(k) => write!(f, "tap {}", k.name()),
            Self::Repeat(k) => write!(f, "repeat {}", k.name()),
            Self::MouseDown(b) => write!(f, "mousedown {}", mouse_name(*b)),
            Self::MouseUp(b) => write!(f, "mouseup {}", mouse_name(*b)),
            Self::Click(b) => write!(f, "click {}", mouse_name(*b)),
            Self::Cursor(x, y) => write!(f, "cursor {x} {y}"),
            Self::CursorLeave => f.write_str("cursorleave"),
            Self::Motion(x, y) => write!(f, "motion {x} {y}"),
            Self::Scroll(x, y) => write!(f, "scroll {x} {y}"),
            Self::Text(text) => write!(f, "text {text}"),
            Self::PadPress(b) => write!(f, "padpress {}", snake(b)),
            Self::PadRelease(b) => write!(f, "padrelease {}", snake(b)),
            Self::PadAxis(a, v) => write!(f, "padaxis {} {v}", snake(a)),
            Self::HoverFile(path) => write!(f, "hoverfile {}", path.display()),
            Self::DropFile(path) => write!(f, "dropfile {}", path.display()),
            Self::FilesLeave => f.write_str("filesleave"),
            Self::ReleaseAll => f.write_str("releaseall"),
        }
    }
}

impl TryFrom<String> for InputCommand {
    type Error = InputCommandError;

    fn try_from(line: String) -> Result<Self, Self::Error> {
        line.parse()
    }
}

impl From<InputCommand> for String {
    fn from(command: InputCommand) -> Self {
        command.to_string()
    }
}

impl InputState {
    /// Applies one command. A [`InputCommand::Tap`] or
    /// [`InputCommand::Click`] only goes down; the returned command lets go
    /// again and is meant to be applied after the frame that saw the press
    /// (after [`Self::consume_edges`]), so code that looks at held keys sees
    /// it too.
    #[must_use = "a tap or click stays held until the returned command is applied"]
    pub fn apply(&mut self, command: &InputCommand) -> Option<InputCommand> {
        match command {
            InputCommand::Press(k) => self.key(*k, true),
            InputCommand::Release(k) => self.key(*k, false),
            InputCommand::Tap(k) => {
                self.key(*k, true);
                return Some(InputCommand::Release(*k));
            }
            InputCommand::Repeat(k) => self.key_event(Some(*k), crate::KeyState::Repeat, None),
            InputCommand::MouseDown(b) => self.mouse_button(*b, true),
            InputCommand::MouseUp(b) => self.mouse_button(*b, false),
            InputCommand::Click(b) => {
                self.mouse_button(*b, true);
                return Some(InputCommand::MouseUp(*b));
            }
            InputCommand::Cursor(x, y) => self.cursor_moved(*x, *y),
            InputCommand::CursorLeave => self.cursor_left(),
            InputCommand::Motion(x, y) => {
                self.relative_motion.0 += x;
                self.relative_motion.1 += y;
            }
            InputCommand::Scroll(x, y) => self.scroll((*x, *y), (0.0, 0.0)),
            InputCommand::Text(text) => self.commit_text(text),
            InputCommand::PadPress(b) => self.gamepad_button(*b, true),
            InputCommand::PadRelease(b) => self.gamepad_button(*b, false),
            InputCommand::PadAxis(axis, value) => self.gamepad_axis(*axis, *value),
            InputCommand::HoverFile(path) => self.hover_file(path),
            InputCommand::DropFile(path) => self.drop_file(path),
            InputCommand::FilesLeave => self.files_left(),
            InputCommand::ReleaseAll => self.release_all(),
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_round_trip() {
        for line in [
            "press KeyW",
            "release Space",
            "tap Digit5",
            "repeat ArrowUp",
            "mousedown Left",
            "mouseup 7",
            "click Right",
            "cursor 640 360.5",
            "cursorleave",
            "motion -4 2",
            "scroll 0 1",
            "text hello  there",
            "text  ",
            "text  hello ",
            "padpress d_pad_up",
            "padrelease south",
            "padaxis left_stick_x -0.5",
            "hoverfile /tmp/a b.txt",
            "dropfile /tmp/a b.txt",
            "filesleave",
            "releaseall",
        ] {
            let command: InputCommand = line.parse().unwrap_or_else(|e| panic!("{line}: {e}"));
            assert_eq!(command.to_string(), line);
            let json = serde_json::to_value(&command).unwrap();
            assert_eq!(json, serde_json::Value::from(line));
            assert_eq!(
                serde_json::from_value::<InputCommand>(json).unwrap(),
                command
            );
        }
        assert_eq!("press w".parse(), Ok(InputCommand::Press(Key::KeyW)));
        assert_eq!("text  ".parse(), Ok(InputCommand::Text(" ".into())));
        assert_eq!("text".parse(), Ok(InputCommand::Text(String::new())));
        assert_eq!("tap 5".parse(), Ok(InputCommand::Tap(Key::Digit5)));
        for bad in [
            "",
            "press",
            "press Nope",
            "cursor 1",
            "padaxis up",
            "dropfile",
            "jump",
        ] {
            assert!(bad.parse::<InputCommand>().is_err(), "{bad}");
        }
    }

    #[test]
    fn taps_are_held_until_let_go() {
        let mut state = InputState::default();
        let up = state.apply(&"tap Space".parse().unwrap()).unwrap();
        assert!(state.pressed(Key::Space) && state.held(Key::Space));
        state.consume_edges();
        assert_eq!(state.apply(&up), None);
        assert!(!state.held(Key::Space) && state.released(Key::Space));
        assert_eq!(state.apply(&InputCommand::Motion(2.0, -1.0)), None);
        assert_eq!(state.relative_motion, (2.0, -1.0));
    }
}
