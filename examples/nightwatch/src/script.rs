//! A tiny script language for the shooter fixture, hosted through
//! `quasar-script` (engine Phase 5). It stands in for GSC: threads, `wait`,
//! `waittill`, `notify` and `endon`, natives that spawn and move pool
//! entities, and reflected field access.
//!
//! ```text
//! # Comments start with '#'. Atoms: numbers, "strings", $variables, level.
//! thread main                  # a thread function; `main` starts first
//!   repeat 3                   # repeat N ... end   (also: loop ... end)
//!     call spawn zombie 10 0 -> z
//!     start walker $z          # start a thread with arguments
//!     wait 100                 # milliseconds of level time
//!   end
//!   waittill level arrived who # wait for a notify; `who` gets its argument
//!   print "arrived" $who
//! end
//!
//! thread walker ent
//!   endon $ent dead            # die when `$ent` is notified `dead`
//!   repeat 4
//!     call move $ent 1 0
//!     wait 50
//!   end
//!   get h $ent GEnt.health     # reflected field read (and `put $ent PATH atom`)
//!   notify level arrived $ent
//! end
//! ```
//!
//! Other statements: `set VAR atom`, `add VAR atom`, `if atom ... end`,
//! `unless atom ... end`,
//! `return`.

use std::collections::BTreeMap;

use quasar_ecs::prelude::*;
use quasar_ecs::slots::SlotPool;
use quasar_script::{
    DebugAction, Natives, ObjectKey, Scheduler, ScriptContext, ScriptError, ScriptHost, ScriptVm,
    StepReport, ThreadId, Value,
};

use crate::server::{GEnt, GEntities, Kind, LevelTime};

#[derive(Clone, Debug, PartialEq)]
enum Atom {
    Lit(Value),
    Var(String),
    Level,
}

#[derive(Clone, Debug, PartialEq)]
enum Op {
    Set(String, Atom),
    Add(String, Atom),
    /// Pushes a loop counter.
    Counter(Atom),
    /// Decrements the top counter; when it was zero, pops it and jumps.
    Repeat(usize),
    Jump(usize),
    JumpUnless(Atom, usize),
    JumpIf(Atom, usize),
    Wait(Atom),
    WaitTill(Atom, String, Option<String>),
    Notify(Atom, String, Vec<Atom>),
    EndOn(Atom, String),
    Start(String, Vec<Atom>),
    Call(String, Vec<Atom>, Option<String>),
    Get(String, Atom, String),
    Put(Atom, String, Atom),
    Print(Vec<Atom>),
    Return,
}

struct Function {
    params: Vec<String>,
    ops: Vec<Op>,
    /// Source line of each op.
    lines: Vec<usize>,
}

/// A parsed program.
pub struct Program {
    functions: BTreeMap<String, Function>,
}

fn tokens(line: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    let mut chars = line.chars().peekable();
    while let Some(&c) = chars.peek() {
        if c == '#' {
            break;
        } else if c.is_whitespace() {
            chars.next();
        } else if c == '"' {
            chars.next();
            let mut s = String::from("\"");
            loop {
                match chars.next() {
                    Some('"') => break,
                    Some(c) => s.push(c),
                    None => return Err("unterminated string".into()),
                }
            }
            out.push(s);
        } else {
            let mut s = String::new();
            while let Some(&c) = chars.peek() {
                if c.is_whitespace() {
                    break;
                }
                s.push(c);
                chars.next();
            }
            out.push(s);
        }
    }
    Ok(out)
}

fn atom(t: &str) -> Atom {
    if let Some(s) = t.strip_prefix('"') {
        Atom::Lit(Value::Str(s.to_string()))
    } else if let Some(v) = t.strip_prefix('$') {
        Atom::Var(v.to_string())
    } else if t == "level" {
        Atom::Level
    } else if let Ok(i) = t.parse::<i64>() {
        Atom::Lit(Value::Int(i))
    } else if let Ok(f) = t.parse::<f64>() {
        Atom::Lit(Value::Float(f))
    } else {
        Atom::Lit(Value::Str(t.to_string()))
    }
}

impl Program {
    /// Parses a program.
    pub fn parse(source: &str) -> Result<Self, ScriptError> {
        let mut functions = BTreeMap::new();
        let mut current: Option<(String, Function)> = None;
        // Open blocks in the current function: (kind, op index).
        let mut blocks: Vec<(&str, usize)> = Vec::new();
        for (n, raw) in source.lines().enumerate() {
            let line = n + 1;
            let err = |m: &str| ScriptError(format!("line {line}: {m}"));
            let t = tokens(raw).map_err(|m| err(&m))?;
            let Some(head) = t.first().map(String::as_str) else {
                continue;
            };
            if head == "thread" {
                if current.is_some() {
                    return Err(err("thread inside a thread"));
                }
                let name = t.get(1).ok_or_else(|| err("thread needs a name"))?;
                current = Some((
                    name.clone(),
                    Function {
                        params: t[2..].to_vec(),
                        ops: Vec::new(),
                        lines: Vec::new(),
                    },
                ));
                continue;
            }
            let Some((name, f)) = current.as_mut() else {
                return Err(err("statement outside a thread"));
            };
            let at = f.ops.len();
            let need = |i: usize| t.get(i).ok_or_else(|| err("missing operand"));
            let op = match head {
                "end" => match blocks.pop() {
                    None => {
                        f.ops.push(Op::Return);
                        f.lines.push(line);
                        let (name, f) = current.take().unwrap();
                        functions.insert(name, f);
                        continue;
                    }
                    Some(("repeat", start)) => {
                        f.ops[start] = Op::Repeat(at + 1);
                        Op::Jump(start)
                    }
                    Some(("loop", start)) => Op::Jump(start),
                    Some((_, start)) => {
                        f.ops[start] = match f.ops[start].clone() {
                            Op::JumpUnless(a, _) => Op::JumpUnless(a, at),
                            Op::JumpIf(a, _) => Op::JumpIf(a, at),
                            _ => unreachable!(),
                        };
                        continue;
                    }
                },
                "repeat" => {
                    f.ops.push(Op::Counter(atom(need(1)?)));
                    f.lines.push(line);
                    blocks.push(("repeat", at + 1));
                    Op::Repeat(usize::MAX)
                }
                "loop" => {
                    blocks.push(("loop", at));
                    continue;
                }
                "if" => {
                    blocks.push(("if", at));
                    Op::JumpUnless(atom(need(1)?), usize::MAX)
                }
                "unless" => {
                    blocks.push(("unless", at));
                    Op::JumpIf(atom(need(1)?), usize::MAX)
                }
                "set" => Op::Set(need(1)?.clone(), atom(need(2)?)),
                "add" => Op::Add(need(1)?.clone(), atom(need(2)?)),
                "wait" => Op::Wait(atom(need(1)?)),
                "waittill" => Op::WaitTill(atom(need(1)?), need(2)?.clone(), t.get(3).cloned()),
                "notify" => Op::Notify(
                    atom(need(1)?),
                    need(2)?.clone(),
                    t[3..].iter().map(|s| atom(s)).collect(),
                ),
                "endon" => Op::EndOn(atom(need(1)?), need(2)?.clone()),
                "start" => Op::Start(need(1)?.clone(), t[2..].iter().map(|s| atom(s)).collect()),
                "call" => {
                    let arrow = t.iter().position(|s| s == "->");
                    let args_end = arrow.unwrap_or(t.len());
                    let out = match arrow {
                        Some(i) => {
                            Some(t.get(i + 1).ok_or_else(|| err("-> needs a name"))?.clone())
                        }
                        None => None,
                    };
                    Op::Call(
                        need(1)?.clone(),
                        t[2..args_end].iter().map(|s| atom(s)).collect(),
                        out,
                    )
                }
                "get" => Op::Get(need(1)?.clone(), atom(need(2)?), need(3)?.clone()),
                "put" => Op::Put(atom(need(1)?), need(2)?.clone(), atom(need(3)?)),
                "print" => Op::Print(t[1..].iter().map(|s| atom(s)).collect()),
                "return" => Op::Return,
                other => return Err(err(&format!("unknown statement '{other}' in {name}"))),
            };
            f.ops.push(op);
            f.lines.push(line);
        }
        if current.is_some() {
            return Err(ScriptError("missing 'end' at end of file".into()));
        }
        if !functions.contains_key("main") {
            return Err(ScriptError("no 'main' thread".into()));
        }
        Ok(Self { functions })
    }
}

/// Why a thread stopped running.
enum Flow {
    /// It waits or ended; run the next thread.
    Yield,
    /// The budget is spent: stop the step.
    Budget,
    /// The debugger paused: stop the step.
    Paused,
}

struct Frame {
    function: String,
    pc: usize,
    vars: BTreeMap<String, Value>,
    counters: Vec<i64>,
    /// Variable to receive the waking notify's first argument.
    receive: Option<String>,
}

/// The VM: a program, the scheduler and each thread's frame.
pub struct TinyVm {
    program: Program,
    scheduler: Scheduler,
    frames: BTreeMap<ThreadId, Frame>,
    started: bool,
}

impl TinyVm {
    /// A VM that starts `main` on its first step.
    pub fn new(program: Program) -> Self {
        Self {
            program,
            scheduler: Scheduler::new(),
            frames: BTreeMap::new(),
            started: false,
        }
    }

    /// Live threads.
    pub fn threads(&self) -> usize {
        self.scheduler.len()
    }

    fn start(&mut self, function: &str, args: Vec<Value>) -> Result<ThreadId, ScriptError> {
        let f = self
            .program
            .functions
            .get(function)
            .ok_or_else(|| ScriptError(format!("unknown thread '{function}'")))?;
        let id = self.scheduler.spawn();
        let vars = f.params.iter().cloned().zip(args).collect();
        self.frames.insert(
            id,
            Frame {
                function: function.to_string(),
                pc: 0,
                vars,
                counters: Vec::new(),
                receive: None,
            },
        );
        Ok(id)
    }

    /// Runs one thread until it waits or ends, or the step must stop.
    fn run(&mut self, id: ThreadId, ctx: &mut ScriptContext<'_>) -> Result<Flow, ScriptError> {
        let args = self.scheduler.take_args(id);
        let Some(mut frame) = self.frames.remove(&id) else {
            return Ok(Flow::Yield);
        };
        if let Some(var) = frame.receive.take() {
            frame
                .vars
                .insert(var, args.into_iter().next().unwrap_or_default());
        }
        let result = self.run_frame(id, &mut frame, ctx);
        if self.scheduler.state(id).is_some() {
            self.frames.insert(id, frame);
        }
        result
    }

    fn run_frame(
        &mut self,
        id: ThreadId,
        frame: &mut Frame,
        ctx: &mut ScriptContext<'_>,
    ) -> Result<Flow, ScriptError> {
        let value = |frame: &Frame, a: &Atom| -> Value {
            match a {
                Atom::Lit(v) => v.clone(),
                Atom::Var(n) => frame.vars.get(n).cloned().unwrap_or_default(),
                Atom::Level => Value::Undefined,
            }
        };
        let object = |frame: &Frame, a: &Atom| -> Result<ObjectKey, ScriptError> {
            match (a, value(frame, a)) {
                (Atom::Level, _) => Ok(ObjectKey::Level),
                (_, Value::Entity(e)) => Ok(ObjectKey::Entity(e)),
                (_, v) => Err(ScriptError(format!("{v} is not an object"))),
            }
        };
        loop {
            let f = &self.program.functions[&frame.function];
            let op = f.ops[frame.pc].clone();
            let location = format!("{}:{}", frame.function, f.lines[frame.pc]);
            let fail = |e: ScriptError| ScriptError(format!("{location}: {}", e.0));
            if ctx.statement(id, &location) == DebugAction::Pause {
                return Ok(Flow::Paused);
            }
            if !ctx.charge(1) {
                return Ok(Flow::Budget);
            }
            frame.pc += 1;
            match op {
                Op::Set(n, a) => {
                    let v = value(frame, &a);
                    frame.vars.insert(n, v);
                }
                Op::Add(n, a) => {
                    let cur = frame.vars.get(&n).cloned().unwrap_or(Value::Int(0));
                    let v = match (cur, value(frame, &a)) {
                        (Value::Int(x), Value::Int(y)) => Value::Int(x + y),
                        (x, y) => match (x.as_f64(), y.as_f64()) {
                            (Some(x), Some(y)) => Value::Float(x + y),
                            _ => return Err(fail(ScriptError("add needs numbers".into()))),
                        },
                    };
                    frame.vars.insert(n, v);
                }
                Op::Counter(a) => frame.counters.push(value(frame, &a).as_i64().unwrap_or(0)),
                Op::Repeat(end) => {
                    let c = frame.counters.last_mut().expect("counter");
                    if *c <= 0 {
                        frame.counters.pop();
                        frame.pc = end;
                    } else {
                        *c -= 1;
                    }
                }
                Op::Jump(to) => frame.pc = to,
                Op::JumpUnless(a, to) => {
                    if !value(frame, &a).truthy() {
                        frame.pc = to;
                    }
                }
                Op::JumpIf(a, to) => {
                    if value(frame, &a).truthy() {
                        frame.pc = to;
                    }
                }
                Op::Wait(a) => {
                    let ms = value(frame, &a).as_f64().unwrap_or(0.0).max(0.0) as u64;
                    self.scheduler.wait(id, ms);
                    return Ok(Flow::Yield);
                }
                Op::WaitTill(o, event, receive) => {
                    let o = object(frame, &o).map_err(fail)?;
                    frame.receive = receive;
                    self.scheduler.waittill(id, o, &event);
                    return Ok(Flow::Yield);
                }
                Op::Notify(o, event, args) => {
                    let o = object(frame, &o).map_err(fail)?;
                    let args: Vec<Value> = args.iter().map(|a| value(frame, a)).collect();
                    self.scheduler.notify(o, &event, &args);
                    if self.scheduler.state(id).is_none() {
                        return Ok(Flow::Yield); // it ended itself
                    }
                }
                Op::EndOn(o, event) => {
                    let o = object(frame, &o).map_err(fail)?;
                    self.scheduler.endon(id, o, &event);
                }
                Op::Start(name, args) => {
                    let args = args.iter().map(|a| value(frame, a)).collect();
                    self.start(&name, args).map_err(fail)?;
                }
                Op::Call(name, args, out) => {
                    let args: Vec<Value> = args.iter().map(|a| value(frame, a)).collect();
                    let v = ctx.call(&name, &args).map_err(fail)?;
                    if let Some(out) = out {
                        frame.vars.insert(out, v);
                    }
                }
                Op::Get(n, e, path) => {
                    let v = ctx.field(&value(frame, &e), &path).map_err(fail)?;
                    frame.vars.insert(n, v);
                }
                Op::Put(e, path, a) => {
                    let (e, v) = (value(frame, &e), value(frame, &a));
                    ctx.set_field(&e, &path, &v).map_err(fail)?;
                }
                Op::Print(atoms) => {
                    let text: Vec<String> =
                        atoms.iter().map(|a| value(frame, a).to_string()).collect();
                    ctx.print(format!("[{}] {}", ctx.now, text.join(" ")));
                }
                Op::Return => {
                    self.scheduler.end(id);
                    return Ok(Flow::Yield);
                }
            }
        }
    }
}

impl ScriptVm for TinyVm {
    fn label(&self) -> &str {
        "nightwatch-script"
    }

    fn step(&mut self, ctx: &mut ScriptContext<'_>) -> Result<StepReport, ScriptError> {
        self.scheduler.begin_step(ctx.now);
        if !self.started {
            self.started = true;
            self.start("main", Vec::new())?;
        }
        let mut report = StepReport::default();
        // Threads woken during the step (notify, start) run in the same
        // step, after the ones already queued, in ID order.
        'outer: loop {
            let ready = self.scheduler.runnable();
            if ready.is_empty() {
                break;
            }
            for id in ready {
                if !self.scheduler.is_ready(id) {
                    continue; // killed by an endon earlier in this pass
                }
                report.threads_run += 1;
                match self.run(id, ctx)? {
                    Flow::Yield => {}
                    Flow::Budget => {
                        report.out_of_budget = true;
                        break 'outer;
                    }
                    Flow::Paused => {
                        report.paused = true;
                        break 'outer;
                    }
                }
            }
        }
        for id in self.scheduler.take_ended() {
            self.frames.remove(&id);
        }
        report.instructions = ctx.used();
        Ok(report)
    }
}

/// The natives the fixture exposes: `spawn KIND X Z` (returns the entity),
/// `move ENT DX DZ`, `kill ENT` (despawns it), `origin ENT`
/// (returns a vector), `live` (entities in the pool).
pub fn natives() -> Natives {
    let mut n = Natives::new();
    n.set_resolver(|world, slot| world.resource::<SlotPool<GEntities>>().get(slot));
    n.add("spawn", |world, args| {
        let kind = match args.first() {
            Some(Value::Str(k)) if k == "zombie" => Kind::Zombie,
            Some(Value::Str(k)) if k == "pickup" => Kind::Pickup,
            Some(Value::Str(k)) if k == "grenade" => Kind::Grenade,
            other => {
                return Err(ScriptError(format!("spawn: unknown kind {other:?}")));
            }
        };
        let x = args.get(1).and_then(Value::as_f64).unwrap_or(0.0) as f32;
        let z = args.get(2).and_then(Value::as_f64).unwrap_or(0.0) as f32;
        let time = world.resource::<LevelTime>().0;
        let ent = GEnt {
            kind,
            origin: [x, z],
            health: 1000,
            next_think: time + 60_000,
            spawned_at: time,
        };
        Ok(crate::server::spawn(world, ent).map_or(Value::Undefined, Value::Entity))
    });
    n.add("move", |world, args| {
        let (Some(Value::Entity(slot)), Some(dx), Some(dz)) = (
            args.first(),
            args.get(1).and_then(Value::as_f64),
            args.get(2).and_then(Value::as_f64),
        ) else {
            return Err(ScriptError("move ENT DX DZ".into()));
        };
        let Some(e) = world.resource::<SlotPool<GEntities>>().get(*slot) else {
            return Ok(Value::Bool(false));
        };
        let mut g = world.get_mut::<GEnt>(e).unwrap();
        g.origin[0] += dx as f32;
        g.origin[1] += dz as f32;
        Ok(Value::Bool(true))
    });
    n.add("origin", |world, args| {
        let Some(Value::Entity(slot)) = args.first() else {
            return Err(ScriptError("origin ENT".into()));
        };
        let pool = world.resource::<SlotPool<GEntities>>();
        Ok(pool.get(*slot).map_or(Value::Undefined, |e| {
            let o = world.get::<GEnt>(e).unwrap().origin;
            Value::Vec3([f64::from(o[0]), 0.0, f64::from(o[1])])
        }))
    });
    n.add("kill", |world, args| {
        let Some(Value::Entity(slot)) = args.first() else {
            return Err(ScriptError("kill ENT".into()));
        };
        let e = world.resource::<SlotPool<GEntities>>().get(*slot);
        if let Some(e) = e {
            world.despawn(e);
        }
        Ok(Value::Bool(e.is_some()))
    });
    n.add("live", |world, _| {
        Ok(Value::Int(i64::from(
            world.resource::<SlotPool<GEntities>>().len(),
        )))
    });
    n
}

/// Runs the hosted VM after each server frame, at the frame's level time.
pub fn run_scripts(world: &mut World) {
    let now = world.resource::<LevelTime>().0;
    world.resource_scope(|world, mut host: Mut<ScriptHost<TinyVm>>| {
        let _ = host.step(world, now);
    });
}
