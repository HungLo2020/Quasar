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
use crate::editor::PlayHost;
use quasar_ecs::prelude::*;
use quasar_runtime::{App, Clock};
use quasar_scene::ecs::SceneId;
use quasar_scene::{DirAssets, Scene};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

/// Builds the game's app (its plugin added, nothing spawned).
pub type AppFactory = Arc<dyn Fn() -> App + Send + Sync>;

/// See the module docs.
pub struct GamePlay {
    make: AppFactory,
    assets: PathBuf,
    app: Option<App>,
}

impl GamePlay {
    /// Play mode with apps from `make`, resolving prefabs and asset
    /// references under `assets`.
    pub fn new(make: AppFactory, assets: impl Into<PathBuf>) -> Self {
        Self {
            make,
            assets: assets.into(),
            app: None,
        }
    }

    /// The play world's app, while playing (for tools and tests).
    pub fn app(&mut self) -> Option<&mut App> {
        self.app.as_mut()
    }

    fn running(&mut self) -> Result<&mut App, String> {
        self.app.as_mut().ok_or_else(|| "not playing".to_owned())
    }
}

impl PlayHost for GamePlay {
    fn start(&mut self, scene: &Scene) -> Result<(), String> {
        self.stop();
        let mut app = (self.make)();
        quasar_scene::ecs::instantiate(app.world_mut(), scene, &DirAssets(self.assets.clone()))
            .map_err(|e| format!("play: {e}"))?;
        // Startup systems run on the first frame; no tick is due yet.
        app.frame(Duration::ZERO);
        self.app = Some(app);
        Ok(())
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
            if app.world().resource::<Clock>().tick() >= target {
                break;
            }
            app.frame(Duration::ZERO);
        }
        let tick = app.world().resource::<Clock>().tick();
        if tick < target {
            return Err(format!("stepped to tick {tick}, wanted {target}"));
        }
        Ok(())
    }

    fn advance(&mut self, seconds: f64) -> Result<(), String> {
        let app = self.running()?;
        app.frame(Duration::from_secs_f64(seconds.clamp(0.0, 0.25)));
        if let Some(code) = app.exit_requested() {
            return Err(format!("the game exited with code {code}"));
        }
        Ok(())
    }

    fn tick(&self) -> u64 {
        self.app
            .as_ref()
            .map_or(0, |a| a.world().resource::<Clock>().tick())
    }

    fn capture(&mut self) -> Result<Scene, String> {
        let app = self.running()?;
        Ok(quasar_scene::ecs::capture(app.world_mut(), "play"))
    }

    fn stop(&mut self) {
        if let Some(mut app) = self.app.take() {
            app.shutdown();
        }
    }

    fn inspect(&mut self, id: &str) -> Option<BTreeMap<String, Value>> {
        let app = self.app.as_mut()?;
        let path = id.replace('~', "/");
        let world = app.world_mut();
        let mut q = world.query::<(Entity, &SceneId)>();
        let entity = q.iter(world).find(|(_, s)| s.0 == path).map(|(e, _)| e)?;
        let mut out = quasar_reflect::reflect_entity(world, entity);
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
}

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
}

impl Connection {
    fn call(&mut self, mut msg: Value) -> Result<Value, String> {
        use std::io::{BufRead, Write};
        self.next += 1;
        msg["id"] = Value::from(self.next);
        let line = msg.to_string() + "\n";
        self.writer
            .write_all(line.as_bytes())
            .map_err(|e| format!("play process: {e}"))?;
        let mut answer = String::new();
        self.reader
            .read_line(&mut answer)
            .map_err(|e| format!("play process: {e}"))?;
        if answer.is_empty() {
            return Err("the play process closed the connection".into());
        }
        let v: Value = serde_json::from_str(&answer).map_err(|e| format!("play process: {e}"))?;
        if v["ok"] == Value::Bool(true) {
            Ok(v["result"].clone())
        } else {
            Err(format!(
                "play process: {}",
                v["error"].as_str().unwrap_or("request failed")
            ))
        }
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

    fn conn(&mut self) -> Result<&mut Connection, String> {
        self.conn.as_mut().ok_or_else(|| "not playing".to_owned())
    }

    fn connect(&mut self, addr: &str) -> Result<Connection, String> {
        let start = std::time::Instant::now();
        loop {
            if let Some(child) = self.child.as_mut()
                && let Ok(Some(status)) = child.try_wait()
            {
                return Err(format!("the game exited before serving ({status})"));
            }
            if let Ok(stream) = std::net::TcpStream::connect(addr) {
                let _ = stream.set_nodelay(true);
                let writer = stream.try_clone().map_err(|e| e.to_string())?;
                return Ok(Connection {
                    reader: std::io::BufReader::new(stream),
                    writer,
                    next: 0,
                });
            }
            if start.elapsed() > self.connect_timeout {
                return Err(format!("the game did not serve {addr} in time"));
            }
            std::thread::sleep(Duration::from_millis(50));
        }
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
        let child = std::process::Command::new(fill(program))
            .args(args.iter().map(fill))
            .current_dir(&self.dir)
            .stdin(std::process::Stdio::null())
            .spawn()
            .map_err(|e| format!("{program}: {e}"))?;
        self.child = Some(child);
        self.scene_file = Some(file);
        match self.connect(&addr) {
            Ok(conn) => self.conn = Some(conn),
            Err(e) => {
                self.stop();
                return Err(e);
            }
        }
        self.tick = 0;
        self.advance(0.0)
    }

    fn set_paused(&mut self, paused: bool) -> Result<(), String> {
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
        // The game keeps its own time; read where it is.
        let r = self.conn()?.call(serde_json::json!({"cmd": "tick"}))?;
        self.tick = r["tick"].as_u64().unwrap_or(self.tick);
        Ok(())
    }

    fn tick(&self) -> u64 {
        self.tick
    }

    fn capture(&mut self) -> Result<Scene, String> {
        let v = self.conn()?.query("scene.capture", Value::Null)?;
        serde_json::from_value(v).map_err(|e| format!("play process scene: {e}"))
    }

    fn stop(&mut self) {
        if let Some(mut conn) = self.conn.take() {
            let _ = conn.call(serde_json::json!({"cmd": "quit"}));
        }
        if let Some(mut child) = self.child.take() {
            let start = std::time::Instant::now();
            while start.elapsed() < Duration::from_secs(5) {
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
}

impl Drop for ProcessPlay {
    fn drop(&mut self) {
        self.stop();
    }
}
