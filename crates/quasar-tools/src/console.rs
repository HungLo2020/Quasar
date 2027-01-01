//! Console commands.

use crate::cvars::{CvarChanged, Cvars};
use quasar_ecs::states::{self, Ask, StateKinds};
use quasar_runtime::prelude::*;
use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

/// A command's result: text to print, or an error.
pub type CommandOutput = Result<String, String>;

/// A command handler. Receives the arguments after the command name.
pub type CommandFn = Arc<dyn Fn(&mut World, &[String]) -> CommandOutput + Send + Sync>;

/// The command registry (a resource).
#[derive(Resource, Default, Clone)]
pub struct ConsoleCommands {
    commands: BTreeMap<String, (String, CommandFn)>,
}

impl ConsoleCommands {
    /// Registers (or replaces) a command.
    pub fn register(
        &mut self,
        name: &str,
        help: &str,
        f: impl Fn(&mut World, &[String]) -> CommandOutput + Send + Sync + 'static,
    ) {
        self.commands
            .insert(name.to_owned(), (help.to_owned(), Arc::new(f)));
    }

    /// Command names in order with their help.
    pub fn list(&self) -> impl Iterator<Item = (&str, &str)> {
        self.commands
            .iter()
            .map(|(n, (h, _))| (n.as_str(), h.as_str()))
    }

    /// Names (commands and cvars) starting with `prefix`, for completion.
    pub fn complete(&self, cvars: Option<&Cvars>, prefix: &str) -> Vec<String> {
        let mut out: Vec<String> = self
            .commands
            .keys()
            .filter(|n| n.starts_with(prefix))
            .cloned()
            .collect();
        if let Some(cvars) = cvars {
            out.extend(
                cvars
                    .iter()
                    .map(|(n, _)| n)
                    .filter(|n| n.starts_with(prefix))
                    .map(str::to_owned),
            );
        }
        out.sort();
        out.dedup();
        out
    }
}

/// The console (a resource): queued lines and the output log.
#[derive(Resource, Debug, Default)]
pub struct Console {
    queue: VecDeque<String>,
    log: Vec<String>,
}

impl Console {
    /// Queues a line to run at the start of the next frame.
    pub fn exec(&mut self, line: impl Into<String>) {
        self.queue.push_back(line.into());
    }

    /// Output so far (most recent last, at most 1,000 lines kept).
    pub fn log(&self) -> &[String] {
        &self.log
    }

    fn print(&mut self, line: String) {
        self.log.push(line);
        if self.log.len() > 1000 {
            self.log.drain(..self.log.len() - 1000);
        }
    }
}

/// Splits a line into statements (`;`) and words (whitespace, with
/// `"quoted strings"`).
pub fn tokenize(line: &str) -> Vec<Vec<String>> {
    let mut statements = Vec::new();
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quoted = false;
    let mut has_word = false;
    for c in line.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                has_word = true;
            }
            ';' if !quoted => {
                if has_word {
                    words.push(std::mem::take(&mut word));
                    has_word = false;
                }
                if !words.is_empty() {
                    statements.push(std::mem::take(&mut words));
                }
            }
            c if c.is_whitespace() && !quoted => {
                if has_word {
                    words.push(std::mem::take(&mut word));
                    has_word = false;
                }
            }
            c => {
                word.push(c);
                has_word = true;
            }
        }
    }
    if has_word {
        words.push(word);
    }
    if !words.is_empty() {
        statements.push(words);
    }
    statements
}

/// Runs a console line now and returns one output per statement. A bare
/// cvar name prints it; `name value` sets it.
pub fn execute(world: &mut World, line: &str) -> Vec<CommandOutput> {
    let mut outputs = Vec::new();
    for words in tokenize(line) {
        let (name, args) = words.split_first().expect("statements are non-empty");
        let command = world
            .get_resource::<ConsoleCommands>()
            .and_then(|c| c.commands.get(name).map(|(_, f)| f.clone()));
        let out = if let Some(f) = command {
            f(world, args)
        } else if let Some(mut cvars) = world.get_resource_mut::<Cvars>() {
            if cvars.get(name).is_none() {
                Err(format!("unknown command or cvar '{name}'"))
            } else if args.is_empty() {
                Ok(format!(
                    "{name} = {}",
                    cvars.string(name).unwrap_or_default()
                ))
            } else {
                cvars
                    .set(name, &args.join(" "))
                    .map(|()| String::new())
                    .map_err(|e| e.to_string())
            }
        } else {
            Err(format!("unknown command '{name}'"))
        };
        outputs.push(out);
    }
    flush_cvar_changes(world);
    outputs
}

pub(crate) fn flush_cvar_changes(world: &mut World) {
    let Some(mut cvars) = world.get_resource_mut::<Cvars>() else {
        return;
    };
    let changed: Vec<CvarChanged> = cvars
        .take_changed()
        .into_iter()
        .filter_map(|name| {
            let value = cvars.get(&name)?.value.clone();
            Some(CvarChanged { name, value })
        })
        .collect();
    if let Some(mut messages) = world.get_resource_mut::<Messages<CvarChanged>>() {
        for m in changed {
            messages.write(m);
        }
    }
}

/// Runs queued console lines (in the `Input` schedule).
pub fn run_console(world: &mut World) {
    while let Some(line) = world.resource_mut::<Console>().queue.pop_front() {
        let outputs = execute(world, &line);
        let mut console = world.resource_mut::<Console>();
        console.print(format!("] {line}"));
        for out in outputs {
            match out {
                Ok(text) if text.is_empty() => {}
                Ok(text) => console.print(text),
                Err(e) => console.print(format!("error: {e}")),
            }
        }
    }
    flush_cvar_changes(world);
}

fn arg<T: std::str::FromStr>(args: &[String], i: usize, default: T) -> Result<T, String> {
    match args.get(i) {
        None => Ok(default),
        Some(a) => a.parse().map_err(|_| format!("bad argument '{a}'")),
    }
}

pub(crate) fn register_builtins(app: &mut App) {
    let world = app.world_mut();
    let mut c = world.resource_mut::<ConsoleCommands>();
    c.register("help", "List commands", |w, _| {
        let c = w.resource::<ConsoleCommands>();
        Ok(c.list()
            .map(|(n, h)| format!("{n} - {h}"))
            .collect::<Vec<_>>()
            .join("\n"))
    });
    c.register("echo", "Print the arguments", |_, a| Ok(a.join(" ")));
    c.register("set", "set <cvar> <value>", |w, a| {
        let [name, rest @ ..] = a else {
            return Err("usage: set <cvar> <value>".into());
        };
        w.resource_mut::<Cvars>()
            .set(name, &rest.join(" "))
            .map(|()| String::new())
            .map_err(|e| e.to_string())
    });
    c.register("get", "get <cvar>", |w, a| {
        let name = a.first().ok_or("usage: get <cvar>")?;
        w.resource::<Cvars>()
            .string(name)
            .ok_or_else(|| format!("unknown cvar '{name}'"))
    });
    c.register("reset", "reset <cvar>: restore the default", |w, a| {
        let name = a.first().ok_or("usage: reset <cvar>")?;
        w.resource_mut::<Cvars>()
            .reset(name)
            .map(|()| String::new())
            .map_err(|e| e.to_string())
    });
    c.register("cvarlist", "List cvars [prefix]", |w, a| {
        let prefix = a.first().map_or("", String::as_str);
        Ok(w.resource::<Cvars>()
            .iter()
            .filter(|(n, _)| n.starts_with(prefix))
            .map(|(n, c)| format!("{n} = {} ({})", c.value, c.help))
            .collect::<Vec<_>>()
            .join("\n"))
    });
    c.register("freeze", "Freeze the simulation clock", |w, _| {
        w.resource_mut::<Clock>().freeze();
        Ok(String::new())
    });
    c.register("unfreeze", "Resume the simulation clock", |w, _| {
        w.resource_mut::<Clock>().unfreeze();
        Ok(String::new())
    });
    c.register(
        "state",
        "state [name | push <name> | leave <name>]: show or change the game's state",
        |w, a| {
            let a: Vec<&str> = a.iter().map(String::as_str).collect();
            let (how, name) = match a[..] {
                [] => {
                    let kinds = w.get_resource::<StateKinds>().cloned();
                    let kinds = kinds.unwrap_or_default();
                    let lines: Vec<_> = kinds
                        .iter()
                        .map(|k| format!("{}: {}", kinds.name_of(k), k.now(w).join(", ")))
                        .collect();
                    return Ok(lines.join("\n"));
                }
                ["push", name] => (Ask::Push, name),
                ["leave", name] => (Ask::Leave, name),
                [name] => (Ask::Set, name),
                _ => return Err("usage: state [name | push <name> | leave <name>]".into()),
            };
            states::ask(w, name, how).map(|()| String::new())
        },
    );
    c.register(
        "step",
        "step [ticks]: run ticks (usually while frozen)",
        |w, a| {
            w.resource_mut::<Clock>().step(arg(a, 0, 1)?);
            Ok(String::new())
        },
    );
    c.register(
        "sprint",
        "sprint <ticks>: run ticks as fast as possible",
        |w, a| {
            w.resource_mut::<Clock>().sprint(arg(a, 0, 0)?);
            Ok(String::new())
        },
    );
    c.register(
        "speed",
        "speed <factor>: run the same ticks slower or faster (1 is normal)",
        |w, a| {
            let speed: f64 = arg(a, 0, 1.0)?;
            if !(speed.is_finite() && speed > 0.0) {
                return Err("the speed must be above 0; freeze stops the game".into());
            }
            w.resource_mut::<Clock>().set_speed(speed);
            Ok(String::new())
        },
    );
    c.register("tick", "Print the tick and simulated time", |w, _| {
        let c = w.resource::<Clock>();
        Ok(format!(
            "tick {} time {:.3}s rate {} Hz speed {}",
            c.tick(),
            c.elapsed().as_secs_f64(),
            c.rate(),
            c.speed()
        ))
    });
    c.register("quit", "quit [code]: exit the app", |w, a| {
        w.resource_mut::<AppExit>().request(arg(a, 0, 0)?);
        Ok(String::new())
    });
}

/// Registration of console commands on [`App`].
pub trait ConsoleExt {
    /// Registers a console command.
    fn add_console_command(
        &mut self,
        name: &str,
        help: &str,
        f: impl Fn(&mut World, &[String]) -> CommandOutput + Send + Sync + 'static,
    ) -> &mut Self;

    /// Registers a cvar.
    fn add_cvar(
        &mut self,
        name: &str,
        default: impl Into<crate::CvarValue>,
        flags: crate::CvarFlags,
        help: &str,
    ) -> &mut Self;
}

impl ConsoleExt for App {
    fn add_console_command(
        &mut self,
        name: &str,
        help: &str,
        f: impl Fn(&mut World, &[String]) -> CommandOutput + Send + Sync + 'static,
    ) -> &mut Self {
        self.init_resource::<ConsoleCommands>();
        self.world_mut()
            .resource_mut::<ConsoleCommands>()
            .register(name, help, f);
        self
    }

    fn add_cvar(
        &mut self,
        name: &str,
        default: impl Into<crate::CvarValue>,
        flags: crate::CvarFlags,
        help: &str,
    ) -> &mut Self {
        self.init_resource::<Cvars>();
        self.world_mut()
            .resource_mut::<Cvars>()
            .register(name, default, flags, help);
        self
    }
}
