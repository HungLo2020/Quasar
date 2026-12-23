//! Play mode: the game that runs in the editor or beside it.
use super::{Editor, LogEntry};
use crate::action::EditorAction;
use crate::command::EditCommand;
use crate::state::{PlayMode, PlayView};
use quasar_input::InputCommand;
use quasar_scene::Scene;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// Runs the game for play mode (see `crate::play`).
pub trait PlayHost: Send {
    /// Builds a play world from `scene` and starts it.
    fn start(&mut self, scene: &Scene) -> Result<(), String>;
    /// Freezes or unfreezes the play world's clock.
    fn set_paused(&mut self, paused: bool) -> Result<(), String>;
    /// Whether the game is still being built or started (play already
    /// counts as on, and `advance` finishes the start).
    fn starting(&self) -> bool {
        false
    }
    /// Runs `ticks` ticks now (paused play).
    fn step(&mut self, ticks: u64) -> Result<(), String>;
    /// Advances real time by `seconds` (called by the window or the
    /// headless loop every frame while playing). An error means the game
    /// ended (it quit, or crashed) and why; the editor then stops play.
    fn advance(&mut self, seconds: f64) -> Result<(), String>;
    /// Ticks the play world has run.
    fn tick(&self) -> u64;
    /// The play world written back as a scene (for `stop` with `keep`).
    fn capture(&mut self) -> Result<Scene, String>;
    /// Drops the play world.
    fn stop(&mut self);
    /// Live component values of a scene node in the play world.
    fn inspect(&mut self, id: &str) -> Option<BTreeMap<String, Value>>;
    /// Asks the running game something, as a remote query of that name does
    /// (`quasar-tools`).
    fn query(&mut self, name: &str, args: &Value) -> Result<Value, String> {
        let _ = args;
        Err(format!("this game does not answer '{name}'"))
    }
    /// The states of the running game, by kind.
    fn states(&mut self) -> Vec<PlayStates> {
        Vec::new()
    }
    /// Changes a state of the running game, by name.
    fn change_state(&mut self, name: &str, how: StateChange) -> Result<(), String> {
        let _ = how;
        Err(format!("this game has no state '{name}'"))
    }
    /// The name of the level to show in the running game's frames instead of
    /// that of its camera; an empty one is the main level.
    fn show_level(&mut self, level: Option<&str>) {
        let _ = level;
    }
    /// Player input for the game's next frame.
    fn input(&mut self, commands: &[InputCommand]) -> Result<(), String> {
        let _ = commands;
        Err("this game takes no input from the editor".into())
    }
    /// The viewport the game is shown in: its size in pixels, the scale
    /// of the interface around it, and whether the person plays in it.
    fn set_view(&mut self, size: (u32, u32), scale: f64, focused: bool) {
        let _ = (size, scale, focused);
    }
    /// The game asked for the mouse (hidden and locked, for mouse look).
    fn wants_mouse(&self) -> bool {
        false
    }
    /// The viewport can show the game's own frames
    /// ([`crate::PlayView::Game`]).
    fn draws(&self) -> bool {
        false
    }
    /// Whether the editor has a window: without one, a game played as its
    /// own process opens none either.
    fn set_windowed(&mut self, windowed: bool) {
        let _ = windowed;
    }
}

/// One kind of state of a running game.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlayStates {
    /// The name of its type, such as `Screen`.
    pub kind: String,
    /// The states the game is in, the lowest first.
    pub now: Vec<String>,
    /// All it could be in.
    pub all: Vec<String>,
}

/// How [`PlayHost::change_state`] changes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StateChange {
    /// It is the only one from now on.
    Set,
    /// It comes on top of the others.
    Push,
    /// It ends, with all on top of it.
    Leave,
}

/// Edit commands that copy every component value that differs between
/// `from` (the edited scene) and `to` (the play world written back), for
/// nodes in both.
pub fn keep_commands(from: &Scene, to: &Scene) -> Vec<EditCommand> {
    let mut out = Vec::new();
    for node in &from.nodes {
        let Some(other) = to.node(&node.id) else {
            continue;
        };
        for (component, value) in &other.components {
            if node.components.get(component) != Some(value)
                && node.components.contains_key(component)
            {
                out.push(EditCommand::SetComponent {
                    id: node.id.clone(),
                    component: component.clone(),
                    value: value.clone(),
                });
            }
        }
    }
    out
}

impl Editor {
    pub(super) fn play_action(&mut self, action: EditorAction) -> Result<Value, String> {
        use EditorAction as A;
        match action {
            A::Play { process } => {
                match self.state.play.mode {
                    PlayMode::Playing => {}
                    PlayMode::Paused => {
                        self.play_host_mut()?.set_paused(false)?;
                    }
                    PlayMode::Stopped => {
                        self.play_error = None;
                        self.state.play.process = process;
                        #[cfg(any(feature = "voxel", feature = "terrain"))]
                        {
                            self.play_copies = crate::tools::play::PlayCopies::of(self)?;
                        }
                        // Borrow the scene and the host apart (no copy of
                        // the scene: large scenes enter play faster).
                        let host = if process {
                            self.process_play.as_mut()
                        } else {
                            self.play.as_mut()
                        };
                        let scene = self.session.scene();
                        #[cfg(any(feature = "voxel", feature = "terrain"))]
                        let scene = self.play_copies.as_ref().map_or(scene, |c| &c.scene);
                        let started = match host {
                            Some(host) => host.start(scene),
                            None => self.play_host_mut().map(|_| ()),
                        };
                        if let Err(e) = started {
                            self.state.play.process = false;
                            return Err(e);
                        }
                        self.state.play.tick = 0;
                    }
                }
                self.state.play.mode = PlayMode::Playing;
                self.play_starting = self.play_host().is_some_and(|p| p.starting());
                // Whoever pressed Play wants to play.
                self.state.play.focused = !self.state.play.process;
                self.refresh_live();
                self.bump()
            }
            A::Pause {} => {
                if self.state.play.mode == PlayMode::Stopped {
                    return Err("not playing".into());
                }
                let host = self.play_host_mut()?;
                host.set_paused(true)?;
                let tick = host.tick();
                self.state.play.mode = PlayMode::Paused;
                self.state.play.focused = false;
                self.state.play.tick = tick;
                self.refresh_live();
                self.bump()
            }
            A::Step { ticks } => {
                if self.state.play.mode == PlayMode::Stopped {
                    #[cfg(any(feature = "voxel", feature = "terrain"))]
                    {
                        self.play_copies = crate::tools::play::PlayCopies::of(self)?;
                    }
                    let scene = self.scene().clone();
                    #[cfg(any(feature = "voxel", feature = "terrain"))]
                    let scene = self.play_copies.as_ref().map_or(scene, |c| c.scene.clone());
                    self.play_host_mut()?.start(&scene)?;
                    self.state.play.tick = 0;
                }
                let host = self.play_host_mut()?;
                host.set_paused(true)?;
                let stepped = host.step(ticks);
                let tick = host.tick();
                if let Err(e) = stepped {
                    return Err(self.play_ended(e));
                }
                self.state.play.mode = PlayMode::Paused;
                self.state.play.focused = false;
                self.state.play.tick = tick;
                self.refresh_live();
                self.revision += 1;
                Ok(json!({"tick": tick}))
            }
            A::Stop { keep } => {
                if self.state.play.mode == PlayMode::Stopped {
                    return Ok(Value::Null);
                }
                let host = self.play_host_mut()?;
                #[cfg_attr(not(any(feature = "voxel", feature = "terrain")), allow(unused_mut))]
                let mut captured = if keep { Some(host.capture()?) } else { None };
                host.stop();
                self.state.play = self.state.play.stopped();
                self.live = None;
                self.play_states.clear();
                self.scene_epoch += 1;
                self.revision += 1;
                #[cfg(any(feature = "voxel", feature = "terrain"))]
                if let (Some(copies), Some(scene)) = (self.play_copies.take(), &mut captured) {
                    copies.restore(scene);
                }
                match captured {
                    Some(scene) => {
                        let commands = keep_commands(self.scene(), &scene);
                        let n = commands.len();
                        self.edit(commands)?;
                        Ok(json!({"kept": n}))
                    }
                    None => Ok(Value::Null),
                }
            }
            A::PlayView { view } => {
                self.state.play.view = view;
                self.show_play_level();
                self.bump()
            }
            A::PlayFocus { focused } => {
                if focused && self.state.play.mode == PlayMode::Stopped {
                    return Err("not playing".into());
                }
                self.state.play.focused = focused;
                self.bump()
            }
            A::PlayState { set, push, leave } => {
                if self.state.play.mode == PlayMode::Stopped {
                    return Err("not playing".into());
                }
                let asked = [
                    (set, StateChange::Set),
                    (push, StateChange::Push),
                    (leave, StateChange::Leave),
                ];
                let mut asked = asked.into_iter().filter_map(|(n, how)| Some((n?, how)));
                let first = asked.next();
                if asked.next().is_some() {
                    return Err("one of set, push and leave at a time".into());
                }
                if let Some((name, how)) = first {
                    self.play_host_mut()?.change_state(&name, how)?;
                }
                self.refresh_live();
                self.revision += 1;
                Ok(json!(self.play_states))
            }
            A::PlayInput { events } => {
                if self.state.play.mode == PlayMode::Stopped {
                    return Err("not playing".into());
                }
                self.play_host_mut()?.input(&events)?;
                Ok(Value::Null)
            }
            _ => Err("not an action of play mode".into()),
        }
    }

    /// Gives the editor a way to run the game (play mode).
    pub fn set_play_host(&mut self, host: Option<Box<dyn PlayHost>>) {
        self.play = host;
    }

    /// The host for separate-process play (`play` with `process`).
    pub fn set_process_play_host(&mut self, host: Option<Box<dyn PlayHost>>) {
        self.process_play = host;
        self.set_windowed(self.windowed);
    }

    /// The play host in use (in-process, or the separate process while
    /// playing with `process`), if one is set.
    pub fn play_host(&mut self) -> Option<&mut (dyn PlayHost + 'static)> {
        if self.state.play.process {
            self.process_play.as_deref_mut()
        } else {
            self.play.as_deref_mut()
        }
    }

    fn play_host_mut(&mut self) -> Result<&mut Box<dyn PlayHost>, String> {
        if self.state.play.process {
            return self
                .process_play
                .as_mut()
                .ok_or_else(|| "separate-process play needs `play_command` in quasar.toml".into());
        }
        self.play.as_mut().ok_or_else(|| {
            "play mode needs the game: run the project's own editor (quasar_editor::run), or play with process=true".into()
        })
    }

    /// Advances play mode by `seconds` of real time (the window and the
    /// headless loop call this every frame). An error means the game ended
    /// by itself (it quit, or crashed): play mode is stopped, the edited
    /// scene is as it was, and [`Self::play_error`] says why.
    pub fn advance(&mut self, seconds: f64) -> Result<(), String> {
        if self.state.play.mode == PlayMode::Playing
            && let Some(play) = self.play_host()
        {
            if let Err(e) = play.advance(seconds) {
                return Err(self.play_ended(e));
            }
            let tick = play.tick();
            let starting = play.starting();
            if tick != self.state.play.tick || starting != self.play_starting {
                self.state.play.tick = tick;
                self.play_starting = starting;
                self.refresh_live();
            }
        }
        Ok(())
    }

    /// Ends play because the game did, and records why.
    fn play_ended(&mut self, why: String) -> String {
        if let Some(host) = self.play_host() {
            host.stop();
        }
        self.state.play = self.state.play.stopped();
        self.live = None;
        self.play_states.clear();
        self.scene_epoch += 1;
        self.revision += 1;
        self.log.push(LogEntry {
            seq: self.log.len() as u64 + 1,
            action: "play".into(),
            args: Value::Null,
            ok: false,
            error: Some(why.clone()),
        });
        self.play_error = Some(why.clone());
        why
    }

    /// Why the last play ended by itself (the game quit or crashed); `None`
    /// when it was stopped, or since play was started again.
    pub fn play_error(&self) -> Option<&str> {
        self.play_error.as_deref()
    }

    /// The states of the running game, by kind.
    pub fn play_states(&self) -> &[PlayStates] {
        &self.play_states
    }

    /// Whether play was started but the game is still being built or
    /// started (play in a separate process).
    pub fn play_starting(&self) -> bool {
        self.state.play.mode != PlayMode::Stopped && self.play_starting
    }

    /// Whether the viewport shows the running game's own frames.
    pub fn shows_game(&self) -> bool {
        let play = &self.state.play;
        play.mode != PlayMode::Stopped
            && !play.process
            && play.view == PlayView::Game
            && self.play.as_ref().is_some_and(|p| p.draws())
    }

    /// Whether a person works in this editor's window.
    pub fn is_windowed(&self) -> bool {
        self.windowed
    }

    /// Tells the editor it has a window (see [`PlayHost::set_windowed`]).
    pub fn set_windowed(&mut self, windowed: bool) {
        self.windowed = windowed;
        if let Some(host) = self.process_play.as_mut() {
            host.set_windowed(windowed);
        }
    }

    /// The play world as a scene, while playing or paused (refreshed every
    /// tick): what the viewport and inspector show in play mode.
    pub fn live_scene(&self) -> Option<&Scene> {
        self.live.as_ref()
    }

    fn refresh_live(&mut self) {
        self.scene_epoch += 1;
        self.live = match (self.state.play.mode, self.play_host()) {
            (PlayMode::Stopped, _) | (_, None) => None,
            (_, Some(play)) => play.capture().ok(),
        };
        self.play_states = match (self.state.play.mode, self.play_host()) {
            (PlayMode::Stopped, _) | (_, None) => Vec::new(),
            (_, Some(play)) => play.states(),
        };
        self.show_play_level();
        #[cfg(any(feature = "voxel", feature = "terrain"))]
        if let (Some(copies), Some(live)) = (&self.play_copies, &mut self.live) {
            copies.restore(live);
        }
    }

    /// Tells the running game which level the scene view looks at.
    pub(super) fn show_play_level(&mut self) {
        let play = self.state.play;
        if play.mode == PlayMode::Stopped {
            return;
        }
        let level = (play.view == PlayView::Scene).then(|| {
            let scene = self.live.as_ref().unwrap_or(self.session.scene());
            let levels = crate::view::levels(scene).into_iter();
            let shown = self.state.level.as_deref();
            let mut shown = levels.filter(|(id, _)| Some(*id) == shown);
            shown.next().map_or(String::new(), |(_, name)| name.into())
        });
        if let Some(host) = self.play_host() {
            host.show_level(level.as_deref());
        }
    }

    /// Asks the running game ([`PlayHost::query`]).
    pub fn ask_play(&mut self, name: &str, args: &Value) -> Result<Value, String> {
        self.play_host_mut()?.query(name, args)
    }

    /// The selected node's live component values while playing.
    pub fn live_components(&mut self, id: &str) -> Option<BTreeMap<String, Value>> {
        if self.state.play.mode == PlayMode::Stopped {
            return None;
        }
        self.play_host()?.inspect(id)
    }
}
