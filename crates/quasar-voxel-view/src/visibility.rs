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
        let mut out = entered & ALL_FACES;
        let mut left = out;
        let [low, high] = self.0.to_le_bytes();
        while left != 0 {
            let table = &Self::EXITS[left.trailing_zeros() as usize];
            left &= left - 1;
            out |= table[low as usize][0] | table[high as usize][1];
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
    // The front of `scratch` holds a state per cell (0 = opaque, 1 = open and
    // unvisited, 2 = visited), the rest the cells still to look at.
    scratch.clear();
    scratch.resize(L::VOLUME, 0);
    // One pass over the storage (decodes packed palettes in bulk rather
    // than per cell).
    chunk.storage(channel).for_each(L::VOLUME, |i, raw| {
        if !policy.opaque(T::from_raw(raw)) {
            scratch[i] = 1;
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
    for start in 0..L::VOLUME {
        if scratch[start] != 1 {
            continue;
        }
        let mut touched = 0u8;
        scratch[start] = 2;
        scratch.push(start as u32);
        while scratch.len() > L::VOLUME {
            let index = scratch.pop().expect("longer than the states");
            let p = L::local(index as usize).as_ivec3();
            touched |= faces_of(p);
            for face in Face::ALL {
                let q = p + face.normal();
                if q.min_element() < 0 || q.max_element() >= n {
                    continue;
                }
                let qi = L::index(q.x as u32, q.y as u32, q.z as u32);
                if scratch[qi] == 1 {
                    scratch[qi] = 2;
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
/// whichever fits. Hooks run for every chunk reached, so reading game data
/// through the payload can cost as much as the walk itself: take coordinates
/// from `chunk`, and pack a few flags into the payload where they fit. Mark
/// hooks (and what they call) `#[inline]` when they live in another module than
/// the traversal's caller: they run once per chunk or neighbour, so in a build
/// without link-time optimization the calls show.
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
/// Chunks are nodes linked to their six face neighbours (links are kept up to
/// date as chunks are added and removed), so a traversal walks from node to
/// node like a hand-written section graph: no hashing, no coordinate
/// arithmetic, and per-node traversal state in small arrays of its own.
///
/// Nodes are stored in bricks of 4 x 4 x 4 chunks, so neighbours sit in nearby
/// memory whatever order the chunks were loaded in, and a node never moves:
/// adding or removing a chunk costs the same small amount every time, and a
/// traversal does no upkeep. A brick takes about 3.5 KB from its first chunk
/// to its last, and is then reused.
#[derive(Debug, Default)]
pub struct VisibilityGraph {
    nodes: Nodes,
    /// Nodes in visit order.
    queue: Vec<u32>,
    /// Marks of the last traversal (visited, refused); 0 before the first.
    marks: (u32, u32),
    /// Seeds that the last traversal could not visit.
    missed_seeds: Vec<IVec3>,
    /// A chunk that the last traversal visited was removed or lost openings.
    shrunk: bool,
    /// Nodes to leave once more ([`extend_each`](Self::extend_each)).
    again: Vec<u32>,
}

impl VisibilityGraph {
    pub fn new() -> Self {
        Self::default()
    }
    /// Stores a chunk's mask (keeping its payload, 0 for a new chunk).
    pub fn set(&mut self, chunk: IVec3, connectivity: Connectivity) {
        self.shrunk |= self.nodes.set(chunk, connectivity, None, self.marks.0);
    }
    /// Stores a chunk's mask with a game payload (an index into the game's
    /// own per-chunk data, for example). Traversal hooks get it
    /// ([`TraversalPolicy::admit_with`], [`TraversalPolicy::exits_with`])
    /// and [`traverse_into`](Self::traverse_into) returns it with each
    /// visit.
    pub fn set_with(&mut self, chunk: IVec3, connectivity: Connectivity, payload: u32) {
        self.shrunk |= (self.nodes).set(chunk, connectivity, Some(payload), self.marks.0);
    }
    /// A chunk's payload ([`set_with`](Self::set_with)).
    pub fn payload(&self, chunk: IVec3) -> Option<u32> {
        self.nodes
            .node(chunk)
            .map(|n| self.nodes.state[n as usize].payload)
    }
    /// What the last traversal did with `chunk`: visited, refused by the
    /// admit hook, or not reached. Valid until the next traversal; chunks
    /// added since then count as not reached.
    pub fn reach(&self, chunk: IVec3) -> Reach {
        if self.marks.0 == 0 {
            return Reach::No;
        }
        match self
            .nodes
            .node(chunk)
            .map(|n| self.nodes.state[n as usize].mark)
        {
            Some(mark) if mark == self.marks.0 => Reach::Visited,
            Some(mark) if mark == self.marks.1 => Reach::Rejected,
            _ => Reach::No,
        }
    }
    pub fn remove(&mut self, chunk: IVec3) {
        self.shrunk |= self.nodes.remove(chunk, self.marks.0);
    }
    pub fn get(&self, chunk: IVec3) -> Option<Connectivity> {
        self.nodes
            .node(chunk)
            .map(|n| Connectivity(self.nodes.state[n as usize].mask))
    }
    pub fn len(&self) -> usize {
        self.nodes.len
    }
    pub fn is_empty(&self) -> bool {
        self.nodes.len == 0
    }
    /// Visible chunks in visit order. Chunks without a mask (not loaded) are
    /// not entered. `start` is the camera's chunk. [`TraversalPolicy::admit`]
    /// is asked at most once per chunk, so it must not change its answer
    /// during a traversal. Same as [`traverse_from`](Self::traverse_from)
    /// with the one seed `(start, 0)`.
    #[inline]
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
    #[inline]
    pub fn traverse_from(
        &mut self,
        seeds: &[(IVec3, u8)],
        policy: &impl TraversalPolicy,
    ) -> Vec<IVec3> {
        // Views change little from one traversal to the next.
        let mut out = Vec::with_capacity(self.queue.len());
        self.traverse_each(seeds, policy, |visit| out.push(visit.chunk));
        out
    }

    /// Like [`traverse_from`](Self::traverse_from), but fills `out` (cleared
    /// first) with each visit's chunk and payload, reusing its memory.
    #[inline]
    pub fn traverse_into(
        &mut self,
        seeds: &[(IVec3, u8)],
        policy: &impl TraversalPolicy,
        out: &mut Vec<Visit>,
    ) {
        out.clear();
        self.traverse_each(seeds, policy, |visit| out.push(visit));
    }

    /// Like [`traverse_into`](Self::traverse_into), but calls `visit` for each
    /// visited chunk as it is reached, in visit order, instead of filling a
    /// list. Cheapest when the game keeps a list of its own.
    // `inline` compiles the walk beside the policy it is used with. Without
    // it, a build without link-time optimization leaves every hook a call.
    #[inline]
    pub fn traverse_each(
        &mut self,
        seeds: &[(IVec3, u8)],
        policy: &impl TraversalPolicy,
        mut visit: impl FnMut(Visit),
    ) {
        self.queue.clear();
        self.missed_seeds.clear();
        self.shrunk = false;
        let accumulate = policy.accumulate_entries();
        let (visited, rejected) = self.nodes.next_marks();
        self.marks = (visited, rejected);
        let nodes = &mut self.nodes;
        let queue = &mut self.queue;
        // Breadth first: `queue` holds each node in visit order. Each node
        // carries a mark (queued this traversal, refused by the policy this
        // traversal, or neither) and, once queued, its queue index, entry
        // faces and travelled directions.
        for &(seed, entered) in seeds {
            let Some(n) = nodes.node(seed) else {
                self.missed_seeds.push(seed);
                continue;
            };
            let node = &mut nodes.state[n as usize];
            if node.mark == visited {
                if accumulate {
                    node.entered |= entered;
                }
                continue;
            }
            if node.mark == rejected {
                continue;
            }
            if !policy.admit_seed_with(seed, node.payload) {
                node.mark = rejected;
                self.missed_seeds.push(seed);
                continue;
            }
            node.mark = visited;
            node.queued = queue.len() as u32;
            node.entered = entered;
            node.travelled = 0;
            queue.push(n);
        }
        let Nodes {
            chunk,
            state,
            links,
            ..
        } = nodes;
        // Per face in the policy's order: its index, bit and the bit of
        // the face a neighbour is entered by.
        let order = policy
            .face_order()
            .map(|face| (face.index(), face.bit(), face.opposite().bit()));
        let mut head = 0;
        while head < queue.len() {
            let h = queue[head] as usize;
            head += 1;
            let (at, here) = (chunk[h], state[h]);
            visit(Visit {
                chunk: at,
                payload: here.payload,
            });
            let exits = policy.exits_with(
                at,
                here.payload,
                here.entered,
                here.travelled,
                Connectivity(here.mask),
            );
            if exits == 0 {
                continue;
            }
            let near = &links[h];
            for (face, bit, entry) in order {
                if exits & bit != 0 {
                    reach(
                        policy,
                        chunk,
                        state,
                        queue,
                        near[face],
                        head,
                        entry,
                        here.travelled | bit,
                        accumulate,
                        visited,
                        rejected,
                    );
                }
            }
        }
    }

    /// Continues the last traversal after chunks opened up or were added, and
    /// calls `visit` for each chunk that it reaches now and didn't before.
    /// `grown` holds every chunk that [`set`](Self::set) or
    /// [`set_with`](Self::set_with) changed since. Costs about as much as
    /// there are chunks in `grown` and new visits, however large the world.
    ///
    /// Returns `false`, without any visit, when only a new traversal can
    /// tell what is visible: there was none yet, a visited chunk was removed
    /// or lost openings, or a seed that was missing or refused is in
    /// `grown`.
    ///
    /// Pass a policy that answers like the one of the last traversal. All of
    /// its visits stay, so this suits a policy whose exits only grow with
    /// more entry faces and never lead back towards the seed, with
    /// [`accumulate_entries`](TraversalPolicy::accumulate_entries) on. From
    /// one seed it then has visited the same chunks as a new traversal, in
    /// another order. The default [`exits`](TraversalPolicy::exits) are not
    /// of that kind, as they depend on the way that first led to a chunk:
    /// the two can then differ by a few chunks.
    #[inline]
    pub fn extend_each(
        &mut self,
        grown: &[IVec3],
        policy: &impl TraversalPolicy,
        mut visit: impl FnMut(Visit),
    ) -> bool {
        let (visited, rejected) = self.marks;
        if visited == 0 || self.shrunk || grown.iter().any(|c| self.missed_seeds.contains(c)) {
            return false;
        }
        let accumulate = policy.accumulate_entries();
        let nodes = &mut self.nodes;
        let (queue, again) = (&mut self.queue, &mut self.again);
        again.clear();
        for &chunk in grown {
            let Some(n) = nodes.node(chunk) else {
                continue;
            };
            let node = &mut nodes.state[n as usize];
            if node.mark == visited {
                again.push(n);
                continue;
            }
            // Its neighbours may lead here. A new payload may let it in.
            node.mark = 0;
            for near in nodes.links[n as usize] {
                if (nodes.state.get(near as usize)).is_some_and(|near| near.mark == visited) {
                    again.push(near);
                }
            }
        }
        let Nodes {
            chunk,
            state,
            links,
            ..
        } = nodes;
        let order = policy
            .face_order()
            .map(|face| (face.index(), face.bit(), face.opposite().bit()));
        let mut head = queue.len();
        loop {
            // Visited chunks with a new way out come before new chunks, which
            // may still get more entry faces while they wait.
            let h = if let Some(n) = again.pop() {
                n as usize
            } else if let Some(&n) = queue.get(head) {
                head += 1;
                visit(Visit {
                    chunk: chunk[n as usize],
                    payload: state[n as usize].payload,
                });
                n as usize
            } else {
                return true;
            };
            let (at, here) = (chunk[h], state[h]);
            let exits = policy.exits_with(
                at,
                here.payload,
                here.entered,
                here.travelled,
                Connectivity(here.mask),
            );
            for (face, bit, entry) in order {
                if exits & bit == 0 {
                    continue;
                }
                let next = links[h][face];
                let travelled = here.travelled | bit;
                if accumulate
                    && let Some(node) = state.get_mut(next as usize)
                    && node.mark == visited
                    && (node.queued as usize) < head
                {
                    // 0: a seed that could be left by every face.
                    if node.entered != 0 && node.entered & entry == 0 {
                        node.entered |= entry;
                        node.travelled |= travelled;
                        again.push(next);
                    }
                    continue;
                }
                reach(
                    policy, chunk, state, queue, next, head, entry, travelled, accumulate, visited,
                    rejected,
                );
            }
        }
    }
}

/// One step of a traversal, to the node `next` behind an open face
/// ([`NO_NODE`]: none).
#[inline(always)]
#[allow(clippy::too_many_arguments, reason = "the traversal's local state")]
fn reach(
    policy: &impl TraversalPolicy,
    chunk: &[IVec3],
    state: &mut [NodeState],
    queue: &mut Vec<u32>,
    next: u32,
    head: usize,
    entry: u8,
    travelled: u8,
    accumulate: bool,
    visited: u32,
    rejected: u32,
) {
    // `NO_NODE` is past the end.
    let Some(node) = state.get_mut(next as usize) else {
        return;
    };
    // Marks of earlier traversals are lower than both of this one's.
    if node.mark < visited {
        if policy.admit_with(chunk[next as usize], node.payload) {
            node.mark = visited;
            node.queued = queue.len() as u32;
            node.entered = entry;
            node.travelled = travelled;
            queue.push(next);
        } else {
            node.mark = rejected;
        }
    } else if node.mark == visited {
        // Only chunks still waiting take the new entry.
        if accumulate && node.queued as usize >= head {
            node.entered |= entry;
            node.travelled |= travelled;
        }
    }
}

const ALL_FACES: u8 = 0x3f;
/// No neighbour node.
const NO_NODE: u32 = u32::MAX;

/// What a traversal reads and writes of a node when it reaches it, in one
/// 16-byte record (one cache line access per neighbour).
#[derive(Clone, Copy, Debug, Default)]
struct NodeState {
    /// This traversal's mark (see [`Nodes::next_marks`]).
    mark: u32,
    /// Queue index while `mark` is this traversal's "visited".
    queued: u32,
    payload: u32,
    mask: u16,
    /// Faces it was entered by and directions travelled on the way.
    entered: u8,
    travelled: u8,
}

/// Chunks per brick.
const BRICK: usize = 64;

/// A brick's coordinates and `chunk`'s place in it.
#[inline]
fn brick_of(chunk: IVec3) -> (IVec3, u32) {
    let place = (chunk.y & 3) << 4 | (chunk.z & 3) << 2 | (chunk.x & 3);
    (chunk >> 2, place as u32)
}

/// Chunks as nodes linked to their face neighbours. Node `64 * b + place`
/// belongs to brick `b`; places without a chunk have no links to them.
#[derive(Debug, Default)]
struct Nodes {
    /// Brick index per brick coordinates, for bricks with chunks.
    bricks: FxHashMap<IVec3, u32>,
    /// Per brick, the places that hold a chunk (bit per place).
    held: Vec<u64>,
    /// Bricks without chunks, to use again.
    free: Vec<u32>,
    chunk: Vec<IVec3>,
    state: Vec<NodeState>,
    /// Neighbour node per face ([`Face::index`] order), or [`NO_NODE`].
    links: Vec<[u32; 6]>,
    /// Traversal counter: marks `2 * epoch` (visited) and `2 * epoch + 1`
    /// (refused) belong to the current traversal.
    epoch: u32,
    /// Chunks stored.
    len: usize,
}

impl Nodes {
    #[inline]
    fn node(&self, chunk: IVec3) -> Option<u32> {
        let (at, place) = brick_of(chunk);
        self.held_node(*self.bricks.get(&at)?, place)
    }

    /// The node at a brick's place, if there is a chunk.
    #[inline]
    fn held_node(&self, brick: u32, place: u32) -> Option<u32> {
        (self.held[brick as usize] >> place & 1 != 0).then_some(brick * BRICK as u32 + place)
    }

    /// An empty brick for the brick coordinates `at`.
    fn add_brick(&mut self, at: IVec3) -> u32 {
        let brick = self.free.pop().unwrap_or_else(|| {
            let nodes = self.chunk.len() + BRICK;
            self.chunk.resize(nodes, IVec3::ZERO);
            self.state.resize(nodes, NodeState::default());
            self.links.resize(nodes, [NO_NODE; 6]);
            self.held.push(0);
            self.held.len() as u32 - 1
        });
        self.bricks.insert(at, brick);
        brick
    }

    /// Starts a traversal: returns its (visited, refused) marks.
    fn next_marks(&mut self) -> (u32, u32) {
        self.epoch += 1;
        if self.epoch > u32::MAX / 2 - 1 {
            // Old marks would look current: clear.
            for state in &mut self.state {
                state.mark = 0;
            }
            self.epoch = 1;
        }
        (self.epoch * 2, self.epoch * 2 + 1)
    }

    /// Stores a mask; `payload` `None` keeps the chunk's payload (0 when
    /// new). A new chunk is linked to its loaded neighbours both ways.
    /// Whether a node marked `visited` lost openings.
    fn set(
        &mut self,
        c: IVec3,
        connectivity: Connectivity,
        payload: Option<u32>,
        visited: u32,
    ) -> bool {
        let (at, place) = brick_of(c);
        let brick = match self.bricks.get(&at) {
            Some(&brick) => brick,
            None => self.add_brick(at),
        };
        let n = brick * BRICK as u32 + place;
        if self.held_node(brick, place).is_some() {
            let state = &mut self.state[n as usize];
            let lost = state.mask & !connectivity.0 != 0;
            state.mask = connectivity.0;
            if let Some(payload) = payload {
                state.payload = payload;
            }
            return lost && state.mark == visited;
        }
        let mut near = [NO_NODE; 6];
        for face in Face::ALL {
            let (next_at, next_place) = brick_of(c + face.normal());
            let next = if next_at == at {
                self.held_node(brick, next_place)
            } else {
                self.node(c + face.normal())
            };
            if let Some(m) = next {
                near[face.index()] = m;
                self.links[m as usize][face.opposite().index()] = n;
            }
        }
        self.held[brick as usize] |= 1 << place;
        self.len += 1;
        self.chunk[n as usize] = c;
        self.state[n as usize] = NodeState {
            payload: payload.unwrap_or(0),
            mask: connectivity.0,
            ..NodeState::default()
        };
        self.links[n as usize] = near;
        false
    }

    /// Removes a chunk, if it is there, and unlinks its neighbours. Whether
    /// it was marked `visited`.
    fn remove(&mut self, c: IVec3, visited: u32) -> bool {
        let Some(n) = self.node(c) else {
            return false;
        };
        for face in Face::ALL {
            let m = self.links[n as usize][face.index()];
            if m != NO_NODE {
                self.links[m as usize][face.opposite().index()] = NO_NODE;
            }
        }
        self.len -= 1;
        let (at, place) = brick_of(c);
        let brick = n / BRICK as u32;
        let held = &mut self.held[brick as usize];
        *held &= !(1 << place);
        if *held == 0 {
            self.bricks.remove(&at);
            self.free.push(brick);
        }
        self.state[n as usize].mark == visited
    }
}

/// Inward frustum planes, one lane per plane, so that one pass over the lanes
/// tests a box against all of them. A lane left at zero passes every box.
#[derive(Clone, Copy, Debug, Default)]
struct FrustumPlanes {
    /// Unit normals, per axis.
    normal: [[f64; 6]; 3],
    /// Per axis, 1 where the normal is non-negative (the chunk corner
    /// furthest along it is on the max side) and 0 elsewhere.
    far: [[f64; 6]; 3],
    offset: [f64; 6],
}

/// View frustum and range test for chunks of a layout, in grid voxel space
/// relative to [`camera`](Self::camera) (camera-relative matrices keep
/// precision).
#[derive(Clone, Debug)]
pub struct ChunkFrustum {
    /// A plane the matrix doesn't bound (an infinite far plane), or all six
    /// when it gives no frustum, stays zero.
    planes: FrustumPlanes,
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
        let mut planes = FrustumPlanes::default();
        if let Ok(frustum) =
            quasar_spatial::Frustum::from_view_projection(m, quasar_spatial::ClipDepth::ZeroToOne)
        {
            debug_assert!(frustum.planes().len() <= 6);
            for (lane, plane) in frustum.planes().iter().enumerate() {
                for (axis, normal) in plane.normal().into_iter().enumerate() {
                    planes.normal[axis][lane] = normal;
                    planes.far[axis][lane] = f64::from(u8::from(normal >= 0.0));
                }
                planes.offset[lane] = plane.offset();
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
        // axes where its normal is non-negative and `min` elsewhere. Plain
        // loops over all six planes: they compile to vector code, also in
        // builds that leave iterator adapters as calls.
        let FrustumPlanes {
            normal,
            far,
            offset,
        } = &self.planes;
        let mut inside = true;
        for lane in 0..6 {
            let along =
                |axis: usize, low: f64| normal[axis][lane] * (low + far[axis][lane] * self.edge);
            let support = along(0, min.x) + along(1, min.y) + along(2, min.z);
            inside &= support + offset[lane] >= 0.0;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn traversals_survive_their_counter_wrapping() {
        struct All;
        impl TraversalPolicy for All {
            fn admit(&self, _: IVec3) -> bool {
                true
            }
        }
        let mut graph = VisibilityGraph::new();
        for x in 0..3 {
            graph.set(IVec3::new(x, 0, 0), Connectivity::ALL);
        }
        // Marks from the first traversals, which the ones after wrapping reuse.
        let expected = graph.traverse(IVec3::ZERO, &All);
        graph.nodes.epoch = u32::MAX / 2 - 3;
        for _ in 0..6 {
            assert_eq!(graph.traverse(IVec3::ZERO, &All), expected);
        }
        assert!(graph.nodes.epoch < 10, "it wrapped");
    }
}
