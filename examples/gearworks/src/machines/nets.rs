//! Wires and pipes: who is connected with whom. Only the nets that a change
//! touches are looked at.
use super::rules::{Item, MachineError};
use super::state::*;
use super::{MachineId, Machines};
use std::collections::BTreeSet;

impl Machines {
    /// How much power it gives now.
    pub(crate) fn gives(&self, i: u32) -> u64 {
        let m = &self.state.machines[i];
        let kind = &self.rules.kinds[m.kind as usize];
        let works = if kind.recipes.is_empty() {
            m.on
        } else {
            m.work.is_some()
        };
        if works {
            m.gives.unwrap_or(kind.gives)
        } else {
            0
        }
    }

    pub(crate) fn needs(&self, i: u32) -> u64 {
        let m = &self.state.machines[i];
        let works = m.work.is_some();
        if works {
            self.rules.kinds[m.kind as usize].power
        } else {
            0
        }
    }

    /// It gave `before`, and may give something else now.
    pub(crate) fn changed_gives(&mut self, i: u32, before: u64) {
        let (now, net) = (self.gives(i), self.state.machines[i].net);
        if now != before && net != NONE {
            self.touch(net);
            let net = &mut self.state.nets[net];
            net.supply = net.supply - before + now;
        }
    }

    pub(crate) fn own_net(&mut self, i: u32) {
        let kind = self.state.machines[i].kind;
        let net = Net {
            size: 1,
            supply: self.gives(i),
            room: self.rules.kinds[kind as usize].battery,
            since: self.state.now,
            ..Net::default()
        };
        let (net, _) = self.state.nets.add(net);
        self.state.machines[i].net = net;
        self.touch(net);
    }

    /// Everything on the wires of `from`.
    fn on_wires(&self, from: u32) -> Vec<u32> {
        reach(from, |i, next| next.extend(&self.state.machines[i].wires))
    }

    fn on_pipes(&self, from: u32, item: Item) -> Vec<u32> {
        reach(from, |i, next| {
            let pipes = self.state.machines[i].pipes.iter();
            next.extend(pipes.filter(|p| p.0 == item).map(|p| p.1));
        })
    }

    /// Connects two machines or poles, so that they share their power.
    pub fn wire(&mut self, a: MachineId, b: MachineId) -> Result<(), MachineError> {
        let (a, b) = (self.is(a)?, self.is(b)?);
        if a == b {
            return Err(MachineError::Itself);
        }
        if self.state.machines[a].wires.contains(&b) {
            return Ok(());
        }
        for i in [a, b] {
            if self.state.machines[i].net == NONE {
                self.own_net(i);
            }
        }
        let net = |i: u32| self.state.machines[i].net;
        let (na, nb) = (net(a), net(b));
        if na != nb {
            // The smaller one joins the larger one.
            let is_a = self.state.nets[na].size >= self.state.nets[nb].size;
            let (into, gone, from) = if is_a { (na, nb, b) } else { (nb, na, a) };
            self.touch(into);
            self.touch(gone);
            for i in self.on_wires(from) {
                self.state.machines[i].net = into;
            }
            let gone = self.state.nets.remove(gone).expect("it is there");
            let net = &mut self.state.nets[into];
            net.size += gone.size;
            net.supply += gone.supply;
            net.demand += gone.demand;
            net.room += gone.room;
            net.charge += gone.charge;
            for (until, i) in gone.queue {
                let until = until - gone.worked + net.worked;
                net.queue.insert((until, i));
                if let Some(work) = &mut self.state.machines[i].work {
                    work.until = until;
                }
            }
        }
        self.changes += 1;
        self.state.machines[a].wires.push(b);
        self.state.machines[b].wires.push(a);
        Ok(())
    }

    /// Takes the wire between two away.
    pub fn unwire(&mut self, a: MachineId, b: MachineId) {
        let (Ok(a), Ok(b)) = (self.is(a), self.is(b)) else {
            return;
        };
        if self.state.machines[a].wires.contains(&b) {
            self.changes += 1;
            self.state.machines[a].wires.retain(|w| *w != b);
            self.state.machines[b].wires.retain(|w| *w != a);
            self.split_net(self.state.machines[a].net, &[a, b]);
        }
    }

    /// Looks what is still connected, after wires went away from `ends`.
    fn split_net(&mut self, net: u32, ends: &[u32]) {
        let size = self.state.nets[net].size as usize;
        let mut parts: Vec<Vec<u32>> = Vec::new();
        let mut seen: BTreeSet<u32> = BTreeSet::new();
        for end in ends {
            if !seen.contains(end) {
                let part = self.on_wires(*end);
                if part.len() == size {
                    return;
                }
                seen.extend(&part);
                parts.push(part);
            }
        }
        self.touch(net);
        let old = self.state.nets.remove(net).expect("it is there");
        let mut left = old.charge;
        let mut room_left = old.room;
        for part in parts {
            let mut net = Net {
                size: part.len() as u32,
                worked: old.worked,
                rate: old.rate,
                since: old.since,
                ..Net::default()
            };
            for i in &part {
                let m = &self.state.machines[*i];
                let kind = &self.rules.kinds[m.kind as usize];
                net.room += kind.battery;
                net.supply += self.gives(*i);
                net.demand += self.needs(*i);
                if kind.power > 0
                    && let Some(work) = m.work
                {
                    net.queue.insert((work.until, *i));
                }
            }
            // What is stored is shared by how much fits.
            net.charge = share(left, net.room, room_left);
            left -= net.charge;
            room_left = room_left.saturating_sub(net.room);
            let (net, _) = self.state.nets.add(net);
            for i in part {
                self.state.machines[i].net = net;
            }
            self.touch(net);
        }
    }

    /// Connects two machines with a pipe for one thing, that much of which
    /// fits into it. All that is connected shares what is in the pipes.
    pub fn pipe(
        &mut self,
        a: MachineId,
        b: MachineId,
        item: &str,
        room: u32,
    ) -> Result<(), MachineError> {
        let (a, b) = (self.is(a)?, self.is(b)?);
        if a == b {
            return Err(MachineError::Itself);
        }
        let item = self.rules.name(item);
        if self.state.machines[a]
            .pipes
            .iter()
            .any(|p| (p.0, p.1) == (item, b))
        {
            return Ok(());
        }
        let [pa, pb] = [a, b].map(|i| self.port(i, item));
        let mut pool = pa;
        if pa != pb {
            let is_a = self.state.pools[pa].size >= self.state.pools[pb].size;
            let (into, gone, from) = if is_a { (pa, pb, b) } else { (pb, pa, a) };
            for i in self.on_pipes(from, item) {
                self.set_port(i, item, into);
            }
            let gone = self.state.pools.remove(gone).expect("it is there");
            let p = &mut self.state.pools[into];
            p.size += gone.size;
            p.amount += gone.amount;
            p.room += gone.room;
            p.takers.extend(gone.takers);
            p.givers.extend(gone.givers);
            pool = into;
        }
        self.state.pools[pool].room += u64::from(room);
        self.changes += 1;
        self.state.machines[a].pipes.push((item, b, room));
        self.state.machines[b].pipes.push((item, a, room));
        self.soon_pool(pool);
        self.soon(a);
        self.soon(b);
        Ok(())
    }

    /// Takes the pipe for one thing between two away, and what was in it.
    pub fn unpipe(&mut self, a: MachineId, b: MachineId, item: &str) {
        let (Ok(a), Ok(b), Some(item)) = (self.is(a), self.is(b), self.item(item)) else {
            return;
        };
        let pipes = &self.state.machines[a].pipes;
        if pipes.iter().any(|p| (p.0, p.1) == (item, b)) {
            self.state.machines[a]
                .pipes
                .retain(|p| (p.0, p.1) != (item, b));
            self.state.machines[b]
                .pipes
                .retain(|p| (p.0, p.1) != (item, a));
            self.split_pool(item, &[a, b]);
        }
    }

    fn port(&mut self, i: u32, item: Item) -> u32 {
        let m = &self.state.machines[i];
        if let Some(port) = m.ports.iter().find(|p| p.item == item) {
            return port.pool;
        }
        let (pool, _) = self.state.pools.add(Pool {
            item,
            size: 1,
            room: self.rules.kinds[m.kind as usize].tank,
            ..Pool::default()
        });
        self.set_port(i, item, pool);
        pool
    }

    fn set_port(&mut self, i: u32, item: Item, pool: u32) {
        let ports = &mut self.state.machines[i].ports;
        match ports.iter_mut().find(|p| p.item == item) {
            Some(port) => port.pool = pool,
            None => ports.push(Port {
                item,
                pool,
                takes: false,
                gives: false,
            }),
        }
    }

    /// Makes new pools of what is still connected with `ends`.
    fn split_pool(&mut self, item: Item, ends: &[u32]) {
        let port = |i: &u32| {
            let ports = &self.state.machines[*i].ports;
            ports.iter().find(|p| p.item == item).map(|p| p.pool)
        };
        let Some(old) = ends.iter().find_map(port) else {
            return;
        };
        let old = self.state.pools.remove(old).expect("it is there");
        let (mut left, mut room_left) = (old.amount, old.room);
        let mut seen: BTreeSet<u32> = BTreeSet::new();
        for end in ends {
            if seen.contains(end) {
                continue;
            }
            let part = self.on_pipes(*end, item);
            let alone = part.len() == 1;
            let mut pool = Pool {
                item,
                size: part.len() as u32,
                ..Pool::default()
            };
            let mut pipes = 0;
            for i in &part {
                let m = &self.state.machines[*i];
                pool.room += self.rules.kinds[m.kind as usize].tank;
                let own = m.pipes.iter().filter(|p| p.0 == item);
                pipes += own.map(|p| u64::from(p.2)).sum::<u64>();
            }
            pool.room += pipes / 2;
            pool.amount = share(left, pool.room, room_left).min(pool.room);
            left -= pool.amount;
            room_left = room_left.saturating_sub(pool.room);
            seen.extend(&part);
            let is_kept = !alone || pool.room > 0;
            let mine: BTreeSet<u32> = part.iter().copied().collect();
            let of = |all: &std::collections::VecDeque<u32>| {
                all.iter().copied().filter(|i| mine.contains(i)).collect()
            };
            if is_kept {
                (pool.takers, pool.givers) = (of(&old.takers), of(&old.givers));
                let (pool, _) = self.state.pools.add(pool);
                for i in part {
                    self.set_port(i, item, pool);
                }
                self.soon_pool(pool);
            } else {
                self.state.machines[*end].ports.retain(|p| p.item != item);
            }
        }
    }

    /// Takes a machine out of all nets, before it goes.
    pub(crate) fn leave_nets(&mut self, i: u32) {
        let near = std::mem::take(&mut self.state.machines[i].wires);
        for other in &near {
            self.state.machines[*other].wires.retain(|w| *w != i);
        }
        let net = self.state.machines[i].net;
        if net != NONE {
            let mut ends = vec![i];
            ends.extend(near);
            self.split_net(net, &ends);
            // It is alone in its own now.
            let own = self.state.machines[i].net;
            self.state.nets.remove(own);
            self.state.dirty.retain(|n| *n != own);
        }
        let pipes = std::mem::take(&mut self.state.machines[i].pipes);
        for port in self.state.machines[i].ports.clone() {
            let mut ends = vec![i];
            for (_, other, _) in pipes.iter().filter(|p| p.0 == port.item) {
                let there = &mut self.state.machines[*other].pipes;
                there.retain(|p| (p.0, p.1) != (port.item, i));
                ends.push(*other);
            }
            self.split_pool(port.item, &ends);
            let ports = &self.state.machines[i].ports;
            if let Some(own) = ports.iter().find(|p| p.item == port.item) {
                self.state.pools.remove(own.pool);
            }
        }
    }
}

/// All that `near` leads to, `from` first.
fn reach(from: u32, near: impl Fn(u32, &mut Vec<u32>)) -> Vec<u32> {
    let mut seen = std::collections::HashSet::from([from]);
    let (mut found, mut at, mut next) = (vec![from], 0, Vec::new());
    while let Some(i) = found.get(at).copied() {
        at += 1;
        near(i, &mut next);
        found.extend(next.drain(..).filter(|n| seen.insert(*n)));
    }
    found
}

/// The part of `all` for `part` of `whole`.
fn share(all: u64, part: u64, whole: u64) -> u64 {
    if whole == 0 {
        return 0;
    }
    (u128::from(all) * u128::from(part) / u128::from(whole)) as u64
}
