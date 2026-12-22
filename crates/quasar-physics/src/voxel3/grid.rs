use super::VoxelMass;
use crate::dim3::Mover;
use quasar_math::{Affine3A, DVec3, IVec3, Mat3, Quat, Vec3};
use quasar_voxel::{CellHit, Face, TieBreak, moved_bounds, traverse};
use rapier3d::dynamics::{MassProperties, RigidBody, RigidBodyHandle, RigidBodySet};
use rapier3d::geometry::{ColliderBuilder, ColliderHandle, ColliderSet, SharedShape};
use rapier3d::math::Pose;
use rapier3d::parry::shape::Voxels as Cubes;
use rapier3d::pipeline::PhysicsWorld as RapierWorld;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::Range;

/// Cells along each side of a chunk of a [`VoxelGrid`].
pub const EDGE: i32 = 16;
/// Steps that a chunk's colliders stay when nothing is near it any more.
const LINGER: u32 = 120;
/// Colliders are made this many cells ahead of what moves.
const AHEAD: f32 = 2.0;
/// Nothing is given ground further from its middle, in chunks.
const FARTHEST: i32 = 16;

/// How solid a cell is.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Cell {
    #[default]
    Open,
    Full,
    /// Only between two corners, each from 0 to 1.
    Part([Vec3; 2]),
}

/// What is solid in a chunk.
#[derive(PartialEq)]
pub struct Solid(Inner);

#[derive(PartialEq)]
enum Inner {
    Full,
    Cells(Box<Cells>),
}

#[derive(PartialEq)]
struct Cells {
    /// A bit for each cell that is solid all over.
    full: [u64; 64],
    /// The boxes in cells that are only partly solid, by cell.
    parts: BTreeMap<u16, [Vec3; 2]>,
}

fn index(local: IVec3) -> usize {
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
    /// A chunk that is solid all over.
    pub const FULL: Self = Self(Inner::Full);

    /// Asks for each cell of a chunk, from 0 to 15 on each axis. `None` when
    /// nothing in it is solid.
    pub fn of(mut cell: impl FnMut(IVec3) -> Cell) -> Option<Self> {
        let mut solid = Cells {
            full: [0; 64],
            parts: BTreeMap::new(),
        };
        for i in 0..(EDGE * EDGE * EDGE) as usize {
            match cell(local(i)) {
                Cell::Open => {}
                Cell::Full => solid.full[i / 64] |= 1 << (i % 64),
                Cell::Part(part) => {
                    solid.parts.insert(i as u16, part);
                }
            }
        }
        if solid.full.iter().all(|w| *w == u64::MAX) {
            Some(Self::FULL)
        } else if solid.parts.is_empty() && solid.full.iter().all(|w| *w == 0) {
            None
        } else {
            Some(Self(Inner::Cells(Box::new(solid))))
        }
    }

    fn is_full(&self, local: IVec3) -> bool {
        match &self.0 {
            Inner::Full => true,
            Inner::Cells(c) => {
                let i = index(local);
                c.full[i / 64] >> (i % 64) & 1 == 1
            }
        }
    }

    /// The solid box in a cell.
    fn at(&self, local: IVec3) -> Option<[Vec3; 2]> {
        if self.is_full(local) {
            return Some([Vec3::ZERO, Vec3::ONE]);
        }
        match &self.0 {
            Inner::Full => None,
            Inner::Cells(c) => c.parts.get(&(index(local) as u16)).copied(),
        }
    }
}

/// The box of cells, from the first to the last, that are not solid in the
/// same way in both.
fn difference(a: Option<&Solid>, b: Option<&Solid>) -> Option<(IVec3, IVec3)> {
    let word = |s: Option<&Solid>, i: usize| match s.map(|s| &s.0) {
        None => 0,
        Some(Inner::Full) => u64::MAX,
        Some(Inner::Cells(c)) => c.full[i],
    };
    let parts = |s: Option<&Solid>| match s.map(|s| &s.0) {
        Some(Inner::Cells(c)) => c.parts.clone(),
        _ => BTreeMap::new(),
    };
    let mut cells: Vec<IVec3> = Vec::new();
    for i in 0..64 {
        let mut bits = word(a, i) ^ word(b, i);
        while bits != 0 {
            cells.push(local(i * 64 + bits.trailing_zeros() as usize));
            bits &= bits - 1;
        }
    }
    let (a, b) = (parts(a), parts(b));
    if a != b {
        let other = |(i, part): &(&u16, &[Vec3; 2]), with: &BTreeMap<u16, [Vec3; 2]>| {
            with.get(i) != Some(part)
        };
        let changed = a.iter().filter(|p| other(p, &b));
        let changed = changed.chain(b.iter().filter(|p| other(p, &a)));
        cells.extend(changed.map(|(i, _)| local(usize::from(*i))));
    }
    let boxes = cells.into_iter().map(|c| (c, c));
    boxes.reduce(|(lo, hi), (c, _)| (lo.min(c), hi.max(c)))
}

impl VoxelMass {
    /// Adds the solid cells of a chunk. `cell` is asked for each cell, from 0
    /// to 15 on each axis, and says how much a full one weighs.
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
                    let full = one == Cell::Full;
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
                    } else if let Cell::Part([a, b]) = one {
                        let at = corner + IVec3::new(x, y, z).as_vec3();
                        self.add_box(at + a, at + b, density);
                    }
                }
            }
        }
    }
}

/// What [`VoxelGrid::follow`] found out about the movers.
#[derive(Clone, Debug)]
pub struct Followed<K> {
    /// What has to stay where it is, because the ground there is not loaded.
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

/// The colliders of a chunk: its whole cells, and the others.
#[derive(Default)]
struct Chunk {
    cubes: Option<ColliderHandle>,
    parts: Option<ColliderHandle>,
    /// How many things are near, and steps since the last one was.
    near: u32,
    idle: u32,
    stale: bool,
    /// Nothing is loaded there, so it is one big wall.
    wall: bool,
}

/// The chunks that something near needs.
struct Claim {
    first: IVec3,
    last: IVec3,
    /// The chunk it is in.
    middle: IVec3,
    /// The cells it can touch.
    cells: [IVec3; 2],
    /// The round in which it was seen last.
    seen: u64,
}

/// The chunks a claim is about, within the layers that there are.
fn chunks_of(claim: &Claim, layers: &Range<i32>) -> impl Iterator<Item = [i32; 3]> + use<> {
    let (first, last) = (claim.first, claim.last);
    (first.y.max(layers.start)..=last.y.min(layers.end - 1)).flat_map(move |y| {
        (first.z..=last.z).flat_map(move |z| (first.x..=last.x).map(move |x| [x, y, z]))
    })
}

/// A grid of blocks as something to collide with: ground in the world, or a
/// ship that is a body.
///
/// It is told which cells are solid, chunk by chunk, and keeps that for rays.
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
    solids: HashMap<IVec3, Solid>,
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

    /// The solid box in a cell, from 0 to 1.
    pub fn solid(&self, cell: IVec3) -> Option<[Vec3; 2]> {
        let (chunk, local) = split(cell);
        self.solids.get(&chunk)?.at(local)
    }

    fn is_full(&self, cell: IVec3) -> bool {
        let (chunk, local) = split(cell);
        self.solids.get(&chunk).is_some_and(|s| s.is_full(local))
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
    /// on a body. `missing`: it is not loaded any more.
    pub fn set_chunk(
        &mut self,
        chunk: IVec3,
        solid: Option<Solid>,
        weight: VoxelMass,
        missing: bool,
    ) {
        let name = chunk.to_array();
        if self.body.is_some() {
            // The same shape may have become heavier.
            let old = match weight.mass() > 0.0 {
                true => self.weights.insert(name, weight),
                false => self.weights.remove(&name),
            };
            self.weighs |= old.unwrap_or_default() != weight;
        }
        let other = difference(self.solids.get(&chunk), solid.as_ref());
        let had = self.solids.contains_key(&chunk);
        if had != solid.is_some() {
            self.bounds = None;
        }
        match solid {
            Some(solid) => self.solids.insert(chunk, solid),
            None => self.solids.remove(&chunk),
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
            for handle in [chunk.cubes, chunk.parts].into_iter().flatten() {
                if let Some(collider) = world.colliders.get_mut(handle) {
                    let corner = self.corner(*at);
                    match self.body {
                        Some(_) => collider.set_position_wrt_parent(corner),
                        None => collider.set_position(corner),
                    }
                }
            }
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

    /// The box around its solid chunks, in the world.
    pub fn around(&mut self) -> Option<(DVec3, DVec3)> {
        let solids = &self.solids;
        let bounds = *self.bounds.get_or_insert_with(|| {
            let each = solids.keys().map(|c| (*c, *c));
            let around = each.reduce(|(lo, hi), (c, _)| (lo.min(c), hi.max(c)));
            around.map(|(lo, hi)| {
                (
                    (lo * EDGE).as_dvec3(),
                    ((hi + IVec3::ONE) * EDGE).as_dvec3(),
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

    /// Its whole cells that something can touch.
    fn cubes(&self, chunk: IVec3) -> Option<SharedShape> {
        let solid = self.solids.get(&chunk)?;
        let from = chunk * EDGE;
        let within = |c: IVec3| c.min_element() >= 0 && c.max_element() < EDGE;
        let full = |c: IVec3| {
            if within(c) {
                solid.is_full(c)
            } else {
                self.is_full(from + c)
            }
        };
        let sides = Face::ALL.map(Face::normal);
        let count = (EDGE * EDGE * EDGE) as usize;
        // Those with an open side, and the ones next to them: with these the
        // first know which of their sides are covered.
        let mut wanted = vec![false; count];
        for (i, cell) in (0..count).map(|i| (i, local(i))) {
            if full(cell) && sides.iter().any(|s| !full(cell + *s)) {
                wanted[i] = true;
                for next in sides.map(|s| cell + s) {
                    if within(next) && full(next) {
                        wanted[index(next)] = true;
                    }
                }
            }
        }
        let list: Vec<IVec3> = (0..count).filter(|i| wanted[*i]).map(local).collect();
        if list.is_empty() {
            return None;
        }
        let mut cubes = Cubes::new(self.scale, &list);
        // Nothing may catch on the seams between chunks.
        let mut around = Vec::new();
        let mut edge = Vec::new();
        for cell in list {
            let before = around.len();
            let outside = sides.map(|s| cell + s).into_iter();
            around.extend(outside.filter(|c| !within(*c) && full(*c)));
            if around.len() > before {
                edge.push(cell);
            }
        }
        if !edge.is_empty() {
            let mut around = Cubes::new(self.scale, &around);
            for cell in edge {
                cubes.propagate_voxel_change(&mut around, cell, IVec3::ZERO);
            }
        }
        Some(SharedShape::new(cubes))
    }

    /// The other solid cells.
    fn parts(&self, chunk: IVec3) -> Option<SharedShape> {
        let Some(Solid(Inner::Cells(cells))) = self.solids.get(&chunk) else {
            return None;
        };
        let boxes: Vec<(Pose, SharedShape)> = cells
            .parts
            .iter()
            .filter(|(_, [a, b])| (*b - *a).min_element() > 1e-4)
            .map(|(i, [a, b])| {
                let center = (local(usize::from(*i)).as_vec3() + (*a + *b) / 2.0) * self.scale;
                let half = (*b - *a) / 2.0 * self.scale;
                (
                    Pose::from_translation(center),
                    SharedShape::cuboid(half.x, half.y, half.z),
                )
            })
            .collect();
        (!boxes.is_empty()).then(|| SharedShape::compound(boxes))
    }

    /// Everything a chunk is made of.
    fn shapes(&self, chunk: IVec3, missing: bool) -> [Option<SharedShape>; 2] {
        if !missing {
            return [self.cubes(chunk), self.parts(chunk)];
        }
        let half = self.scale * (EDGE as f32 / 2.0);
        let wall = SharedShape::cuboid(half.x, half.y, half.z);
        let wall = SharedShape::compound(vec![(Pose::from_translation(half), wall)]);
        [None, Some(wall)]
    }

    /// Where a chunk's colliders are: in the world, or on the body.
    fn corner(&self, chunk: [i32; 3]) -> Pose {
        let first = IVec3::from(chunk) * EDGE;
        if let Some((_, from)) = self.body {
            return from * Pose::from_translation(first.as_vec3() * self.scale);
        }
        self.place * Pose::from_translation((first - self.base).as_vec3() * self.scale)
    }

    /// What `mover` can reach, unless it is nowhere.
    fn claim(&self, mover: &Mover<K>, inside: &Affine3A) -> Option<Claim> {
        let (mut lo, mut hi) = (Vec3::INFINITY, Vec3::NEG_INFINITY);
        for corner in 0..8 {
            let pick = |bit: u32, axis: usize| {
                if corner >> bit & 1 == 0 {
                    mover.min[axis]
                } else {
                    mover.max[axis]
                }
            };
            let at = inside.transform_point3(Vec3::new(pick(0, 0), pick(1, 1), pick(2, 2)));
            lo = lo.min(at);
            hi = hi.max(at);
        }
        if !lo.is_finite() || !hi.is_finite() {
            return None;
        }
        let center = self.base + inside.transform_point3(mover.center).floor().as_ivec3();
        let (middle, _) = split(center);
        let cells = [lo - AHEAD, hi + AHEAD].map(|v| self.base + v.floor().as_ivec3());
        let [first, last] = cells.map(|c| split(c).0.clamp(middle - FARTHEST, middle + FARTHEST));
        Some(Claim {
            first,
            last,
            middle,
            cells,
            seen: self.round,
        })
    }

    /// Works out which chunks of ground the movers need. All of them have to
    /// be there each time. Adds to `found`. `layers` are the chunks upwards
    /// that the world has, and `missing` says which of them are not loaded.
    pub fn follow(
        &mut self,
        movers: &[Mover<K>],
        layers: Range<i32>,
        missing: impl Fn(IVec3) -> bool,
        found: &mut Followed<K>,
    ) {
        self.round += 1;
        let moved = std::mem::take(&mut self.moved);
        let inside = self.inside();
        let missing = |c: &Claim| layers.contains(&c.middle.y) && missing(c.middle);
        for mover in movers {
            let old = self.claims.get_mut(&mover.id);
            if let Some(old) = old.filter(|c| mover.asleep && !moved && !missing(c)) {
                old.seen = self.round;
                continue;
            }
            let Some(new) = self.claim(mover, &inside) else {
                continue;
            };
            if missing(&new) {
                found.held.insert(mover.id);
                continue;
            }
            let old = self.claims.get(&mover.id);
            if old.is_none_or(|old| (old.first, old.last) != (new.first, new.last)) {
                self.busy = true;
                for at in chunks_of(&new, &layers) {
                    let stale = || Chunk {
                        stale: true,
                        ..Chunk::default()
                    };
                    let chunk = self.chunks.entry(at).or_insert_with(stale);
                    chunk.near += 1;
                    chunk.idle = 0;
                }
                for at in old.into_iter().flat_map(|old| chunks_of(old, &layers)) {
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
            for at in chunks_of(claim, &layers) {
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
    /// with the friction and so on of the ground. On a body, colliders weigh
    /// nothing: see [`weight`](Self::weight).
    pub fn build(
        &mut self,
        world: &mut RapierWorld,
        missing: impl Fn(IVec3) -> bool,
        collider: impl Fn(SharedShape) -> ColliderBuilder,
    ) {
        if self.weighs {
            self.weight = self.weights.values().copied().sum();
        }
        if !std::mem::take(&mut self.busy) {
            return;
        }
        let on = self.body();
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
                for handle in [chunk.cubes, chunk.parts].into_iter().flatten() {
                    world.remove_collider(handle);
                }
                return false;
            }
            if std::mem::take(&mut chunk.stale) {
                chunk.wall = missing(IVec3::from(*at));
                let shapes = self.shapes(IVec3::from(*at), chunk.wall);
                for (slot, shape) in [&mut chunk.cubes, &mut chunk.parts].into_iter().zip(shapes) {
                    match (shape, slot.and_then(|h| world.colliders.get_mut(h))) {
                        // Kept, so that what stands on it never misses it.
                        (Some(shape), Some(old)) => old.set_shape(shape),
                        (Some(shape), None) => {
                            let mut built = collider(shape).position(self.corner(*at));
                            if on.is_some() {
                                built = built.density(0.0);
                            }
                            *slot = Some(world.insert_collider(built, on));
                        }
                        (None, _) => {
                            if let Some(handle) = slot.take() {
                                world.remove_collider(handle);
                            }
                        }
                    }
                }
            }
            true
        });
        self.chunks = chunks;
    }

    /// Removes its colliders. Its body stays.
    pub fn clear(&mut self, world: &mut RapierWorld) {
        for chunk in std::mem::take(&mut self.chunks).into_values() {
            for handle in [chunk.cubes, chunk.parts].into_iter().flatten() {
                world.remove_collider(handle);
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
                let Some([min, max]) = self.solid(self.base + visit.voxel) else {
                    return CellHit::Miss;
                };
                let corner = visit.voxel.as_vec3();
                let ray = ahead / pace;
                let (mut enter, mut exit) = (visit.t_enter.max(0.0), f32::INFINITY);
                normal = visit
                    .entry_face
                    .map_or(Vec3::ZERO, |f| f.normal().as_vec3());
                if (min, max) != (Vec3::ZERO, Vec3::ONE) {
                    normal = Vec3::ZERO;
                    enter = 0.0;
                    for axis in 0..3 {
                        let (a, b) = (
                            (corner + min)[axis] - start[axis],
                            (corner + max)[axis] - start[axis],
                        );
                        if ray[axis] == 0.0 {
                            if a > 0.0 || b < 0.0 {
                                return CellHit::Miss;
                            }
                            continue;
                        }
                        let (a, b) = (a / ray[axis], b / ray[axis]);
                        if a.min(b) > enter {
                            enter = a.min(b);
                            normal = Vec3::ZERO;
                            normal[axis] = -ray[axis].signum();
                        }
                        exit = exit.min(a.max(b));
                    }
                }
                if enter > exit || enter > distance * pace {
                    CellHit::Miss
                } else {
                    CellHit::Hit {
                        t: enter,
                        face: visit.entry_face,
                    }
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
        self.solids.iter().any(|(chunk, solid)| {
            let corner = (*chunk * EDGE - self.base).as_vec3();
            if !touches(corner, corner + edge) {
                return false;
            }
            let lo = ((center - around) / self.scale - corner).floor();
            let hi = ((center + around) / self.scale - corner).floor();
            let last = edge - 1.0;
            let (lo, hi) = (
                lo.clamp(Vec3::ZERO, last).as_ivec3(),
                hi.clamp(Vec3::ZERO, last).as_ivec3(),
            );
            (lo.y..=hi.y).any(|y| {
                (lo.z..=hi.z).any(|z| {
                    (lo.x..=hi.x).any(|x| {
                        let cell = IVec3::new(x, y, z);
                        let at = corner + cell.as_vec3();
                        solid.at(cell).is_some_and(|[a, b]| touches(at + a, at + b))
                    })
                })
            })
        })
    }
}

fn is_near(a: &Pose, b: &Pose) -> bool {
    let room = 1e-4 * a.translation.abs().max_element().max(1.0);
    a.translation.abs_diff_eq(b.translation, room) && a.rotation.dot(b.rotation).abs() > 1.0 - 1e-6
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
