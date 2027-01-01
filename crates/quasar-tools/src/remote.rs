//! The remote-control API.
//!
//! Line-delimited JSON over a local TCP socket (and optionally stdin and
//! stdout). Each request is one JSON object with a `cmd` and an optional
//! `id` that is echoed back. Each response is one line:
//! `{"id":..,"ok":true,"result":..}` or `{"id":..,"ok":false,"error":".."}`.
//!
//! | `cmd` | Fields | Result |
//! |---|---|---|
//! | `ping` | | `"pong"` |
//! | `exec` | `line` | array of command outputs |
//! | `get` | `name` | cvar value |
//! | `set` | `name`, `value` | `null` |
//! | `cvars` | | object of cvar values |
//! | `commands` | | array of command names |
//! | `tick` | | `{tick, time, frozen}` |
//! | `freeze` / `unfreeze` | | `null` |
//! | `states` | | the kinds of state the game has: `[{kind, now, all}]` |
//! | `state` | `set`, `push` or `leave`: a name | `null`; the state changes before the next tick |
//! | `step` | `ticks` | `{tick}`, sent after the ticks ran |
//! | `input` | `events` | `null`; plays the game from the next frame on |
//! | `entities` | | `{count}` (game entities, not resources or observers) |
//! | `query` | `name`, `args` | whatever the registered query returns |
//! | `quit` | `code` | `null`; the app exits after this frame |
//!
//! `input` events are [`quasar_input::InputCommand`] lines, such as
//! `"press KeyD"`, `"tap Space"`, `"click Left"` or `"cursor 640 360"`; they
//! reach the game's [`Input`] next to whatever its window reports (see
//! [`VirtualInput`]).
//!
//! Requests are handled at the start of a frame (in the `Input` schedule),
//! so the world is never observed mid-tick. Bind to `127.0.0.1` only: the
//! API has no authentication. A connection that sends a line which is not a
//! JSON object is closed, so a web page cannot reach the game by posting to
//! its address.

use crate::console::{ConsoleCommands, execute, flush_cvar_changes};
use crate::cvars::Cvars;
use quasar_ecs::states::{self, Ask, StateKinds};
use quasar_runtime::prelude::*;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A registered query: receives the request's `args` and returns JSON.
pub type RemoteQueryFn = Arc<dyn Fn(&mut World, &Value) -> Result<Value, String> + Send + Sync>;

struct Request {
    message: Value,
    reply: Sender<String>,
}

/// Reads one line as a request; an error is the answer to send instead.
fn parse(line: &str) -> Result<Value, String> {
    match serde_json::from_str(line) {
        Ok(message @ Value::Object(_)) => Ok(message),
        Ok(_) => Err("a request is a JSON object"),
        Err(_) => Err("invalid JSON"),
    }
    .map_err(|e| answer(&Value::Null, Err(e.into())))
}

/// The remote-control endpoint (a resource).
#[derive(Resource)]
pub struct RemoteControl {
    rx: Mutex<Receiver<Request>>,
    tx: Sender<Request>,
    local_addr: Option<SocketAddr>,
    pending_steps: Vec<(u64, Value, Sender<String>)>,
    queries: BTreeMap<String, RemoteQueryFn>,
}

impl Default for RemoteControl {
    fn default() -> Self {
        let (tx, rx) = channel();
        Self {
            rx: Mutex::new(rx),
            tx,
            local_addr: None,
            pending_steps: Vec::new(),
            queries: BTreeMap::new(),
        }
    }
}

impl RemoteControl {
    /// The socket address actually bound (useful with port 0).
    pub fn local_addr(&self) -> Option<SocketAddr> {
        self.local_addr
    }

    /// Starts listening on `addr` (for example `127.0.0.1:7777`).
    pub fn listen(&mut self, addr: &str) -> std::io::Result<SocketAddr> {
        let listener = TcpListener::bind(addr)?;
        let local = listener.local_addr()?;
        self.local_addr = Some(local);
        let tx = self.tx.clone();
        std::thread::Builder::new()
            .name("quasar-remote".into())
            .spawn(move || {
                for stream in listener.incoming().flatten() {
                    let tx = tx.clone();
                    std::thread::spawn(move || {
                        let Ok(mut writer) = stream.try_clone() else {
                            return;
                        };
                        for line in BufReader::new(stream).lines() {
                            let Ok(line) = line else { break };
                            if line.trim().is_empty() {
                                continue;
                            }
                            let message = match parse(&line) {
                                Ok(message) => message,
                                Err(answer) => {
                                    let _ = writeln!(writer, "{answer}");
                                    return;
                                }
                            };
                            let (reply, wait) = channel();
                            if tx.send(Request { message, reply }).is_err() {
                                return;
                            }
                            let Ok(answer) = wait.recv() else { return };
                            if writeln!(writer, "{answer}").is_err() {
                                return;
                            }
                        }
                    });
                }
            })?;
        Ok(local)
    }

    /// Serves requests from stdin, answering on stdout.
    pub fn serve_stdio(&self) {
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let stdin = std::io::stdin();
            for line in stdin.lock().lines() {
                let Ok(line) = line else { break };
                let answer = match parse(&line) {
                    Ok(message) => {
                        let (reply, wait) = channel();
                        if tx.send(Request { message, reply }).is_err() {
                            return;
                        }
                        let Ok(answer) = wait.recv() else { return };
                        answer
                    }
                    Err(answer) => answer,
                };
                let mut out = std::io::stdout().lock();
                let _ = writeln!(out, "{answer}");
                let _ = out.flush();
            }
        });
    }

    /// Handles one request line synchronously against `world` (the same
    /// handling the socket uses; `step` answers immediately with the target
    /// tick instead of waiting). Useful for in-process tools and tests.
    pub fn handle_now(world: &mut World, line: &str) -> String {
        let message = match parse(line) {
            Ok(message) => message,
            Err(answer) => return answer,
        };
        let (reply, wait) = channel();
        handle(world, Request { message, reply }, true);
        wait.recv().unwrap_or_default()
    }
}

fn answer(id: &Value, result: Result<Value, String>) -> String {
    match result {
        Ok(r) => json!({"id": id, "ok": true, "result": r}).to_string(),
        Err(e) => json!({"id": id, "ok": false, "error": e}).to_string(),
    }
}

fn handle(world: &mut World, request: Request, immediate_steps: bool) {
    let msg = request.message;
    let id = msg.get("id").cloned().unwrap_or(Value::Null);
    let cmd = msg.get("cmd").and_then(Value::as_str).unwrap_or("");
    let str_field = |k: &str| msg.get(k).and_then(Value::as_str).map(str::to_owned);
    let result: Result<Value, String> = match cmd {
        "ping" => Ok("pong".into()),
        "exec" => match str_field("line") {
            Some(line) => Ok(execute(world, &line)
                .into_iter()
                .map(|o| match o {
                    Ok(t) => json!({"ok": true, "text": t}),
                    Err(e) => json!({"ok": false, "error": e}),
                })
                .collect()),
            None => Err("exec needs 'line'".into()),
        },
        "get" => {
            let name = str_field("name").unwrap_or_default();
            world
                .get_resource::<Cvars>()
                .and_then(|c| c.get(&name))
                .map(|c| c.value.to_json())
                .ok_or_else(|| format!("unknown cvar '{name}'"))
        }
        "set" => {
            let name = str_field("name").unwrap_or_default();
            let value = match msg.get("value") {
                Some(Value::String(s)) => s.clone(),
                Some(Value::Bool(b)) => b.to_string(),
                Some(v) => v.to_string(),
                None => String::new(),
            };
            let result = match world.get_resource_mut::<Cvars>() {
                Some(mut cvars) => cvars.set(&name, &value).map_err(|e| e.to_string()),
                None => Err(format!("unknown cvar '{name}'")),
            };
            flush_cvar_changes(world);
            result.map(|()| Value::Null)
        }
        "cvars" => Ok(world.get_resource::<Cvars>().map_or(json!({}), |c| {
            Value::Object(
                c.iter()
                    .map(|(n, v)| (n.to_owned(), v.value.to_json()))
                    .collect(),
            )
        })),
        "commands" => Ok(world
            .get_resource::<ConsoleCommands>()
            .map_or(json!([]), |c| {
                c.list().map(|(n, _)| Value::from(n)).collect()
            })),
        "tick" => {
            let c = world.resource::<Clock>();
            Ok(
                json!({"tick": c.tick(), "time": c.elapsed().as_secs_f64(), "frozen": c.is_frozen()}),
            )
        }
        "freeze" => {
            world.resource_mut::<Clock>().freeze();
            Ok(Value::Null)
        }
        "unfreeze" => {
            world.resource_mut::<Clock>().unfreeze();
            Ok(Value::Null)
        }
        "states" => {
            let kinds = world.get_resource::<StateKinds>().cloned();
            let kinds = kinds.unwrap_or_default();
            Ok(kinds
                .iter()
                .map(|k| json!({"kind": kinds.name_of(k), "now": k.now(world), "all": k.all}))
                .collect())
        }
        "state" => [
            ("set", Ask::Set),
            ("push", Ask::Push),
            ("leave", Ask::Leave),
        ]
        .into_iter()
        .find_map(|(key, how)| Some((str_field(key)?, how)))
        .ok_or_else(|| "state needs 'set', 'push' or 'leave'".to_owned())
        .and_then(|(name, how)| states::ask(world, &name, how))
        .map(|()| Value::Null),
        "step" => {
            let n = msg.get("ticks").and_then(Value::as_u64).unwrap_or(1);
            let mut clock = world.resource_mut::<Clock>();
            let target = clock.tick() + n;
            clock.step(n);
            if immediate_steps {
                Ok(json!({"tick": target}))
            } else {
                world.resource_mut::<RemoteControl>().pending_steps.push((
                    target,
                    id,
                    request.reply,
                ));
                return;
            }
        }
        "input" => serde_json::from_value::<Vec<quasar_input::InputCommand>>(
            msg.get("events").cloned().unwrap_or(Value::Null),
        )
        .map_err(|e| format!("input needs 'events', a list of input lines: {e}"))
        .map(|events| {
            world.init_resource::<VirtualInput>();
            let mut input = world.resource_mut::<VirtualInput>();
            for event in &events {
                input.apply(event);
            }
            Value::Null
        }),
        "entities" => {
            // Game entities only: resources and observers are entities too.
            let mut q = world.query_filtered::<(), (
                Without<quasar_ecs::resource::IsResource>,
                Without<quasar_ecs::observer::Observer>,
            )>();
            Ok(json!({"count": q.iter(world).count()}))
        }
        "query" => {
            let name = str_field("name").unwrap_or_default();
            let args = msg.get("args").cloned().unwrap_or(Value::Null);
            let q = world
                .get_resource::<RemoteControl>()
                .and_then(|r| r.queries.get(&name).cloned());
            match q {
                Some(q) => q(world, &args),
                None => Err(format!("unknown query '{name}'")),
            }
        }
        "quit" => {
            let code = msg.get("code").and_then(Value::as_i64).unwrap_or(0);
            world.resource_mut::<AppExit>().request(code as i32);
            Ok(Value::Null)
        }
        other => Err(format!("unknown cmd '{other}'")),
    };
    let quits = cmd == "quit" && !immediate_steps;
    let _ = request.reply.send(answer(&id, result));
    if quits {
        // The app may be gone in a moment, and the answer with it. Its thread
        // lets go of the channel once it is written.
        let since = Instant::now();
        while since.elapsed() < Duration::from_secs(1) && request.reply.send(String::new()).is_ok()
        {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

/// Handles queued requests and answers finished steps (`Input` schedule).
pub fn serve_requests(world: &mut World) {
    let tick = world.resource::<Clock>().tick();
    {
        let mut remote = world.resource_mut::<RemoteControl>();
        let (done, waiting): (Vec<_>, Vec<_>) = std::mem::take(&mut remote.pending_steps)
            .into_iter()
            .partition(|(target, _, _)| *target <= tick);
        remote.pending_steps = waiting;
        for (_, id, reply) in done {
            let _ = reply.send(answer(&id, Ok(json!({"tick": tick}))));
        }
    }
    loop {
        let request = {
            let remote = world.resource::<RemoteControl>();
            let rx = remote.rx.lock().expect("remote queue");
            rx.try_recv().ok()
        };
        let Some(request) = request else { break };
        handle(world, request, false);
    }
}

/// Starts the remote-control API.
#[derive(Clone, Debug, Default)]
pub struct RemoteControlPlugin {
    /// Address to listen on, for example `127.0.0.1:7777` (`None`: no socket).
    pub listen: Option<String>,
    /// Also serve stdin/stdout.
    pub stdio: bool,
}

impl Plugin for RemoteControlPlugin {
    fn build(&self, app: &mut App) {
        // Plugins added earlier may have registered queries already.
        app.add_plugins(crate::ToolsPlugin)
            .init_resource::<RemoteControl>()
            .add_systems(InputSchedule, serve_requests);
        let mut remote = app.world_mut().resource_mut::<RemoteControl>();
        if let Some(addr) = &self.listen {
            remote
                .listen(addr)
                .unwrap_or_else(|e| panic!("remote control cannot listen on {addr}: {e}"));
        }
        if self.stdio {
            remote.serve_stdio();
        }
    }
}

/// Registration of remote queries on [`App`].
pub trait RemoteExt {
    /// Registers a query answered by `f` (for example an entity inspector).
    fn add_remote_query(
        &mut self,
        name: &str,
        f: impl Fn(&mut World, &Value) -> Result<Value, String> + Send + Sync + 'static,
    ) -> &mut Self;
}

impl RemoteExt for App {
    fn add_remote_query(
        &mut self,
        name: &str,
        f: impl Fn(&mut World, &Value) -> Result<Value, String> + Send + Sync + 'static,
    ) -> &mut Self {
        self.init_resource::<RemoteControl>();
        self.world_mut()
            .resource_mut::<RemoteControl>()
            .queries
            .insert(name.to_owned(), Arc::new(f));
        self
    }
}
