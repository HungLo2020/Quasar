use super::VoxelMass;
use super::sweep::pieces_of;
use super::touch::{Edges, Known};
use crate::dim3::{Moved, Mover};
use crate::same_place;
use quasar_math::{Affine3A, DVec3, IVec3, Mat3, Quat, Vec3};
use quasar_voxel::{CellHit, Face, TieBreak, moved_bounds, traverse};
use rapier3d::dynamics::{MassProperties, RigidBody, RigidBodyHandle, RigidBodySet};
use rapier3d::geometry::{ColliderBuilder, ColliderHandle, ColliderSet, SharedShape};
use rapier3d::math::Pose;
use rapier3d::parry::query::details::intersection_test_cuboid_cuboid;
use rapier3d::parry::shape::{Cuboid, Voxels as Cubes};
use rapier3d::pipeline::PhysicsWorld as RapierWorld;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::Range;
use std::sync::Arc;

/// Cells along each side of a chunk of a [`VoxelGrid`].
pub const EDGE: i32 = 16;
/// Steps that a chunk's colliders stay when nothing is near it any more.
const LINGER: u32 = 120;
/// With this many chunks to make, all processors help.
const SPREAD: usize = 16;
/// Colliders are made this many cells ahead of what moves.
const AHEAD: f32 = 2.0;
/// What is less deep in a chunk only touches it, in cells.
const TOUCHING: f32 = 0.05;
/// Nothing is given ground further from its middle, in chunks.
const FARTHEST: i32 = 16;
/// Searches in blocks that a game keeps itself go this far, in chunks.
const SEARCHED: i32 = 64;

/// How solid a cell is.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Cell {
    #[default]
    Open,
    Full,
    /// Only between two corners, each from 0 to 1. It may reach up into the
    /// cell above, to a height of 2, such as a fence that is too high to jump
    /// over (see [`BlockSource::has_tall_cells`]).
    Part([Vec3; 2]),
    /// In several boxes like that, such as a stair or a fence. Cells of the
    /// same shape can share one list.
    Parts(Arc<[[Vec3; 2]]>),
}

impl Cell {
    fn boxes(&self) -> &[[Vec3; 2]] {
        match self {
            Self::Open => &[],
            Self::Full => &WHOLE,
            Self::Part(part) => std::slice::from_ref(part),
            Self::Parts(parts) => parts,
        }
    }
}

const WHOLE: [[Vec3; 2]; 1] = [[Vec3::ZERO, Vec3::ONE]];

/// Blocks that a game keeps in its own way, for a [`VoxelGrid`] over them.
///
/// Physics works with chunks of 16³ cells ([`EDGE`]), whatever the game has.
/// It asks when it needs to know, and keeps only what is near something that
/// moves. Questions come from the thread that runs physics, and from those
/// that cast rays.
pub trait BlockSource: Send + Sync {
    /// The chunks that there are upwards, loaded or not.
    fn layers(&self) -> Range<i32>;
    /// Whether the blocks of a chunk are there. What flies towards one that is
    /// not waits at its edge and then goes on as fast; what is slow stops
    /// there like at a wall. What reaches into one waits too: a ship is held as
    /// long as a part of it does. Say yes for chunks
    /// that never come, such as those past the end of the world, and
    /// [`Solid::OPEN`] or [`Solid::FULL`] for what is in them. Asked often.
    fn is_loaded(&self, chunk: IVec3) -> bool;
    /// What is solid in a chunk that is loaded: [`Solid::OPEN`],
    /// [`Solid::FULL`] or [`Solid::of`] its cells. With
    /// [`Solid::with_friction`] some of them can be slippery.
    fn chunk(&self, chunk: IVec3) -> Solid;
    /// How solid one cell is, anywhere. [`Cell::Open`] where nothing is
    /// loaded.
    fn cell(&self, cell: IVec3) -> Cell;
    /// Whether any [`Cell::Part`] reaches up into the cell above. Then rays
    /// and searches also ask about the cell below each that they pass.
    fn has_tall_cells(&self) -> bool {
        false
    }
}

/// What is solid in a chunk, and how slippery it is.
#[derive(Clone, PartialEq)]
pub struct Solid {
    inner: Inner,
    /// The cells with a friction of their own, a bit for each, by friction.
    /// None twice, and from the lowest up.
    frictions: Vec<(f32, Bits)>,
}

/// A bit for each cell of a chunk.
type Bits = Box<[u64; 64]>;

#[derive(Clone, PartialEq)]
enum Inner {
    Open,
    Full,
    Cells(Box<Cells>),
}

#[derive(Clone, PartialEq)]
struct Cells {
    /// A bit for each cell that is solid all over.
    full: [u64; 64],
    /// The boxes in cells that are only partly solid, by cell.
    parts: Vec<Part>,
    /// Whether any of those reaches up into the cell above.
    tall: bool,
}

/// A box in a cell.
type Part = (u16, [Vec3; 2]);

/// Those of one cell.
fn parts_at(parts: &[Part], index: u16) -> &[Part] {
    let from = parts.partition_point(|(i, _)| *i < index);
    let count = parts[from..].partition_point(|(i, _)| *i == index);
    &parts[from..from + count]
}

pub(super) fn index(local: IVec3) -> usize {
    (local.x + local.z * EDGE + local.y * EDGE * EDGE) as usize
}

fn local(index: usize) -> IVec3 {
    let (i, e) = (index as i32, EDGE);
    IVec3::new(i % e, i / (e * e), i / e % e)
}

fn split(cell: IVec3) -> (IVec3, IVec3) {
    let edge = IVec3::splat(EDGE);
    (cell.div_euclid(edge), cell.rem_euclid(edge))
}

impl Solid {
    /// A chunk with nothing solid in it.
    pub const OPEN: Self = Self::new(Inner::Open);
    /// A chunk that is solid all over.
    pub const FULL: Self = Self::new(Inner::Full);

    const fn new(inner: Inner) -> Self {
        Self {
            inner,
            frictions: Vec::new(),
        }
    }

    /// Asks for each cell of a chunk, from 0 to 15 on each axis.
    pub fn of(mut cell: impl FnMut(IVec3) -> Cell) -> Self {
        let mut solid = Cells {
            full: [0; 64],
            parts: Vec::new(),
            tall: false,
        };
        for i in 0..(EDGE * EDGE * EDGE) as usize {
            match cell(local(i)) {
                Cell::Open => {}
                Cell::Full => solid.full[i / 64] |= 1 << (i % 64),
                other => solid
                    .parts
                    .extend(other.boxes().iter().map(|part| (i as u16, *part))),
            }
        }
        solid.tall = solid.parts.iter().any(|(_, [_, max])| max.y > 1.0);
        if solid.full.iter().all(|w| *w == u64::MAX) {
            Self::FULL
        } else if solid.parts.is_empty() && solid.full.iter().all(|w| *w == 0) {
            Self::OPEN
        } else {
            Self::new(Inner::Cells(Box::new(solid)))
        }
    }

    /// Gives cells a friction of their own, such as ice. `friction` is asked
    /// for each solid cell, from 0 to 15 on each axis, and says `None` for
    /// one that is like the rest of the ground.
    ///
    /// Each value makes a collider of its own, so use a few and not one for
    /// every cell. Chunks without such cells need no call.
    ///
    /// ```
    /// use quasar_physics::voxel3::{Cell, Solid};
    ///
    /// let floor = Solid::of(|cell| if cell.y == 0 { Cell::Full } else { Cell::Open });
    /// // Half of it is ice.
    /// let floor = floor.with_friction(|cell| (cell.x < 8).then_some(0.03));
    /// ```
    #[must_use]
    pub fn with_friction(mut self, mut friction: impl FnMut(IVec3) -> Option<f32>) -> Self {
        self.frictions.clear();
        for i in 0..(EDGE * EDGE * EDGE) as usize {
            let cell = local(i);
            if !self.any(cell, &mut |_| true) {
                continue;
            }
            let Some(value) = friction(cell).filter(|f| f.is_finite()) else {
                continue;
            };
            let value = value.max(0.0);
            let at = self.frictions.partition_point(|(f, _)| *f < value);
            if self.frictions.get(at).is_none_or(|(f, _)| *f != value) {
                self.frictions.insert(at, (value, Box::new([0; 64])));
            }
            self.frictions[at].1[i / 64] |= 1 << (i % 64);
        }
        self
    }

    /// The friction of a cell, if it has one of its own.
    fn friction(&self, index: usize) -> Option<f32> {
        let of = |(_, bits): &&(f32, Bits)| bits[index / 64] >> (index % 64) & 1 == 1;
        self.frictions.iter().find(of).map(|(f, _)| *f)
    }

    fn is_open(&self) -> bool {
        matches!(self.inner, Inner::Open)
    }

    /// Whether something reaches up out of its cell.
    fn is_tall(&self) -> bool {
        matches!(&self.inner, Inner::Cells(cells) if cells.tall)
    }

    fn is_full(&self, local: IVec3) -> bool {
        match &self.inner {
            Inner::Open => false,
            Inner::Full => true,
            Inner::Cells(c) => {
                let i = index(local);
                c.full[i / 64] >> (i % 64) & 1 == 1
            }
        }
    }

    /// The full cells of a row along x, a bit for each.
    fn row(&self, y: i32, z: i32) -> u16 {
        match &self.inner {
            Inner::Open => 0,
            Inner::Full => u16::MAX,
            Inner::Cells(c) => {
                let i = index(IVec3::new(0, y, z));
                (c.full[i / 64] >> (i % 64)) as u16
            }
        }
    }

    /// Whether `check` says yes to a solid box in a cell.
    fn any(&self, local: IVec3, check: &mut impl FnMut([Vec3; 2]) -> bool) -> bool {
        if self.is_full(local) {
            return check(WHOLE[0]);
        }
        match &self.inner {
            Inner::Cells(c) if !c.parts.is_empty() => {
                let mut parts = parts_at(&c.parts, index(local) as u16).iter();
                parts.any(|(_, part)| check(*part))
            }
            _ => false,
        }
    }
}

/// The box of cells, from the first to the last, that are not solid in the
/// same way in both, or not as slippery.
fn difference(a: &Solid, b: &Solid) -> Option<(IVec3, IVec3)> {
    fn parts(s: &Solid) -> &[Part] {
        match &s.inner {
            Inner::Cells(c) => &c.parts,
            _ => &[],
        }
    }
    // The first and the last of each row are enough.
    let mut cells: Vec<IVec3> = Vec::new();
    for (y, z) in (0..EDGE).flat_map(|y| (0..EDGE).map(move |z| (y, z))) {
        let bits = a.row(y, z) ^ b.row(y, z);
        if bits != 0 {
            let ends = [bits.trailing_zeros(), 15 - bits.leading_zeros()];
            cells.extend(ends.map(|x| IVec3::new(x as i32, y, z)));
        }
    }
    if a.frictions != b.frictions {
        let all = 0..(EDGE * EDGE * EDGE) as usize;
        cells.extend(all.filter(|i| a.friction(*i) != b.friction(*i)).map(local));
    }
    let (a, b) = (parts(a), parts(b));
    if a != b {
        for (one, other) in [(a, b), (b, a)] {
            let changed = one.iter().filter(|p| !parts_at(other, p.0).contains(p));
            cells.extend(changed.map(|(i, _)| local(usize::from(*i))));
        }
    }
    let boxes = cells.into_iter().map(|c| (c, c));
    boxes.reduce(|(lo, hi), (c, _)| (lo.min(c), hi.max(c)))
}

impl VoxelMass {
    /// Adds the solid cells of a chunk. `cell` is asked for each cell, from 0
    /// to 15 on each axis, and says how much a full one weighs. For what weighs
    /// something without being solid, say [`Cell::Full`] here.
    pub fn add_chunk(&mut self, chunk: IVec3, mut cell: impl FnMut(IVec3) -> (Cell, f32)) {
        let corner = (chunk * EDGE).as_vec3();
        for y in 0..EDGE {
            for z in 0..EDGE {
                // Those that are alike are one box.
                let mut run: Option<(i32, f32)> = None;
                for x in 0..=EDGE {
                    let (one, density) = match x < EDGE {
                        true => cell(IVec3::new(x, y, z)),
                        false => (Cell::Open, 0.0),
                    };
                    let full = matches!(one, Cell::Full);
                    if let Some((from, weighs)) = run
                        && !(full && weighs == density)
                    {
                        let from = corner + IVec3::new(from, y, z).as_vec3();
                        let to = corner + IVec3::new(x, y + 1, z + 1).as_vec3();
                        self.add_box(from, to, weighs);
                        run = None;
                    }
                    if full {
                        run = run.or(Some((x, density)));
                    } else if !matches!(one, Cell::Open) {
                        let at = corner + IVec3::new(x, y, z).as_vec3();
                        for [a, b] in one.boxes() {
                            self.add_box(at + *a, at + *b, density);
                        }
                    }
                }
            }
        }
    }
}

/// How much of a body is in chunks that are missing.
struct Reaching<'a> {
    world: &'a RapierWorld,
    body: &'a RigidBody,
    /// The place, the base and the scale of the grid.
    frame: (Pose, IVec3, Vec3),
    /// The body is looked at where it is after this way.
    way: Vec3,
    /// So many cells deep don't count.
    deep: f32,
}

/// The chunks out of `range` that are missing and have a piece of a body in
/// them, more than some cells deep. The box around all of it may say so when
/// nothing is there: it has empty corners, and Parry makes it larger than the
/// blocks. Each can come several times.
fn reached<'a>(
    body: Reaching<'a>,
    [first, last]: [IVec3; 2],
    missing: impl Fn(IVec3) -> bool + Copy + 'a,
) -> impl Iterator<Item = IVec3> + 'a {
    let Reaching {
        world,
        body,
        frame: (place, base, scale),
        way,
        deep,
    } = body;
    // The part of a chunk that is deep enough. Where the next one is missing
    // too, it goes on.
    let core = move |at: IVec3| {
        let side = |way: i32| {
            let way = [IVec3::X, IVec3::Y, IVec3::Z].map(|axis| missing(at + axis * way));
            Vec3::from(way.map(|goes_on| if goes_on { 0.0 } else { deep }))
        };
        let corner = (at * EDGE - base).as_vec3();
        let (from, to) = (corner + side(-1), corner + EDGE as f32 - side(1));
        let middle = Pose::from_translation((from + to) / 2.0 * scale);
        (at, middle.inverse(), Cuboid::new((to - from) / 2.0 * scale))
    };
    let back = place.inverse();
    let own = body.colliders().iter();
    let own = own.filter_map(|h| world.colliders.get(*h));
    own.flat_map(move |collider| {
        let from = back * Pose::from_translation(way) * *collider.position();
        let around = collider.shape().compute_aabb(&from);
        let [lo, hi] = [around.mins, around.maxs].map(|v| {
            let cell = base + (v / scale).floor().as_ivec3();
            split(cell).0.clamp(first - 1, last + 1)
        });
        let chunks = chunks_in(lo.max(first), hi.min(last)).map(IVec3::from);
        let gone = chunks.filter(|at| missing(*at)).map(core);
        let gone: Vec<(IVec3, Pose, Cuboid)> = gone.collect();
        let pieces = match gone.is_empty() {
            true => Vec::new(),
            false => pieces_of(collider),
        };
        gone.into_iter().filter_map(move |(at, to, core)| {
            let is_in = pieces.iter().any(|piece| {
                let pose = to * from * piece.pose();
                intersection_test_cuboid_cuboid(&pose, &core, &Cuboid::new(piece.half))
            });
            is_in.then_some(at)
        })
    })
}

/// What [`VoxelGrid::follow`] found out about the movers.
#[derive(Clone, Debug)]
pub struct Followed<K> {
    /// What has to stay where it is, because it reaches into ground that is
    /// not loaded.
    pub held: BTreeSet<K>,
    /// Who rested on something that changed.
    pub wake: BTreeSet<K>,
}

impl<K> Default for Followed<K> {
    fn default() -> Self {
        Self {
            held: BTreeSet::new(),
            wake: BTreeSet::new(),
        }
    }
}

/// A box in place.
type Placed = (Pose, SharedShape);

/// What tells the colliders of a chunk apart: whether they are its whole
/// cells or the others, and their friction, if it is not that of the ground.
type Kind = (bool, Option<f32>);

/// A collider of a chunk.
struct Piece {
    kind: Kind,
    handle: ColliderHandle,
    /// The edges of whole cells, for as long as it has this shape.
    _known: Option<Known>,
}

/// A shape for one, with the edges of whole cells.
type Shaped = (Kind, SharedShape, Option<Edges>);

#[derive(Default)]
struct Chunk {
    colliders: Vec<Piece>,
    /// How many things are near, and steps since the last one was.
    near: u32,
    idle: u32,
    stale: bool,
    /// Nothing is loaded there, so it is one big wall.
    wall: bool,
}

/// The chunks that something near needs.
struct Claim {
    /// Within the layers that there were.
    first: IVec3,
    last: IVec3,
    /// Those that it reaches into by more than a cell, and the one that its
    /// middle is in. None are left where the first is above the last.
    inside: [IVec3; 2],
    /// The cells it can touch.
    cells: [IVec3; 2],
    /// The round in which it was seen last.
    seen: u64,
}

/// The chunks a claim is about.
fn chunks_of(claim: &Claim) -> impl Iterator<Item = [i32; 3]> + use<> {
    chunks_in(claim.first, claim.last)
}

fn chunks_in(first: IVec3, last: IVec3) -> impl Iterator<Item = [i32; 3]> {
    (first.y..=last.y).flat_map(move |y| {
        (first.z..=last.z).flat_map(move |z| (first.x..=last.x).map(move |x| [x, y, z]))
    })
}

/// A grid of blocks as something to collide with: ground in the world, or a
/// ship that is a body.
///
/// It is told which cells are solid, chunk by chunk, and keeps that for rays.
/// Or it asks a [`BlockSource`], and keeps next to nothing
/// ([`over`](Self::over)).
/// Nothing catches on the seams between blocks or chunks. Ground gets
/// colliders only near what moves ([`follow`](Self::follow)), so a world can
/// be any size; a grid on a body gets all of them. What rests costs nothing,
/// and only changed chunks are made again.
///
/// ```
/// use quasar_math::{IVec3, Vec3};
/// use quasar_physics::rapier3d::prelude::*;
/// use quasar_physics::voxel3::{Cell, Solid, VoxelGrid, VoxelMass, set_weight};
///
/// let mut world = PhysicsWorld::default();
/// let body = world.insert_body(RigidBodyBuilder::dynamic());
/// let mut raft = VoxelGrid::<()>::on_body(Vec3::ONE, body, Pose::IDENTITY);
///
/// let floor = |cell: IVec3| if cell.y == 0 { Cell::Full } else { Cell::Open };
/// let mut weight = VoxelMass::default();
/// weight.add_chunk(IVec3::ZERO, |cell| (floor(cell), 0.5));
/// raft.set_chunk(IVec3::ZERO, Solid::of(floor), weight, false);
/// raft.build(&mut world, |_| false, ColliderBuilder::new);
/// set_weight(&mut world.bodies[body], &world.colliders, raft.weight());
/// assert_eq!(world.bodies[body].mass(), 128.0);
/// ```
pub struct VoxelGrid<K> {
    /// Where the cell `base` is, from which others are counted.
    place: Pose,
    base: IVec3,
    scale: Vec3,
    /// What it was told, without open ones. With a source, what it asked
    /// for: all chunks with colliders, also the open ones.
    solids: HashMap<IVec3, Solid>,
    source: Option<Arc<dyn BlockSource>>,
    /// By their coordinates, so that every run is the same.
    chunks: BTreeMap<[i32; 3], Chunk>,
    /// The body it is part of, and where its first cell is from there.
    body: Option<(RigidBodyHandle, Pose)>,
    /// What each chunk weighs, and all of them.
    weights: BTreeMap<[i32; 3], VoxelMass>,
    weight: VoxelMass,
    claims: BTreeMap<K, Claim>,
    round: u64,
    /// Whether some of the chunks have to be looked at.
    busy: bool,
    moved: bool,
    /// The cells that are not as solid as they were, chunk by chunk.
    changed: Vec<[IVec3; 2]>,
    /// Whether its weight is another one now.
    weighs: bool,
    /// The box of all solid chunks, once somebody asked.
    bounds: Option<Option<(DVec3, DVec3)>>,
}

impl<K: Copy + Ord> VoxelGrid<K> {
    fn with(scale: Vec3, place: Pose, base: IVec3, body: Option<(RigidBodyHandle, Pose)>) -> Self {
        Self {
            place,
            base,
            scale,
            solids: HashMap::new(),
            source: None,
            chunks: BTreeMap::new(),
            body,
            weights: BTreeMap::new(),
            weight: VoxelMass::default(),
            claims: BTreeMap::new(),
            round: 0,
            busy: true,
            moved: false,
            changed: Vec::new(),
            weighs: true,
            bounds: None,
        }
    }

    /// Ground in the world, with cells of size `scale`. `place` is where the
    /// lower corner of the cell `base` is: far from the first cell, numbers
    /// stay small and exact.
    pub fn in_world(scale: Vec3, place: Pose, base: IVec3) -> Self {
        Self::with(scale, place, base, None)
    }

    /// Ground made of blocks that the game keeps itself, placed like that
    /// [`in_world`](Self::in_world). [`changed`](Self::changed) takes the
    /// place of [`set_chunk`](Self::set_chunk).
    ///
    /// ```
    /// use quasar_math::{IVec3, Vec3};
    /// use quasar_physics::rapier3d::prelude::*;
    /// use quasar_physics::voxel3::{BlockSource, Cell, EDGE, Solid, VoxelGrid};
    /// use std::sync::Arc;
    ///
    /// /// Endless ground, solid below 0.
    /// struct Plain;
    ///
    /// impl BlockSource for Plain {
    ///     fn layers(&self) -> std::ops::Range<i32> {
    ///         -4..4
    ///     }
    ///     fn is_loaded(&self, _: IVec3) -> bool {
    ///         true
    ///     }
    ///     fn chunk(&self, chunk: IVec3) -> Solid {
    ///         if chunk.y < 0 { Solid::FULL } else { Solid::OPEN }
    ///     }
    ///     fn cell(&self, cell: IVec3) -> Cell {
    ///         if cell.y < 0 { Cell::Full } else { Cell::Open }
    ///     }
    /// }
    ///
    /// let ground = VoxelGrid::<()>::over(Arc::new(Plain), Vec3::ONE, Pose::IDENTITY, IVec3::ZERO);
    /// let (distance, normal) = ground.cast(Vec3::new(0.5, 9.0, 0.5), Vec3::NEG_Y, 20.0).unwrap();
    /// assert_eq!((distance, normal), (9.0, Vec3::Y));
    /// ```
    pub fn over(source: Arc<dyn BlockSource>, scale: Vec3, place: Pose, base: IVec3) -> Self {
        Self {
            source: Some(source),
            ..Self::with(scale, place, base, None)
        }
    }

    /// The blocks it is over.
    pub fn source(&self) -> Option<&Arc<dyn BlockSource>> {
        self.source.as_ref()
    }

    /// A grid that is part of a body, with its first cell `from` there.
    pub fn on_body(scale: Vec3, body: RigidBodyHandle, from: Pose) -> Self {
        Self::with(scale, from, IVec3::ZERO, Some((body, from)))
    }

    /// The body it is part of.
    pub fn body(&self) -> Option<RigidBodyHandle> {
        self.body.map(|(handle, _)| handle)
    }

    pub fn scale(&self) -> Vec3 {
        self.scale
    }

    /// Whether `check` says yes to what is solid in a cell, in boxes from 0
    /// to 1, also of the one below that reaches up into it.
    fn any(&self, cell: IVec3, check: &mut impl FnMut([Vec3; 2]) -> bool) -> bool {
        let (chunk, local) = split(cell);
        let solid = self.solids.get(&chunk);
        let (under, local_under) = match local.y {
            0 => (self.solids.get(&(chunk - IVec3::Y)), local.with_y(EDGE - 1)),
            _ => (solid, local - IVec3::Y),
        };
        let mut own = |[a, b]: [Vec3; 2]| a.y < 1.0 && check([a, b.with_y(b.y.min(1.0))]);
        let found = match (solid, &self.source) {
            (Some(solid), _) => solid.any(local, &mut own),
            (None, Some(source)) => source.cell(cell).boxes().iter().any(|b| own(*b)),
            (None, None) => false,
        };
        let mut high = |[a, b]: [Vec3; 2]| {
            b.y > 1.0 && check([a.with_y((a.y - 1.0).max(0.0)), b.with_y(b.y - 1.0)])
        };
        found
            || match (under, &self.source) {
                (Some(solid), _) => solid.is_tall() && solid.any(local_under, &mut high),
                (None, Some(source)) if source.has_tall_cells() => source
                    .cell(cell - IVec3::Y)
                    .boxes()
                    .iter()
                    .any(|b| high(*b)),
                _ => false,
            }
    }

    fn is_full(&self, cell: IVec3) -> bool {
        let (chunk, local) = split(cell);
        match (self.solids.get(&chunk), &self.source) {
            (Some(solid), _) => solid.is_full(local),
            (None, Some(source)) => matches!(source.cell(cell), Cell::Full),
            (None, None) => false,
        }
    }

    /// From the world to cells, counted from the base.
    fn inside(&self) -> Affine3A {
        let (turn, at) = (self.place.rotation, self.place.translation);
        Affine3A::from_scale_rotation_translation(self.scale, turn, at).inverse()
    }

    /// The chunks it knows something about, solid or near a mover.
    pub fn chunks(&self) -> impl Iterator<Item = [i32; 3]> {
        let near = self.chunks.keys().copied();
        near.chain(self.solids.keys().map(|c| c.to_array()))
    }

    /// Says what is solid in a chunk now, and what that weighs, which counts
    /// on a body. `missing`: it is not loaded any more. Not for one that is
    /// [`over`](Self::over) other blocks.
    pub fn set_chunk(&mut self, chunk: IVec3, solid: Solid, weight: VoxelMass, missing: bool) {
        let name = chunk.to_array();
        if self.body.is_some() {
            // The same shape may have become heavier.
            let old = match weight.mass() > 0.0 {
                true => self.weights.insert(name, weight),
                false => self.weights.remove(&name),
            };
            self.weighs |= old.unwrap_or_default() != weight;
        }
        let keep = !solid.is_open() || self.source.is_some();
        let old = self.solids.get(&chunk);
        let other = difference(old.unwrap_or(&Solid::OPEN), &solid);
        let was_tall = old.is_some_and(Solid::is_tall);
        if old.is_some() != keep || was_tall != solid.is_tall() {
            self.bounds = None;
        }
        match keep {
            true => self.solids.insert(chunk, solid),
            false => self.solids.remove(&chunk),
        };
        // One that is not loaded is a wall.
        let wall = self.chunks.get(&name).is_some_and(|c| c.wall != missing);
        let all = (IVec3::ZERO, IVec3::splat(EDGE - 1));
        let Some((from, to)) = other.or(wall.then_some(all)) else {
            return;
        };
        self.busy = true;
        self.changed.push([from, to].map(|c| chunk * EDGE + c));
        if self.body.is_some() {
            self.chunks.entry(name).or_default().stale = true;
        }
        // The edges of those around it depend on what is next to them.
        let ends = IVec3::splat(EDGE - 1);
        for side in Face::ALL.map(Face::normal).into_iter().chain([IVec3::ZERO]) {
            let out = from + side;
            if out.min_element() >= 0 && (to + side).cmple(ends).all() && side != IVec3::ZERO {
                continue;
            }
            if let Some(near) = self.chunks.get_mut(&(chunk + side).to_array()) {
                near.stale = true;
            }
        }
    }

    /// Says that blocks of the [`source`](Self::source) changed in a chunk,
    /// or that it was loaded or is gone. Costs next to nothing where nothing
    /// is near.
    pub fn changed(&mut self, chunk: IVec3) {
        let Some(source) = self.source.clone() else {
            return;
        };
        if self.solids.contains_key(&chunk) {
            let solid = ask(&*source, chunk);
            let missing = !source.is_loaded(chunk);
            self.set_chunk(chunk, solid, VoxelMass::default(), missing);
            return;
        }
        // The edges of those next to it may be others now.
        for side in Face::ALL.map(Face::normal) {
            if let Some(near) = self.chunks.get_mut(&(chunk + side).to_array()) {
                near.stale = true;
                self.busy = true;
            }
        }
    }

    /// Moves ground, with its colliders. Returns whether it was elsewhere.
    pub fn set_place(&mut self, world: &mut RapierWorld, place: Pose, base: IVec3) -> bool {
        let moved = self.base != base || !is_near(&self.place, &place);
        if moved {
            (self.place, self.base) = (place, base);
            if self.body.is_none() {
                self.moved = true;
                self.move_colliders(world);
            }
        }
        moved
    }

    /// Puts it elsewhere on its body.
    pub fn set_from(&mut self, world: &mut RapierWorld, from: Pose) {
        if let Some((_, old)) = &mut self.body
            && !is_near(old, &from)
        {
            *old = from;
            self.weighs = true;
            self.move_colliders(world);
        }
    }

    fn move_colliders(&self, world: &mut RapierWorld) {
        for (at, chunk) in &self.chunks {
            for piece in &chunk.colliders {
                if let Some(collider) = world.colliders.get_mut(piece.handle) {
                    let corner = self.corner(*at);
                    match self.body {
                        Some(_) => collider.set_position_wrt_parent(corner),
                        None => collider.set_position(corner),
                    }
                }
            }
        }
    }

    /// Its body went to another world, with these colliders. Nothing is made
    /// anew there.
    pub fn go_along(&mut self, moved: &Moved) {
        if let Some((body, _)) = &mut self.body
            && let Some(new) = moved.body(*body)
        {
            *body = new;
        }
        for chunk in self.chunks.values_mut() {
            chunk.colliders.retain_mut(|piece| {
                let new = moved.collider(piece.handle);
                piece.handle = new.unwrap_or(piece.handle);
                new.is_some()
            });
        }
    }

    /// Follows its body, for rays and searches. Returns whether it moved.
    pub fn settle(&mut self, bodies: &RigidBodySet) -> bool {
        let Some((handle, from)) = self.body else {
            return false;
        };
        let Some(body) = bodies.get(handle).filter(|b| !b.is_sleeping()) else {
            return false;
        };
        let base = Pose::from_translation(self.base.as_vec3() * self.scale);
        let now = *body.position() * from * base;
        let moved = self.place != now;
        self.place = now;
        moved
    }

    /// All numbers of the world got smaller by `by`.
    pub fn shift(&mut self, by: Vec3) {
        self.place.translation -= by;
    }

    /// The box around its solid chunks, in the world. `None` for one
    /// [`over`](Self::over) other blocks: those can be anywhere.
    pub fn around(&mut self) -> Option<(DVec3, DVec3)> {
        if self.source.is_some() {
            return None;
        }
        let solids = &self.solids;
        let bounds = *self.bounds.get_or_insert_with(|| {
            let each = solids.keys().map(|c| (*c, *c));
            let around = each.reduce(|(lo, hi), (c, _)| (lo.min(c), hi.max(c)));
            let is_tall = solids.values().any(Solid::is_tall);
            around.map(|(lo, hi)| {
                (
                    (lo * EDGE).as_dvec3(),
                    ((hi + IVec3::ONE) * EDGE + IVec3::Y * i32::from(is_tall)).as_dvec3(),
                )
            })
        });
        let base = self.base.as_dvec3();
        let turn = self.place.rotation.as_dquat();
        let at = self.place.translation.as_dvec3();
        let place = |cell| at + turn * ((cell - base) * self.scale.as_dvec3());
        Some(moved_bounds(bounds?, place))
    }

    /// Mass, middle and what it takes to turn it, on its body.
    pub fn weight(&self) -> MassProperties {
        let from = self.body.map_or(Pose::IDENTITY, |(_, from)| from);
        self.weight.properties(self.scale, &from)
    }

    /// The mass alone.
    pub fn mass(&self) -> f32 {
        self.weight.mass() * self.scale.x * self.scale.y * self.scale.z
    }

    /// Whether [`weight`](Self::weight) is another one since the last time
    /// this was asked.
    pub fn take_weight_changed(&mut self) -> bool {
        std::mem::take(&mut self.weighs)
    }

    /// Whether a grid on a body has another shape since the last time this
    /// was asked. Who rested on ground is in [`Followed::wake`].
    pub fn take_shape_changed(&mut self) -> bool {
        !std::mem::take(&mut self.changed).is_empty()
    }

    /// Its whole cells that something can touch, by friction.
    fn cubes(&self, chunk: IVec3) -> Vec<(Option<f32>, SharedShape, Edges)> {
        let Some(solid) = self.solids.get(&chunk).filter(|s| !s.is_open()) else {
            return Vec::new();
        };
        // Which cells are full: a bit for each along x, for all y and z. With
        // one more on every side, of the chunks around this one.
        const SIZE: usize = EDGE as usize + 2;
        const INSIDE: u32 = (1 << (SIZE - 1)) - 2;
        let mut rows = [[0u32; SIZE]; SIZE];
        for (y, z) in (0..EDGE).flat_map(|y| (0..EDGE).map(move |z| (y, z))) {
            rows[y as usize + 1][z as usize + 1] = u32::from(solid.row(y, z)) << 1;
        }
        let mut outside = Vec::new();
        for side in Face::ALL.map(Face::normal) {
            let near = self.solids.get(&(chunk + side));
            let (u, v) = match side.to_array() {
                [0, 0, _] => (IVec3::X, IVec3::Y),
                [0, ..] => (IVec3::X, IVec3::Z),
                _ => (IVec3::Y, IVec3::Z),
            };
            let first = side.max(IVec3::ZERO) * (EDGE - 1);
            for i in 0..EDGE * EDGE {
                let cell = first + u * (i % EDGE) + v * (i / EDGE);
                if !solid.is_full(cell) {
                    continue;
                }
                let next = cell + side;
                let full = match near {
                    Some(near) => near.is_full(next.rem_euclid(IVec3::splat(EDGE))),
                    None => self.is_full(chunk * EDGE + next),
                };
                if full {
                    let at = (next + 1).as_uvec3().to_array().map(|v| v as usize);
                    rows[at[1]][at[2]] |= 1 << at[0];
                    outside.push((cell, next));
                }
            }
        }
        // Those with an open side, and the ones next to them: with these the
        // first know which of their sides are covered.
        let mut open = [[0u32; SIZE]; SIZE];
        for y in 1..SIZE - 1 {
            for z in 1..SIZE - 1 {
                let row = rows[y][z];
                let covered = row << 1 & row >> 1;
                let covered = covered & rows[y - 1][z] & rows[y + 1][z];
                let covered = covered & rows[y][z - 1] & rows[y][z + 1];
                open[y][z] = row & !covered & INSIDE;
            }
        }
        let mut list: Vec<IVec3> = Vec::new();
        for y in 1..SIZE - 1 {
            for z in 1..SIZE - 1 {
                let row = open[y][z];
                let next = row | row << 1 | row >> 1;
                let next = next | open[y - 1][z] | open[y + 1][z] | open[y][z - 1] | open[y][z + 1];
                let mut wanted = next & rows[y][z] & INSIDE;
                while wanted != 0 {
                    let x = wanted.trailing_zeros() as i32;
                    list.push(IVec3::new(x, y as i32, z as i32) - 1);
                    wanted &= wanted - 1;
                }
            }
        }
        if list.is_empty() {
            return Vec::new();
        }
        let covered = |at: IVec3| {
            let [x, y, z] = (at + 1).to_array().map(|v| v as usize);
            let is_full = |x: usize, y: usize, z: usize| (rows[y][z] >> x & 1) as u8;
            is_full(x + 1, y, z)
                | is_full(x - 1, y, z) << 1
                | is_full(x, y + 1, z) << 2
                | is_full(x, y - 1, z) << 3
                | is_full(x, y, z + 1) << 4
                | is_full(x, y, z - 1) << 5
        };
        let edges = |list: &[IVec3]| {
            let each = list.iter().map(|at| (*at, covered(*at)));
            Edges::new(self.scale, each)
        };
        if solid.frictions.is_empty() {
            return vec![(None, self.joined(&list, outside), edges(&list))];
        }
        // Those that are slippery in another way are like another chunk.
        let all: Vec<_> = list
            .iter()
            .map(|c| (*c, solid.friction(index(*c))))
            .collect();
        let mut kinds: Vec<Option<f32>> = Vec::new();
        for (_, friction) in &all {
            if !kinds.contains(friction) {
                kinds.push(*friction);
            }
        }
        let shape = |kind: Option<f32>| {
            let own = all.iter().filter(|(_, f)| *f == kind).map(|(c, _)| *c);
            let own: Vec<IVec3> = own.collect();
            let is_own = |c: IVec3| solid.friction(index(c)) == kind;
            let mut around = outside.clone();
            around.retain(|(cell, _)| is_own(*cell));
            for cell in &own {
                for side in Face::ALL.map(Face::normal) {
                    let next = *cell + side;
                    let is_here = next.min_element() >= 0 && next.max_element() < EDGE;
                    if is_here && solid.is_full(next) && !is_own(next) {
                        around.push((*cell, next));
                    }
                }
            }
            (kind, self.joined(&own, around), edges(&own))
        };
        kinds.into_iter().map(shape).collect()
    }

    /// A shape of whole cells that knows those next to it which are not part
    /// of it, so that nothing catches on the seams. `outside` has them, each
    /// after the cell that it is next to.
    fn joined(&self, list: &[IVec3], outside: Vec<(IVec3, IVec3)>) -> SharedShape {
        let mut cubes = Cubes::new(self.scale, list);
        if !outside.is_empty() {
            let around: Vec<IVec3> = outside.iter().map(|(_, next)| *next).collect();
            let mut around = Cubes::new(self.scale, &around);
            let mut edge: Vec<IVec3> = outside.into_iter().map(|(cell, _)| cell).collect();
            edge.sort_unstable_by_key(|c| index(*c));
            edge.dedup();
            // Those in the middle of something solid are not in it.
            edge.retain(|c| cubes.voxel_state(*c).is_some_and(|state| !state.is_empty()));
            for cell in edge {
                cubes.propagate_voxel_change(&mut around, cell, IVec3::ZERO);
            }
        }
        SharedShape::new(cubes)
    }

    /// The other solid cells, by friction.
    fn parts(&self, chunk: IVec3) -> Vec<(Option<f32>, SharedShape)> {
        let Some(solid) = self.solids.get(&chunk) else {
            return Vec::new();
        };
        let Inner::Cells(cells) = &solid.inner else {
            return Vec::new();
        };
        let mut kinds: Vec<(Option<f32>, Vec<Placed>)> = Vec::new();
        for (i, [a, b]) in &cells.parts {
            if (*b - *a).min_element() <= 1e-4 {
                continue;
            }
            let i = usize::from(*i);
            let center = (local(i).as_vec3() + (*a + *b) / 2.0) * self.scale;
            let half = (*b - *a) / 2.0 * self.scale;
            let shape = SharedShape::cuboid(half.x, half.y, half.z);
            let one = (Pose::from_translation(center), shape);
            let friction = solid.friction(i);
            match kinds.iter_mut().find(|(f, _)| *f == friction) {
                Some((_, boxes)) => boxes.push(one),
                None => kinds.push((friction, vec![one])),
            }
        }
        let shape = |(friction, boxes)| (friction, SharedShape::compound(boxes));
        kinds.into_iter().map(shape).collect()
    }

    /// Everything a chunk is made of.
    fn shapes(&self, chunk: IVec3, missing: bool) -> Vec<Shaped> {
        if missing {
            let half = self.scale * (EDGE as f32 / 2.0);
            let wall = SharedShape::cuboid(half.x, half.y, half.z);
            let wall = SharedShape::compound(vec![(Pose::from_translation(half), wall)]);
            return vec![((false, None), wall, None)];
        }
        let cubes = self.cubes(chunk).into_iter();
        let cubes = cubes.map(|(friction, shape, edges)| ((true, friction), shape, Some(edges)));
        let parts = self.parts(chunk).into_iter();
        let parts = parts.map(|(friction, shape)| ((false, friction), shape, None));
        cubes.chain(parts).collect()
    }

    /// Where a chunk's colliders are: in the world, or on the body.
    fn corner(&self, chunk: [i32; 3]) -> Pose {
        let first = IVec3::from(chunk) * EDGE;
        if let Some((_, from)) = self.body {
            return from * Pose::from_translation(first.as_vec3() * self.scale);
        }
        self.place * Pose::from_translation((first - self.base).as_vec3() * self.scale)
    }

    /// What `mover` can reach in `layers`, unless it is nowhere.
    fn claim(&self, mover: &Mover<K>, inside: &Affine3A, layers: &Range<i32>) -> Option<Claim> {
        let middle = inside.transform_point3((mover.min + mover.max) / 2.0);
        let half = inside.matrix3.abs() * ((mover.max - mover.min) / 2.0);
        let reach = inside.matrix3.abs() * mover.reach;
        let (lo, hi) = (middle - half, middle + half);
        let (from, to) = (lo - reach - AHEAD, hi + reach + AHEAD);
        if !from.is_finite() || !to.is_finite() {
            return None;
        }
        let center = self.base + inside.transform_point3(mover.center).floor().as_ivec3();
        let (middle, _) = split(center);
        // Less than a cell doesn't count: what stands at a wall isn't stuck.
        let inside = [
            (self.base + (lo + 1.0).floor().as_ivec3()).min(center),
            (self.base + (hi - 1.0).floor().as_ivec3()).max(center),
        ];
        let cells = [from, to].map(|v| self.base + v.floor().as_ivec3());
        let [mut first, mut last] =
            cells.map(|c| split(c).0.clamp(middle - FARTHEST, middle + FARTHEST));
        first.y = first.y.max(layers.start);
        last.y = last.y.min(layers.end - 1);
        let [from, to] = inside.map(|c| split(c).0);
        Some(Claim {
            first,
            last,
            inside: [from.max(first), to.min(last)],
            cells,
            seen: self.round,
        })
    }

    /// Works out which chunks of ground the movers need. All of them have to
    /// be there each time. One that is in a chunk that is not loaded, with its
    /// middle or by more than a cell, is held. Without a
    /// [`body`](Mover::body), the box around it counts. So is one whose
    /// [`way`](Mover::way) leads into such a chunk. Adds to `found`. `layers` are
    /// the chunks upwards that the world has, and `missing` says which of them
    /// are not loaded.
    pub fn follow(
        &mut self,
        world: &RapierWorld,
        movers: &[Mover<K>],
        layers: Range<i32>,
        missing: impl Fn(IVec3) -> bool,
        found: &mut Followed<K>,
    ) {
        self.round += 1;
        let moved = std::mem::take(&mut self.moved);
        let inside = self.inside();
        let frame = (self.place, self.base, self.scale);
        // Above and below the world there is nothing to wait for.
        let missing = |at: IVec3| layers.contains(&at.y) && missing(at);
        let missing = &missing;
        let center_of = |mover: &Mover<K>| {
            let center = inside.transform_point3(mover.center).floor().as_ivec3();
            split(frame.1 + center).0
        };
        // Whether it gets into one that it isn't in yet.
        let flies_in = |mover: &Mover<K>, claim: &Claim| {
            // What falls onto the world from above lands on it.
            let is_outside = !layers.contains(&center_of(mover).y);
            let all = [claim.first, claim.last];
            if mover.way == Vec3::ZERO
                || is_outside
                || !chunks_in(all[0], all[1]).any(|at| missing(at.into()))
            {
                return false;
            }
            let Some(body) = mover.body.and_then(|b| world.bodies.get(b)) else {
                return false;
            };
            let after = |part: f32| {
                let way = mover.way * part;
                let deep = TOUCHING;
                let body = Reaching {
                    world,
                    body,
                    frame,
                    way,
                    deep,
                };
                reached(body, all, missing)
            };
            let then: BTreeSet<[i32; 3]> = [0.5, 1.0]
                .into_iter()
                .flat_map(|part| after(part).map(|at| at.to_array()))
                .collect();
            if then.is_empty() {
                return false;
            }
            let now: BTreeSet<_> = after(0.0).map(|at| at.to_array()).collect();
            !then.is_subset(&now)
        };
        let is_stuck = |mover: &Mover<K>, claim: &Claim| {
            if flies_in(mover, claim) {
                return true;
            }
            let [first, last] = claim.inside;
            let mut all = chunks_in(first, last).map(IVec3::from);
            // Mostly everything is there.
            if !all.any(missing) {
                return false;
            }
            let Some(body) = mover.body.and_then(|b| world.bodies.get(b)) else {
                return true;
            };
            let center = center_of(mover);
            let is_near = center.cmpge(first).all() && center.cmple(last).all();
            let body = Reaching {
                world,
                body,
                frame,
                way: Vec3::ZERO,
                deep: 1.0 + 1e-3,
            };
            mover.is_box
                || is_near && missing(center)
                || reached(body, claim.inside, missing).next().is_some()
        };
        for mover in movers {
            let old = self.claims.get_mut(&mover.id);
            if let Some(old) = old.filter(|_| mover.asleep && !moved) {
                if is_stuck(mover, old) {
                    found.held.insert(mover.id);
                } else {
                    old.seen = self.round;
                }
                continue;
            }
            let Some(new) = self.claim(mover, &inside, &layers) else {
                continue;
            };
            if is_stuck(mover, &new) {
                found.held.insert(mover.id);
                continue;
            }
            let old = self.claims.get(&mover.id);
            if old.is_none() && self.source.is_some() {
                // Nobody said what is there, as `set_chunk` does.
                found.wake.insert(mover.id);
            }
            if old.is_none_or(|old| (old.first, old.last) != (new.first, new.last)) {
                self.busy = true;
                for at in chunks_of(&new) {
                    let stale = || Chunk {
                        stale: true,
                        ..Chunk::default()
                    };
                    let chunk = self.chunks.entry(at).or_insert_with(stale);
                    chunk.near += 1;
                    chunk.idle = 0;
                }
                for at in old.into_iter().flat_map(chunks_of) {
                    if let Some(chunk) = self.chunks.get_mut(&at) {
                        chunk.near -= 1;
                    }
                }
            }
            self.claims.insert(mover.id, new);
        }
        let round = self.round;
        self.claims.retain(|_, claim| {
            if claim.seen == round {
                return true;
            }
            self.busy = true;
            for at in chunks_of(claim) {
                if let Some(chunk) = self.chunks.get_mut(&at) {
                    chunk.near -= 1;
                }
            }
            false
        });
        let changed = std::mem::take(&mut self.changed);
        for (id, claim) in &self.claims {
            let [min, max] = claim.cells;
            let meets = |[a, b]: &[IVec3; 2]| a.cmple(max).all() && b.cmpge(min).all();
            if moved || changed.iter().any(meets) {
                found.wake.insert(*id);
            }
        }
    }

    /// Whether it knows which chunks a mover needs.
    pub fn knows(&self, id: K) -> bool {
        self.claims.contains_key(&id)
    }

    /// Makes, updates and removes colliders. `missing` says which chunks are
    /// not loaded: those are walls. `collider` makes a collider of a shape,
    /// with the friction and so on of the ground, except where cells have
    /// [their own](Solid::with_friction). On a body, colliders weigh
    /// nothing: see [`weight`](Self::weight).
    pub fn build(
        &mut self,
        world: &mut RapierWorld,
        missing: impl Fn(IVec3) -> bool,
        collider: impl Fn(SharedShape) -> ColliderBuilder,
    ) where
        K: Sync,
    {
        if self.weighs {
            self.weight = self.weights.values().copied().sum();
        }
        if !std::mem::take(&mut self.busy) {
            return;
        }
        let on = self.body();
        if let Some(source) = &self.source {
            for (at, _) in self.chunks.iter().filter(|(_, c)| c.stale) {
                let solid = self.solids.entry(IVec3::from(*at));
                solid.or_insert_with(|| ask(&**source, IVec3::from(*at)));
            }
        }
        let stale = self.chunks.iter().filter(|(at, chunk)| {
            let is_ground = on.is_none() && (chunk.near > 0 || chunk.idle < LINGER);
            chunk.stale && (is_ground || self.solids.contains_key(&IVec3::from(**at)))
        });
        let stale: Vec<_> = stale.map(|(at, _)| (*at, missing((*at).into()))).collect();
        let threads = (stale.len() < SPREAD).then_some(1);
        let made = quasar_jobs::parallel(threads, stale, |(at, wall)| {
            (at, (wall, self.shapes(IVec3::from(at), wall)))
        });
        let mut made: BTreeMap<_, _> = made.into_iter().collect();
        let mut chunks = std::mem::take(&mut self.chunks);
        chunks.retain(|at, chunk| {
            let left = match on {
                Some(_) => !self.solids.contains_key(&IVec3::from(*at)),
                None if chunk.near == 0 => {
                    self.busy = true;
                    chunk.idle += 1;
                    chunk.idle > LINGER
                }
                None => false,
            };
            if left {
                for piece in &chunk.colliders {
                    world.remove_collider(piece.handle);
                }
                if self.source.is_some() {
                    self.solids.remove(&IVec3::from(*at));
                }
                return false;
            }
            if let Some((wall, shapes)) = made.remove(at) {
                (chunk.stale, chunk.wall) = (false, wall);
                let mut old = std::mem::take(&mut chunk.colliders);
                for (kind, shape, edges) in shapes {
                    let known = edges.map(|edges| Known::new(&shape, edges));
                    let same = old.iter().position(|piece| piece.kind == kind);
                    let same = same.map(|i| old.swap_remove(i).handle);
                    let handle = match same.and_then(|h| Some((h, world.colliders.get_mut(h)?))) {
                        // Kept, so that what stands on it never misses it.
                        Some((handle, old)) => {
                            old.set_shape(shape);
                            handle
                        }
                        None => {
                            let mut built = collider(shape).position(self.corner(*at));
                            if let (_, Some(friction)) = kind {
                                built = built.friction(friction);
                            }
                            if on.is_some() {
                                built = built.density(0.0);
                            }
                            world.insert_collider(built, on)
                        }
                    };
                    chunk.colliders.push(Piece {
                        kind,
                        handle,
                        _known: known,
                    });
                }
                for piece in old {
                    world.remove_collider(piece.handle);
                }
            }
            true
        });
        self.chunks = chunks;
    }

    /// Removes its colliders. Its body stays.
    pub fn clear(&mut self, world: &mut RapierWorld) {
        for chunk in std::mem::take(&mut self.chunks).into_values() {
            for piece in chunk.colliders {
                world.remove_collider(piece.handle);
            }
        }
    }

    /// The first solid thing on a ray: how far, and which way it faces.
    /// `direction` has a length of 1. Rays see every block, also where there
    /// are no colliders.
    pub fn cast(&self, from: Vec3, direction: Vec3, distance: f32) -> Option<(f32, Vec3)> {
        let inside = self.inside();
        let start = inside.transform_point3(from);
        let ahead = inside.transform_vector3(direction);
        // Cells passed in one unit of the world.
        let pace = ahead.length();
        let mut normal = Vec3::ZERO;
        let hit = traverse(
            start,
            ahead,
            distance * pace,
            TieBreak::default(),
            |visit| {
                let corner = visit.voxel.as_vec3();
                let ray = ahead / pace;
                let mut first = f32::INFINITY;
                self.any(self.base + visit.voxel, &mut |[min, max]| {
                    let (mut enter, mut exit) = (visit.t_enter.max(0.0), f32::INFINITY);
                    let mut side = visit
                        .entry_face
                        .map_or(Vec3::ZERO, |f| f.normal().as_vec3());
                    if [min, max] != WHOLE[0] {
                        side = Vec3::ZERO;
                        enter = 0.0;
                        for axis in 0..3 {
                            let (a, b) = (
                                (corner + min)[axis] - start[axis],
                                (corner + max)[axis] - start[axis],
                            );
                            if ray[axis] == 0.0 {
                                if a > 0.0 || b < 0.0 {
                                    return false;
                                }
                                continue;
                            }
                            let (a, b) = (a / ray[axis], b / ray[axis]);
                            if a.min(b) > enter {
                                enter = a.min(b);
                                side = Vec3::ZERO;
                                side[axis] = -ray[axis].signum();
                            }
                            exit = exit.min(a.max(b));
                        }
                    }
                    if enter <= exit && enter <= distance * pace && enter < first {
                        (first, normal) = (enter, side);
                    }
                    false
                });
                if first.is_finite() {
                    CellHit::Hit {
                        t: first,
                        face: visit.entry_face,
                    }
                } else {
                    CellHit::Miss
                }
            },
        )?;
        Some((hit.t / pace, self.place.rotation * normal))
    }

    /// Whether anything solid is within `radius` of `center`.
    pub fn is_near(&self, center: Vec3, radius: f32) -> bool {
        let center = self.place.rotation.inverse() * (center - self.place.translation);
        self.any_solid(center, Vec3::splat(radius), |from, to| {
            center.clamp(from, to).distance_squared(center) <= radius * radius
        })
    }

    /// Whether anything solid reaches into a box.
    pub fn is_in_box(&self, center: Vec3, half: Vec3, turn: Quat) -> bool {
        let back = self.place.rotation.inverse();
        let center = back * (center - self.place.translation);
        let sides = Mat3::from_quat(back * turn);
        let sides = [sides.x_axis, sides.y_axis, sides.z_axis];
        let axes = [Vec3::X, Vec3::Y, Vec3::Z];
        // The directions along which there can be a gap between two boxes.
        let mut gaps: Vec<Vec3> = axes.into_iter().chain(sides).collect();
        gaps.extend(axes.iter().flat_map(|a| sides.map(|b| a.cross(b))));
        gaps.retain(|g| g.length_squared() > 1e-6);
        let reach = |along: Vec3| {
            let part = |i: usize| (sides[i].dot(along) * half[i]).abs();
            part(0) + part(1) + part(2)
        };
        let gaps: Vec<_> = gaps.into_iter().map(|g| (g, reach(g))).collect();
        let around = Vec3::from_array(axes.map(reach));
        self.any_solid(center, around, |from, to| {
            let (middle, size) = ((from + to) * 0.5 - center, (to - from) * 0.5);
            let meet =
                |(g, reach): &(Vec3, f32)| middle.dot(*g).abs() <= reach + size.abs().dot(g.abs());
            gaps.iter().all(meet)
        })
    }

    /// Whether `touches` says yes to the box of a solid block at most
    /// `around` from `center`. All in the world's own directions, but not
    /// in cells: those may be stretched.
    fn any_solid(&self, center: Vec3, around: Vec3, touches: impl Fn(Vec3, Vec3) -> bool) -> bool {
        let touches = |from: Vec3, to: Vec3| touches(from * self.scale, to * self.scale);
        let edge = Vec3::splat(EDGE as f32);
        let cells = [center - around, center + around].map(|v| (v / self.scale).floor());
        let check = |chunk: IVec3, solid: &Solid| {
            let corner = (chunk * EDGE - self.base).as_vec3();
            let up = Vec3::Y * f32::from(u8::from(solid.is_tall()));
            if solid.is_open() || !touches(corner, corner + edge + up) {
                return false;
            }
            let last = edge - 1.0;
            let [lo, hi] = [cells[0] - up, cells[1]];
            let [lo, hi] = [lo, hi].map(|c| (c - corner).clamp(Vec3::ZERO, last).as_ivec3());
            (lo.y..=hi.y).any(|y| {
                (lo.z..=hi.z).any(|z| {
                    (lo.x..=hi.x).any(|x| {
                        let cell = IVec3::new(x, y, z);
                        let at = corner + cell.as_vec3();
                        solid.any(cell, &mut |[a, b]| touches(at + a, at + b))
                    })
                })
            })
        };
        let Some(source) = &self.source else {
            return self.solids.iter().any(|(at, solid)| check(*at, solid));
        };
        let far = Vec3::splat((SEARCHED * EDGE) as f32);
        let middle = (center / self.scale).floor();
        let down = Vec3::Y * f32::from(u8::from(source.has_tall_cells()));
        let [lo, hi] = [cells[0] - down, cells[1]]
            .map(|c| c.clamp(middle - far, middle + far).as_ivec3())
            .map(|c| split(self.base.saturating_add(c)).0);
        let layers = source.layers();
        (lo.y.max(layers.start)..=hi.y.min(layers.end - 1)).any(|y| {
            (lo.z..=hi.z).any(|z| {
                (lo.x..=hi.x).any(|x| {
                    let chunk = IVec3::new(x, y, z);
                    match self.solids.get(&chunk) {
                        Some(solid) => check(chunk, solid),
                        None => check(chunk, &ask(&**source, chunk)),
                    }
                })
            })
        })
    }
}

/// What is solid in a chunk, loaded or not.
fn ask(source: &dyn BlockSource, chunk: IVec3) -> Solid {
    match source.is_loaded(chunk) {
        true => source.chunk(chunk),
        false => Solid::OPEN,
    }
}

fn is_near(a: &Pose, b: &Pose) -> bool {
    same_place(a.translation.to_array(), b.translation.to_array(), 1e-4)
        && a.rotation.dot(b.rotation).abs() > 1.0 - 1e-6
}

/// Gives a body the weight of its grids, instead of that of its colliders. It
/// goes on as it was moving, also when its middle is elsewhere now.
pub fn set_weight(body: &mut RigidBody, colliders: &ColliderSet, weight: MassProperties) {
    let before = body.center_of_mass();
    body.set_additional_mass_properties(weight, false);
    body.recompute_mass_properties_from_colliders(colliders);
    let aside = body.center_of_mass() - before;
    if body.is_dynamic() && body.angvel() != Vec3::ZERO {
        let speed = body.linvel() + body.angvel().cross(aside);
        body.set_linvel(speed, false);
    }
}
