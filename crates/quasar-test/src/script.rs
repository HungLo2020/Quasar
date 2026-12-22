//! Scripted input.
//!
//! A script is plain text, one event per line, applied at the start of the
//! given frame (1-based, as in [`quasar_runtime::FrameTime`]):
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
//! Every event but `exit` is a [`quasar_input::InputCommand`], which lists
//! them all (keys, mouse, wheel, text, gamepad). Keys use `quasar-input`'s
//! key names (`KeyW`, `Space`, `ArrowUp`, ...); single letters and digits
//! are shorthand (`W`, `5`).

use quasar_input::{InputCommand, InputState};
use quasar_runtime::prelude::*;
use std::fmt;

/// One scripted event.
#[derive(Clone, Debug, PartialEq)]
pub enum ScriptEvent {
    /// Player input, in `quasar-input`'s line form.
    Input(InputCommand),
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
            let (frame, event) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
            let frame: u64 = frame.parse().map_err(|_| err("expected a frame number"))?;
            let event = event.trim();
            if event.is_empty() {
                return Err(err("expected an event"));
            }
            let event = match event.split_once(char::is_whitespace) {
                Some(("exit", code)) => {
                    ScriptEvent::Exit(code.trim().parse().map_err(|_| err("exit needs a code"))?)
                }
                _ if event == "exit" => return Err(err("exit needs a code")),
                _ => ScriptEvent::Input(
                    event
                        .parse()
                        .map_err(|e: quasar_input::InputCommandError| err(&e.to_string()))?,
                ),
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
            ScriptEvent::Input(command) => releases.extend(state.apply(command)),
            ScriptEvent::Exit(code) => exit.request(*code),
        }
    }
    scripted.state.capture_frame(&mut input.0, time.frame);
    scripted.state.consume_edges();
    for release in releases {
        let _ = scripted.state.apply(&release);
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
