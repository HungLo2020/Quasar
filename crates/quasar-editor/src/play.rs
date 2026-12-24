//! Play mode inside the editor: the game's own plugin runs a play world
//! built from the edited scene.
//!
//! [`GamePlay`] is the [`PlayHost`] a project's editor uses
//! ([`crate::run`]): on `play` it builds a fresh `quasar-runtime` [`App`]
//! with the game's plugin, instantiates the scene into its world and runs
//! it in the editor's frames; `pause` freezes the play world's clock,
//! `step` runs exact ticks, and `stop` drops the world, so the edited
//! scene is never touched (unless `stop` is asked to keep values). The edit
//! world is the scene document itself: no game system ever runs on it.
//!
//! The play world has what a windowed game has: an `Input` that the
//! viewport (and the `play.input` action) feeds, a `WindowSize` of the
//! viewport's size, and window requests such as mouse capture. A system
//! that panics ends play with its message; the editor goes on.
use crate::editor::{PlayHost, PlayStates, StateChange};
use quasar_components::level::{InLevel, Level, ViewedLevel};
use quasar_ecs::prelude::*;
use quasar_input::InputCommand;
#[cfg(feature = "gui")]
use quasar_runtime::DeviceEvents;
use quasar_runtime::{
    App, Clock, VirtualInput, WindowRequests, WindowState, init_window_resources,
};
use quasar_scene::ecs::SceneId;
use quasar_scene::{AssetFiles, Scene};
use quasar_tools::RemoteControl;
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

/// Builds the game's app (its plugin added, nothing spawned).
pub type AppFactory = Arc<dyn Fn() -> App + Send + Sync>;

/// The latest frame the running game extracted for its renderer, on its
/// way from [`GamePlay`] to the viewport
/// ([`crate::scene_view::GameViewport`]).
#[cfg(feature = "gui")]
#[derive(Clone, Default)]
pub struct PlayFrame(Arc<std::sync::Mutex<Option<quasar_render_graph::OwnedSnapshot>>>);

#[cfg(feature = "gui")]
impl PlayFrame {
    /// The frame, while the game runs and draws.
    pub fn lock(&self) -> std::sync::MutexGuard<'_, Option<quasar_render_graph::OwnedSnapshot>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// See the module docs.
pub struct GamePlay {
    make: AppFactory,
    assets: PathBuf,
    app: Option<App>,
    size: (u32, u32),
    scale: f64,
    focused: bool,
    #[cfg(feature = "gui")]
    frame: Option<PlayFrame>,
}

/// What a panic said.
fn panic_text(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| payload.downcast_ref::<&str>().copied())
        .unwrap_or("no message")
        .to_owned()
}

/// Runs game code: a panic in it becomes an error.
fn guarded<T>(f: impl FnOnce() -> T) -> Result<T, String> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f))
        .map_err(|p| format!("the game crashed: {}", panic_text(&*p)))
}

impl GamePlay {
    /// Play mode with apps from `make`, resolving prefabs and asset
    /// references under `assets`.
    pub fn new(make: AppFactory, assets: impl Into<PathBuf>) -> Self {
        Self {
            make,
            assets: assets.into(),
            app: None,
            size: (1280, 720),
            scale: 1.0,
            focused: false,
            #[cfg(feature = "gui")]
            frame: None,
        }
    }

    /// Hands every frame the game extracts to `frame`, for the viewport.
    #[cfg(feature = "gui")]
    pub fn with_frame(mut self, frame: PlayFrame) -> Self {
        self.frame = Some(frame);
        self
    }

    /// The play world's app, while playing (for tools and tests).
    pub fn app(&mut self) -> Option<&mut App> {
        self.app.as_mut()
    }

    fn running(&mut self) -> Result<&mut App, String> {
        self.app.as_mut().ok_or_else(|| "not playing".to_owned())
    }

    /// Runs `f` on the app. If the game panics, its world is dropped and
    /// the panic's message returned.
    fn with_app<T>(&mut self, f: impl FnOnce(&mut App) -> T) -> Result<T, String> {
        let app = self.running()?;
        let result = guarded(|| f(app));
        if result.is_err() {
            self.discard();
        }
        result
    }

    /// Drops the world without running the game's `Shutdown`.
    fn discard(&mut self) {
        if let Some(app) = self.app.take() {
            let _ = guarded(|| drop(app));
        }
        #[cfg(feature = "gui")]
        if let Some(frame) = &self.frame {
            *frame.lock() = None;
        }
    }

    /// Handles a line of remote control.
    fn call(&mut self, mut request: Value) -> Result<Value, String> {
        request["id"] = 0.into();
        let request = request.to_string();
        let answer = self.with_app(|app| RemoteControl::handle_now(app.world_mut(), &request))?;
        result_of(serde_json::from_str(&answer).map_err(|e| e.to_string())?)
    }

    fn window_state(&self) -> (quasar_runtime::WindowSize, bool) {
        let size = quasar_runtime::WindowSize {
            width: self.size.0,
            height: self.size.1,
            scale_factor: self.scale,
        };
        (size, self.focused)
    }

    /// One frame of the game, as `run_windowed` runs it. What the game
    /// draws goes to the viewport instead of a window.
    fn frame(&mut self, elapsed: Duration) -> Result<(), String> {
        let (size, focused) = self.window_state();
        #[cfg(feature = "gui")]
        let drawn = self.frame.clone();
        self.with_app(|app| {
            let world = app.world_mut();
            world.insert_resource(size);
            let mut state = world.resource_mut::<WindowState>();
            state.focus_changed = (state.focused != focused).then_some(focused);
            state.focused = focused;
            // Without a window (the command line) nobody sees or hears it.
            #[cfg(feature = "gui")]
            {
                state.drawable = drawn.is_some();
            }
            VirtualInput::fill(world);
            #[cfg(feature = "gui")]
            {
                use quasar_render_graph::runtime::{Extracted, RenderSetup};
                if let Some(drawn) = &drawn
                    && world.contains_resource::<RenderSetup>()
                {
                    world.insert_resource(Extracted::default());
                    app.begin_frame(elapsed);
                    app.end_frame_without_render();
                    if let Some(mut extracted) = app.world_mut().get_resource_mut::<Extracted>() {
                        *drawn.lock() = Some(std::mem::take(&mut extracted.0));
                    }
                } else {
                    app.frame(elapsed);
                }
            }
            #[cfg(not(feature = "gui"))]
            app.frame(elapsed);
            #[cfg(feature = "gui")]
            {
                app.world_mut().resource_mut::<DeviceEvents>().0.clear();
            }
            let requests = std::mem::take(&mut *app.world_mut().resource_mut::<WindowRequests>());
            if let Some(capture) = requests.cursor_capture {
                app.world_mut()
                    .resource_mut::<WindowState>()
                    .cursor_captured = capture;
            }
        })
    }
}

/// The line of remote control that changes a state.
fn state_request(name: &str, how: StateChange) -> Value {
    let how = match how {
        StateChange::Set => "set",
        StateChange::Push => "push",
        StateChange::Leave => "leave",
    };
    serde_json::json!({"cmd": "state", how: name})
}

impl PlayHost for GamePlay {
    fn start(&mut self, scene: &Scene) -> Result<(), String> {
        self.stop();
        let (make, assets) = (self.make.clone(), AssetFiles::folder(self.assets.clone()));
        let app = guarded(|| {
            let mut app = make();
            init_window_resources(&mut app);
            app.init_resource::<VirtualInput>();
            quasar_scene::ecs::instantiate(app.world_mut(), scene, &assets)
                .map_err(|e| format!("play: {e}"))?;
            Ok::<_, String>(app)
        })??;
        self.app = Some(app);
        self.focused = true;
        // Startup systems run on the first frame; no tick is due yet.
        self.frame(Duration::ZERO)
    }

    fn set_paused(&mut self, paused: bool) -> Result<(), String> {
        let app = self.running()?;
        let mut clock = app.world_mut().resource_mut::<Clock>();
        if paused {
            clock.freeze();
        } else {
            clock.unfreeze();
        }
        Ok(())
    }

    fn step(&mut self, ticks: u64) -> Result<(), String> {
        let app = self.running()?;
        let target = app.world().resource::<Clock>().tick() + ticks;
        app.world_mut().resource_mut::<Clock>().step(ticks);
        // A frame runs a bounded number of ticks; keep going until done.
        for _ in 0..ticks.saturating_mul(2) + 8 {
            if self.running()?.world().resource::<Clock>().tick() >= target {
                break;
            }
            self.frame(Duration::ZERO)?;
        }
        let tick = self.running()?.world().resource::<Clock>().tick();
        if tick < target {
            return Err(format!("stepped to tick {tick}, wanted {target}"));
        }
        Ok(())
    }

    fn advance(&mut self, seconds: f64) -> Result<(), String> {
        self.frame(Duration::from_secs_f64(seconds.clamp(0.0, 0.25)))?;
        let app = self.running()?;
        match (app.exit_requested(), app.exit_error()) {
            (None, _) => Ok(()),
            (_, Some(error)) => Err(format!("the game stopped: {error}")),
            (Some(0), _) => Err("the game quit".into()),
            (Some(code), _) => Err(format!("the game quit with code {code}")),
        }
    }

    fn tick(&self) -> u64 {
        self.app
            .as_ref()
            .map_or(0, |a| a.world().resource::<Clock>().tick())
    }

    fn capture(&mut self) -> Result<Scene, String> {
        self.with_app(|app| quasar_scene::ecs::capture(app.world_mut(), "play"))
    }

    fn query(&mut self, name: &str, args: &Value) -> Result<Value, String> {
        self.call(serde_json::json!({"cmd": "query", "name": name, "args": args}))
    }

    fn states(&mut self) -> Vec<PlayStates> {
        let states = self.call(serde_json::json!({"cmd": "states"})).ok();
        let states = states.and_then(|v| serde_json::from_value(v).ok());
        states.unwrap_or_default()
    }

    fn change_state(&mut self, name: &str, how: StateChange) -> Result<(), String> {
        self.call(state_request(name, how))?;
        // Also while the game is paused, when it has no frames.
        self.frame(Duration::ZERO)
    }

    fn show_level(&mut self, level: Option<&str>) {
        let Ok(app) = self.running() else { return };
        let world = app.world_mut();
        let mut all = world.query::<(Entity, &Level)>();
        let found = level.map(|name| {
            let found = all.iter(world).find(|(_, l)| l.name == name);
            found.map_or(InLevel::MAIN, |(e, _)| InLevel::new(e))
        });
        if let Some(mut viewed) = world.get_resource_mut::<ViewedLevel>()
            && viewed.instead != found
        {
            viewed.instead = found;
            // Its picture, also while the game is paused.
            let _ = self.frame(Duration::ZERO);
        }
    }

    fn stop(&mut self) {
        if self.app.is_some() {
            if let Err(e) = self.with_app(App::shutdown) {
                eprintln!("play: while stopping, {e}");
            }
            self.discard();
        }
    }

    fn input(&mut self, commands: &[InputCommand]) -> Result<(), String> {
        let mut input = self
            .running()?
            .world_mut()
            .get_resource_or_init::<VirtualInput>();
        for command in commands {
            input.apply(command);
        }
        // Mouse look is often read from the raw events.
        #[cfg(feature = "gui")]
        for command in commands {
            if let InputCommand::Motion(x, y) = command {
                use quasar_window::winit::event::DeviceEvent;
                let event = DeviceEvent::MouseMotion { delta: (*x, *y) };
                let world = self.running()?.world_mut();
                world.resource_mut::<DeviceEvents>().0.push(event);
            }
        }
        Ok(())
    }

    fn set_view(&mut self, size: (u32, u32), scale: f64, focused: bool) {
        self.size = (size.0.max(1), size.1.max(1));
        self.scale = scale;
        self.focused = focused;
    }

    fn wants_mouse(&self) -> bool {
        self.app
            .as_ref()
            .and_then(|a| a.world().get_resource::<WindowState>())
            .is_some_and(|s| s.cursor_captured)
    }

    #[cfg(feature = "gui")]
    fn draws(&self) -> bool {
        self.frame.as_ref().is_some_and(|f| f.lock().is_some())
    }

    fn inspect(&mut self, id: &str) -> Option<BTreeMap<String, Value>> {
        let app = self.app.as_mut()?;
        let path = id.replace('~', "/");
        let world = app.world_mut();
        let mut q = world.query::<(Entity, &SceneId)>();
        let entity = q.iter(world).find(|(_, s)| s.0 == path).map(|(e, _)| e)?;
        let mut out = quasar_reflect::reflect_entity(world, entity);
        out.append(&mut quasar_reflect::reflect_states(world, entity));
        out.remove("SceneId");
        out.remove("Name");
        Some(out)
    }
}

/// Play mode in a separate process: the project's game binary, launched
/// with the scene and a remote-control address, and driven over
/// `quasar-tools` remote control (`freeze`, `unfreeze`, `step`, `tick`, and
/// the `scene.capture` / `scene.inspect` queries of
/// `quasar_scene::remote::SceneRemotePlugin`). A crash or a long hitch in
/// the game never takes the editor down, and the game runs exactly as it
/// ships.
///
/// The game opens its own window when the editor has one, and the editor
/// stays usable while the command builds and starts it
/// ([`PlayHost::starting`]). Otherwise it is started with
/// `QUASAR_HEADLESS=1` in its environment, which asks it to run without a
/// window, and `play` returns once it runs.
///
/// `command` is the program and its arguments; `{scene}` is replaced by the
/// path of a scene file holding the edited scene and `{addr}` by the
/// address the game must serve remote control on. In `quasar.toml`:
///
/// ```toml
/// play_command = ["cargo", "run", "-p", "mygame", "--", "--scene", "{scene}", "--remote", "{addr}"]
/// ```
pub struct ProcessPlay {
    command: Vec<String>,
    dir: PathBuf,
    child: Option<std::process::Child>,
    conn: Option<Connection>,
    scene_file: Option<PathBuf>,
    tick: u64,
    /// How long to wait for the game to start serving (it may be built
    /// first).
    pub connect_timeout: Duration,
    watch: Vec<PathBuf>,
    stamp: Option<std::time::SystemTime>,
    checked: Option<std::time::Instant>,
    scene: Option<Scene>,
    reloads: u64,
    windowed: bool,
    /// The command was started, but the game does not answer yet.
    starting: Option<Starting>,
}

/// A game being built and started.
struct Starting {
    addr: String,
    since: std::time::Instant,
    /// Pause it as soon as it runs.
    paused: bool,
}

/// How long the game may take to answer a question about its state before
/// it counts as hung (a frame of it, usually).
const ANSWER_TIMEOUT: Duration = Duration::from_secs(10);

/// The newest modification time of the files under `paths` (at most
/// 20,000 files are looked at).
pub fn newest_change(paths: &[PathBuf]) -> Option<std::time::SystemTime> {
    let mut newest = None;
    let mut stack: Vec<PathBuf> = paths.to_vec();
    let mut seen = 0;
    while let Some(p) = stack.pop() {
        seen += 1;
        if seen > 20_000 {
            break;
        }
        let Ok(meta) = std::fs::metadata(&p) else {
            continue;
        };
        if meta.is_dir() {
            if let Ok(entries) = std::fs::read_dir(&p) {
                stack.extend(entries.flatten().map(|e| e.path()));
            }
        } else if let Ok(t) = meta.modified() {
            newest = newest.max(Some(t));
        }
    }
    newest
}

struct Connection {
    reader: std::io::BufReader<std::net::TcpStream>,
    writer: std::net::TcpStream,
    next: u64,
    /// The answer being read, also when only a part came in time.
    line: Vec<u8>,
}

/// The result in an answer of a game's remote control.
fn result_of(mut v: Value) -> Result<Value, String> {
    if v["ok"] == Value::Bool(true) {
        Ok(v["result"].take())
    } else {
        Err(v["error"].as_str().unwrap_or("request failed").to_owned())
    }
}

impl Connection {
    /// Reaches the game at `addr`. `None` if it doesn't answer: until it
    /// serves its port, something else can be there for a moment.
    fn to(addr: &str) -> Option<Self> {
        let stream = std::net::TcpStream::connect(addr).ok()?;
        let _ = stream.set_nodelay(true);
        let mut conn = Self {
            writer: stream.try_clone().ok()?,
            reader: std::io::BufReader::new(stream),
            next: 0,
            line: Vec::new(),
        };
        conn.call(serde_json::json!({"cmd": "tick"})).ok()?;
        Some(conn)
    }

    fn call(&mut self, mut msg: Value) -> Result<Value, String> {
        use std::io::Write;
        // Steps may take as long as they need; anything else is one frame.
        let timeout = match msg["cmd"].as_str() {
            Some("step") => None,
            Some("quit") => Some(Duration::from_secs(2)),
            _ => Some(ANSWER_TIMEOUT),
        };
        let _ = self.writer.set_read_timeout(timeout);
        self.next += 1;
        msg["id"] = Value::from(self.next);
        let line = msg.to_string() + "\n";
        self.writer
            .write_all(line.as_bytes())
            .map_err(|e| format!("play process: {e}"))?;
        // An answer to an earlier call that timed out can still come first.
        loop {
            let answer = self.answer()?;
            if answer["id"].as_u64() == Some(self.next) {
                return result_of(answer).map_err(|e| format!("play process: {e}"));
            }
        }
    }

    fn answer(&mut self) -> Result<Value, String> {
        use std::io::BufRead;
        self.reader
            .read_until(b'\n', &mut self.line)
            .map_err(|e| match e.kind() {
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut => format!(
                    "the game stopped answering for {} seconds",
                    ANSWER_TIMEOUT.as_secs()
                ),
                _ => format!("play process: {e}"),
            })?;
        let line = std::mem::take(&mut self.line);
        if line.is_empty() {
            return Err("the play process closed the connection".into());
        }
        serde_json::from_slice(&line).map_err(|e| format!("play process: {e}"))
    }

    fn query(&mut self, name: &str, args: Value) -> Result<Value, String> {
        self.call(serde_json::json!({"cmd": "query", "name": name, "args": args}))
    }
}

impl ProcessPlay {
    /// Runs `command` in `dir` (the project folder) for each play session.
    pub fn new(command: Vec<String>, dir: impl Into<PathBuf>) -> Self {
        Self {
            command,
            dir: dir.into(),
            child: None,
            conn: None,
            scene_file: None,
            tick: 0,
            connect_timeout: Duration::from_secs(600),
            watch: Vec::new(),
            stamp: None,
            checked: None,
            scene: None,
            reloads: 0,
            windowed: false,
            starting: None,
        }
    }

    /// Restarts play (running the play command again, which rebuilds the
    /// game) when a file under `paths` changes: hot reload of game code,
    /// keeping the editor and the edited scene.
    pub fn with_watch(mut self, paths: Vec<PathBuf>) -> Self {
        self.watch = paths;
        self
    }

    /// How many times play restarted for changed code.
    pub fn reloads(&self) -> u64 {
        self.reloads
    }

    /// Restarts the game if watched files changed (checked at most twice a
    /// second). Returns whether it restarted.
    fn reload_if_changed(&mut self) -> Result<bool, String> {
        if self.watch.is_empty() || self.child.is_none() {
            return Ok(false);
        }
        if self
            .checked
            .is_some_and(|t| t.elapsed() < Duration::from_millis(500))
        {
            return Ok(false);
        }
        self.checked = Some(std::time::Instant::now());
        let now = newest_change(&self.watch);
        if now <= self.stamp {
            return Ok(false);
        }
        let Some(scene) = self.scene.clone() else {
            return Ok(false);
        };
        self.start(&scene)?;
        self.reloads += 1;
        Ok(true)
    }

    /// How the game ended, if it did (its window was closed, it crashed).
    fn ended(&mut self) -> Option<String> {
        let child = self.child.as_mut()?;
        // The connection closes a moment before the process is gone.
        for _ in 0..20 {
            if let Ok(Some(status)) = child.try_wait() {
                return Some(if status.success() {
                    "the game quit".into()
                } else {
                    format!(
                        "the game crashed ({status}); its output is in the terminal the editor runs in"
                    )
                });
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        None
    }

    fn conn(&mut self) -> Result<&mut Connection, String> {
        let why = if self.starting.is_some() {
            "the game is still being built or started"
        } else {
            "not playing"
        };
        self.conn.as_mut().ok_or_else(|| why.to_owned())
    }

    /// Tries once to reach the game being started. `Ok(false)`: not yet.
    fn try_connect(&mut self) -> Result<bool, String> {
        let Some(starting) = &self.starting else {
            return Ok(self.conn.is_some());
        };
        if let Some(child) = self.child.as_mut()
            && let Ok(Some(status)) = child.try_wait()
        {
            return Err(format!(
                "the game did not build or start ({status}): Code > Check lists build errors, and its output is in the terminal the editor runs in"
            ));
        }
        let Some(conn) = Connection::to(&starting.addr) else {
            if starting.since.elapsed() > self.connect_timeout {
                return Err(format!("the game did not serve {} in time", starting.addr));
            }
            return Ok(false);
        };
        self.conn = Some(conn);
        let paused = self.starting.take().is_some_and(|s| s.paused);
        if paused {
            self.set_paused(true)?;
        }
        Ok(true)
    }
}

impl PlayHost for ProcessPlay {
    fn start(&mut self, scene: &Scene) -> Result<(), String> {
        self.stop();
        self.scene = Some(scene.clone());
        self.stamp = newest_change(&self.watch);
        self.checked = Some(std::time::Instant::now());
        let (program, args) = self.command.split_first().ok_or("play_command is empty")?;
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .and_then(|l| l.local_addr())
            .map_err(|e| e.to_string())?
            .port();
        let addr = format!("127.0.0.1:{port}");
        let file = std::env::temp_dir().join(format!(
            "quasar-play-{}-{port}.scene.json",
            std::process::id()
        ));
        std::fs::write(&file, scene.to_text()).map_err(|e| format!("{}: {e}", file.display()))?;
        let fill = |a: &String| {
            a.replace("{scene}", &file.display().to_string())
                .replace("{addr}", &addr)
        };
        let mut command = std::process::Command::new(fill(program));
        if !self.windowed {
            command.env("QUASAR_HEADLESS", "1");
        }
        let child = command
            .args(args.iter().map(fill))
            .current_dir(&self.dir)
            .stdin(std::process::Stdio::null())
            // The editor's own output can be a protocol.
            .stdout(std::io::stderr())
            .spawn()
            .map_err(|e| format!("{program}: {e}"))?;
        self.child = Some(child);
        self.scene_file = Some(file);
        self.tick = 0;
        self.starting = Some(Starting {
            addr,
            since: std::time::Instant::now(),
            paused: false,
        });
        // A window goes on; `advance` finishes the start.
        while !self.windowed {
            match self.try_connect() {
                Ok(true) => return self.advance(0.0),
                Ok(false) => std::thread::sleep(Duration::from_millis(50)),
                Err(e) => {
                    self.stop();
                    return Err(e);
                }
            }
        }
        Ok(())
    }

    fn starting(&self) -> bool {
        self.starting.is_some()
    }

    fn set_paused(&mut self, paused: bool) -> Result<(), String> {
        if let Some(starting) = &mut self.starting {
            starting.paused = paused;
            return Ok(());
        }
        let cmd = if paused { "freeze" } else { "unfreeze" };
        self.conn()?.call(serde_json::json!({ "cmd": cmd }))?;
        self.advance(0.0)
    }

    fn step(&mut self, ticks: u64) -> Result<(), String> {
        let r = self
            .conn()?
            .call(serde_json::json!({"cmd": "step", "ticks": ticks}))?;
        self.tick = r["tick"].as_u64().unwrap_or(self.tick);
        Ok(())
    }

    fn advance(&mut self, _seconds: f64) -> Result<(), String> {
        self.reload_if_changed()?;
        if !self.try_connect()? {
            return Ok(());
        }
        // The game keeps its own time; read where it is.
        let r = match self.conn()?.call(serde_json::json!({"cmd": "tick"})) {
            Ok(r) => r,
            Err(e) => return Err(self.ended().unwrap_or(e)),
        };
        self.tick = r["tick"].as_u64().unwrap_or(self.tick);
        Ok(())
    }

    fn tick(&self) -> u64 {
        self.tick
    }

    fn query(&mut self, name: &str, args: &Value) -> Result<Value, String> {
        self.conn()?.query(name, args.clone())
    }

    fn states(&mut self) -> Vec<PlayStates> {
        let conn = self.conn().ok();
        let states = conn.and_then(|c| c.call(serde_json::json!({"cmd": "states"})).ok());
        let states = states.and_then(|v| serde_json::from_value(v).ok());
        states.unwrap_or_default()
    }

    fn change_state(&mut self, name: &str, how: StateChange) -> Result<(), String> {
        self.conn()?.call(state_request(name, how)).map(|_| ())
    }

    fn capture(&mut self) -> Result<Scene, String> {
        if self.starting.is_some() {
            return self.scene.clone().ok_or_else(|| "not playing".into());
        }
        let v = self.conn()?.query("scene.capture", Value::Null)?;
        serde_json::from_value(v).map_err(|e| format!("play process scene: {e}"))
    }

    fn stop(&mut self) {
        self.starting = None;
        // A game that answers gets to shut down; a build or a hung game is
        // stopped at once.
        let quits = self
            .conn
            .take()
            .is_some_and(|mut conn| conn.call(serde_json::json!({"cmd": "quit"})).is_ok());
        if let Some(mut child) = self.child.take() {
            let start = std::time::Instant::now();
            while quits && start.elapsed() < Duration::from_secs(5) {
                if let Ok(Some(_)) = child.try_wait() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Some(file) = self.scene_file.take() {
            let _ = std::fs::remove_file(file);
        }
    }

    fn inspect(&mut self, id: &str) -> Option<BTreeMap<String, Value>> {
        let v = self
            .conn()
            .ok()?
            .query("scene.inspect", serde_json::json!({ "id": id }))
            .ok()?;
        serde_json::from_value(v).ok()
    }

    fn input(&mut self, commands: &[InputCommand]) -> Result<(), String> {
        self.conn()?
            .call(serde_json::json!({"cmd": "input", "events": commands}))
            .map(|_| ())
    }

    fn set_windowed(&mut self, windowed: bool) {
        self.windowed = windowed;
    }
}

impl Drop for ProcessPlay {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};

    #[test]
    fn something_else_at_the_port_is_not_taken_for_the_game() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap().to_string();
        let game = std::thread::spawn(move || {
            drop(listener.accept().unwrap());
            let (mut out, _) = listener.accept().unwrap();
            for line in BufReader::new(out.try_clone().unwrap()).lines() {
                let asked: Value = serde_json::from_str(&line.unwrap()).unwrap();
                let result = serde_json::json!({"tick": 3});
                let answer = serde_json::json!({"id": asked["id"], "ok": true, "result": result});
                writeln!(out, "{answer}").unwrap();
            }
        });
        let mut play = ProcessPlay::new(vec!["game".into()], ".");
        play.starting = Some(Starting {
            addr,
            since: std::time::Instant::now(),
            paused: false,
        });
        assert_eq!(play.try_connect(), Ok(false));
        assert!(play.starting());
        assert_eq!(play.try_connect(), Ok(true));
        play.advance(0.0).unwrap();
        assert_eq!(play.tick(), 3);
        drop(play);
        game.join().unwrap();
    }

    #[test]
    fn a_late_answer_is_not_taken_for_the_next() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let game = std::thread::spawn(move || {
            let (mut out, _) = listener.accept().unwrap();
            let mut asked = BufReader::new(out.try_clone().unwrap());
            let mut line = String::new();
            asked.read_line(&mut line).unwrap();
            let asked: Value = serde_json::from_str(&line).unwrap();
            let answer = |id: &Value, of: &str| {
                serde_json::json!({"id": id, "ok": true, "result": of}).to_string() + "\n"
            };
            let late = answer(&Value::from(0), "late");
            let text = late + &answer(&asked["id"], "right");
            out.write_all(text.as_bytes()).unwrap();
        });
        let writer = std::net::TcpStream::connect(addr).unwrap();
        let mut conn = Connection {
            reader: BufReader::new(writer.try_clone().unwrap()),
            writer,
            next: 0,
            line: Vec::new(),
        };
        let tick = serde_json::json!({"cmd": "tick"});
        assert_eq!(conn.call(tick).unwrap(), "right");
        game.join().unwrap();
    }
}
