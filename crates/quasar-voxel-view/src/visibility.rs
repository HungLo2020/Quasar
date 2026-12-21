//! Chunk connectivity and visibility traversal ("cave culling").
//!
//! Each chunk gets a 15-bit mask of which of its six faces connect to each
//! other through non-opaque cells. A breadth-first traversal from the camera
//! chunk only crosses a chunk when the face it entered through connects to
//! the face it leaves through, and never steps back towards the camera, so
//! sealed caves and terrain behind solid ground are skipped. Every choice that
//! decides the visit set or order is a [`TraversalPolicy`].
use quasar_math::{IVec3, Vec3};
use quasar_voxel::{ChannelId, ChunkLayout, Face, FxHashMap, Value, Volume};

/// Face-to-face connectivity of one chunk (bit per unordered face pair).
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct Connectivity(pub u16);

impl Connectivity {
    pub const ALL: Self = Self(0x7fff);
    pub const NONE: Self = Self(0);
    const fn bit(a: usize, b: usize) -> u16 {
        let (i, j) = if a < b { (a, b) } else { (b, a) };
        // Pairs (i < j) enumerated row by row: 15 bits.
        let index = i * 6 - i * (i + 1) / 2 + (j - i - 1);
        1 << index
    }
    /// `PAIRS[a][b]`: the bit for faces `a` and `b` (0 when equal).
    const PAIRS: [[u16; 6]; 6] = {
        let mut table = [[0; 6]; 6];
        let mut a = 0;
        while a < 6 {
            let mut b = 0;
            while b < 6 {
                if a != b {
                    table[a][b] = Self::bit(a, b);
                }
                b += 1;
            }
            a += 1;
        }
        table
    };
    pub fn connects(self, a: Face, b: Face) -> bool {
        a == b || self.0 & Self::PAIRS[a.index()][b.index()] != 0
    }
    /// `EXITS[entry][byte][half]`: faces (bit per face) that the pair bits
    /// in byte `half` of a mask, equal to `byte`, connect to `entry`.
    const EXITS: [[[u8; 2]; 256]; 6] = {
        let mut table = [[[0; 2]; 256]; 6];
        let mut entry = 0;
        while entry < 6 {
            let mut byte = 0;
            while byte < 256 {
                let mut half = 0;
                while half < 2 {
                    let bits = (byte as u16) << (8 * half);
                    let mut face = 0;
                    while face < 6 {
                        if bits & Self::PAIRS[entry][face] != 0 {
                            table[entry][byte][half] |= 1 << face;
                        }
                        face += 1;
                    }
                    half += 1;
                }
                byte += 1;
            }
            entry += 1;
        }
        table
    };
    /// Faces (bit per face) reachable from `entry`, `entry` included.
    #[inline]
    pub fn exits(self, entry: Face) -> u8 {
        let table = &Self::EXITS[entry.index()];
        let [low, high] = self.0.to_le_bytes();
        entry.bit() | table[low as usize][0] | table[high as usize][1]
    }
    /// Faces reachable from any face in `entered` (bit per face), those
    /// faces included. 0 for no faces.
    #[inline]
    pub fn exits_any(self, entered: u8) -> u8 {
        let mut out = 0;
        for face in Face::ALL {
            if entered & face.bit() != 0 {
                out |= self.exits(face);
            }
        }
        out
    }
    pub fn set(&mut self, a: Face, b: Face) {
        self.0 |= Self::PAIRS[a.index()][b.index()];
    }
}

/// The faces opposite to each face in `faces` (bit per face).
#[inline]
pub fn opposite_faces(faces: u8) -> u8 {
    // Faces come in (negative, positive) pairs on adjacent bits.
    ((faces & 0x15) << 1) | ((faces & 0x2a) >> 1)
}

/// The default exit rule ([`TraversalPolicy::exits`]): a chunk entered by
/// no face (a seed with no entry faces) may leave by every face; otherwise
/// by the faces its connectivity links to any entered face (every face
/// when `use_connectivity` is false). Faces that step back against a
/// direction already travelled (`travelled`, bit per direction) are
/// removed.
#[inline]
pub fn standard_exits(
    entered: u8,
    travelled: u8,
    connectivity: Connectivity,
    use_connectivity: bool,
) -> u8 {
    let open = if entered == 0 || !use_connectivity {
        ALL_FACES
    } else {
        connectivity.exits_any(entered)
    };
    open & !opposite_faces(travelled)
}

/// Decides which cells block visibility.
pub trait ConnectivityPolicy<T: Value> {
    fn opaque(&self, value: T) -> bool;
}

impl<T: Value, F: Fn(T) -> bool> ConnectivityPolicy<T> for F {
    fn opaque(&self, value: T) -> bool {
        self(value)
    }
}

/// Computes a chunk's connectivity by flood-filling its non-opaque cells.
/// Absent and uniform chunks take a fast path.
pub fn chunk_connectivity<L: ChunkLayout, T: Value>(
    volume: &Volume<L>,
    channel: ChannelId<T>,
    coord: IVec3,
    policy: &impl ConnectivityPolicy<T>,
    scratch: &mut Vec<u32>,
) -> Connectivity {
    let uniform = match volume.chunk(coord) {
        None => Some(T::from_raw(<T::Raw as quasar_voxel::Raw>::from_u32(
            volume.default_raw(channel.index()),
        ))),
        Some(chunk) => chunk.storage(channel).uniform().map(T::from_raw),
    };
    if let Some(value) = uniform {
        return if policy.opaque(value) {
            Connectivity::NONE
        } else {
            Connectivity::ALL
        };
    }
    let chunk = volume.chunk(coord).expect("non-uniform implies present");
    let n = L::EDGE as i32;
    debug_assert_eq!(
        channel.shift(),
        0,
        "visibility needs a full-resolution channel"
    );
    // 0 = opaque, 1 = open and unvisited, 2 = visited.
    let mut state = vec![0u8; L::VOLUME];
    // One pass over the storage (decodes packed palettes in bulk rather
    // than per cell).
    chunk.storage(channel).for_each(L::VOLUME, |i, raw| {
        if !policy.opaque(T::from_raw(raw)) {
            state[i] = 1;
        }
    });
    let mut result = Connectivity::NONE;
    let faces_of = |p: IVec3| -> u8 {
        let mut mask = 0u8;
        for face in Face::ALL {
            let c = p[face.axis()];
            if (face.is_positive() && c == n - 1) || (!face.is_positive() && c == 0) {
                mask |= face.bit();
            }
        }
        mask
    };
    scratch.clear();
    for start in 0..L::VOLUME {
        if state[start] != 1 {
            continue;
        }
        let mut touched = 0u8;
        state[start] = 2;
        scratch.push(start as u32);
        while let Some(index) = scratch.pop() {
            let p = L::local(index as usize).as_ivec3();
            touched |= faces_of(p);
            for face in Face::ALL {
                let q = p + face.normal();
                if q.min_element() < 0 || q.max_element() >= n {
                    continue;
                }
                let qi = L::index(q.x as u32, q.y as u32, q.z as u32);
                if state[qi] == 1 {
                    state[qi] = 2;
                    scratch.push(qi as u32);
                }
            }
        }
        for a in Face::ALL {
            for b in Face::ALL {
                if touched & a.bit() != 0 && touched & b.bit() != 0 {
                    result.set(a, b);
                }
            }
        }
        if result == Connectivity::ALL {
            break;
        }
    }
    result
}

/// Decisions that fix a traversal's visit set and order.
///
/// Every hook has a `_with` form that also gets the chunk's payload (the
/// `u32` stored with [`VisibilityGraph::set_with`], 0 by default), so a
/// game can index its own per-chunk data instead of looking the chunk up
/// in every hook. The `_with` forms default to the plain ones; override
/// whichever fits.
pub trait TraversalPolicy {
    /// Order in which a chunk's neighbours are queued.
    fn face_order(&self) -> [Face; 6] {
        Face::ALL
    }
    /// Whether `chunk` may be visited at all (frustum, distance, loaded).
    /// Default: every chunk.
    fn admit(&self, chunk: IVec3) -> bool {
        let _ = chunk;
        true
    }
    /// [`admit`](Self::admit) with the chunk's payload.
    #[inline]
    fn admit_with(&self, chunk: IVec3, payload: u32) -> bool {
        let _ = payload;
        self.admit(chunk)
    }
    /// Use connectivity masks (false = plain frustum BFS).
    fn use_connectivity(&self) -> bool {
        true
    }
    /// Whether a seed of [`VisibilityGraph::traverse_from`] may be visited.
    /// Defaults to [`admit`](Self::admit); return `true` to always keep
    /// the camera's own chunk.
    fn admit_seed(&self, chunk: IVec3) -> bool {
        self.admit(chunk)
    }
    /// [`admit_seed`](Self::admit_seed) with the chunk's payload. Defaults
    /// to `admit_seed` (and so, unless that is overridden, to `admit`).
    fn admit_seed_with(&self, chunk: IVec3, payload: u32) -> bool {
        let _ = payload;
        self.admit_seed(chunk)
    }
    /// Faces the traversal may leave `chunk` by. `entered` holds every face
    /// of the chunk it was entered by (0 for a seed with no entry faces),
    /// `travelled` every direction travelled on the way here (bit per
    /// face: the face crossed when leaving the previous chunk), and
    /// `connectivity` the chunk's mask. Asked once per chunk, when it is
    /// dequeued. The default is [`standard_exits`]: connected to an entry
    /// face, and never back against a travelled direction. Override it for
    /// camera-relative rules (outward faces, angle masks).
    fn exits(&self, chunk: IVec3, entered: u8, travelled: u8, connectivity: Connectivity) -> u8 {
        let _ = chunk;
        standard_exits(entered, travelled, connectivity, self.use_connectivity())
    }
    /// [`exits`](Self::exits) with the chunk's payload.
    #[inline]
    fn exits_with(
        &self,
        chunk: IVec3,
        payload: u32,
        entered: u8,
        travelled: u8,
        connectivity: Connectivity,
    ) -> u8 {
        let _ = payload;
        self.exits(chunk, entered, travelled, connectivity)
    }
    /// Whether a chunk reached again before it is dequeued adds the new
    /// entry face (and travelled directions) to the ones it was queued
    /// with (default `false`: the first entry decides). With `true`,
    /// concave openings reached from several neighbours in one wave stay
    /// visible. The visit order is unchanged: a chunk keeps its first
    /// place in the queue.
    fn accumulate_entries(&self) -> bool {
        false
    }
}

/// A chunk waiting in a traversal.
#[derive(Clone, Copy, Debug, Default)]
struct Queued {
    chunk: IVec3,
    /// The chunk's home index in the grid.
    home: u32,
    payload: u32,
    entered: u8,
    travelled: u8,
    mask: u16,
}

/// One visited chunk ([`VisibilityGraph::traverse_into`]): its coordinates
/// and the payload stored with it ([`VisibilityGraph::set_with`]).
#[derive(Clone, Copy, Debug, Default, Eq, Hash, PartialEq)]
pub struct Visit {
    pub chunk: IVec3,
    pub payload: u32,
}

/// What the last traversal did with a chunk ([`VisibilityGraph::reach`]).
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Reach {
    /// Not reached (or not in the graph).
    No,
    /// Reached and visited.
    Visited,
    /// Reached, and refused by the policy's admit hook.
    Rejected,
}

/// Connectivity masks for loaded chunks plus a reusable traversal.
///
/// Masks live in a dense grid that wraps around (each chunk goes to the slot
/// its coordinates pick modulo the grid's size), so a traversal reads
/// neighbouring chunks from neighbouring memory instead of hashing them. The
/// grid resizes itself to the loaded extent; a chunk whose slot is taken
/// waits in a small overflow map until the next resize. Results don't depend
/// on where a chunk is stored.
#[derive(Debug, Default)]
pub struct VisibilityGraph {
    grid: MaskGrid,
    queue: Vec<Queued>,
    /// Marks of the last traversal (visited, refused).
    marks: (u16, u16),
}

impl VisibilityGraph {
    pub fn new() -> Self {
        Self::default()
    }
    /// Stores a chunk's mask (keeping its payload, 0 for a new chunk).
    pub fn set(&mut self, chunk: IVec3, connectivity: Connectivity) {
        self.grid.set(chunk, connectivity, None);
    }
    /// Stores a chunk's mask with a game payload (an index into the game's
    /// own per-chunk data, for example). Traversal hooks get it
    /// ([`TraversalPolicy::admit_with`], [`TraversalPolicy::exits_with`])
    /// and [`traverse_into`](Self::traverse_into) returns it with each
    /// visit.
    pub fn set_with(&mut self, chunk: IVec3, connectivity: Connectivity, payload: u32) {
        self.grid.set(chunk, connectivity, Some(payload));
    }
    /// A chunk's payload ([`set_with`](Self::set_with)).
    pub fn payload(&self, chunk: IVec3) -> Option<u32> {
        self.grid.slot(chunk).map(|s| s.payload)
    }
    /// What the last traversal did with `chunk`: visited, refused by the
    /// admit hook, or not reached. Valid until the next traversal or a
    /// change to the graph's chunks.
    pub fn reach(&self, chunk: IVec3) -> Reach {
        if self.marks.0 == 0 {
            return Reach::No;
        }
        match self.grid.slot(chunk).map(|s| s.mark) {
            Some(mark) if mark == self.marks.0 => Reach::Visited,
            Some(mark) if mark == self.marks.1 => Reach::Rejected,
            _ => Reach::No,
        }
    }
    pub fn remove(&mut self, chunk: IVec3) {
        self.grid.remove(chunk);
    }
    pub fn get(&self, chunk: IVec3) -> Option<Connectivity> {
        self.grid
            .slot(chunk)
            .map(|s| Connectivity(s.mask & !OCCUPIED))
    }
    pub fn len(&self) -> usize {
        self.grid.len
    }
    pub fn is_empty(&self) -> bool {
        self.grid.len == 0
    }
    /// Visible chunks in visit order. Chunks without a mask (not loaded) are
    /// not entered. `start` is the camera's chunk. [`TraversalPolicy::admit`]
    /// is asked at most once per chunk, so it must not change its answer
    /// during a traversal. Same as [`traverse_from`](Self::traverse_from)
    /// with the one seed `(start, 0)`.
    pub fn traverse(&mut self, start: IVec3, policy: &impl TraversalPolicy) -> Vec<IVec3> {
        self.traverse_from(&[(start, 0)], policy)
    }

    /// Like [`traverse`](Self::traverse) from several seeds, each with the
    /// faces it counts as entered by (0: it may leave by every face). Seeds
    /// are visited first, in the order given, if loaded and
    /// [`TraversalPolicy::admit_seed`] accepts them; a seed listed twice
    /// keeps its first place (with
    /// [`accumulate_entries`](TraversalPolicy::accumulate_entries) its
    /// entry faces add up). Use it for a camera outside the loaded world:
    /// seed the boundary layer in the order the game defines.
    pub fn traverse_from(
        &mut self,
        seeds: &[(IVec3, u8)],
        policy: &impl TraversalPolicy,
    ) -> Vec<IVec3> {
        self.run(seeds, policy);
        self.queue.iter().map(|q| q.chunk).collect()
    }

    /// Like [`traverse_from`](Self::traverse_from), but fills `out` (cleared
    /// first) with each visit's chunk and payload, reusing its memory.
    pub fn traverse_into(
        &mut self,
        seeds: &[(IVec3, u8)],
        policy: &impl TraversalPolicy,
        out: &mut Vec<Visit>,
    ) {
        self.run(seeds, policy);
        out.clear();
        out.extend(self.queue.iter().map(|q| Visit {
            chunk: q.chunk,
            payload: q.payload,
        }));
    }

    fn run(&mut self, seeds: &[(IVec3, u8)], policy: &impl TraversalPolicy) {
        self.queue.clear();
        let accumulate = policy.accumulate_entries();
        let (visited, rejected) = self.grid.next_marks();
        self.marks = (visited, rejected);
        // Breadth first: `queue` holds each chunk in visit order with its
        // entry faces, travelled directions, mask and payload. Each chunk's
        // slot carries a mark (queued this traversal, refused by the policy
        // this traversal, or neither) and, once queued, its queue index.
        for &(seed, entered) in seeds {
            let home = self.grid.index(seed);
            let Some(slot) = self.grid.slot_at(home, seed) else {
                continue;
            };
            if slot.mark == visited {
                if accumulate {
                    self.queue[slot.queued as usize].entered |= entered;
                }
                continue;
            }
            if slot.mark == rejected {
                continue;
            }
            if !policy.admit_seed_with(seed, slot.payload) {
                slot.mark = rejected;
                continue;
            }
            slot.mark = visited;
            slot.queued = self.queue.len() as u32;
            self.queue.push(Queued {
                chunk: seed,
                home: home as u32,
                payload: slot.payload,
                entered,
                travelled: 0,
                mask: slot.mask & !OCCUPIED,
            });
        }
        // Per face: the step, its bits, and the grid index bits of its axis
        // (neighbour indices are found by carrying through those bits).
        let axis_bits = self.grid.axis_bits();
        let order = policy.face_order().map(|face| {
            (
                face.normal(),
                face.bit(),
                face.opposite().bit(),
                axis_bits[face.axis()],
                face.is_positive(),
            )
        });
        let mut head = 0;
        while head < self.queue.len() {
            let here = self.queue[head];
            head += 1;
            let exits = policy.exits_with(
                here.chunk,
                here.payload,
                here.entered,
                here.travelled,
                Connectivity(here.mask),
            );
            if exits == 0 {
                continue;
            }
            for (normal, bit, entry, axis, positive) in order {
                if exits & bit == 0 {
                    continue;
                }
                let next = here.chunk + normal;
                let home = step_index(here.home, axis, positive);
                let Some(slot) = self.grid.slot_at(home as usize, next) else {
                    continue;
                };
                if slot.mark == visited {
                    if accumulate {
                        let i = slot.queued as usize;
                        // Only chunks still waiting take the new entry.
                        if i >= head {
                            let queued = &mut self.queue[i];
                            queued.entered |= entry;
                            queued.travelled |= here.travelled | bit;
                        }
                    }
                    continue;
                }
                if slot.mark == rejected {
                    continue;
                }
                if !policy.admit_with(next, slot.payload) {
                    slot.mark = rejected;
                    continue;
                }
                slot.mark = visited;
                slot.queued = self.queue.len() as u32;
                self.queue.push(Queued {
                    chunk: next,
                    home,
                    payload: slot.payload,
                    entered: entry,
                    travelled: here.travelled | bit,
                    mask: slot.mask & !OCCUPIED,
                });
            }
        }
    }
}

const ALL_FACES: u8 = 0x3f;

/// The grid index one step along an axis whose coordinate lives in the
/// index bits `axis` (carrying across that axis's separate bit fields, and
/// wrapping like the grid does).
#[inline]
fn step_index(index: u32, axis: u32, positive: bool) -> u32 {
    let moved = if positive {
        (index | !axis).wrapping_add(1) & axis
    } else {
        (index & axis).wrapping_sub(1) & axis
    };
    moved | (index & !axis)
}

/// One grid slot: a chunk's mask, payload and this traversal's mark and
/// queue index for it.
#[derive(Clone, Copy, Debug, Default)]
struct Slot {
    chunk: IVec3,
    /// Connectivity bits, plus [`OCCUPIED`].
    mask: u16,
    mark: u16,
    payload: u32,
    /// Queue index while `mark` is this traversal's "visited".
    queued: u32,
}

const OCCUPIED: u16 = 0x8000;
/// Overflow entries tolerated before a resize, at least.
const MIN_OVERFLOW: usize = 64;

/// Wrapping dense grid of masks, power-of-two sized per axis.
#[derive(Debug)]
struct MaskGrid {
    slots: Vec<Slot>,
    /// log2 of the size along x, y, z.
    bits: [u32; 3],
    /// Chunks whose slot was taken (a full slot each).
    overflow: FxHashMap<IVec3, Slot>,
    len: usize,
    /// Overflow size that triggers a resize.
    overflow_limit: usize,
    /// Removals since the last resize, and the size then.
    removed: usize,
    len_at_resize: usize,
    /// Traversal counter: marks `2 * epoch` (visited) and `2 * epoch + 1`
    /// (refused) belong to the current traversal.
    epoch: u16,
}

impl Default for MaskGrid {
    fn default() -> Self {
        Self {
            slots: vec![Slot::default(); 64],
            bits: [2; 3],
            overflow: FxHashMap::default(),
            len: 0,
            overflow_limit: MIN_OVERFLOW,
            removed: 0,
            len_at_resize: 0,
            epoch: 0,
        }
    }
}

impl MaskGrid {
    /// The index bits that hold each axis's coordinate.
    fn axis_bits(&self) -> [u32; 3] {
        let [bx, by, bz] = self.bits;
        [
            self.index(IVec3::new((1 << bx) - 1, 0, 0)) as u32,
            self.index(IVec3::new(0, (1 << by) - 1, 0)) as u32,
            self.index(IVec3::new(0, 0, (1 << bz) - 1)) as u32,
        ]
    }

    #[inline]
    fn index(&self, c: IVec3) -> usize {
        // 4 x 4 x 4 bricks of slots, so neighbours along any axis are
        // usually in the same or an adjacent cache line.
        let [bx, by, bz] = self.bits;
        let x = c.x as u32 & ((1 << bx) - 1);
        let y = c.y as u32 & ((1 << by) - 1);
        let z = c.z as u32 & ((1 << bz) - 1);
        let inner = (x & 3) | (z & 3) << 2 | (y & 3) << 4;
        let outer = (x >> 2) | (z >> 2) << (bx - 2) | (y >> 2) << (bx + bz - 4);
        (outer << 6 | inner) as usize
    }

    fn slot(&self, c: IVec3) -> Option<&Slot> {
        let slot = &self.slots[self.index(c)];
        if slot.mask & OCCUPIED != 0 && slot.chunk == c {
            return Some(slot);
        }
        self.overflow.get(&c)
    }

    /// The chunk's slot (in the grid or the overflow).
    #[inline]
    fn slot_mut(&mut self, c: IVec3) -> Option<&mut Slot> {
        self.slot_at(self.index(c), c)
    }

    /// Like [`slot_mut`](Self::slot_mut) with the chunk's home index known.
    #[inline]
    fn slot_at(&mut self, index: usize, c: IVec3) -> Option<&mut Slot> {
        let slot = &mut self.slots[index];
        if slot.mask & OCCUPIED != 0 && slot.chunk == c {
            return Some(slot);
        }
        if self.overflow.is_empty() {
            return None;
        }
        self.overflow.get_mut(&c)
    }

    /// Starts a traversal: returns its (visited, refused) marks.
    fn next_marks(&mut self) -> (u16, u16) {
        self.epoch += 1;
        if self.epoch > u16::MAX / 2 {
            // Marks from 32,767 traversals ago would look current: clear.
            for slot in &mut self.slots {
                slot.mark = 0;
            }
            for slot in self.overflow.values_mut() {
                slot.mark = 0;
            }
            self.epoch = 1;
        }
        (self.epoch * 2, self.epoch * 2 + 1)
    }

    /// Stores a mask; `payload` `None` keeps the chunk's payload (0 when
    /// new).
    fn set(&mut self, c: IVec3, connectivity: Connectivity, payload: Option<u32>) {
        let mask = connectivity.0 & !OCCUPIED | OCCUPIED;
        if let Some(slot) = self.slot_mut(c) {
            slot.mask = mask;
            if let Some(payload) = payload {
                slot.payload = payload;
            }
            return;
        }
        let fresh = Slot {
            chunk: c,
            mask,
            mark: 0,
            payload: payload.unwrap_or(0),
            queued: 0,
        };
        self.len += 1;
        let index = self.index(c);
        let slot = &mut self.slots[index];
        if slot.mask & OCCUPIED == 0 {
            *slot = fresh;
            return;
        }
        self.overflow.insert(c, fresh);
        self.maybe_resize();
    }

    fn remove(&mut self, c: IVec3) {
        let index = self.index(c);
        let slot = &mut self.slots[index];
        if slot.mask & OCCUPIED != 0 && slot.chunk == c {
            *slot = Slot::default();
        } else if self.overflow.remove(&c).is_none() {
            return;
        }
        self.len -= 1;
        self.removed += 1;
        self.maybe_resize();
    }

    /// Resizes when the overflow has grown, or after enough removals that
    /// its chunks may fit now (the loaded region moved).
    fn maybe_resize(&mut self) {
        if self.overflow.is_empty() {
            return;
        }
        if self.overflow.len() > self.overflow_limit
            || (self.removed > self.len_at_resize / 2 + MIN_OVERFLOW
                && self.overflow.len() >= MIN_OVERFLOW / 4)
        {
            self.resize();
        }
    }

    /// Picks a size that fits the bounding box of every chunk (capped at 16
    /// slots per chunk) and reinserts them.
    fn resize(&mut self) {
        let mut entries: Vec<Slot> = Vec::with_capacity(self.len);
        entries.extend(self.slots.iter().filter(|s| s.mask & OCCUPIED != 0));
        entries.extend(self.overflow.drain().map(|(_, slot)| slot));
        let (mut min, mut max) = (IVec3::MAX, IVec3::MIN);
        for &Slot { chunk: c, .. } in &entries {
            min = min.min(c);
            max = max.max(c);
        }
        // Extent plus a margin, so a region that streams one chunk ahead
        // before it evicts still fits.
        let mut bits = [0, 1, 2].map(|axis| {
            let extent = (max[axis] as i64 - min[axis] as i64 + 3).max(1) as u64;
            extent.next_power_of_two().trailing_zeros().clamp(2, 20)
        });
        let cap = (entries.len() * 16)
            .max(4096)
            .next_power_of_two()
            .trailing_zeros();
        while bits.iter().sum::<u32>() > cap.max(6) {
            let largest = (0..3).max_by_key(|&a| (bits[a], a)).unwrap_or(0);
            bits[largest] -= 1;
        }
        self.bits = bits;
        self.slots.clear();
        self.slots
            .resize(1 << bits.iter().sum::<u32>(), Slot::default());
        self.len = 0;
        for entry in entries {
            let entry = Slot { mark: 0, ..entry };
            let index = self.index(entry.chunk);
            let slot = &mut self.slots[index];
            if slot.mask & OCCUPIED == 0 {
                *slot = entry;
            } else {
                self.overflow.insert(entry.chunk, entry);
            }
            self.len += 1;
        }
        self.overflow_limit = MIN_OVERFLOW.max(self.len / 8).max(self.overflow.len() * 2);
        self.removed = 0;
        self.len_at_resize = self.len;
    }
}

/// An inward frustum plane and, per axis, whether its normal is
/// non-negative (the chunk corner furthest along it is on the max side).
#[derive(Clone, Copy, Debug)]
struct FrustumPlane {
    normal: [f64; 3],
    offset: f64,
    positive: [bool; 3],
}

impl FrustumPlane {
    /// Passes every box (fills the slots of planes a frustum leaves out).
    const OPEN: Self = Self {
        normal: [0.0; 3],
        offset: 0.0,
        positive: [true; 3],
    };
}

/// View frustum and range test for chunks of a layout, in grid voxel space
/// relative to `camera_origin` (camera-relative matrices keep precision).
#[derive(Clone, Debug)]
pub struct ChunkFrustum {
    /// Inward frustum planes (unit normal, offset). A plane the matrix
    /// doesn't bound (an infinite far plane), or all six when it gives no
    /// frustum, is [`FrustumPlane::OPEN`].
    planes: [FrustumPlane; 6],
    pub edge: f64,
    pub camera: Vec3,
    pub max_distance: f32,
}

impl ChunkFrustum {
    /// `view_projection` maps grid voxel space to clip space (`[0, 1]` depth).
    pub fn new(
        view_projection: quasar_math::Mat4,
        edge: usize,
        camera: Vec3,
        max_distance: f32,
    ) -> Self {
        let m = view_projection.as_dmat4().to_cols_array_2d();
        let mut planes = [FrustumPlane::OPEN; 6];
        if let Ok(frustum) =
            quasar_spatial::Frustum::from_view_projection(m, quasar_spatial::ClipDepth::ZeroToOne)
        {
            debug_assert!(frustum.planes().len() <= 6);
            for (slot, plane) in planes.iter_mut().zip(frustum.planes()) {
                *slot = FrustumPlane {
                    normal: plane.normal(),
                    offset: plane.offset(),
                    positive: plane.normal().map(|n| n >= 0.0),
                };
            }
        }
        Self {
            planes,
            edge: edge as f64,
            camera,
            max_distance,
        }
    }
    #[inline]
    pub fn contains(&self, chunk: IVec3) -> bool {
        let min = chunk.as_dvec3() * self.edge;
        let max = min + quasar_math::DVec3::splat(self.edge);
        let centre = ((min + max) * 0.5).as_vec3();
        let radius = (self.edge * 0.87) as f32;
        if (centre - self.camera).length() - radius > self.max_distance {
            return false;
        }
        // The same sums as `quasar_spatial::Plane::intersects_aabb`, in the
        // same order (so the same answers), without building an `Aabb`:
        // each plane's support corner is `min + edge` (`max`, exactly) on
        // axes where its normal is non-negative and `min` elsewhere. All six
        // planes are tested without early exits, which runs them side by side.
        let min = min.to_array();
        let mut inside = true;
        for plane in &self.planes {
            let mut support = 0.0;
            for ((&normal, &positive), &low) in plane.normal.iter().zip(&plane.positive).zip(&min) {
                let corner = if positive { low + self.edge } else { low };
                support += normal * corner;
            }
            inside &= support + plane.offset >= 0.0;
        }
        inside
    }
}

/// Default traversal policy: frustum + range, connectivity on.
pub struct FrustumPolicy<'a> {
    pub frustum: &'a ChunkFrustum,
    pub connectivity: bool,
}

impl TraversalPolicy for FrustumPolicy<'_> {
    #[inline]
    fn admit(&self, chunk: IVec3) -> bool {
        self.frustum.contains(chunk)
    }
    fn use_connectivity(&self) -> bool {
        self.connectivity
    }
}
