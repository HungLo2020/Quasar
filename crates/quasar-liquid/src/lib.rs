//! Liquids in worlds made of cells: they fall, spread, level out and go to
//! sleep when they are still.
//!
//! [`Liquids`] moves what is in a [`LiquidSpace`], which is anything that can
//! say how much liquid a cell has and whether liquid can be in it: a tile
//! map, blocks, or the game's own grid. The same rules work for tiles seen
//! from the side and for blocks. Amounts are whole numbers and only ever
//! move, so nothing is made or lost.
//!
//! ```
//! use quasar_liquid::{Cell, FULL, Flow, Layout, Liquid, LiquidSpace, Liquids};
//! use std::collections::HashMap;
//!
//! /// A pit, 4 cells wide and open at the top.
//! #[derive(Default)]
//! struct Pit(HashMap<Cell, Liquid>);
//! impl LiquidSpace for Pit {
//!     fn liquid(&self, at: Cell) -> Liquid {
//!         self.0.get(&at).copied().unwrap_or_default()
//!     }
//!     fn set_liquid(&mut self, at: Cell, liquid: Liquid) {
//!         self.0.insert(at, liquid);
//!     }
//!     fn open(&self, [x, y, _]: Cell) -> bool {
//!         (0..4).contains(&x) && y < 10
//!     }
//! }
//!
//! let water = 1;
//! let mut pit = Pit::default();
//! let mut liquids = Liquids::new(Layout::Tiles, vec![Flow::default()]);
//! liquids.pour(&mut pit, [1, 0, 0], water, 2 * FULL);
//! while liquids.awake() > 0 {
//!     liquids.tick(&mut pit, 1000);
//! }
//! // Two cells' worth in a pit of four: each is half full.
//! assert_eq!(pit.liquid([3, 9, 0]), Liquid::new(water, FULL / 2));
//! ```
mod rules;

pub use rules::{LiquidError, LiquidKind, LiquidRules};

use quasar_core::FxHashSet;
use std::collections::BTreeMap;

/// The place of a cell: X, Y, Z. Tiles have Z 0.
pub type Cell = [i32; 3];

/// How much liquid a whole cell holds.
pub const FULL: u16 = 1000;

/// How many kinds of liquid there can be.
pub const MOST_KINDS: usize = 63;

/// How far to each side a cell levels with others at once.
const REACH: usize = 16;

/// Liquid whose surface differs by no more than this is leveled only every
/// [`LATER`]-th round. In a large lake that is most of it.
const NEARLY: u16 = FULL / 20;
const LATER: u32 = 8;

/// How many entries [`Liquids::take_reached`] and [`Liquids::take_meetings`]
/// collect at most, for games that never call them.
const MOST_EVENTS: usize = 1 << 16;

/// The liquid in a cell, in 16 bits.
#[derive(Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Liquid(u16);

impl std::fmt::Debug for Liquid {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Liquid({}, {})", self.kind(), self.amount())
    }
}

impl Liquid {
    pub const NONE: Self = Self(0);

    /// `kind` is 1 to [`MOST_KINDS`], `amount` up to [`FULL`]. Without an
    /// amount it is [`NONE`](Self::NONE).
    pub fn new(kind: u8, amount: u16) -> Self {
        debug_assert!((1..=MOST_KINDS).contains(&(kind as usize)) || amount == 0);
        if amount == 0 {
            return Self::NONE;
        }
        Self(u16::from(kind) << 10 | amount.min(FULL))
    }

    /// 0 for no liquid.
    pub fn kind(self) -> u8 {
        (self.0 >> 10) as u8
    }

    pub fn amount(self) -> u16 {
        self.0 & 1023
    }

    /// How much of the cell it fills, from 0 to 1.
    pub fn part(self) -> f32 {
        f32::from(self.amount()) / f32::from(FULL)
    }

    pub fn is_none(self) -> bool {
        self.0 == 0
    }

    /// For keeping it in a layer of numbers.
    pub fn to_bits(self) -> u16 {
        self.0
    }

    /// What [`to_bits`](Self::to_bits) gave; anything else is no liquid.
    pub fn from_bits(bits: u16) -> Self {
        let new = Self(bits);
        if new.kind() == 0 || new.amount() == 0 || new.amount() > FULL {
            return Self::NONE;
        }
        new
    }
}

/// Cells with liquid in them.
pub trait LiquidSpace {
    /// The liquid there; none in places that are not loaded.
    fn liquid(&self, at: Cell) -> Liquid;
    fn set_liquid(&mut self, at: Cell, liquid: Liquid);
    /// Whether liquid can be there: not in something solid, not outside of
    /// the world, and not where nothing is loaded.
    fn open(&self, at: Cell) -> bool;
}

/// Which way is down, and to how many sides liquid spreads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    /// Tiles seen from the side: Y grows downward, and liquid goes left and
    /// right.
    Tiles,
    /// Blocks: Y grows upward, and liquid goes along X and Z.
    Voxels,
}

const ALONG: [Cell; 2] = [[1, 0, 0], [0, 0, 1]];

fn step([x, y, z]: Cell, [dx, dy, dz]: Cell, times: i32) -> Cell {
    [x + dx * times, y + dy * times, z + dz * times]
}

impl Layout {
    fn axes(self) -> &'static [Cell] {
        match self {
            Self::Tiles => &ALONG[..1],
            Self::Voxels => &ALONG,
        }
    }

    /// The cell above.
    pub fn above(self, [x, y, z]: Cell) -> Cell {
        match self {
            Self::Tiles => [x, y - 1, z],
            Self::Voxels => [x, y + 1, z],
        }
    }

    /// The cell below.
    pub fn below(self, [x, y, z]: Cell) -> Cell {
        match self {
            Self::Tiles => [x, y + 1, z],
            Self::Voxels => [x, y - 1, z],
        }
    }

    /// Larger is higher up.
    fn height(self, y: i32) -> i32 {
        match self {
            Self::Tiles => -y,
            Self::Voxels => y,
        }
    }

    /// The cells beside it at the same height.
    pub fn beside(self, at: Cell) -> impl Iterator<Item = Cell> {
        self.axes()
            .iter()
            .flat_map(move |axis| [step(at, *axis, -1), step(at, *axis, 1)])
    }

    /// Which liquid a box is in most, and how much of the box is in it, from
    /// 0 to 1. The corners are in cells, the least of each first; with
    /// [`Tiles`](Self::Tiles) their Z is not used.
    pub fn in_liquid(
        self,
        space: &impl LiquidSpace,
        least: [f32; 3],
        most: [f32; 3],
    ) -> Option<(u8, f32)> {
        let mut sums: Vec<(u8, f32)> = Vec::new();
        let range = |i: usize| {
            if self == Self::Tiles && i == 2 {
                return 0..=0;
            }
            least[i].floor() as i32..=(most[i].ceil() as i32 - 1).max(least[i].floor() as i32)
        };
        // How much of the box is between two places on an axis.
        let part = |i: usize, from: f32, to: f32| {
            if self == Self::Tiles && i == 2 {
                return 1.0;
            }
            let size = (most[i] - least[i]).max(1e-6);
            ((to.min(most[i]) - from.max(least[i])) / size).clamp(0.0, 1.0)
        };
        for z in range(2) {
            for y in range(1) {
                for x in range(0) {
                    let liquid = space.liquid([x, y, z]);
                    if liquid.is_none() {
                        continue;
                    }
                    let (bottom, top) = match self {
                        Self::Tiles => (y as f32 + 1.0 - liquid.part(), y as f32 + 1.0),
                        Self::Voxels => (y as f32, y as f32 + liquid.part()),
                    };
                    let wet = part(0, x as f32, x as f32 + 1.0)
                        * part(1, bottom, top)
                        * part(2, z as f32, z as f32 + 1.0);
                    match sums.iter_mut().find(|(kind, _)| *kind == liquid.kind()) {
                        Some((_, sum)) => *sum += wet,
                        None => sums.push((liquid.kind(), wet)),
                    }
                }
            }
        }
        sums.into_iter()
            .filter(|(_, part)| *part > 0.0)
            .max_by(|a, b| a.1.total_cmp(&b.1))
    }
}

/// How one kind of liquid moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Flow {
    /// It moves one cell in this many ticks.
    pub every: u32,
    /// It doesn't spread further over the ground when it would get thinner
    /// than this, of [`FULL`].
    pub thinnest: u16,
}

impl Default for Flow {
    fn default() -> Self {
        Self {
            every: 1,
            thinnest: FULL / 50,
        }
    }
}

/// A liquid wants to go where another kind is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Meeting {
    /// Where the liquid is that moved.
    pub at: Cell,
    pub kind: u8,
    /// Where the other one is.
    pub other_at: Cell,
    pub other: u8,
}

/// What a tick did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ticked {
    /// Cells looked at. This is what the work limit counts.
    pub work: usize,
    /// Cells whose liquid changed.
    pub changed: usize,
}

/// Cells to look at, the lowest first.
type Queue = BTreeMap<i32, FxHashSet<Cell>>;

#[derive(Default)]
struct Kind {
    flow: Flow,
    /// What is left of this round.
    now: Queue,
    /// The cells of one height that are being looked at, the last one first.
    row: Vec<Cell>,
    next: Queue,
    /// Cells that are nearly level: they can wait for a few rounds.
    later: Queue,
    rounds: u32,
    /// Ticks since the round began.
    since: u32,
    /// Cells of the row that were levelled in this round, by axis.
    level: [FxHashSet<Cell>; 2],
}

/// Moves liquid, and knows which of it is not still.
pub struct Liquids {
    layout: Layout,
    kinds: Vec<Kind>,
    /// Which kind goes first.
    turn: usize,
    met: FxHashSet<Meeting>,
    /// Places that had none before.
    reached: Vec<Cell>,
    run: Vec<(Cell, u16)>,
}

impl Liquids {
    /// `flows` says how each kind moves, from kind 1 on.
    pub fn new(layout: Layout, flows: Vec<Flow>) -> Self {
        assert!(flows.len() <= MOST_KINDS, "at most {MOST_KINDS} liquids");
        let kinds = flows
            .into_iter()
            .map(|flow| Kind {
                flow,
                ..Kind::default()
            })
            .collect();
        Self {
            layout,
            kinds,
            turn: 0,
            met: FxHashSet::default(),
            reached: Vec::new(),
            run: Vec::new(),
        }
    }

    pub fn layout(&self) -> Layout {
        self.layout
    }

    /// Changes how the kinds move.
    pub fn set_flows(&mut self, flows: &[Flow]) {
        for (kind, flow) in self.kinds.iter_mut().zip(flows) {
            kind.flow = *flow;
        }
    }

    /// How many cells may still move. 0 means that all is still, and a tick
    /// costs nothing.
    pub fn awake(&self) -> usize {
        let count = |q: &Queue| q.values().map(FxHashSet::len).sum::<usize>();
        self.kinds
            .iter()
            .map(|k| count(&k.now) + k.row.len() + count(&k.next) + count(&k.later))
            .sum()
    }

    /// Whether nothing moves.
    pub fn is_still(&self) -> bool {
        self.kinds.iter().all(|k| {
            let queues = [&k.now, &k.next, &k.later];
            k.row.is_empty() && queues.iter().all(|q| q.is_empty())
        })
    }

    /// Where different liquids met since this was last asked, in order. Up to
    /// 65,536 of them are kept.
    pub fn take_meetings(&mut self) -> Vec<Meeting> {
        let mut met: Vec<_> = self.met.drain().collect();
        met.sort_unstable();
        met
    }

    /// Where liquid came in ticks since this was last asked, to places that
    /// had none. Some of it may have gone on since. Up to 65,536 are kept.
    pub fn take_reached(&mut self) -> Vec<Cell> {
        std::mem::take(&mut self.reached)
    }

    fn rouse(&mut self, space: &impl LiquidSpace, at: Cell) {
        let kind = space.liquid(at).kind();
        if kind > 0
            && let Some(kind) = self.kinds.get_mut(kind as usize - 1)
        {
            let row = kind.next.entry(self.layout.height(at[1])).or_default();
            row.insert(at);
        }
    }

    /// Call this where something was dug, built, poured or taken: what is
    /// there and around it looks whether it can move.
    pub fn wake(&mut self, space: &impl LiquidSpace, at: Cell) {
        let above = self.layout.above(at);
        self.rouse(space, at);
        self.rouse(space, above);
        for at in self.layout.beside(at).chain(self.layout.beside(above)) {
            self.rouse(space, at);
        }
    }

    /// Wakes the liquid of one cell if it could move. For everything that
    /// was just loaded, and for what is beside it.
    pub fn check(&mut self, space: &impl LiquidSpace, at: Cell) {
        let own = space.liquid(at);
        if own.is_none() {
            return;
        }
        let goes = |to: Cell, room: u16| {
            let other = space.liquid(to);
            (other.is_none() || other.kind() == own.kind())
                && other.amount() < room
                && space.open(to)
        };
        let loose = !space.open(at)
            || goes(self.layout.below(at), FULL)
            || (self.layout.beside(at)).any(|to| goes(to, own.amount().saturating_sub(1)));
        if loose {
            self.rouse(space, at);
        }
    }

    /// Puts liquid in a cell and, when that is full, in those above it.
    /// Returns what did not fit: where the way up is blocked, or by another
    /// liquid.
    pub fn pour(&mut self, space: &mut impl LiquidSpace, at: Cell, kind: u8, amount: u16) -> u16 {
        let mut left = amount;
        let mut to = at;
        while left > 0 && space.open(to) {
            let there = space.liquid(to);
            if !there.is_none() && there.kind() != kind {
                break;
            }
            let more = left.min(FULL - there.amount());
            if more > 0 {
                space.set_liquid(to, Liquid::new(kind, there.amount() + more));
                self.wake(space, to);
                left -= more;
            }
            to = self.layout.above(to);
        }
        left
    }

    /// Takes up to `amount` out of a cell, and returns what it was.
    pub fn take(&mut self, space: &mut impl LiquidSpace, at: Cell, amount: u16) -> Liquid {
        let there = space.liquid(at);
        let taken = amount.min(there.amount());
        if taken > 0 {
            space.set_liquid(at, Liquid::new(there.kind(), there.amount() - taken));
            self.wake(space, at);
        }
        Liquid::new(there.kind(), taken)
    }

    /// Moves what isn't still, looking at about `work` cells at most. What
    /// is left goes on in the next tick, so a flood gets slower and the game
    /// doesn't.
    pub fn tick(&mut self, space: &mut impl LiquidSpace, work: usize) -> Ticked {
        let mut done = Ticked::default();
        let count = self.kinds.len();
        for i in 0..count {
            let index = (self.turn + i) % count;
            let kind = &mut self.kinds[index];
            kind.since = kind.since.saturating_add(1);
            if kind.now.is_empty() && kind.row.is_empty() {
                let any = !kind.next.is_empty() || !kind.later.is_empty();
                if !any || kind.since < kind.flow.every {
                    continue;
                }
                kind.rounds = kind.rounds.wrapping_add(1);
                if kind.next.is_empty() || kind.rounds.is_multiple_of(LATER) {
                    for (height, row) in std::mem::take(&mut kind.later) {
                        kind.next.entry(height).or_default().extend(row);
                    }
                }
                kind.since = 0;
                kind.now = std::mem::take(&mut kind.next);
            }
            // An equal share of what is left, so that later kinds get theirs.
            let most = done.work + (work.saturating_sub(done.work)).div_ceil(count - i);
            while done.work < most {
                let kind = &mut self.kinds[index];
                let Some(at) = kind.row.pop() else {
                    let Some((_, row)) = kind.now.pop_first() else {
                        break;
                    };
                    kind.row.extend(row);
                    kind.row.sort_unstable();
                    kind.level.iter_mut().for_each(FxHashSet::clear);
                    continue;
                };
                self.flow(space, index, at, &mut done);
            }
        }
        if count > 0 {
            self.turn = (self.turn + 1) % count;
        }
        done
    }

    fn put(&mut self, space: &mut impl LiquidSpace, at: Cell, liquid: Liquid, done: &mut Ticked) {
        let before = space.liquid(at).amount();
        space.set_liquid(at, liquid);
        done.changed += 1;
        if before == 0 && self.reached.len() < MOST_EVENTS {
            self.reached.push(at);
        }
        let above = self.layout.above(at);
        self.rouse(space, at);
        self.rouse(space, above);
        for at in self.layout.beside(at) {
            self.rouse(space, at);
        }
        if before == FULL {
            // What lies thin beside the cell above can fall in now.
            for at in self.layout.beside(above) {
                self.rouse(space, at);
            }
        }
    }

    /// How much a cell can still take of a kind. Notes when another kind is
    /// in the way.
    fn room(&mut self, space: &impl LiquidSpace, from: Cell, kind: u8, to: Cell) -> Option<Liquid> {
        if !space.open(to) {
            return None;
        }
        let there = space.liquid(to);
        if !there.is_none() && there.kind() != kind {
            if self.met.len() < MOST_EVENTS {
                self.met.insert(Meeting {
                    at: from,
                    kind,
                    other_at: to,
                    other: there.kind(),
                });
            }
            return None;
        }
        Some(there)
    }

    /// Whether what is there would fall.
    fn falls(&self, space: &impl LiquidSpace, at: Cell, kind: u8) -> bool {
        let below = self.layout.below(at);
        let there = space.liquid(below);
        there.amount() < FULL && (there.is_none() || there.kind() == kind) && space.open(below)
    }

    fn flow(&mut self, space: &mut impl LiquidSpace, index: usize, at: Cell, done: &mut Ticked) {
        done.work += 1;
        let kind = index as u8 + 1;
        let own = space.liquid(at);
        if own.kind() != kind {
            return;
        }
        if !space.open(at) {
            self.squeeze(space, at, own, done);
            return;
        }
        let below = self.layout.below(at);
        if let Some(there) = self.room(space, at, kind, below) {
            let more = own.amount().min(FULL - there.amount());
            if more > 0 {
                self.put(space, below, Liquid::new(kind, there.amount() + more), done);
                self.put(space, at, Liquid::new(kind, own.amount() - more), done);
                if more == own.amount() {
                    return;
                }
                // The cell below is full now: the rest lies on it.
            }
        }
        if self.deep(space, at, kind) {
            self.press(space, at, kind, done);
            return;
        }
        for (i, axis) in self.layout.axes().iter().enumerate() {
            if !self.kinds[index].level[i].contains(&at) {
                self.level(space, index, at, i, *axis, done);
            }
        }
    }

    /// Whether more of the same is above.
    fn deep(&self, space: &impl LiquidSpace, at: Cell, kind: u8) -> bool {
        space.liquid(self.layout.above(at)).kind() == kind
    }

    /// Fills the cells beside one that is under others, which fall in after
    /// it. So only the surface has to be leveled, and not all of a deep lake.
    fn press(&mut self, space: &mut impl LiquidSpace, at: Cell, kind: u8, done: &mut Ticked) {
        let mut own = space.liquid(at).amount();
        let before = own;
        for to in self.layout.beside(at) {
            done.work += 1;
            let Some(there) = self.room(space, at, kind, to) else {
                continue;
            };
            let more = own.min(FULL - there.amount());
            // A cell with much less is one that liquid falls through, as into
            // a drain. What comes from above doesn't fill it fast enough.
            let low = there.amount() + FULL / 4 < own;
            if more > 0 && (low || !self.deep(space, to, kind)) {
                self.put(space, to, Liquid::new(kind, there.amount() + more), done);
                own -= more;
            }
        }
        if own != before {
            self.put(space, at, Liquid::new(kind, own), done);
        }
    }

    /// Something was built where liquid is: it goes up and to the sides. What
    /// has nowhere to go stays inside until that is dug away.
    fn squeeze(&mut self, space: &mut impl LiquidSpace, at: Cell, own: Liquid, done: &mut Ticked) {
        let mut left = own.amount();
        let mut to = self.layout.above(at);
        let mut ways: Vec<Cell> = self.layout.beside(at).collect();
        for _ in 0..REACH {
            ways.push(to);
            if !space.open(to) {
                break;
            }
            to = self.layout.above(to);
        }
        for to in ways {
            let there = space.liquid(to);
            let fits = space.open(to) && (there.is_none() || there.kind() == own.kind());
            let more = left.min(FULL - there.amount());
            if fits && more > 0 {
                self.put(
                    space,
                    to,
                    Liquid::new(own.kind(), there.amount() + more),
                    done,
                );
                left -= more;
            }
        }
        if left < own.amount() {
            space.set_liquid(at, Liquid::new(own.kind(), left));
            done.changed += 1;
        }
    }

    /// Evens out the liquid around a cell along one axis, and lets it spread
    /// one cell further at both ends.
    fn level(
        &mut self,
        space: &mut impl LiquidSpace,
        index: usize,
        at: Cell,
        axis_index: usize,
        axis: Cell,
        done: &mut Ticked,
    ) {
        let kind = index as u8 + 1;
        if space.liquid(at).is_none() {
            return; // all of it went along the other axis
        }
        let mut run = std::mem::take(&mut self.run);
        run.clear();
        run.push((at, space.liquid(at).amount()));
        // The last cells looked at, where the liquid goes on beyond REACH.
        let mut far = [None; 2];
        // The cells at both ends that have none yet, whether it would fall
        // there, and whether it would lie on more of the same.
        let mut dry = [None; 2];
        for (end, way) in [-1, 1].into_iter().enumerate() {
            for i in 1..=REACH as i32 {
                let to = step(at, axis, i * way);
                let from = step(at, axis, (i - 1) * way);
                let Some(there) = self.room(space, from, kind, to) else {
                    break;
                };
                done.work += 1;
                let falls = self.falls(space, to, kind);
                if there.is_none() {
                    let below = space.liquid(self.layout.below(to));
                    dry[end] = Some((to, falls, below.kind() == kind));
                    break;
                }
                if self.deep(space, to, kind) {
                    // That one fills this one by itself.
                    break;
                }
                run.push((to, there.amount()));
                if falls {
                    break;
                }
                if i == REACH as i32 {
                    far[end] = Some(to);
                }
            }
        }
        let mut total: u32 = run.iter().map(|(_, a)| u32::from(*a)).sum();
        let thinnest = u32::from(self.kinds[index].flow.thinnest.max(2));
        let edge = dry.iter().flatten().find(|(_, falls, _)| *falls).copied();
        match edge {
            // Too little to spread: all of it goes over the edge.
            Some((to, ..)) if total < thinnest * run.len() as u32 => {
                let mut room = u32::from(FULL);
                for (cell, amount) in run.iter_mut() {
                    let part = room.min(u32::from(*amount));
                    room -= part;
                    if part > 0 {
                        let rest = Liquid::new(kind, *amount - part as u16);
                        self.put(space, *cell, rest, done);
                    }
                }
                let over = u32::from(FULL) - room;
                self.put(space, to, Liquid::new(kind, over as u16), done);
                self.run = run;
                return;
            }
            _ => {
                for (to, falls, floats) in dry.into_iter().flatten() {
                    let least = if floats { 1 } else { thinnest };
                    if falls || total >= least * (run.len() as u32 + 1) {
                        run.push((to, 0));
                    }
                }
            }
        }
        let most = run.iter().map(|(_, a)| *a).max().unwrap_or(0);
        let least = run.iter().map(|(_, a)| *a).min().unwrap_or(0);
        let quick = self.kinds[index].rounds.is_multiple_of(LATER) || most - least > NEARLY;
        if most - least > 1 && !quick {
            let height = self.layout.height(at[1]);
            let later = self.kinds[index].later.entry(height).or_default();
            later.insert(at);
        } else if most - least > 1 {
            // In the order of the cells, so that it is the same for whichever
            // of them began.
            run.sort_unstable();
            let count = run.len() as u32;
            for (i, (cell, before)) in run.iter().enumerate() {
                let share = total.div_ceil(count - i as u32) as u16;
                total -= u32::from(share);
                if share != *before {
                    self.put(space, *cell, Liquid::new(kind, share), done);
                }
            }
        }
        let level = &mut self.kinds[index].level[axis_index];
        let known = run.iter().map(|(cell, _)| *cell);
        level.extend(known.filter(|cell| !far.contains(&Some(*cell))));
        self.run = run;
    }
}
