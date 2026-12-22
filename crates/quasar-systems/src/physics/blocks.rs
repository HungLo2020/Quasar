//! Block worlds as something to collide with, in 3D.
//!
//! Which cells are solid is kept for everything that is loaded, for rays.
//! A streamed world gets colliders only for the chunks near things that can
//! move. A whole grid on a body gets all of them, as part of that body.
//!
//! What rests costs nothing: who needs which chunks is only worked out for
//! what is awake, and only changed chunks are made again.
use super::near::{Mover, Style};
use super::{BodyOf, Place, RayHit, close};
use quasar_components::voxel::VoxelWorld;
use quasar_components::{GlobalTransform, InLevel};
use quasar_ecs::prelude::*;
use quasar_math::{Affine3A, DVec3, IVec3, Mat3, Quat, UVec3, Vec3};
use quasar_physics::dim3::{PhysicsWorld, Pose};
use quasar_physics::rapier3d::dynamics::{RigidBody, RigidBodyHandle, RigidBodySet};
use quasar_physics::rapier3d::geometry::{ColliderHandle, ColliderSet, SharedShape};
use quasar_physics::rapier3d::parry::shape::Voxels as Cubes;
use quasar_physics::voxel3::VoxelMass;
use quasar_voxel::{CellHit, Face, GridIndex, TieBreak, moved_bounds, traverse};
use quasar_voxel_world::live::{EDGE, MeshFeed, Voxels};
use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::voxel::{CellSpace, VoxelProblem, VoxelTerrains};

/// Ticks that a chunk's colliders stay when nothing is near it any more.
const LINGER: u32 = 120;
/// Colliders are made this many cells ahead of what moves.
const AHEAD: f32 = 2.0;
/// Nothing is given ground further from its middle, in chunks.
const FARTHEST: i32 = 16;

/// The solid parts of a chunk that has any.
enum Solid {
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
    /// What is solid in a chunk of `voxels`.
    fn of(voxels: &Voxels, chunk: IVec3) -> Option<Self> {
        #[derive(Clone, Copy, PartialEq)]
        enum Kind {
            Air,
            Full,
            Part,
        }
        let catalog = &voxels.blocks().catalog;
        let kind = |block: u16| match catalog.get(block) {
            Some(def) if def.collision && def.is_partial() => Kind::Part,
            Some(def) if def.collision => Kind::Full,
            _ => Kind::Air,
        };
        let channel = voxels.channels().block;
        let cells = voxels.volume().chunk(chunk)?;
        if let Some(block) = cells.storage(channel).uniform() {
            match kind(block) {
                Kind::Air => return None,
                Kind::Full => return Some(Self::Full),
                Kind::Part => {}
            }
        }
        let mut solid = Cells {
            full: [0; 64],
            parts: BTreeMap::new(),
        };
        // Neighbours are often alike.
        let mut last = (0, kind(0));
        for i in 0..(EDGE * EDGE * EDGE) as usize {
            let at = local(i);
            let block = cells.get(channel, UVec3::new(at.x as u32, at.y as u32, at.z as u32));
            if block != last.0 {
                last = (block, kind(block));
            }
            match last.1 {
                Kind::Air => {}
                Kind::Full => solid.full[i / 64] |= 1 << (i % 64),
                Kind::Part => {
                    if let Some(part) = voxels.solid_box(chunk * EDGE + at) {
                        solid.parts.insert(i as u16, part);
                    }
                }
            }
        }
        if solid.full.iter().all(|w| *w == u64::MAX) {
            Some(Self::Full)
        } else if solid.parts.is_empty() && solid.full.iter().all(|w| *w == 0) {
            None
        } else {
            Some(Self::Cells(Box::new(solid)))
        }
    }

    fn is_full(&self, local: IVec3) -> bool {
        match self {
            Self::Full => true,
            Self::Cells(c) => {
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
        match self {
            Self::Full => None,
            Self::Cells(c) => c.parts.get(&(index(local) as u16)).copied(),
        }
    }
}

/// The box of cells, from the first to the last, that are not solid in the
/// same way in both.
fn difference(a: Option<&Solid>, b: Option<&Solid>) -> Option<(IVec3, IVec3)> {
    let word = |s: Option<&Solid>, i: usize| match s {
        None => 0,
        Some(Solid::Full) => u64::MAX,
        Some(Solid::Cells(c)) => c.full[i],
    };
    let parts = |s: Option<&Solid>| match s {
        Some(Solid::Cells(c)) => c.parts.clone(),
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

/// What the solid blocks of a chunk weigh, in cells of the whole grid.
fn weight_of(voxels: &Voxels, chunk: IVec3) -> VoxelMass {
    let mut mass = VoxelMass::default();
    let channel = voxels.channels().block;
    let Some(cells) = voxels.volume().chunk(chunk) else {
        return mass;
    };
    let catalog = &voxels.blocks().catalog;
    let corner = chunk * EDGE;
    let block = |at: IVec3| cells.get(channel, at.as_uvec3());
    let whole = |b: u16| {
        let def = catalog.get(b).filter(|d| d.collision && !d.is_partial());
        def.map(|d| d.density)
    };
    if let Some(density) = cells.storage(channel).uniform().and_then(whole) {
        mass.add_box(corner.as_vec3(), (corner + EDGE).as_vec3(), density);
        return mass;
    }
    for y in 0..EDGE {
        for z in 0..EDGE {
            let mut x = 0;
            while x < EDGE {
                let at = IVec3::new(x, y, z);
                let one = block(at);
                let from = (corner + at).as_vec3();
                x += 1;
                if let Some(density) = whole(one) {
                    while x < EDGE && block(IVec3::new(x, y, z)) == one {
                        x += 1;
                    }
                    let to = (corner + IVec3::new(x, y + 1, z + 1)).as_vec3();
                    mass.add_box(from, to, density);
                } else if let Some([a, b]) = voxels.solid_box(corner + at) {
                    let density = catalog.get(one).map_or(1.0, |d| d.density);
                    mass.add_box(from + a, from + b, density);
                }
            }
        }
    }
    mass
}

/// What all solid blocks of a grid weigh.
pub(crate) fn weight(voxels: &Voxels) -> VoxelMass {
    let chunks = voxels.volume().chunk_coords();
    chunks.into_iter().map(|c| weight_of(voxels, c)).sum()
}

/// The colliders of a chunk: its whole cells, and the others.
#[derive(Default)]
struct Chunk {
    cubes: Option<ColliderHandle>,
    parts: Option<ColliderHandle>,
    /// How many things are near, and ticks since the last one was.
    near: u32,
    idle: u32,
    stale: bool,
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

/// The body that a whole grid is part of.
struct OnBody {
    entity: Entity,
    handle: RigidBodyHandle,
    /// Where the first cell is from the body.
    from: Pose,
    /// What each chunk weighs.
    weights: BTreeMap<[i32; 3], VoxelMass>,
    weight: VoxelMass,
}

/// One block world.
struct Terrain {
    /// Tells it from another world that took its place.
    feed: MeshFeed,
    version: u64,
    /// Where the cell `base` is, from which others are counted.
    place: Place,
    base: IVec3,
    scale: Vec3,
    solids: HashMap<IVec3, Solid>,
    /// By their coordinates, so that every run is the same.
    chunks: BTreeMap<[i32; 3], Chunk>,
    body: Option<OnBody>,
    claims: BTreeMap<Entity, Claim>,
    round: u64,
    /// Whether some of the chunks have to be looked at.
    busy: bool,
    /// The cells that are not as solid as they were, chunk by chunk.
    changed: Vec<[IVec3; 2]>,
    /// Whether its weight is another one now.
    weighs: bool,
    /// The box of all solid chunks, for a whole grid.
    bounds: Option<(DVec3, DVec3)>,
}

impl Terrain {
    fn solid(&self, cell: IVec3) -> Option<[Vec3; 2]> {
        let (chunk, local) = split(cell);
        self.solids.get(&chunk)?.at(local)
    }

    fn is_full(&self, cell: IVec3) -> bool {
        let (chunk, local) = split(cell);
        self.solids.get(&chunk).is_some_and(|s| s.is_full(local))
    }

    fn pose(&self) -> Pose {
        Pose::from_parts(self.place.at, self.place.turn)
    }

    /// From the world to cells, counted from the base.
    fn inside(&self) -> Affine3A {
        Affine3A::from_scale_rotation_translation(self.scale, self.place.turn, self.place.at)
            .inverse()
    }

    /// Notes what changed in the world's blocks.
    fn follow(&mut self, voxels: &Voxels) {
        if self.version == voxels.version() {
            return;
        }
        let changed: Vec<IVec3> = match voxels.changed_since(self.version) {
            Some(changed) => changed.collect(),
            None => {
                let mut all: BTreeSet<[i32; 3]> = self.chunks.keys().copied().collect();
                all.extend(self.solids.keys().map(|c| c.to_array()));
                all.extend(voxels.volume().chunk_coords().iter().map(|c| c.to_array()));
                all.into_iter().map(IVec3::from).collect()
            }
        };
        self.version = voxels.version();
        for chunk in changed {
            let new = Solid::of(voxels, chunk);
            let name = chunk.to_array();
            if let Some(body) = &mut self.body {
                // The same shape may have become heavier.
                let weight = weight_of(voxels, chunk);
                let old = match weight.mass() > 0.0 {
                    true => body.weights.insert(name, weight),
                    false => body.weights.remove(&name),
                };
                self.weighs |= old.unwrap_or_default() != weight;
            }
            let other = difference(self.solids.get(&chunk), new.as_ref());
            match new {
                Some(solid) => self.solids.insert(chunk, solid),
                None => self.solids.remove(&chunk),
            };
            // One that was not loaded was a wall.
            let known = self.chunks.contains_key(&name);
            let all = (IVec3::ZERO, IVec3::splat(EDGE - 1));
            let Some((from, to)) = other.or((known && !voxels.is_whole()).then_some(all)) else {
                continue;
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
        if let (true, Some(body)) = (self.weighs, &mut self.body) {
            body.weight = body.weights.values().copied().sum();
        }
        if voxels.is_whole() {
            let each = self.solids.keys().map(|c| (*c, *c));
            let around = each.reduce(|(lo, hi), (c, _)| (lo.min(c), hi.max(c)));
            self.bounds = around.map(|(lo, hi)| {
                (
                    (lo * EDGE).as_dvec3(),
                    ((hi + IVec3::ONE) * EDGE).as_dvec3(),
                )
            });
        }
    }

    /// The box around a whole grid, in the level's numbers.
    fn around(&self) -> Option<(DVec3, DVec3)> {
        let bounds = self.bounds?;
        let base = self.base.as_dvec3();
        let (turn, at) = (self.place.turn.as_dquat(), self.place.at.as_dvec3());
        let place = |cell| at + turn * ((cell - base) * self.scale.as_dvec3());
        Some(moved_bounds(bounds, place))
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
        let Some(Solid::Cells(cells)) = self.solids.get(&chunk) else {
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

    /// Everything a chunk is made of. One that is not loaded is a wall.
    fn shapes(&self, chunk: IVec3, missing: bool) -> [Option<SharedShape>; 2] {
        if !missing {
            return [self.cubes(chunk), self.parts(chunk)];
        }
        let half = self.scale * (EDGE as f32 / 2.0);
        let wall = SharedShape::cuboid(half.x, half.y, half.z);
        [
            None,
            Some(SharedShape::compound(vec![(
                Pose::from_translation(half),
                wall,
            )])),
        ]
    }

    /// Where a chunk's colliders are: in the world, or on the body.
    fn corner(&self, chunk: [i32; 3]) -> Pose {
        if let Some(body) = &self.body {
            let at = (IVec3::from(chunk) * EDGE).as_vec3() * self.scale;
            return body.from * Pose::from_translation(at);
        }
        let at = (IVec3::from(chunk) * EDGE - self.base).as_vec3() * self.scale;
        self.pose() * Pose::from_translation(at)
    }

    /// What `mover` can reach, unless it is nowhere.
    fn claim(&self, mover: &Mover, inside: &Affine3A) -> Option<Claim> {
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

    /// Works out which chunks the movers need. Adds to `found.held` what is
    /// where nothing is loaded, and to `found.wake` who rested on something
    /// that changed.
    fn follow_movers(
        &mut self,
        voxels: &Voxels,
        movers: &[Mover],
        moved: bool,
        found: &mut Followed,
    ) {
        self.round += 1;
        let inside = self.inside();
        let layers = voxels.layers();
        let chunks = |c: &Claim| {
            let (first, last) = (c.first, c.last);
            (first.y.max(layers.start)..=last.y.min(layers.end - 1)).flat_map(move |y| {
                (first.z..=last.z).flat_map(move |z| (first.x..=last.x).map(move |x| [x, y, z]))
            })
        };
        for mover in movers {
            let old = self.claims.get_mut(&mover.entity);
            let missing = |c: &Claim| {
                layers.contains(&c.middle.y) && voxels.is_missing(c.middle.x, c.middle.z)
            };
            if let Some(old) = old.filter(|c| mover.asleep && !moved && !missing(c)) {
                old.seen = self.round;
                continue;
            }
            let Some(new) = self.claim(mover, &inside) else {
                continue;
            };
            if missing(&new) {
                found.held.insert(mover.entity);
                continue;
            }
            let old = self.claims.get(&mover.entity);
            if old.is_none_or(|old| (old.first, old.last) != (new.first, new.last)) {
                self.busy = true;
                for at in chunks(&new) {
                    let stale = || Chunk {
                        stale: true,
                        ..Chunk::default()
                    };
                    let chunk = self.chunks.entry(at).or_insert_with(stale);
                    chunk.near += 1;
                    chunk.idle = 0;
                }
                for at in old.into_iter().flat_map(chunks) {
                    if let Some(chunk) = self.chunks.get_mut(&at) {
                        chunk.near -= 1;
                    }
                }
            }
            self.claims.insert(mover.entity, new);
        }
        let round = self.round;
        self.claims.retain(|_, claim| {
            if claim.seen == round {
                return true;
            }
            self.busy = true;
            for at in chunks(claim) {
                if let Some(chunk) = self.chunks.get_mut(&at) {
                    chunk.near -= 1;
                }
            }
            false
        });
        let changed = std::mem::take(&mut self.changed);
        for (entity, claim) in &self.claims {
            let [min, max] = claim.cells;
            let meets = |[a, b]: &[IVec3; 2]| a.cmple(max).all() && b.cmpge(min).all();
            if moved || changed.iter().any(meets) {
                found.wake.insert(*entity);
            }
        }
    }

    /// Makes, updates and removes colliders.
    fn build(&mut self, entity: Entity, voxels: &Voxels, sim: &mut PhysicsWorld, style: &Style) {
        if !std::mem::take(&mut self.busy) {
            return;
        }
        let on = self.body.as_ref().map(|b| b.handle);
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
                    sim.remove_collider(handle);
                }
                return false;
            }
            if std::mem::take(&mut chunk.stale) {
                let missing = voxels.is_missing(at[0], at[2]);
                let shapes = self.shapes(IVec3::from(*at), missing);
                for (slot, shape) in [&mut chunk.cubes, &mut chunk.parts].into_iter().zip(shapes) {
                    let raw = sim.raw_mut();
                    match (shape, slot.and_then(|h| raw.colliders.get_mut(h))) {
                        // Kept, so that what stands on it never misses it.
                        (Some(shape), Some(collider)) => collider.set_shape(shape),
                        (Some(shape), None) => {
                            let mut built =
                                style.collider(shape, entity).position(self.corner(*at));
                            if on.is_some() {
                                // Its blocks are weighed instead.
                                built = built.density(0.0);
                            }
                            *slot = Some(raw.insert_collider(built, on));
                        }
                        (None, _) => {
                            if let Some(handle) = slot.take() {
                                raw.remove_collider(handle);
                            }
                        }
                    }
                }
            }
            true
        });
        self.chunks = chunks;
    }

    fn clear(&mut self, sim: &mut PhysicsWorld) {
        for chunk in std::mem::take(&mut self.chunks).into_values() {
            for handle in [chunk.cubes, chunk.parts].into_iter().flatten() {
                sim.remove_collider(handle);
            }
        }
    }

    /// The first solid thing on a ray: how far, and which way it faces.
    fn cast(&self, from: Vec3, direction: Vec3, distance: f32) -> Option<(f32, Vec3)> {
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
        Some((hit.t / pace, self.place.turn * normal))
    }

    /// Whether anything solid is within `radius` of `center`.
    fn is_near(&self, center: Vec3, radius: f32) -> bool {
        let center = self.place.turn.inverse() * (center - self.place.at);
        self.any_solid(center, Vec3::splat(radius), |from, to| {
            center.clamp(from, to).distance_squared(center) <= radius * radius
        })
    }

    /// Whether anything solid reaches into a box.
    fn is_in_box(&self, center: Vec3, half: Vec3, turn: Quat) -> bool {
        let back = self.place.turn.inverse();
        let center = back * (center - self.place.at);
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

/// All block worlds.
#[derive(Default)]
pub(super) struct Blocks {
    all: BTreeMap<Entity, Terrain>,
    /// Which of them are on a body, and which on none.
    on: BTreeMap<Option<Entity>, BTreeSet<Entity>>,
    /// Where the whole grids are.
    index: GridIndex<Entity>,
}

/// What [`Blocks::update`] asks for.
#[derive(Default)]
pub(super) struct Followed {
    /// What has to stay where it is, because the ground there is not loaded.
    pub held: BTreeSet<Entity>,
    /// Who rested on something that changed.
    pub wake: BTreeSet<Entity>,
    /// Bodies whose blocks weigh something else now.
    pub weigh: BTreeSet<Entity>,
}

type Found = (
    Entity,
    Option<&'static VoxelWorld>,
    &'static Voxels,
    &'static GlobalTransform,
    &'static InLevel,
);

/// Where a block world is.
struct Here<'a> {
    voxels: &'a Voxels,
    place: Place,
    base: IVec3,
    scale: Vec3,
    /// The body it is on, and where it is from there.
    body: Option<(Entity, RigidBodyHandle, Pose)>,
}

impl Blocks {
    /// Whether there is any block world to collide with.
    pub fn is_needed(&self, world: &mut World) -> bool {
        !self.all.is_empty()
            || world
                .query_filtered::<(), Or<(With<Voxels>, With<VoxelWorld>)>>()
                .iter(world)
                .next()
                .is_some()
    }

    /// Follows the game's block worlds. `body_of` finds the body that an
    /// entity is part of.
    pub fn update(
        &mut self,
        world: &mut World,
        level: InLevel,
        sim: &mut PhysicsWorld,
        style: &Style,
        movers: &[Mover],
        body_of: BodyOf<RigidBodyHandle>,
    ) -> Followed {
        let mut found = Followed::default();
        if world.contains_resource::<VoxelTerrains>() {
            // They start at the end of this tick.
            let mut coming = world
                .query_filtered::<(Entity, &VoxelWorld, &InLevel), (Without<Voxels>, Without<VoxelProblem>)>();
            let coming: Vec<(Entity, bool)> = coming
                .iter(world)
                .filter(|(_, w, l)| w.solid && **l == level)
                .map(|(e, w, _)| (e, w.whole))
                .collect();
            for (entity, whole) in coming {
                if whole {
                    found.held.extend(body_of(world, entity).map(|(e, _)| e));
                } else {
                    found.held.extend(movers.iter().map(|m| m.entity));
                }
            }
        }
        let mut query = world.query::<Found>();
        let mut here = BTreeMap::new();
        for (entity, settings, voxels, at, in_level) in query.iter(world) {
            if *in_level != level {
                continue;
            }
            let space = CellSpace::of(at);
            let (scale, turn, from) = space.place.to_scale_rotation_translation();
            let scale = scale.abs();
            let fits = scale.is_finite() && scale.min_element() > 1e-6;
            if settings.is_none_or(|w| w.solid) && fits && from.is_finite() && turn.is_finite() {
                let body = voxels.is_whole().then(|| body_of(world, entity)).flatten();
                let body = body.map(|(e, handle)| {
                    let own = |at: &GlobalTransform| {
                        let (_, turn, at) = at.0.to_scale_rotation_translation();
                        Pose::from_parts(at, turn)
                    };
                    let from = match world.get::<GlobalTransform>(e) {
                        Some(base) if e != entity => own(base).inverse() * own(at),
                        _ => Pose::IDENTITY,
                    };
                    (e, handle, from)
                });
                here.insert(
                    entity,
                    Here {
                        voxels,
                        place: Place { at: from, turn },
                        base: space.base,
                        scale,
                        body,
                    },
                );
            }
        }
        self.all.retain(|entity, terrain| {
            let stays = here.get(entity).is_some_and(|now| {
                now.voxels.feed().is_same(&terrain.feed)
                    && close(now.scale, terrain.scale)
                    && now.body.map(|b| b.1) == terrain.body.as_ref().map(|b| b.handle)
            });
            if !stays {
                terrain.clear(sim);
                self.index.remove(*entity);
                let body = terrain.body.as_ref().map(|b| b.entity);
                if let Some(on) = self.on.get_mut(&body) {
                    on.remove(entity);
                    if on.is_empty() {
                        self.on.remove(&body);
                    }
                }
                found.weigh.extend(body);
            }
            stays
        });
        for (entity, now) in here {
            let voxels = now.voxels;
            if !self.all.contains_key(&entity) {
                let body = now.body.map(|b| b.0);
                self.on.entry(body).or_default().insert(entity);
            }
            let terrain = self.all.entry(entity).or_insert_with(|| Terrain {
                feed: voxels.feed().clone(),
                version: 0,
                place: now.place,
                base: now.base,
                scale: now.scale,
                solids: HashMap::new(),
                chunks: BTreeMap::new(),
                body: now.body.map(|(entity, handle, from)| OnBody {
                    entity,
                    handle,
                    from,
                    weights: BTreeMap::new(),
                    weight: VoxelMass::default(),
                }),
                claims: BTreeMap::new(),
                round: 0,
                busy: true,
                changed: Vec::new(),
                weighs: true,
                bounds: None,
            });
            let moved = terrain.base != now.base || !terrain.place.near(&now.place);
            if moved {
                (terrain.place, terrain.base) = (now.place, now.base);
            }
            let shifted = match (&mut terrain.body, now.body) {
                (Some(old), Some((.., from))) => {
                    let place = |p: &Pose| Place {
                        at: p.translation,
                        turn: p.rotation,
                    };
                    let shifted = !place(&old.from).near(&place(&from));
                    if shifted {
                        old.from = from;
                    }
                    terrain.weighs |= shifted;
                    shifted
                }
                _ => moved,
            };
            if shifted {
                for (at, chunk) in &terrain.chunks {
                    for handle in [chunk.cubes, chunk.parts].into_iter().flatten() {
                        if let Some(collider) = sim.raw_mut().colliders.get_mut(handle) {
                            if terrain.body.is_some() {
                                collider.set_position_wrt_parent(terrain.corner(*at));
                            } else {
                                collider.set_position(terrain.corner(*at));
                            }
                        }
                    }
                }
            }
            let version = terrain.version;
            terrain.follow(voxels);
            if terrain.body.is_none() {
                terrain.follow_movers(voxels, movers, moved, &mut found);
            }
            terrain.build(entity, voxels, sim, style);
            if voxels.is_whole() && (moved || version != terrain.version) {
                self.index.set(entity, terrain.around());
            }
            if let Some(body) = &terrain.body {
                if std::mem::take(&mut terrain.weighs) {
                    found.weigh.insert(body.entity);
                }
                if !terrain.changed.is_empty() {
                    terrain.changed.clear();
                    found.wake.insert(body.entity);
                }
            }
        }
        found
    }

    /// Whether every block world knows which of its chunks something needs.
    pub fn knows(&self, entity: Entity) -> bool {
        let mut free = self.of(None);
        free.all(|t| t.claims.contains_key(&entity))
    }

    /// Those on a body, or on none.
    fn of(&self, body: Option<Entity>) -> impl Iterator<Item = &Terrain> {
        let on = self.on.get(&body).into_iter().flatten();
        on.map(|entity| &self.all[entity])
    }

    fn on(&self, body: Entity) -> impl Iterator<Item = (&Terrain, &OnBody)> {
        self.of(Some(body))
            .filter_map(|t| Some((t, t.body.as_ref()?)))
    }

    /// What the blocks on a body weigh.
    pub fn mass(&self, body: Entity) -> f32 {
        let size = |t: &Terrain| t.scale.x * t.scale.y * t.scale.z;
        self.on(body).map(|(t, b)| b.weight.mass() * size(t)).sum()
    }

    /// Gives a body the weight of its blocks, times `share`, and `extra`
    /// where it is. It goes on as it was moving, also when its middle is
    /// elsewhere now. Returns false for one without blocks.
    pub fn weigh(
        &self,
        entity: Entity,
        share: f32,
        extra: f32,
        body: &mut RigidBody,
        colliders: &ColliderSet,
    ) -> bool {
        let mut properties = quasar_physics::rapier3d::dynamics::MassProperties::default();
        let mut any = false;
        for (terrain, on) in self.on(entity) {
            any = true;
            properties += on.weight.properties(terrain.scale, &on.from);
        }
        if !any {
            return false;
        }
        properties.set_mass(properties.mass() * share, true);
        if extra > 0.0 {
            properties +=
                SharedShape::ball(0.5).mass_properties(extra / std::f32::consts::FRAC_PI_6);
        }
        let before = body.center_of_mass();
        body.set_additional_mass_properties(properties, false);
        body.recompute_mass_properties_from_colliders(colliders);
        let aside = body.center_of_mass() - before;
        if body.is_dynamic() && body.angvel() != Vec3::ZERO {
            let speed = body.linvel() + body.angvel().cross(aside);
            body.set_linvel(speed, false);
        }
        true
    }

    /// After a step: the grids are where their bodies went.
    pub fn settle(&mut self, bodies: &RigidBodySet) {
        for (entity, terrain) in &mut self.all {
            let Some(on) = &terrain.body else { continue };
            let Some(body) = bodies.get(on.handle).filter(|b| !b.is_sleeping()) else {
                continue;
            };
            let base = Pose::from_translation(terrain.base.as_vec3() * terrain.scale);
            let now = *body.position() * on.from * base;
            let place = Place {
                at: now.translation,
                turn: now.rotation,
            };
            if terrain.place != place {
                terrain.place = place;
                self.index.set(*entity, terrain.around());
            }
        }
    }

    /// Whether an entity is one of them. Its colliders are hollow, and not
    /// everywhere, so rays ask [`cast_ray`](Self::cast_ray) instead.
    pub fn contains(&self, entity: Entity) -> bool {
        self.all.contains_key(&entity)
    }

    /// All numbers of the world got smaller by `by`.
    pub fn shift(&mut self, by: Vec3) {
        for (entity, terrain) in &mut self.all {
            terrain.place.at -= by;
            self.index.set(*entity, terrain.around());
        }
    }

    /// The streamed worlds, which can be anywhere.
    fn streamed(&self) -> impl Iterator<Item = (Entity, &Terrain)> {
        let all = self.all.iter().map(|(e, t)| (*e, t));
        all.filter(|(e, t)| t.bounds.is_none() && self.index.get(*e).is_none())
    }

    pub fn cast_ray(
        &self,
        from: Vec3,
        direction: Vec3,
        distance: f32,
        wanted: &dyn Fn(Entity) -> bool,
    ) -> Option<RayHit> {
        let direction = direction.try_normalize()?;
        if !from.is_finite() || distance.is_nan() || distance < 0.0 {
            return None;
        }
        let distance = distance.min(1e6);
        let mut best: Option<RayHit> = None;
        let near = self
            .index
            .along_ray(from.as_dvec3(), direction.as_dvec3(), f64::from(distance));
        let near = near.into_iter().map(|(d, e)| (d, e, &self.all[&e]));
        let all = self.streamed().map(|(e, t)| (0.0, e, t)).chain(near);
        for (enter, collider, terrain) in all {
            let reach = best.map_or(distance, |b| b.distance);
            if enter > f64::from(reach) {
                break;
            }
            let entity = terrain.body.as_ref().map_or(collider, |b| b.entity);
            if !wanted(entity) {
                continue;
            }
            if let Some((distance, normal)) = terrain.cast(from, direction, reach)
                && best.is_none_or(|b| distance < b.distance)
            {
                best = Some(RayHit {
                    entity,
                    collider,
                    distance,
                    point: from + direction * distance,
                    normal,
                });
            }
        }
        best
    }

    /// The bodies, or else the grids, of those within `around` of `center`
    /// that `touches` says yes to.
    fn which(
        &self,
        center: Vec3,
        around: f32,
        touches: impl Fn(&Terrain) -> bool,
    ) -> impl Iterator<Item = Entity> {
        let around = Vec3::splat(around);
        let (min, max) = (center - around, center + around);
        let near = self.index.in_box(min.as_dvec3(), max.as_dvec3());
        let near = near.into_iter().map(|e| (e, &self.all[&e]));
        self.streamed()
            .chain(near)
            .filter(move |(_, t)| touches(t))
            .map(|(e, t)| t.body.as_ref().map_or(e, |b| b.entity))
    }

    pub fn within(&self, center: Vec3, radius: f32) -> impl Iterator<Item = Entity> + '_ {
        self.which(center, radius, move |t| t.is_near(center, radius))
    }

    pub fn within_box(
        &self,
        center: Vec3,
        half: Vec3,
        turn: Quat,
    ) -> impl Iterator<Item = Entity> + '_ {
        let touches = move |t: &Terrain| t.is_in_box(center, half, turn);
        self.which(center, half.length(), touches)
    }
}
