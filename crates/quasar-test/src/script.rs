//! Scripted input.
//!
//! A script is plain text, one event per line, applied at the start of the
//! given frame (1-based, as in [`FrameTime`](quasar_runtime::FrameTime)):
//!
//! ```text
//! # comments and blank lines are ignored
//! 1 press W
//! 40 release W
//! 41 click Left          # press and release a mouse button this frame
//! 42 cursor 640 360
//! 43 text hello
//! 50 exit 0              # request exit with code 0
//! ```
//!
//! Keys use `quasar-input`'s key names (`KeyW`, `Space`, `ArrowUp`, ...);
//! single letters and digits are shorthand (`W`, `5`).

use quasar_input::{InputState, Key, MouseButton};
use quasar_runtime::prelude::*;
use std::fmt;

/// One scripted event.
#[derive(Clone, Debug, PartialEq)]
pub enum ScriptEvent {
    /// Key down.
    Press(Key),
    /// Key up.
    Release(Key),
    /// Key down and up in the same frame.
    Tap(Key),
    /// Mouse button down.
    MouseDown(MouseButton),
    /// Mouse button up.
    MouseUp(MouseButton),
    /// Mouse button down and up in the same frame.
    Click(MouseButton),
    /// Cursor position in physical pixels.
    Cursor(f64, f64),
    /// Committed text.
    Text(String),
    /// Request exit.
    Exit(i32),
}

/// A parsed script: events sorted by frame (stable within a frame).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct InputScript {
    events: Vec<(u64, ScriptEvent)>,
}

/// A script line that failed to parse.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScriptError {
    /// 1-based line number.
    pub line: usize,
    /// What was wrong.
    pub message: String,
}

impl fmt::Display for ScriptError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "script line {}: {}", self.line, self.message)
    }
}

impl std::error::Error for ScriptError {}

/// A key name: `quasar-input`'s W3C code names (`KeyW`, `Space`,
/// `ArrowUp`), plus single letters and digits as shorthand (`W`, `5`).
fn parse_key(name: &str) -> Option<Key> {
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
        "Left" => MouseButton::Left,
        "Right" => MouseButton::Right,
        "Middle" => MouseButton::Middle,
        "Back" => MouseButton::Back,
        "Forward" => MouseButton::Forward,
        _ => return None,
    })
}

impl InputScript {
    /// Parses a script.
    pub fn parse(text: &str) -> Result<Self, ScriptError> {
        let mut events = Vec::new();
        for (i, raw) in text.lines().enumerate() {
            let line = raw.split('#').next().unwrap_or("").trim();
            if line.is_empty() {
                continue;
            }
            let err = |message: &str| ScriptError {
                line: i + 1,
                message: message.to_owned(),
            };
            let mut words = line.splitn(3, char::is_whitespace);
            let frame: u64 = words
                .next()
                .and_then(|w| w.parse().ok())
                .ok_or_else(|| err("expected a frame number"))?;
            let verb = words.next().ok_or_else(|| err("expected an event"))?;
            let rest = words.next().unwrap_or("").trim();
            let key = || parse_key(rest).ok_or_else(|| err(&format!("unknown key '{rest}'")));
            let button =
                || mouse(rest).ok_or_else(|| err(&format!("unknown mouse button '{rest}'")));
            let event = match verb {
                "press" => ScriptEvent::Press(key()?),
                "release" => ScriptEvent::Release(key()?),
                "tap" => ScriptEvent::Tap(key()?),
                "mousedown" => ScriptEvent::MouseDown(button()?),
                "mouseup" => ScriptEvent::MouseUp(button()?),
                "click" => ScriptEvent::Click(button()?),
                "cursor" => {
                    let mut xy = rest.split_whitespace().map(str::parse::<f64>);
                    match (xy.next(), xy.next()) {
                        (Some(Ok(x)), Some(Ok(y))) => ScriptEvent::Cursor(x, y),
                        _ => return Err(err("cursor needs x and y")),
                    }
                }
                "text" => ScriptEvent::Text(rest.to_owned()),
                "exit" => ScriptEvent::Exit(rest.parse().map_err(|_| err("exit needs a code"))?),
                other => return Err(err(&format!("unknown event '{other}'"))),
            };
            if frame == 0 {
                return Err(err("frames start at 1"));
            }
            events.push((frame, event));
        }
        events.sort_by_key(|(frame, _)| *frame);
        Ok(Self { events })
    }

    /// Adds an event (kept sorted, after existing events of the same frame).
    pub fn push(&mut self, frame: u64, event: ScriptEvent) {
        let at = self.events.partition_point(|(f, _)| *f <= frame);
        self.events.insert(at, (frame, event));
    }

    /// Events in order.
    pub fn events(&self) -> &[(u64, ScriptEvent)] {
        &self.events
    }

    /// The last frame with an event.
    pub fn last_frame(&self) -> u64 {
        self.events.last().map_or(0, |(f, _)| *f)
    }
}

/// The running script and its input state (a resource).
#[derive(Resource, Debug, Default)]
pub struct ScriptedInput {
    script: InputScript,
    next: usize,
    state: InputState,
}

impl ScriptedInput {
    /// Runs `script` from the next frame.
    pub fn new(script: InputScript) -> Self {
        Self {
            script,
            next: 0,
            state: InputState::default(),
        }
    }

    /// Whether every event has been applied.
    pub fn finished(&self) -> bool {
        self.next >= self.script.events.len()
    }

    /// The input state the script drives (bindings can be set on it).
    pub fn state_mut(&mut self) -> &mut InputState {
        &mut self.state
    }
}

fn apply_script(
    mut scripted: ResMut<ScriptedInput>,
    mut input: ResMut<Input>,
    time: Res<FrameTime>,
    mut exit: ResMut<AppExit>,
) {
    let scripted = &mut *scripted;
    let mut releases = Vec::new();
    while let Some((frame, event)) = scripted.script.events.get(scripted.next) {
        if *frame > time.frame {
            break;
        }
        scripted.next += 1;
        let state = &mut scripted.state;
        match event {
            ScriptEvent::Press(k) => state.key(*k, true),
            ScriptEvent::Release(k) => state.key(*k, false),
            ScriptEvent::Tap(k) => {
                state.key(*k, true);
                releases.push(ScriptEvent::Release(*k));
            }
            ScriptEvent::MouseDown(b) => state.mouse_button(*b, true),
            ScriptEvent::MouseUp(b) => state.mouse_button(*b, false),
            ScriptEvent::Click(b) => {
                state.mouse_button(*b, true);
                releases.push(ScriptEvent::MouseUp(*b));
            }
            ScriptEvent::Cursor(x, y) => state.cursor_moved(*x, *y),
            ScriptEvent::Text(t) => state.commit_text(t),
            ScriptEvent::Exit(code) => exit.request(*code),
        }
    }
    scripted.state.capture_frame(&mut input.0, time.frame);
    scripted.state.consume_edges();
    for event in releases {
        match event {
            ScriptEvent::Release(k) => scripted.state.key(k, false),
            ScriptEvent::MouseUp(b) => scripted.state.mouse_button(b, false),
            _ => {}
        }
    }
}

/// Drives the app's [`Input`] resource from a script at the start of every
/// frame (replacing window input).
pub struct ScriptedInputPlugin(pub InputScript);

impl Plugin for ScriptedInputPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Input>()
            .insert_resource(ScriptedInput::new(self.0.clone()))
            .add_systems(InputSchedule, apply_script);
    }
}
