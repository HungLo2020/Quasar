//! What happens from tick to tick.
use crate::Machines;
use crate::rules::Item;
use crate::state::*;

impl Machines {
    /// One tick. Costs what happens in it, not how many machines there are.
    pub fn tick(&mut self) {
        self.state.now += 1;
        self.catch_up();
        while let Some(first) = self.state.events.first_entry() {
            if *first.key() > self.state.now {
                break;
            }
            for event in first.remove() {
                self.happened += 1;
                match event {
                    Event::Machine(i) => {
                        let machine = self.state.machines.get(i);
                        let own = |m: &&Machine| self.rules.kinds[m.kind as usize].power == 0;
                        let work = machine.filter(own).and_then(|m| m.work);
                        if work.is_some_and(|w| w.until == self.state.now) {
                            self.finish(i);
                        }
                    }
                    Event::Belt(i) => {
                        if self
                            .state
                            .belts
                            .get(i)
                            .is_some_and(|b| b.wakes == self.state.now)
                        {
                            self.try_belt(i);
                        }
                    }
                    Event::Net(i) => {
                        if self
                            .state
                            .nets
                            .get(i)
                            .is_some_and(|n| n.wakes == self.state.now)
                        {
                            self.wake_net(i);
                        }
                    }
                }
                self.catch_up();
            }
        }
        let mut dirty = std::mem::take(&mut self.state.dirty);
        for net in dirty.drain(..) {
            self.settle(net);
        }
        self.state.dirty = dirty;
    }

    /// The same as as many calls of [`tick`](Self::tick), without the ticks
    /// in which nothing happens: for the time that somebody was away. Stops
    /// after about `most` things that happen, and returns how many ticks
    /// are left to do.
    pub fn run(&mut self, ticks: u64, most: u64) -> u64 {
        let end = self.state.now.saturating_add(ticks);
        let stop = self.happened.saturating_add(most);
        while self.state.now < end && self.happened < stop {
            if self.state.todo.is_empty() && self.state.dirty.is_empty() {
                let next = self
                    .state
                    .events
                    .first_key_value()
                    .map_or(u64::MAX, |e| *e.0);
                if next > end {
                    self.state.now = end;
                    break;
                }
                self.state.now = next.max(self.state.now + 1) - 1;
            }
            self.tick();
        }
        end - self.state.now
    }

    /// Does what follows from what just happened.
    fn catch_up(&mut self) {
        while let Some(todo) = self.state.todo.pop_front() {
            self.happened += 1;
            match todo {
                Todo::Machine(i) => {
                    if let Some(m) = self.state.machines.get_mut(i) {
                        m.queued = false;
                        self.try_machine(i);
                    }
                }
                Todo::Belt(i) => {
                    if let Some(b) = self.state.belts.get_mut(i) {
                        b.queued = false;
                        self.try_belt(i);
                    }
                }
                Todo::Pool(i) => {
                    if let Some(p) = self.state.pools.get_mut(i) {
                        p.queued = false;
                        self.serve(i);
                    }
                }
            }
        }
    }

    pub(crate) fn soon(&mut self, i: u32) {
        let m = &mut self.state.machines[i];
        if !std::mem::replace(&mut m.queued, true) {
            self.state.todo.push_back(Todo::Machine(i));
        }
    }

    pub(crate) fn soon_belt(&mut self, i: u32) {
        let b = &mut self.state.belts[i];
        if !std::mem::replace(&mut b.queued, true) {
            self.state.todo.push_back(Todo::Belt(i));
        }
    }

    pub(crate) fn soon_pool(&mut self, i: u32) {
        let p = &mut self.state.pools[i];
        if !std::mem::replace(&mut p.queued, true) {
            self.state.todo.push_back(Todo::Pool(i));
        }
    }

    fn at(&mut self, tick: u64, event: Event) {
        self.state.events.entry(tick).or_default().push(event);
    }

    /// There is more to carry away.
    pub(crate) fn call_outs(&mut self, i: u32) {
        let m = &self.state.machines[i];
        let count = m.outs.len();
        for n in 0..count {
            let m = &self.state.machines[i];
            let belt = m.outs[(m.turn as usize + n) % count];
            self.soon_belt(belt);
        }
    }

    /// There is room for more.
    pub(crate) fn call_ins(&mut self, i: u32) {
        for n in 0..self.state.machines[i].ins.len() {
            let belt = self.state.machines[i].ins[n];
            self.soon_belt(belt);
        }
    }

    /// The recipes that it may do next.
    pub(crate) fn choices(&self, i: u32) -> &[u16] {
        let m = &self.state.machines[i];
        match &m.recipe {
            Some(one) => std::slice::from_ref(one),
            None => &self.rules.kinds[m.kind as usize].recipes,
        }
    }

    /// How much of something it keeps to work with.
    pub(crate) fn wants(&self, i: u32, item: Item) -> u32 {
        let recipes = self.choices(i).iter();
        let needs = recipes.map(|r| count(&self.rules.recipes[*r as usize].takes, item));
        needs.max().unwrap_or(0).saturating_mul(2)
    }

    /// How much of something fits in.
    pub(crate) fn fits(&self, i: u32, item: Item) -> u32 {
        let m = &self.state.machines[i];
        let kind = &self.rules.kinds[m.kind as usize];
        if kind.holds > 0 {
            let all: u32 = m.has.iter().map(|c| c.1).fold(0, u32::saturating_add);
            return kind.holds.saturating_sub(all);
        }
        self.wants(i, item).saturating_sub(count(&m.takes, item))
    }

    /// Puts in as much as fits, and says how much that was.
    pub(crate) fn accept(&mut self, i: u32, item: Item, n: u32) -> u32 {
        let n = n.min(self.fits(i, item));
        if n == 0 {
            return 0;
        }
        let m = &mut self.state.machines[i];
        if self.rules.kinds[m.kind as usize].holds > 0 {
            add(&mut m.has, item, n);
            self.call_outs(i);
        } else {
            add(&mut m.takes, item, n);
            self.soon(i);
        }
        n
    }

    /// Lets a machine work when it can.
    fn try_machine(&mut self, i: u32) {
        self.use_pipes(i);
        let m = &self.state.machines[i];
        if m.work.is_some() || !m.on {
            return;
        }
        let ready = |r: &&u16| {
            let recipe = &self.rules.recipes[**r as usize];
            recipe
                .takes
                .iter()
                .all(|(item, n)| count(&m.takes, *item) >= *n)
                && recipe
                    .makes
                    .iter()
                    .all(|(item, n)| count(&m.has, *item) <= *n)
        };
        let Some(recipe) = self.choices(i).iter().find(ready).copied() else {
            return;
        };
        let ticks = u64::from(self.rules.recipes[recipe as usize].ticks);
        let m = &mut self.state.machines[i];
        for (item, n) in &self.rules.recipes[recipe as usize].takes {
            take(&mut m.takes, *item, *n);
            *self.state.used.entry(*item).or_default() += u64::from(*n);
        }
        let kind = &self.rules.kinds[m.kind as usize];
        let (power, net) = (kind.power, m.net);
        let gives = m.gives.unwrap_or(kind.gives);
        if net != NONE && (power > 0 || gives > 0) {
            self.touch(net);
            let net = &mut self.state.nets[net];
            net.demand += power;
            net.supply += gives;
        }
        let until = if power > 0 {
            let n = &mut self.state.nets[net];
            let until = n.worked + ticks * WHOLE;
            n.queue.insert((until, i));
            until
        } else {
            let until = self.state.now + ticks;
            self.at(until, Event::Machine(i));
            until
        };
        self.state.machines[i].work = Some(Work { recipe, until });
        self.use_pipes(i);
        self.call_ins(i);
    }

    /// Its work is done.
    fn finish(&mut self, i: u32) {
        let m = &mut self.state.machines[i];
        let Some(work) = m.work.take() else {
            return;
        };
        m.done += 1;
        for (item, n) in &self.rules.recipes[work.recipe as usize].makes {
            add(&mut m.has, *item, *n);
            *self.state.made.entry(*item).or_default() += u64::from(*n);
        }
        self.stop_power(i);
        self.call_outs(i);
        self.soon(i);
    }

    /// It neither needs nor gives power any more. For one that worked.
    pub(crate) fn stop_power(&mut self, i: u32) {
        let m = &self.state.machines[i];
        let kind = &self.rules.kinds[m.kind as usize];
        let (power, gives) = (kind.power, m.gives.unwrap_or(kind.gives));
        if m.net != NONE && (power > 0 || gives > 0) {
            let net = m.net;
            self.touch(net);
            let net = &mut self.state.nets[net];
            net.demand = net.demand.saturating_sub(power);
            net.supply = net.supply.saturating_sub(gives);
        }
    }

    /// Fills up from the pipes, and empties into them.
    fn use_pipes(&mut self, i: u32) {
        for p in 0..self.state.machines[i].ports.len() {
            let port = self.state.machines[i].ports[p];
            let wants = self.wants(i, port.item);
            let m = &mut self.state.machines[i];
            let pool = &mut self.state.pools[port.pool];
            let lacks = wants.saturating_sub(count(&m.takes, port.item));
            let got = u32::try_from(pool.amount).unwrap_or(u32::MAX).min(lacks);
            pool.amount -= u64::from(got);
            add(&mut m.takes, port.item, got);
            let room = u32::try_from(pool.room.saturating_sub(pool.amount)).unwrap_or(u32::MAX);
            let put = if self.rules.kinds[m.kind as usize].holds > 0 {
                0
            } else {
                take(&mut m.has, port.item, room)
            };
            pool.amount += u64::from(put);
            let gives = put > 0 && !pool.takers.is_empty();
            let frees = got > 0 && !pool.givers.is_empty();
            if lacks > got && !port.takes {
                pool.takers.push_back(i);
                m.ports[p].takes = true;
            }
            if count(&m.has, port.item) > 0 && !port.gives {
                pool.givers.push_back(i);
                m.ports[p].gives = true;
            }
            if gives || frees {
                self.soon_pool(port.pool);
            }
        }
    }

    /// Lets those take and give that wait for it, one after the other.
    fn serve(&mut self, i: u32) {
        for is_taker in [true, false] {
            let pool = &self.state.pools[i];
            let waiting = if is_taker { &pool.takers } else { &pool.givers };
            for _ in 0..waiting.len() {
                let pool = &mut self.state.pools[i];
                if is_taker && pool.amount == 0 || !is_taker && pool.amount >= pool.room {
                    break;
                }
                let waiting = if is_taker {
                    &mut pool.takers
                } else {
                    &mut pool.givers
                };
                let Some(one) = waiting.pop_front() else {
                    break;
                };
                let ports = &mut self.state.machines[one].ports;
                if let Some(port) = ports.iter_mut().find(|p| p.pool == i) {
                    let waits = if is_taker {
                        &mut port.takes
                    } else {
                        &mut port.gives
                    };
                    *waits = false;
                }
                self.try_machine(one);
            }
        }
    }

    /// Unloads what has arrived, and loads what fits on.
    fn try_belt(&mut self, i: u32) {
        let now = self.state.now;
        let mut next = u64::MAX;
        let to = self.state.belts[i].to;
        if let Some(&(since, item, n)) = self.state.belts[i].things.front() {
            let there =
                (since + u64::from(self.state.belts[i].ticks)).max(self.state.belts[i].next_out);
            if there <= now {
                let put = self.accept(to, item, n);
                let b = &mut self.state.belts[i];
                if put == n {
                    b.things.pop_front();
                    b.next_out = now + u64::from(b.gap);
                    if let Some((since, ..)) = b.things.front() {
                        next = (since + u64::from(b.ticks)).max(b.next_out);
                    }
                } else {
                    b.things[0].2 -= put;
                }
            } else {
                next = there;
            }
        }
        let b = &self.state.belts[i];
        let m = &self.state.machines[b.from];
        // Only what they can use there, so that it doesn't get stuck.
        let is_chest = |m: u32| {
            let kind = self.state.machines[m].kind;
            self.rules.kinds[kind as usize].holds > 0
        };
        let into_chest = is_chest(b.to);
        let fits = |c: &&(Item, u32)| {
            b.only.is_none_or(|only| only == c.0) && (into_chest || self.wants(b.to, c.0) > 0)
        };
        let what = m.has.iter().find(fits);
        if let Some((item, there)) = what.copied()
            && b.things.len() < (b.ticks / b.gap).max(1) as usize
        {
            if b.next_in <= now {
                let (from, n) = (b.from, there.min(b.load));
                let m = &mut self.state.machines[from];
                take(&mut m.has, item, n);
                m.turn = m
                    .outs
                    .iter()
                    .position(|o| *o == i)
                    .map_or(0, |at| at as u32 + 1);
                let is_chest = self.rules.kinds[m.kind as usize].holds > 0;
                let has_more = n < there || !m.has.is_empty();
                let b = &mut self.state.belts[i];
                b.things.push_back((now, item, n));
                b.next_in = now + u64::from(b.gap);
                if b.things.len() == 1 {
                    next = (now + u64::from(b.ticks)).max(b.next_out);
                }
                if has_more {
                    next = next.min(self.state.belts[i].next_in);
                }
                if is_chest {
                    self.call_ins(from);
                } else {
                    self.soon(from);
                }
            } else {
                next = next.min(b.next_in);
            }
        }
        let b = &mut self.state.belts[i];
        if next != u64::MAX && b.wakes != next {
            b.wakes = next;
            self.at(next, Event::Belt(i));
        }
    }

    /// Brings a net up to now, before something about it changes.
    pub(crate) fn touch(&mut self, i: u32) {
        let now = self.state.now;
        let net = &mut self.state.nets[i];
        let ticks = now - net.since;
        net.worked += net.rate * ticks;
        if net.supply >= net.demand {
            let more = (net.supply - net.demand).saturating_mul(ticks);
            net.charge = net.charge.saturating_add(more).min(net.room);
        } else if net.fed {
            let less = (net.demand - net.supply).saturating_mul(ticks);
            net.charge = net.charge.saturating_sub(less);
        }
        net.since = now;
        if !std::mem::replace(&mut net.dirty, true) {
            self.state.dirty.push(i);
        }
    }

    fn wake_net(&mut self, i: u32) {
        self.touch(i);
        loop {
            let net = &mut self.state.nets[i];
            let Some(first) = net.queue.first().copied() else {
                break;
            };
            if first.0 > net.worked {
                break;
            }
            net.queue.pop_first();
            self.finish(first.1);
        }
    }

    /// Works out how quickly a net works from now on.
    fn settle(&mut self, i: u32) {
        if self.state.nets.get(i).is_none_or(|n| !n.dirty) {
            return;
        }
        // It may have changed before this tick.
        self.touch(i);
        let now = self.state.now;
        let net = &mut self.state.nets[i];
        net.dirty = false;
        let lacks = net.demand.saturating_sub(net.supply);
        net.fed = lacks > 0 && net.charge >= lacks;
        net.rate = if lacks == 0 || net.fed {
            WHOLE
        } else {
            net.supply * WHOLE / net.demand
        };
        let mut next = u64::MAX;
        if let Some((until, _)) = net.queue.first()
            && net.rate > 0
        {
            next = now + until.saturating_sub(net.worked).div_ceil(net.rate).max(1);
        }
        if net.fed {
            next = next.min(now + net.charge / lacks);
        }
        if next != u64::MAX && net.wakes != next {
            net.wakes = next;
            self.at(next, Event::Net(i));
        }
    }
}
