//! Draws that may change places, laid out with room between them, so that a
//! few of them can change without moving the others.
use crate::batch::Place;
use quasar_voxel::FxHashMap;
use std::ops::Range;

/// Where one of a pass's draws is: its space and its argument.
#[derive(Clone, Copy)]
struct Slot {
    space: u32,
    at: u32,
    /// How many records it draws.
    records: u32,
}

/// The arguments of one [`Place`]. Those that aren't in use are zero, which
/// draws nothing.
struct Space<P> {
    place: Place,
    program: P,
    start: u32,
    /// How many were ever in use, and how many there are.
    used: u32,
    room: u32,
    /// Those that are out of use again.
    free: Vec<u32>,
}

/// Where the draws of each step of a pass are.
pub(crate) struct Spaces<P> {
    spaces: Vec<Space<P>>,
    index: FxHashMap<Place, u32>,
    slots: Vec<Slot>,
    /// The slots of each step.
    steps: Vec<Range<u32>>,
    /// The records of all draws.
    records: usize,
    /// Arguments that changed since [`take_changed`](Self::take_changed).
    changed: Vec<u32>,
}

impl<P> Default for Spaces<P> {
    fn default() -> Self {
        Self {
            spaces: Vec::new(),
            index: FxHashMap::default(),
            slots: Vec::new(),
            steps: Vec::new(),
            records: 0,
            changed: Vec::new(),
        }
    }
}

impl<P> Spaces<P> {
    pub fn take_changed(&mut self) -> Vec<u32> {
        std::mem::take(&mut self.changed)
    }

    pub fn records(&self) -> usize {
        self.records
    }
}

impl<P: Copy> Spaces<P> {
    /// Makes a space for `count` draws from argument `start` on, and some more.
    /// Returns its number and where it ends.
    pub fn add(&mut self, place: Place, program: P, start: usize, count: usize) -> (u32, usize) {
        let room = count + count / 8 + 8;
        let number = self.spaces.len() as u32;
        let before = self.index.insert(place, number);
        debug_assert!(before.is_none(), "each place comes up once");
        self.spaces.push(Space {
            place,
            program,
            start: start as u32,
            used: count as u32,
            room: room as u32,
            free: Vec::new(),
        });
        (number, start + room)
    }

    /// The next draw, in the order of the steps, is argument `at` and draws
    /// so many records.
    pub fn is_at(&mut self, space: u32, at: usize, records: u32) {
        let at = at as u32;
        self.records += records as usize;
        self.slots.push(Slot { space, at, records });
    }

    /// Says how many draws there were after each step.
    pub fn finish(&mut self, ends: &[u32]) {
        let starts = [0].iter().chain(ends);
        self.steps
            .extend(starts.zip(ends).map(|(from, to)| *from..*to));
    }

    /// The spaces in use, in their order: the place, the program, the
    /// arguments and how many of them draw something.
    pub fn in_use(&self) -> impl Iterator<Item = (Place, P, Range<usize>, usize)> + '_ {
        self.spaces.iter().filter_map(|s| {
            let draws = s.used as usize - s.free.len();
            let range = s.start as usize..(s.start + s.used) as usize;
            (draws > 0).then_some((s.place, s.program, range, draws))
        })
    }

    /// Whether most of what it remembers is about draws that are gone.
    pub fn is_worn(&self) -> bool {
        let draws: usize = self.in_use().map(|(.., draws)| draws).sum();
        self.slots.len() > draws * 2 + 4096
    }

    /// Starts over with the steps, to go through them with
    /// [`keep`](Self::keep), [`free`](Self::free) and [`put`](Self::put).
    pub fn begin(&mut self) -> Vec<Range<u32>> {
        let steps = Vec::with_capacity(self.steps.len() + 16);
        std::mem::replace(&mut self.steps, steps)
    }

    /// The next steps stay as they were.
    pub fn keep(&mut self, steps: &[Range<u32>]) {
        self.steps.extend_from_slice(steps);
    }

    /// Takes out what a step drew: calls `clear` for each argument.
    pub fn free(&mut self, step: Range<u32>, mut clear: impl FnMut(usize)) {
        for slot in &self.slots[step.start as usize..step.end as usize] {
            self.spaces[slot.space as usize].free.push(slot.at);
            self.changed.push(slot.at);
            self.records -= slot.records as usize;
            clear(slot.at as usize);
        }
    }

    /// A place for one more draw of the next step. `None`: there is no room,
    /// and all draws have to be laid out again.
    pub fn put(&mut self, place: Place) -> Option<usize> {
        let number = *self.index.get(&place)?;
        let space = &mut self.spaces[number as usize];
        let at = match space.free.pop() {
            Some(at) => at,
            None if space.used < space.room => {
                space.used += 1;
                space.start + space.used - 1
            }
            None => return None,
        };
        self.is_at(number, at as usize, 1);
        self.changed.push(at);
        Some(at as usize)
    }

    /// The last draw that was [put](Self::put) somewhere draws one record
    /// more.
    pub fn joined(&mut self) {
        let last = self.slots.last_mut().expect("a draw to join");
        last.records += 1;
        self.records += 1;
    }

    /// The draws since `from` (see [`mark`](Self::mark)) were the next step.
    pub fn end_step(&mut self, from: u32) {
        self.steps.push(from..self.mark());
    }

    pub fn mark(&self) -> u32 {
        self.slots.len() as u32
    }
}
