//! The hosted-VM interface with a minimal command VM.
use quasar_ecs::prelude::*;
use quasar_script::*;
use serde::{Deserialize, Serialize};

#[test]
fn scheduler_waits_notifies_and_endons_in_thread_order() {
    let mut s = Scheduler::new();
    s.begin_step(0);
    let a = s.spawn();
    let b = s.spawn();
    let c = s.spawn();
    s.wait(a, 0);
    s.waittill(b, ObjectKey::Level, "go");
    s.waittill(c, ObjectKey::Level, "go");
    s.endon(c, ObjectKey::Entity(7), "dead");
    assert!(
        s.runnable().is_empty(),
        "wait 0 never wakes in the same step"
    );
    s.begin_step(50);
    assert_eq!(s.runnable(), vec![a]);
    s.wait(a, 100);
    s.notify(ObjectKey::Entity(7), "dead", &[]);
    assert_eq!(s.state(c), None, "endon killed c");
    assert_eq!(s.take_ended(), vec![c]);
    let woken = s.notify(ObjectKey::Level, "go", &[Value::Int(3)]);
    assert_eq!(woken, vec![b]);
    assert_eq!(s.take_args(b), vec![Value::Int(3)]);
    s.begin_step(100);
    assert_eq!(s.runnable(), vec![b], "a sleeps until 150");
    s.begin_step(150);
    assert_eq!(s.runnable(), vec![a, b]);
}

/// A VM whose threads run lists of commands.
#[derive(Clone, Debug)]
enum Cmd {
    Wait(u64),
    WaitTill(&'static str),
    Notify(&'static str),
    Call(&'static str, Vec<Value>),
    Spin(u64),
    Print(&'static str),
    SetHealth(u32, i64),
}

struct ListVm {
    scheduler: Scheduler,
    programs: Vec<Vec<Cmd>>,
    pcs: std::collections::BTreeMap<ThreadId, (usize, usize, u64)>,
}

impl ListVm {
    fn new(programs: Vec<Vec<Cmd>>) -> Self {
        let mut scheduler = Scheduler::new();
        let mut pcs = std::collections::BTreeMap::new();
        for p in 0..programs.len() {
            pcs.insert(scheduler.spawn(), (p, 0, 0));
        }
        Self {
            scheduler,
            programs,
            pcs,
        }
    }
}

impl ScriptVm for ListVm {
    fn label(&self) -> &str {
        "list"
    }
    fn step(&mut self, ctx: &mut ScriptContext<'_>) -> Result<StepReport, ScriptError> {
        self.scheduler.begin_step(ctx.now);
        let mut report = StepReport::default();
        loop {
            let ready = self.scheduler.runnable();
            if ready.is_empty() {
                break;
            }
            for id in ready {
                report.threads_run += 1;
                loop {
                    let (p, pc, spun) = self.pcs[&id];
                    let Some(cmd) = self.programs[p].get(pc).cloned() else {
                        self.scheduler.end(id);
                        break;
                    };
                    if ctx.statement(id, &format!("{p}:{pc}")) == DebugAction::Pause {
                        report.paused = true;
                        report.instructions = ctx.used();
                        return Ok(report);
                    }
                    if !ctx.charge(1) {
                        report.out_of_budget = true;
                        report.instructions = ctx.used();
                        return Ok(report);
                    }
                    let mut next = (p, pc + 1, 0);
                    match cmd {
                        Cmd::Wait(ms) => {
                            self.scheduler.wait(id, ms);
                            self.pcs.insert(id, next);
                            break;
                        }
                        Cmd::WaitTill(e) => {
                            self.scheduler.waittill(id, ObjectKey::Level, e);
                            self.pcs.insert(id, next);
                            break;
                        }
                        Cmd::Notify(e) => {
                            self.scheduler.notify(ObjectKey::Level, e, &[]);
                        }
                        Cmd::Call(name, args) => {
                            ctx.call(name, &args)?;
                        }
                        Cmd::Spin(n) => {
                            if spun + 1 < n {
                                next = (p, pc, spun + 1);
                            }
                        }
                        Cmd::Print(text) => ctx.print(format!("{} {text}", ctx.now)),
                        Cmd::SetHealth(e, h) => {
                            let entity = Value::Entity(e);
                            ctx.set_field(&entity, "Health.current", &Value::Int(h))?;
                            let back = ctx.field(&entity, "Health.current")?;
                            ctx.print(format!("health {back}"));
                        }
                    }
                    self.pcs.insert(id, next);
                }
            }
        }
        report.instructions = ctx.used();
        Ok(report)
    }
}

#[derive(Component, Serialize, Deserialize, Default)]
struct Health {
    current: i64,
}

#[derive(Resource, Default)]
struct Spawned(Vec<i64>);

#[derive(Resource)]
struct Ids(Vec<Entity>);

fn natives() -> Natives {
    let mut n = Natives::new();
    n.add("spawn", |world, args| {
        let v = args[0].as_i64().unwrap();
        world.resource_mut::<Spawned>().0.push(v);
        Ok(Value::Undefined)
    });
    n.set_resolver(|world, id| world.resource::<Ids>().0.get(id as usize).copied());
    n
}

fn world() -> World {
    let mut world = World::new();
    world.init_resource::<Spawned>();
    world.init_resource::<quasar_reflect::TypeRegistry>();
    world
        .resource_mut::<quasar_reflect::TypeRegistry>()
        .register_component::<Health>();
    let e = world.spawn(Health { current: 5 }).id();
    world.insert_resource(Ids(vec![e]));
    world
}

#[test]
fn host_runs_threads_with_waits_notifies_natives_and_fields() {
    let vm = ListVm::new(vec![
        vec![
            Cmd::Call("spawn", vec![Value::Int(1)]),
            Cmd::Wait(100),
            Cmd::Call("spawn", vec![Value::Int(2)]),
            Cmd::Notify("ready"),
            Cmd::Print("first done"),
        ],
        vec![
            Cmd::WaitTill("ready"),
            Cmd::Call("spawn", vec![Value::Int(3)]),
            Cmd::SetHealth(0, 42),
        ],
    ]);
    let mut host = ScriptHost::new(vm, natives());
    let mut world = world();
    for t in 0..4 {
        host.step(&mut world, t * 50).unwrap();
    }
    assert_eq!(world.resource::<Spawned>().0, vec![1, 2, 3]);
    assert_eq!(host.console.lines(), ["100 first done", "health 42"]);
    assert_eq!(host.stats().steps, 4);
    assert_eq!(host.stats().label, "list");
    assert!(host.vm.scheduler.is_empty());
}

#[test]
fn budgets_yield_and_resume_in_the_same_order() {
    let programs = vec![vec![Cmd::Spin(250), Cmd::Print("a")], vec![Cmd::Print("b")]];
    let mut host = ScriptHost::new(ListVm::new(programs), natives());
    host.budget = Budget {
        instructions: 100,
        time: None,
    };
    let mut world = world();
    let mut reports = Vec::new();
    for t in 0..4 {
        reports.push(host.step(&mut world, t).unwrap());
    }
    assert!(reports[0].out_of_budget && reports[1].out_of_budget);
    assert!(!reports[3].out_of_budget);
    assert_eq!(host.console.lines(), ["2 a", "2 b"], "b waits for a");
    assert_eq!(host.stats().out_of_budget, 2);
}

struct BreakAt(&'static str, bool);
impl Debugger for BreakAt {
    fn statement(&mut self, _: ThreadId, location: &str) -> DebugAction {
        if location == self.0 && !self.1 {
            self.1 = true;
            return DebugAction::Pause;
        }
        DebugAction::Continue
    }
}

#[test]
fn debugger_pauses_and_errors_reach_the_console() {
    let programs = vec![vec![
        Cmd::Print("one"),
        Cmd::Print("two"),
        Cmd::Call("missing", vec![]),
    ]];
    let mut host = ScriptHost::new(ListVm::new(programs), natives());
    host.set_debugger(Some(Box::new(BreakAt("0:1", false))));
    let mut world = world();
    let first = host.step(&mut world, 0).unwrap();
    assert!(first.paused);
    assert_eq!(host.console.lines(), ["0 one"]);
    let err = host.step(&mut world, 1).unwrap_err();
    assert_eq!(err.0, "unknown function 'missing'");
    assert_eq!(host.stats().errors, 1);
    assert_eq!(host.console.lines()[1], "1 two");
    assert!(host.console.lines()[2].contains("unknown function"));
}

#[cfg(feature = "runtime")]
#[test]
fn script_plugin_steps_each_fixed_tick() {
    use quasar_runtime::prelude::*;
    let vm = ListVm::new(vec![vec![
        Cmd::Print("start"),
        Cmd::Wait(100),
        Cmd::Print("later"),
    ]]);
    let mut app = App::new();
    app.add_plugins(ScriptPlugin::<ListVm>::default())
        .insert_resource(ScriptHost::new(vm, natives()));
    let step = app.world().resource::<Clock>().step_duration();
    app.set_time_source(TimeSource::Fixed(step));
    for _ in 0..4 {
        app.update();
    }
    let host = app.world().resource::<ScriptHost<ListVm>>();
    assert_eq!(host.stats().steps, 4);
    assert_eq!(host.console.lines().len(), 2, "{:?}", host.console.lines());
}
