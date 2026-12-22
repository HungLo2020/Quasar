//! Block worlds as something to collide with, in 3D.
//!
//! Which cells are solid is kept for everything that is loaded, for rays.
//! Colliders are only made for the chunks near things that can move.
use super::{Place, RayHit, close};
use quasar_components::voxel::VoxelWorld;
use quasar_components::{GlobalTransform, InLevel};
use quasar_ecs::prelude::*;
use quasar_math::{Affine3A, IVec3, Mat3, Quat, UVec3, Vec3};
use quasar_physics::dim3::{PhysicsWorld, Pose};
use quasar_physics::rapier3d::geometry::{
    ColliderBuilder, ColliderHandle, InteractionGroups, SharedShape,
};
use quasar_physics::rapier3d::parry::shape::Voxels as Cubes;
use quasar_voxel::{CellHit, Face, TieBreak, traverse};
use quasar_voxel_world::live::{EDGE, MeshFeed, Voxels};
use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::voxel::{CellSpace, VoxelProblem, VoxelTerrains};

/// Ticks that a chunk's colliders stay when nothing is near it any more.
const LINGER: u32 = 120;
/// Colliders are made this many cells ahead of what moves.
const AHEAD: f32 = 2.0;
/// Nothing is given ground further from its middle, in chunks.
const FARTHEST: i32 = 16;

/// Something that moves, as large as everything it may reach in this tick.
pub(super) struct Mover {
    pub entity: Entity,
    pub center: Vec3,
    pub min: Vec3,
    pub max: Vec3,
}

/// The solid parts of a chunk that has any.
enum Solid {
    Full,
    Cells(Box<Cells>),
}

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

/// The colliders of a chunk: its whole cells, and the others.
#[derive(Default)]
struct Chunk {
    cubes: Option<ColliderHandle>,
    parts: Option<ColliderHandle>,
    /// Ticks since something was near.
    idle: u32,
    stale: bool,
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
            match Solid::of(voxels, chunk) {
                Some(solid) => self.solids.insert(chunk, solid),
                None => self.solids.remove(&chunk),
            };
            // The edges of those around it depend on what is next to them.
            for side in Face::ALL.map(Face::normal).into_iter().chain([IVec3::ZERO]) {
                if let Some(near) = self.chunks.get_mut(&(chunk + side).to_array()) {
                    near.stale = true;
                }
            }
        }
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

    fn corner(&self, chunk: [i32; 3]) -> Pose {
        let at = (IVec3::from(chunk) * EDGE - self.base).as_vec3() * self.scale;
        self.pose() * Pose::from_translation(at)
    }

    /// Makes, updates and removes colliders. Adds to `held` what is where
    /// nothing is loaded.
    fn build(
        &mut self,
        entity: Entity,
        voxels: &Voxels,
        sim: &mut PhysicsWorld,
        style: &Style,
        movers: &[Mover],
        held: &mut BTreeSet<Entity>,
    ) {
        let inside = self.inside();
        let mut wanted = BTreeSet::new();
        let layers = voxels.layers();
        for mover in movers {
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
                continue;
            }
            let center = self.base + inside.transform_point3(mover.center).floor().as_ivec3();
            let (middle, _) = split(center);
            if layers.contains(&middle.y) && voxels.is_missing(middle.x, middle.z) {
                held.insert(mover.entity);
                continue;
            }
            let chunk = |v: Vec3| {
                let c = split(self.base + v.floor().as_ivec3()).0;
                c.clamp(middle - FARTHEST, middle + FARTHEST)
            };
            let (lo, hi) = (chunk(lo - AHEAD), chunk(hi + AHEAD));
            for y in lo.y.max(layers.start)..=hi.y.min(layers.end - 1) {
                for z in lo.z..=hi.z {
                    for x in lo.x..=hi.x {
                        wanted.insert([x, y, z]);
                    }
                }
            }
        }
        for at in &wanted {
            self.chunks
                .entry(*at)
                .or_insert_with(|| Chunk {
                    stale: true,
                    ..Chunk::default()
                })
                .idle = 0;
        }
        let mut chunks = std::mem::take(&mut self.chunks);
        chunks.retain(|at, chunk| {
            if !wanted.contains(at) {
                chunk.idle += 1;
                if chunk.idle > LINGER {
                    for handle in [chunk.cubes, chunk.parts].into_iter().flatten() {
                        sim.remove_collider(handle);
                    }
                    return false;
                }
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
                            let built = ColliderBuilder::new(shape)
                                .position(self.corner(*at))
                                .friction(style.friction)
                                .friction_combine_rule(style.friction_rule)
                                .restitution(style.bounce)
                                .restitution_combine_rule(style.bounce_rule)
                                .collision_groups(style.groups)
                                .active_collision_types(style.types)
                                .user_data(u128::from(entity.to_bits()));
                            *slot = Some(raw.insert_collider(built, None));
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

/// How every block feels.
pub(super) struct Style {
    pub friction: f32,
    pub friction_rule: quasar_physics::rapier3d::dynamics::CoefficientCombineRule,
    pub bounce: f32,
    pub bounce_rule: quasar_physics::rapier3d::dynamics::CoefficientCombineRule,
    pub groups: InteractionGroups,
    pub types: quasar_physics::rapier3d::geometry::ActiveCollisionTypes,
}

/// All block worlds.
#[derive(Default)]
pub(super) struct Blocks(BTreeMap<Entity, Terrain>);

type Found = (
    Entity,
    Option<&'static VoxelWorld>,
    &'static Voxels,
    &'static GlobalTransform,
    &'static InLevel,
);

impl Blocks {
    /// Whether there is any block world to collide with.
    pub fn is_needed(&self, world: &mut World) -> bool {
        !self.0.is_empty()
            || world
                .query_filtered::<(), Or<(With<Voxels>, With<VoxelWorld>)>>()
                .iter(world)
                .next()
                .is_some()
    }

    /// Follows the game's block worlds. Returns what has to stay where it
    /// is, because the ground there is not loaded.
    pub fn follow(
        &mut self,
        world: &mut World,
        level: InLevel,
        sim: &mut PhysicsWorld,
        style: &Style,
        movers: &[Mover],
    ) -> BTreeSet<Entity> {
        let mut held = BTreeSet::new();
        let coming = world.contains_resource::<VoxelTerrains>()
            && world
                .query_filtered::<(&VoxelWorld, &InLevel), (Without<Voxels>, Without<VoxelProblem>)>()
                .iter(world)
                .any(|(w, l)| w.solid && *l == level);
        if coming {
            // It starts at the end of this tick.
            held.extend(movers.iter().map(|m| m.entity));
        }
        let mut query = world.query::<Found>();
        let mut here = BTreeMap::new();
        for (entity, settings, voxels, at, in_level) in query.iter(world) {
            if *in_level != level {
                continue;
            }
            let space = CellSpace::of(at);
            let (scale, turn, at) = space.place.to_scale_rotation_translation();
            let scale = scale.abs();
            let fits = scale.is_finite() && scale.min_element() > 1e-6;
            if settings.is_none_or(|w| w.solid) && fits && at.is_finite() && turn.is_finite() {
                here.insert(entity, (voxels, Place { at, turn }, space.base, scale));
            }
        }
        self.0.retain(|entity, terrain| {
            let stays = here.get(entity).is_some_and(|(v, _, _, scale)| {
                v.feed().is_same(&terrain.feed) && close(*scale, terrain.scale)
            });
            if !stays {
                terrain.clear(sim);
            }
            stays
        });
        for (entity, (voxels, place, base, scale)) in here {
            let terrain = self.0.entry(entity).or_insert_with(|| Terrain {
                feed: voxels.feed().clone(),
                version: 0,
                place,
                base,
                scale,
                solids: HashMap::new(),
                chunks: BTreeMap::new(),
            });
            if terrain.base != base || !terrain.place.near(&place) {
                (terrain.place, terrain.base) = (place, base);
                for (at, chunk) in &terrain.chunks {
                    for handle in [chunk.cubes, chunk.parts].into_iter().flatten() {
                        if let Some(collider) = sim.raw_mut().colliders.get_mut(handle) {
                            collider.set_position(terrain.corner(*at));
                        }
                    }
                }
            }
            terrain.follow(voxels);
            terrain.build(entity, voxels, sim, style, movers, &mut held);
        }
        held
    }

    /// Whether an entity is one of them. Its colliders are not everywhere,
    /// so rays ask [`cast_ray`](Self::cast_ray) instead.
    pub fn contains(&self, entity: Entity) -> bool {
        self.0.contains_key(&entity)
    }

    /// All numbers of the world got smaller by `by`.
    pub fn shift(&mut self, by: Vec3) {
        for terrain in self.0.values_mut() {
            terrain.place.at -= by;
        }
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
        let hits = self.0.iter().filter(|(e, _)| wanted(**e));
        hits.filter_map(|(entity, terrain)| {
            let (distance, normal) = terrain.cast(from, direction, distance)?;
            Some(RayHit {
                entity: *entity,
                collider: *entity,
                distance,
                point: from + direction * distance,
                normal,
            })
        })
        .min_by(|a, b| a.distance.total_cmp(&b.distance))
    }

    pub fn within(&self, center: Vec3, radius: f32) -> impl Iterator<Item = Entity> + '_ {
        self.0
            .iter()
            .filter(move |(_, t)| t.is_near(center, radius))
            .map(|(e, _)| *e)
    }

    pub fn within_box(
        &self,
        center: Vec3,
        half: Vec3,
        turn: Quat,
    ) -> impl Iterator<Item = Entity> + '_ {
        self.0
            .iter()
            .filter(move |(_, t)| t.is_in_box(center, half, turn))
            .map(|(e, _)| *e)
    }
}
