//! What is saved of machines, belts, power nets and pipes.
use crate::rules::{Counts, Item};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

pub(crate) const NONE: u32 = u32::MAX;
/// How much is done in a tick with all the power it needs.
pub(crate) const WHOLE: u64 = 1024;

/// Things with numbers that are used again, each time as another generation.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Slots<T> {
    all: Vec<(u32, Option<T>)>,
    free: Vec<u32>,
}

impl<T> Default for Slots<T> {
    fn default() -> Self {
        let (all, free) = (Vec::new(), Vec::new());
        Self { all, free }
    }
}

impl<T> Slots<T> {
    pub fn add(&mut self, thing: T) -> (u32, u32) {
        if let Some(at) = self.free.pop() {
            let slot = &mut self.all[at as usize];
            slot.1 = Some(thing);
            return (at, slot.0);
        }
        self.all.push((0, Some(thing)));
        (self.all.len() as u32 - 1, 0)
    }

    pub fn remove(&mut self, at: u32) -> Option<T> {
        let slot = self.all.get_mut(at as usize)?;
        let thing = slot.1.take()?;
        slot.0 = slot.0.wrapping_add(1);
        self.free.push(at);
        Some(thing)
    }

    pub fn get(&self, at: u32) -> Option<&T> {
        self.all.get(at as usize)?.1.as_ref()
    }

    pub fn get_mut(&mut self, at: u32) -> Option<&mut T> {
        self.all.get_mut(at as usize)?.1.as_mut()
    }

    pub fn generation(&self, at: u32) -> u32 {
        self.all[at as usize].0
    }

    pub fn is(&self, at: u32, generation: u32) -> bool {
        self.all
            .get(at as usize)
            .is_some_and(|s| s.0 == generation && s.1.is_some())
    }

    pub fn iter(&self) -> impl Iterator<Item = (u32, u32, &T)> {
        let all = self.all.iter().enumerate();
        all.filter_map(|(i, (g, t))| Some((i as u32, *g, t.as_ref()?)))
    }

    pub fn iter_mut(&mut self) -> impl Iterator<Item = &mut T> {
        self.all.iter_mut().filter_map(|s| s.1.as_mut())
    }

    pub fn len(&self) -> usize {
        self.all.len() - self.free.len()
    }

    /// Whether the free numbers are those of what is gone.
    pub fn is_whole(&self) -> bool {
        let free: BTreeSet<u32> = self.free.iter().copied().collect();
        let gone = self.all.iter().filter(|s| s.1.is_none()).count();
        free.len() == self.free.len()
            && gone == free.len()
            && free
                .iter()
                .all(|i| self.all.get(*i as usize).is_some_and(|s| s.1.is_none()))
    }
}

impl<T> std::ops::Index<u32> for Slots<T> {
    type Output = T;
    fn index(&self, at: u32) -> &T {
        self.get(at).expect("it is there")
    }
}

impl<T> std::ops::IndexMut<u32> for Slots<T> {
    fn index_mut(&mut self, at: u32) -> &mut T {
        self.get_mut(at).expect("it is there")
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub(crate) struct Work {
    pub recipe: u16,
    /// The tick when it is done; with power, how much the net has done then.
    pub until: u64,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub(crate) struct Port {
    pub item: Item,
    pub pool: u32,
    /// Whether it waits there to take, or to give.
    pub takes: bool,
    pub gives: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Machine {
    pub kind: u16,
    pub on: bool,
    pub queued: bool,
    pub recipe: Option<u16>,
    pub work: Option<Work>,
    /// What it will use, and what it has made or holds.
    pub takes: Counts,
    pub has: Counts,
    /// What it gives instead of what its kind does.
    pub gives: Option<u64>,
    pub done: u64,
    pub ins: Vec<u32>,
    pub outs: Vec<u32>,
    /// Which belt comes first the next time.
    pub turn: u32,
    pub net: u32,
    pub wires: Vec<u32>,
    pub ports: Vec<Port>,
    pub pipes: Vec<(Item, u32, u32)>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct Belt {
    pub from: u32,
    pub to: u32,
    pub ticks: u32,
    pub gap: u32,
    pub load: u32,
    pub only: Option<Item>,
    /// Since when each is on it, first the one that is furthest.
    pub things: VecDeque<(u64, Item, u32)>,
    pub next_in: u64,
    pub next_out: u64,
    pub wakes: u64,
    pub queued: bool,
}

/// Machines on the same wires.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct Net {
    pub size: u32,
    pub supply: u64,
    pub demand: u64,
    pub room: u64,
    pub charge: u64,
    /// How much of [`WHOLE`] is done each tick, and how much was so far.
    pub rate: u64,
    pub worked: u64,
    pub since: u64,
    pub fed: bool,
    /// Who works, by when each is done.
    pub queue: BTreeSet<(u64, u32)>,
    pub wakes: u64,
    pub dirty: bool,
}

/// Machines on the same pipes for one thing.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct Pool {
    pub item: Item,
    pub size: u32,
    pub amount: u64,
    pub room: u64,
    pub takers: VecDeque<u32>,
    pub givers: VecDeque<u32>,
    pub queued: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Event {
    Machine(u32),
    Belt(u32),
    Net(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Todo {
    Machine(u32),
    Belt(u32),
    Pool(u32),
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct State {
    pub now: u64,
    pub machines: Slots<Machine>,
    pub belts: Slots<Belt>,
    pub nets: Slots<Net>,
    pub pools: Slots<Pool>,
    pub events: BTreeMap<u64, Vec<Event>>,
    pub todo: VecDeque<Todo>,
    pub dirty: Vec<u32>,
    /// How much was made and used up, ever.
    pub made: BTreeMap<Item, u64>,
    pub used: BTreeMap<Item, u64>,
}

pub(crate) fn count(counts: &Counts, item: Item) -> u32 {
    counts
        .binary_search_by_key(&item, |c| c.0)
        .map_or(0, |i| counts[i].1)
}

pub(crate) fn add(counts: &mut Counts, item: Item, n: u32) {
    if n == 0 {
        return;
    }
    match counts.binary_search_by_key(&item, |c| c.0) {
        Ok(i) => counts[i].1 = counts[i].1.saturating_add(n),
        Err(i) => counts.insert(i, (item, n)),
    }
}

/// Takes up to `n`, and says how many it got.
pub(crate) fn take(counts: &mut Counts, item: Item, n: u32) -> u32 {
    let Ok(i) = counts.binary_search_by_key(&item, |c| c.0) else {
        return 0;
    };
    let got = n.min(counts[i].1);
    counts[i].1 -= got;
    if counts[i].1 == 0 {
        counts.remove(i);
    }
    got
}
