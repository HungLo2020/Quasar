//! Saving and loading. The rules are saved along, so that they may change in
//! between.
use crate::Machines;
use crate::rules::{Compiled, Kind, MachineError, MachineRules};
use crate::state::{Event, NONE, State, WHOLE};
use serde::{Deserialize, Serialize};

#[derive(Serialize)]
struct Saving<'a> {
    rules: &'a MachineRules,
    items: &'a [String],
    state: &'a State,
}

#[derive(Deserialize)]
struct Saved {
    rules: MachineRules,
    items: Vec<String>,
    state: State,
}

impl Serialize for Machines {
    fn serialize<S: serde::Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        let saving = Saving {
            rules: &self.rules.source,
            items: &self.rules.items,
            state: &self.state,
        };
        saving.serialize(to)
    }
}

impl<'de> Deserialize<'de> for Machines {
    fn deserialize<D: serde::Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        let saved = Saved::deserialize(from)?;
        saved.rules.check().map_err(D::Error::custom)?;
        let machines = Self {
            rules: Compiled::new(&saved.rules, &saved.items),
            state: saved.state,
            happened: 0,
            changes: 0,
        };
        if !machines.is_whole() {
            return Err(D::Error::custom("something in it leads nowhere"));
        }
        Ok(machines)
    }
}

impl Machines {
    /// Everything there is, as readable text. It can be serialized with
    /// `serde` too.
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("only numbers and names")
    }

    /// Goes on where [`to_json`](Self::to_json) was. The rules may have
    /// changed since, as with [`set_rules`](Self::set_rules).
    pub fn from_json(rules: &MachineRules, json: &str) -> Result<Self, MachineError> {
        let mut machines: Self =
            serde_json::from_str(json).map_err(|e| MachineError::Saved(e.to_string()))?;
        machines.set_rules(rules)?;
        Ok(machines)
    }

    /// Changes the rules while it runs, as after a file was edited. Machines
    /// of a kind that is gone are gone, and so is work on a recipe that is.
    pub fn set_rules(&mut self, rules: &MachineRules) -> Result<(), MachineError> {
        if *rules == self.rules.source {
            return Ok(());
        }
        rules.check()?;
        let ids: Vec<_> = self.iter().collect();
        // By the old rules still.
        let nets: Vec<u32> = self.state.nets.iter().map(|(i, ..)| i).collect();
        for net in &nets {
            self.touch(*net);
        }
        let left: Vec<u64> = ids.iter().map(|id| self.ticks_left(id.0)).collect();
        let mut new = Compiled::new(rules, &self.rules.items);
        // What is gone is this until it is removed.
        let gone = new.kinds.len() as u16;
        new.kinds.push(Kind::default());
        let old = std::mem::replace(&mut self.rules, new);
        for net in &nets {
            let net = &mut self.state.nets[*net];
            (net.supply, net.demand, net.room) = (0, 0, 0);
            net.queue.clear();
        }
        for pool in self.state.pools.iter_mut() {
            pool.room = 0;
        }
        for (id, left) in ids.iter().zip(left) {
            let m = &mut self.state.machines[id.0];
            m.kind = self
                .rules
                .kind(&old.kind_names[m.kind as usize])
                .unwrap_or(gone);
            let kind = &self.rules.kinds[m.kind as usize];
            let number = |r: u16| {
                let r = self.rules.recipe(&old.recipe_names[r as usize])?;
                kind.recipes.contains(&r).then_some(r)
            };
            m.recipe = m.recipe.and_then(number);
            m.work = m.work.and_then(|mut work| {
                work.recipe = number(work.recipe)?;
                Some(work)
            });
            for port in &m.ports {
                let pipes = m.pipes.iter().filter(|p| p.0 == port.item);
                // Each pipe is counted from both of its ends.
                let pipes: u64 = pipes.map(|p| u64::from(p.2)).sum();
                self.state.pools[port.pool].room += kind.tank * 2 + pipes;
            }
            if m.net == NONE && (kind.power > 0 || kind.gives > 0 || kind.battery > 0) {
                self.own_net(id.0);
            } else if m.net != NONE {
                let (gives, needs) = (self.gives(id.0), self.needs(id.0));
                let kind = &self.rules.kinds[self.state.machines[id.0].kind as usize];
                let net = &mut self.state.nets[self.state.machines[id.0].net];
                net.supply += gives;
                net.demand += needs;
                net.room += kind.battery;
            }
            let m = &mut self.state.machines[id.0];
            if let Some(work) = &mut m.work {
                if self.rules.kinds[m.kind as usize].power > 0 {
                    let net = &mut self.state.nets[m.net];
                    work.until = net.worked + left * WHOLE;
                    net.queue.insert((work.until, id.0));
                } else {
                    work.until = self.state.now + left.max(1);
                    let events = self.state.events.entry(work.until).or_default();
                    events.push(Event::Machine(id.0));
                }
            }
        }
        for net in self.state.nets.iter_mut() {
            net.charge = net.charge.min(net.room);
        }
        for pool in self.state.pools.iter_mut() {
            pool.room /= 2;
            pool.amount = pool.amount.min(pool.room);
        }
        for id in ids {
            if self.state.machines[id.0].kind == gone {
                self.remove(id);
            } else {
                self.soon(id.0);
                self.call_ins(id.0);
                self.call_outs(id.0);
            }
        }
        self.rules.kinds.pop();
        Ok(())
    }

    /// Whether everything leads to something that is there.
    fn is_whole(&self) -> bool {
        let (s, rules) = (&self.state, &self.rules);
        let machine = |i: &u32| s.machines.get(*i).is_some();
        let belt = |i: &u32| s.belts.get(*i).is_some();
        let item = |i: u16| usize::from(i) < rules.items.len();
        let recipe = |i: u16| usize::from(i) < rules.recipes.len();
        s.machines.is_whole()
            && s.belts.is_whole()
            && s.nets.is_whole()
            && s.pools.is_whole()
            && s.machines.iter().all(|(_, _, m)| {
                usize::from(m.kind) < rules.kinds.len() && {
                    let kind = &rules.kinds[usize::from(m.kind)];
                    let has_net = s.nets.get(m.net).is_some();
                    let needs_net = kind.power > 0 || kind.gives > 0 || kind.battery > 0;
                    (has_net || m.net == NONE && !needs_net && m.wires.is_empty())
                        && m.recipe
                            .into_iter()
                            .chain(m.work.map(|w| w.recipe))
                            .all(recipe)
                        && m.takes.iter().chain(&m.has).all(|c| item(c.0))
                        && m.ins.iter().chain(&m.outs).all(belt)
                        && m.wires.iter().all(machine)
                        && m.pipes.iter().all(|p| item(p.0) && machine(&p.1))
                        && m.pipes
                            .iter()
                            .all(|p| m.ports.iter().any(|o| o.item == p.0))
                        && m.ports.iter().all(|p| s.pools.get(p.pool).is_some())
                }
            })
            && s.belts.iter().all(|(_, _, b)| {
                machine(&b.from)
                    && machine(&b.to)
                    && b.ticks > 0
                    && b.gap > 0
                    && b.only.is_none_or(item)
                    && b.things.iter().all(|t| t.0 <= s.now && item(t.1))
            })
            && s.nets.iter().all(|(_, _, n)| {
                n.since <= s.now && n.rate <= WHOLE && n.queue.iter().all(|q| machine(&q.1))
            })
            && s.pools
                .iter()
                .all(|(_, _, p)| item(p.item) && p.takers.iter().chain(&p.givers).all(machine))
            && s.made.keys().chain(s.used.keys()).all(|i| item(*i))
            && s.events.keys().all(|tick| *tick > s.now)
    }

    /// A number that is the same for the same state, to compare two of them.
    pub fn fingerprint(&self) -> u64 {
        self.to_json()
            .bytes()
            .fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
                (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
            })
    }
}
