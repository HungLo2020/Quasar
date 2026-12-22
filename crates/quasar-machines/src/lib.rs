//! Machines that work whether or not somebody looks: drills, furnaces and
//! assemblers, belts between them, power, and pipes. For factories, and for
//! bases that go on while the player is far away.
//!
//! [`Machines`] knows no places, pictures or entities. The game says what is
//! connected to what. A tick costs what happens in it: a machine that works
//! costs nothing until it is done, and one that waits costs nothing at all,
//! so [`Machines::run`] skips over hours in which little happens.
//!
//! The same calls in the same order always give the same result, on every
//! computer, also after [`Machines::to_json`] and [`Machines::from_json`].
//!
//! ```
//! use quasar_machines::{BeltKind, MachineRules, Machines};
//!
//! let rules = MachineRules::from_json(r#"{
//!     "recipes": {
//!         "dig": { "makes": { "ore": 1 }, "ticks": 10 },
//!         "smelt": { "takes": { "ore": 2 }, "makes": { "iron": 1 }, "ticks": 30 }
//!     },
//!     "machines": {
//!         "drill": { "recipes": ["dig"], "power": 5 },
//!         "furnace": { "recipes": ["smelt"] },
//!         "windmill": { "gives": 5 },
//!         "chest": { "holds": 100 }
//!     }
//! }"#)?;
//! let mut machines = Machines::new(&rules)?;
//! let drill = machines.add("drill")?;
//! let windmill = machines.add("windmill")?;
//! let furnace = machines.add("furnace")?;
//! let chest = machines.add("chest")?;
//! machines.wire(windmill, drill)?;
//! machines.belt(drill, furnace, BeltKind::default())?;
//! machines.belt(furnace, chest, BeltKind::default())?;
//! machines.run(1000, u64::MAX);
//! assert!(machines.has(chest, "iron") > 20);
//! # Ok::<(), quasar_machines::MachineError>(())
//! ```
#![forbid(unsafe_code)]
mod nets;
mod rules;
mod run;
mod save;
mod state;

use rules::{Compiled, Item};
pub use rules::{MachineError, MachineKind, MachineRules, Recipe};
use serde::{Deserialize, Serialize};
use state::{Belt, Machine, NONE, State, WHOLE, add, count, take};

/// One machine of a [`Machines`]. It is never used again for another.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct MachineId(u32, u32);

/// One belt of a [`Machines`]. It is never used again for another.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct BeltId(u32, u32);

/// How things get from one machine to the next: a belt, an arm, a drone.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BeltKind {
    /// How long it takes from one end to the other.
    pub ticks: u32,
    /// How long after one the next comes. Room for `ticks / gap` things.
    pub gap: u32,
    /// How many go together at most, for drones and carts.
    pub load: u32,
    /// Takes nothing else than this.
    pub only: Option<String>,
}

impl Default for BeltKind {
    fn default() -> Self {
        Self {
            ticks: 20,
            gap: 4,
            load: 1,
            only: None,
        }
    }
}

/// What a machine does right now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub enum Doing {
    /// It is turned off.
    #[default]
    Off,
    /// It works. Without enough power more slowly.
    Working,
    /// It would work, but there is no power at all.
    NoPower,
    /// Something that it takes isn't there.
    Lacks,
    /// What it made isn't taken away.
    Full,
    /// It has nothing to do: a chest, a pole, a solar panel.
    Stands,
}

/// The power of all that is on the same wires.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Power {
    /// How much there is and how much is needed, each tick.
    pub supply: u64,
    pub demand: u64,
    /// What is stored, and how much fits.
    pub charge: u64,
    pub room: u64,
    /// How fast the machines work: 1 is all they can.
    pub speed: f32,
}

/// Any number of machines and what connects them. See the [crate].
#[derive(Clone, Debug, Default)]
pub struct Machines {
    rules: Compiled,
    state: State,
    happened: u64,
    changes: u64,
}

impl Machines {
    pub fn new(rules: &MachineRules) -> Result<Self, MachineError> {
        rules.check()?;
        Ok(Self {
            rules: Compiled::new(rules, &[]),
            state: State::default(),
            happened: 0,
            changes: 0,
        })
    }

    pub fn rules(&self) -> &MachineRules {
        &self.rules.source
    }

    /// How many ticks it has done.
    pub fn now(&self) -> u64 {
        self.state.now
    }

    /// How many machines there are.
    pub fn len(&self) -> usize {
        self.state.machines.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// How many things have happened since it was made or loaded, which is
    /// what it costs.
    pub fn happened(&self) -> u64 {
        self.happened
    }

    /// Grows when a machine, belt, wire or pipe comes or goes, so that who
    /// draws them knows when to look.
    pub fn changes(&self) -> u64 {
        self.changes
    }

    pub fn iter(&self) -> impl Iterator<Item = MachineId> {
        self.state.machines.iter().map(|(i, g, _)| MachineId(i, g))
    }

    pub fn contains(&self, id: MachineId) -> bool {
        self.state.machines.is(id.0, id.1)
    }

    pub(crate) fn is(&self, id: MachineId) -> Result<u32, MachineError> {
        self.contains(id).then_some(id.0).ok_or(MachineError::Gone)
    }

    fn machine(&self, id: MachineId) -> Option<&Machine> {
        self.state.machines.get(self.is(id).ok()?)
    }

    fn item(&self, name: &str) -> Option<Item> {
        self.rules.item.get(name).copied()
    }

    /// Adds a machine of a kind in the rules.
    pub fn add(&mut self, kind: &str) -> Result<MachineId, MachineError> {
        let unknown = || MachineError::Unknown(kind.to_owned());
        let number = self.rules.kind(kind).ok_or_else(unknown)?;
        let (i, generation) = self.state.machines.add(Machine {
            kind: number,
            on: true,
            queued: false,
            recipe: None,
            work: None,
            takes: Vec::new(),
            has: Vec::new(),
            gives: None,
            done: 0,
            ins: Vec::new(),
            outs: Vec::new(),
            turn: 0,
            net: NONE,
            wires: Vec::new(),
            ports: Vec::new(),
            pipes: Vec::new(),
        });
        let kind = &self.rules.kinds[number as usize];
        if kind.power > 0 || kind.gives > 0 || kind.battery > 0 {
            self.own_net(i);
        }
        self.soon(i);
        self.changes += 1;
        Ok(MachineId(i, generation))
    }

    /// Takes a machine away, with its belts, wires and pipes. Returns all
    /// that was in it and on its belts, by name.
    pub fn remove(&mut self, id: MachineId) -> Vec<(String, u32)> {
        let Ok(i) = self.is(id) else {
            return Vec::new();
        };
        let mut left = Vec::new();
        let m = &self.state.machines[i];
        for belt in m.ins.iter().chain(&m.outs).copied().collect::<Vec<_>>() {
            self.drop_belt(belt, &mut left);
        }
        self.changes += 1;
        self.leave_nets(i);
        let m = self.state.machines.remove(i).expect("it is there");
        for (item, n) in m.takes.into_iter().chain(m.has) {
            add(&mut left, item, n);
        }
        if let Some(work) = m.work {
            for (item, n) in &self.rules.recipes[work.recipe as usize].takes {
                add(&mut left, *item, *n);
            }
        }
        self.names(&left)
    }

    fn names(&self, counts: &rules::Counts) -> Vec<(String, u32)> {
        let name = |(item, n): &(Item, u32)| (self.rules.items[*item as usize].clone(), *n);
        counts.iter().map(name).collect()
    }

    /// Lets things go from what `from` makes or holds to `to`: only what
    /// `to` can use, and what is `only` allowed.
    pub fn belt(
        &mut self,
        from: MachineId,
        to: MachineId,
        kind: BeltKind,
    ) -> Result<BeltId, MachineError> {
        let (from, to) = (self.is(from)?, self.is(to)?);
        if from == to {
            return Err(MachineError::Itself);
        }
        let only = kind.only.map(|name| self.rules.name(&name));
        let (i, generation) = self.state.belts.add(Belt {
            from,
            to,
            ticks: kind.ticks.max(1),
            gap: kind.gap.max(1),
            load: kind.load.max(1),
            only,
            things: Default::default(),
            next_in: 0,
            next_out: 0,
            wakes: 0,
            queued: false,
        });
        self.state.machines[from].outs.push(i);
        self.state.machines[to].ins.push(i);
        self.soon_belt(i);
        self.changes += 1;
        Ok(BeltId(i, generation))
    }

    /// Takes a belt away, and returns what was on it.
    pub fn remove_belt(&mut self, id: BeltId) -> Vec<(String, u32)> {
        let mut left = Vec::new();
        if self.state.belts.is(id.0, id.1) {
            self.drop_belt(id.0, &mut left);
        }
        self.names(&left)
    }

    fn drop_belt(&mut self, i: u32, left: &mut rules::Counts) {
        let Some(belt) = self.state.belts.remove(i) else {
            return;
        };
        self.changes += 1;
        self.state.machines[belt.from].outs.retain(|b| *b != i);
        self.state.machines[belt.to].ins.retain(|b| *b != i);
        for (_, item, n) in belt.things {
            add(left, item, n);
        }
    }

    /// The belts there are, and what each connects.
    pub fn belts(&self) -> impl Iterator<Item = (BeltId, MachineId, MachineId)> {
        let id = |i: u32| MachineId(i, self.state.machines.generation(i));
        let belts = self.state.belts.iter();
        belts.map(move |(i, g, b)| (BeltId(i, g), id(b.from), id(b.to)))
    }

    /// The wires there are, each once.
    pub fn wires(&self) -> impl Iterator<Item = (MachineId, MachineId)> {
        let id = |i: u32| MachineId(i, self.state.machines.generation(i));
        let all = self.state.machines.iter();
        let wires = all.flat_map(|(i, _, m)| m.wires.iter().map(move |w| (i, *w)));
        wires
            .filter(|(a, b)| a < b)
            .map(move |(a, b)| (id(a), id(b)))
    }

    /// What is on a belt, first what is furthest: the thing, how many, and
    /// how far along it is, from 0 to 1. For drawing them.
    pub fn on_belt(&self, id: BeltId) -> impl Iterator<Item = (&str, u32, f32)> {
        let is = self.state.belts.is(id.0, id.1);
        let belt = self.state.belts.get(id.0).filter(|_| is);
        let now = self.state.now;
        let mut most = belt.map_or(0, |b| {
            i64::from(b.ticks) - b.next_out.saturating_sub(now) as i64
        });
        let things = belt
            .into_iter()
            .flat_map(|b| b.things.iter().map(move |t| (b, t)));
        things.map(move |(b, (since, item, n))| {
            let at = most.min((now - since) as i64).max(0);
            most = at - i64::from(b.gap);
            let part = at as f32 / b.ticks as f32;
            (self.rules.items[*item as usize].as_str(), *n, part)
        })
    }

    /// Lets it do only one of its recipes, or with none any again.
    pub fn set_recipe(&mut self, id: MachineId, recipe: Option<&str>) -> Result<(), MachineError> {
        let i = self.is(id)?;
        let kind = self.state.machines[i].kind;
        let recipe = match recipe {
            None => None,
            Some(name) => {
                let number = self.rules.recipe(name);
                let known = number.filter(|r| self.rules.kinds[kind as usize].recipes.contains(r));
                Some(known.ok_or_else(|| MachineError::Unknown(name.to_owned()))?)
            }
        };
        if self.state.machines[i].recipe == recipe {
            return Ok(());
        }
        self.state.machines[i].recipe = recipe;
        self.soon(i);
        self.call_ins(i);
        Ok(())
    }

    /// Turns it on or off. It still finishes what it is doing.
    pub fn set_on(&mut self, id: MachineId, on: bool) {
        let Ok(i) = self.is(id) else {
            return;
        };
        if self.state.machines[i].on != on {
            let before = self.gives(i);
            self.state.machines[i].on = on;
            self.changed_gives(i, before);
            self.soon(i);
        }
    }

    /// Lets it give another amount of power than its kind does: for the sun
    /// on a panel, or the wind.
    pub fn set_gives(&mut self, id: MachineId, gives: u32) {
        let Ok(i) = self.is(id) else {
            return;
        };
        let before = self.gives(i);
        self.state.machines[i].gives = Some(gives.into());
        if self.state.machines[i].net == NONE && gives > 0 {
            self.own_net(i);
        } else {
            self.changed_gives(i, before);
        }
    }

    /// Puts something in by hand, into its pipes too, and returns how much
    /// of it fitted.
    pub fn put(&mut self, id: MachineId, item: &str, n: u32) -> u32 {
        let (Ok(i), Some(item)) = (self.is(id), self.item(item)) else {
            // Nothing in the rules uses it, but a chest holds anything.
            let holds = self
                .machine(id)
                .is_some_and(|m| self.rules.kinds[m.kind as usize].holds > 0);
            return if holds {
                self.rules.name(item);
                self.put(id, item, n)
            } else {
                0
            };
        };
        let port = self.state.machines[i].ports.iter().find(|p| p.item == item);
        let Some(pool) = port.map(|p| p.pool) else {
            return self.accept(i, item, n);
        };
        let p = &mut self.state.pools[pool];
        let room = u32::try_from(p.room.saturating_sub(p.amount)).unwrap_or(u32::MAX);
        let n = n.min(room);
        p.amount += u64::from(n);
        self.soon_pool(pool);
        n
    }

    /// Takes something out by hand: what it made or holds, then what it
    /// would use, then what is in its pipes. Returns how much it got.
    pub fn take(&mut self, id: MachineId, item: &str, n: u32) -> u32 {
        let (Ok(i), Some(item)) = (self.is(id), self.item(item)) else {
            return 0;
        };
        let m = &mut self.state.machines[i];
        let mut got = take(&mut m.has, item, n);
        got += take(&mut m.takes, item, n - got);
        if let Some(port) = m.ports.iter().find(|p| p.item == item).copied()
            && got < n
        {
            let pool = &mut self.state.pools[port.pool];
            let more = u64::from(n - got).min(pool.amount);
            pool.amount -= more;
            got += more as u32;
            self.soon_pool(port.pool);
        }
        if got > 0 {
            self.soon(i);
            self.call_ins(i);
        }
        got
    }

    /// How much of something it made or holds.
    pub fn has(&self, id: MachineId, item: &str) -> u32 {
        let item = self.item(item);
        self.machine(id)
            .zip(item)
            .map_or(0, |(m, item)| count(&m.has, item))
    }

    /// All that it made or holds, by name.
    pub fn holds(&self, id: MachineId) -> Vec<(String, u32)> {
        self.machine(id)
            .map_or_else(Vec::new, |m| self.names(&m.has))
    }

    /// All that it will use, by name.
    pub fn stock(&self, id: MachineId) -> Vec<(String, u32)> {
        self.machine(id)
            .map_or_else(Vec::new, |m| self.names(&m.takes))
    }

    /// How much of something is in its pipes, and how much fits.
    pub fn piped(&self, id: MachineId, item: &str) -> Option<(u64, u64)> {
        let (m, item) = self.machine(id).zip(self.item(item))?;
        let port = m.ports.iter().find(|p| p.item == item)?;
        let pool = &self.state.pools[port.pool];
        Some((pool.amount, pool.room))
    }

    pub fn kind(&self, id: MachineId) -> Option<&str> {
        Some(&self.rules.kind_names[self.machine(id)?.kind as usize])
    }

    /// The recipe that it works on, or was told to do.
    pub fn recipe(&self, id: MachineId) -> Option<&str> {
        let m = self.machine(id)?;
        let recipe = m.work.map(|w| w.recipe).or(m.recipe)?;
        Some(&self.rules.recipe_names[recipe as usize])
    }

    pub fn is_on(&self, id: MachineId) -> bool {
        self.machine(id).is_some_and(|m| m.on)
    }

    /// How often it has done a recipe.
    pub fn done(&self, id: MachineId) -> u64 {
        self.machine(id).map_or(0, |m| m.done)
    }

    /// How much of something was made, and used up, by all of them so far.
    pub fn made_and_used(&self, item: &str) -> (u64, u64) {
        let of = |all: &std::collections::BTreeMap<Item, u64>| {
            self.item(item)
                .and_then(|i| all.get(&i))
                .copied()
                .unwrap_or(0)
        };
        (of(&self.state.made), of(&self.state.used))
    }

    /// How far it is with what it does, from 0 to 1.
    pub fn progress(&self, id: MachineId) -> f32 {
        let Some((m, work)) = self.machine(id).and_then(|m| Some((m, m.work?))) else {
            return 0.0;
        };
        let left = if self.rules.kinds[m.kind as usize].power == 0 {
            work.until.saturating_sub(self.state.now) as f64
        } else {
            let net = &self.state.nets[m.net];
            let worked = net.worked + net.rate * (self.state.now - net.since);
            work.until.saturating_sub(worked) as f64 / WHOLE as f64
        };
        let ticks = f64::from(self.rules.recipes[work.recipe as usize].ticks);
        (1.0 - left / ticks).clamp(0.0, 1.0) as f32
    }

    /// How long what it works on takes still, with all its power.
    pub(crate) fn ticks_left(&self, i: u32) -> u64 {
        let m = &self.state.machines[i];
        let Some(work) = m.work else {
            return 0;
        };
        if self.rules.kinds[m.kind as usize].power == 0 {
            return work.until.saturating_sub(self.state.now);
        }
        let net = &self.state.nets[m.net];
        let worked = net.worked + net.rate * (self.state.now - net.since);
        work.until.saturating_sub(worked).div_ceil(WHOLE)
    }

    /// The power on its wires.
    pub fn power(&self, id: MachineId) -> Option<Power> {
        let net = self.state.nets.get(self.machine(id)?.net)?;
        let ticks = self.state.now - net.since;
        let charge = if net.supply >= net.demand {
            net.charge + (net.supply - net.demand) * ticks
        } else if net.fed {
            net.charge.saturating_sub((net.demand - net.supply) * ticks)
        } else {
            net.charge
        };
        Some(Power {
            supply: net.supply,
            demand: net.demand,
            charge: charge.min(net.room),
            room: net.room,
            speed: net.rate as f32 / WHOLE as f32,
        })
    }

    /// How fast it works, or would: 1 with all the power it needs.
    pub fn speed(&self, id: MachineId) -> f32 {
        let Some(m) = self.machine(id) else {
            return 0.0;
        };
        if self.rules.kinds[m.kind as usize].power == 0 {
            return 1.0;
        }
        self.state.nets[m.net].rate as f32 / WHOLE as f32
    }

    pub fn doing(&self, id: MachineId) -> Doing {
        let Some(m) = self.machine(id) else {
            return Doing::Off;
        };
        let kind = &self.rules.kinds[m.kind as usize];
        if m.work.is_some() {
            let dark = kind.power > 0 && self.state.nets[m.net].rate == 0;
            return if dark { Doing::NoPower } else { Doing::Working };
        }
        if !m.on {
            return Doing::Off;
        }
        let choices = self.choices(id.0);
        if choices.is_empty() {
            return Doing::Stands;
        }
        let has_all = |r: &u16| {
            let takes = &self.rules.recipes[*r as usize].takes;
            takes.iter().all(|(item, n)| count(&m.takes, *item) >= *n)
        };
        if choices.iter().any(has_all) {
            Doing::Full
        } else {
            Doing::Lacks
        }
    }
}
