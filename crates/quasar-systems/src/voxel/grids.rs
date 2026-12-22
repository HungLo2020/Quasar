//! Many block grids in one level: finding the block under a ray, and what
//! happens when one comes apart.
use super::{CellSpace, Started, VoxelSystems, VoxelWorld, Voxels};
use quasar_components::multiplayer::{Replica, Shared};
use quasar_components::physics::{Body, Velocity};
use quasar_components::{
    GlobalTransform, InLevel, Level, OriginMoved, Persistent, Transform, WorldPosition,
    propagate_transforms,
};
use quasar_ecs::prelude::*;
use quasar_math::{Affine3A, DVec3, IVec3, Vec3};
use quasar_runtime::{App, Extract, PostTick, TickEnd};
use quasar_voxel::{Face, GridIndex, moved_bounds};
use std::collections::{BTreeSet, HashMap};
use std::time::Instant;

pub(super) fn add(app: &mut App) {
    app.init_resource::<VoxelGrids>()
        .add_systems(TickEnd, index.after(VoxelSystems::Load))
        .add_systems(Extract, index.after(VoxelSystems::Load))
        .add_systems(PostTick, index.after(propagate_transforms));
    let split = come_apart.before(propagate_transforms);
    #[cfg(any(feature = "physics-2d", feature = "physics-3d"))]
    let split = split.before(crate::physics::PhysicsSystems);
    app.add_systems(PostTick, split);
    app.world_mut()
        .add_observer(|_: On<OriginMoved>, mut commands: Commands| {
            commands.run_system_cached(index);
        });
}

/// Where every block world is (a resource), to find the block under a ray
/// among all of them without looking at each. As of the last tick.
#[derive(Resource, Default)]
pub struct VoxelGrids {
    levels: HashMap<InLevel, OfLevel>,
    known: HashMap<Entity, Known>,
}

#[derive(Default)]
struct OfLevel {
    index: GridIndex<Entity>,
    /// Those that load around who looks, and so may be anywhere.
    streamed: BTreeSet<Entity>,
}

struct Known {
    level: InLevel,
    version: u64,
    at: Affine3A,
    bounds: Option<(DVec3, DVec3)>,
}

/// A block that a ray met first.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VoxelHit {
    /// The entity of its [`Voxels`].
    pub entity: Entity,
    pub cell: IVec3,
    /// The block's number.
    pub block: u16,
    /// The side of the block, in the directions of its grid. `None` when the
    /// ray starts inside.
    pub face: Option<Face>,
    /// In units of the level, like `point`.
    pub distance: f32,
    pub point: Vec3,
}

impl VoxelGrids {
    /// The first block that a ray meets within `distance`, in any block
    /// world or grid of a level. `grids` looks one up, usually in a query;
    /// `wanted` says which blocks count (all but air are asked about).
    ///
    /// ```
    /// use quasar_components::{GlobalTransform, InLevel};
    /// use quasar_math::Vec3;
    /// use quasar_runtime::prelude::*;
    /// use quasar_systems::voxel::{VoxelGrids, Voxels};
    ///
    /// fn dig(grids: Res<VoxelGrids>, mut voxels: Query<(&mut Voxels, &GlobalTransform)>) {
    ///     let (eye, ahead) = (Vec3::ZERO, Vec3::NEG_Z);
    ///     let find = |e| voxels.get(e).ok();
    ///     let hit = grids.pick(InLevel::MAIN, eye, ahead, 5.0, find, |_, _| true);
    ///     if let Some(hit) = hit
    ///         && let Ok((mut voxels, _)) = voxels.get_mut(hit.entity)
    ///     {
    ///         voxels.remove(hit.cell);
    ///     }
    /// }
    /// # let _ = dig;
    /// ```
    pub fn pick<'a>(
        &self,
        level: InLevel,
        from: Vec3,
        direction: Vec3,
        distance: f32,
        grids: impl Fn(Entity) -> Option<(&'a Voxels, &'a GlobalTransform)>,
        wanted: impl Fn(Entity, u16) -> bool,
    ) -> Option<VoxelHit> {
        let of = self.levels.get(&level)?;
        let direction = direction.try_normalize()?;
        if !from.is_finite() || distance.is_nan() || distance < 0.0 {
            return None;
        }
        let distance = distance.min(1e9);
        let near = of
            .index
            .along_ray(from.as_dvec3(), direction.as_dvec3(), f64::from(distance));
        let streamed = of.streamed.iter().map(|e| (0.0, *e));
        let mut best: Option<VoxelHit> = None;
        for (enter, entity) in streamed.chain(near) {
            let reach = best.map_or(distance, |b| b.distance);
            if enter > f64::from(reach) {
                break;
            }
            let Some((voxels, at)) = grids(entity) else {
                continue;
            };
            let space = CellSpace::of(at);
            // Cells passed in one unit of the level.
            let pace = space.inside.transform_vector3(direction).length();
            // Nothing is in the way before its box.
            let skip = (enter as f32 - 1.0).max(0.0);
            let start = from + direction * skip;
            let reach = (reach - skip) * pace;
            let hit = space.raycast(voxels, start, direction, reach, |b| wanted(entity, b));
            let Some(hit) = hit.filter(|_| pace > 0.0) else {
                continue;
            };
            let distance = skip + hit.t / pace;
            if best.is_none_or(|b| distance < b.distance) {
                best = Some(VoxelHit {
                    entity,
                    cell: hit.voxel,
                    block: voxels.block(hit.voxel),
                    face: hit.face,
                    distance,
                    point: from + direction * distance,
                });
            }
        }
        best
    }

    /// The grids whose box touches a box in the level, and the worlds that
    /// load around who looks.
    pub fn in_box(&self, level: InLevel, min: Vec3, max: Vec3) -> Vec<Entity> {
        let Some(of) = self.levels.get(&level) else {
            return Vec::new();
        };
        let mut found: Vec<Entity> = of.streamed.iter().copied().collect();
        found.extend(of.index.in_box(min.as_dvec3(), max.as_dvec3()));
        found
    }

    /// The box of cells with blocks of a whole one, as of the last tick:
    /// its first corner and the one after its last cell.
    #[cfg(feature = "saves")]
    pub(crate) fn cells(&self, entity: Entity) -> Option<(DVec3, DVec3)> {
        self.known.get(&entity)?.bounds
    }

    fn forget(&mut self, entity: Entity) {
        if let Some(known) = self.known.remove(&entity)
            && let Some(of) = self.levels.get_mut(&known.level)
        {
            of.index.remove(entity);
            of.streamed.remove(&entity);
            if of.index.is_empty() && of.streamed.is_empty() {
                self.levels.remove(&known.level);
            }
        }
    }
}

/// Notes where the grids are now.
fn index(mut grids: ResMut<VoxelGrids>, all: Query<(Entity, &Voxels, &GlobalTransform, &InLevel)>) {
    let grids = &mut *grids;
    if grids.known.len() > all.iter().len() || grids.known.keys().any(|e| !all.contains(*e)) {
        let gone: Vec<Entity> = grids.known.keys().copied().collect();
        for entity in gone.into_iter().filter(|e| !all.contains(*e)) {
            grids.forget(entity);
        }
    }
    for (entity, voxels, at, level) in &all {
        let old = grids.known.get(&entity);
        let same = old.is_some_and(|k| k.level == *level);
        let changed = !same || old.is_some_and(|k| k.version != voxels.version());
        if !changed && (!voxels.is_whole() || old.is_some_and(|k| k.at == at.0)) {
            continue;
        }
        if !same {
            grids.forget(entity);
        }
        let bounds = match grids.known.get(&entity) {
            Some(known) if !changed => known.bounds,
            _ if voxels.is_whole() => voxels
                .bounds()
                .map(|(lo, hi)| (lo.as_dvec3(), (hi + 1).as_dvec3())),
            _ => None,
        };
        let known = Known {
            level: *level,
            version: voxels.version(),
            at: at.0,
            bounds,
        };
        grids.known.insert(entity, known);
        let of = grids.levels.entry(*level).or_default();
        if !voxels.is_whole() {
            of.streamed.insert(entity);
            continue;
        }
        let (turn, from) = (at.0.matrix3.as_dmat3(), at.0.translation.as_dvec3());
        let around = bounds.map(|b| moved_bounds(b, |cell| from + turn * cell));
        of.index.set(entity, around);
    }
}

/// A piece came off a block grid (an [`Event`] for observers, right when it
/// happens). It is where it was, with the blocks' own data, and moves on as
/// it did as part of the whole. What the game keeps beside the blocks (seats,
/// engines, a name) stays with `from`: move what belongs to the piece here.
#[derive(Event, Clone, Copy, Debug, PartialEq, Eq)]
pub struct VoxelSplit {
    /// The grid it was part of, which keeps the largest part.
    pub from: Entity,
    pub piece: Entity,
}

/// Takes the grids apart that were cut in two in this tick.
fn come_apart(world: &mut World) {
    let mut all = world.query_filtered::<(Entity, &VoxelWorld, &Voxels), Without<Replica>>();
    let cut: Vec<Entity> = all
        .iter(world)
        .filter(|(_, settings, voxels)| settings.splits && voxels.is_cut())
        .map(|(e, ..)| e)
        .collect();
    for entity in cut {
        let center = center(world, entity);
        let pieces = world.get_mut::<Voxels>(entity);
        for piece in pieces.map_or_else(Vec::new, |mut v| v.split()) {
            spawn(world, entity, piece, center);
        }
    }
}

/// Moves blocks of a grid into an entity of their own, as when they break
/// off: with the same place, body and speed. Returns that entity, or `None`
/// if `entity` has no [`Voxels`] or none of the `cells` has a block.
pub fn split_off(world: &mut World, entity: Entity, cells: &[IVec3]) -> Option<Entity> {
    let center = center(world, entity);
    let mut voxels = world.get_mut::<Voxels>(entity)?;
    if cells.iter().all(|c| voxels.block(*c) == quasar_voxel::AIR) {
        return None;
    }
    let piece = voxels.split_off(cells);
    Some(spawn(world, entity, piece, center))
}

/// The entity whose body something is part of.
fn body_of(world: &World, entity: Entity) -> Option<Entity> {
    let above = |e: &Entity| world.get::<ChildOf>(*e).map(ChildOf::parent);
    std::iter::successors(Some(entity), above).find(|e| world.get::<Body>(*e).is_some())
}

/// Around which point the body of `entity` turns.
#[cfg(feature = "physics-3d")]
fn center(world: &World, entity: Entity) -> Option<Vec3> {
    let level = world.get::<InLevel>(entity).copied().unwrap_or_default();
    let physics = world.get_resource::<crate::physics::Physics>()?;
    let body = body_of(world, entity)?;
    physics.level(level)?.center_of_mass(body)
}

#[cfg(not(feature = "physics-3d"))]
fn center(_: &World, _: Entity) -> Option<Vec3> {
    None
}

/// How a piece moves on, and which part of the weight it takes along.
#[cfg(feature = "physics-3d")]
fn moves_on(
    world: &World,
    from: Entity,
    piece: &Voxels,
    at: &Affine3A,
    center: Option<Vec3>,
    velocity: Velocity,
) -> (Velocity, f32) {
    use crate::physics::blocks::weight;
    let weighs = weight(piece);
    let rest = world.get::<Voxels>(from).map(weight).unwrap_or_default();
    let share = weighs.mass() / (weighs.mass() + rest.mass()).max(f32::MIN_POSITIVE);
    let middle = at.transform_point3(weighs.center());
    let aside = center.map_or(Vec3::ZERO, |c| middle - c);
    let turn = velocity.angular * (std::f32::consts::PI / 180.0);
    let velocity = Velocity {
        linear: velocity.linear + turn.cross(aside),
        ..velocity
    };
    (velocity, share)
}

#[cfg(not(feature = "physics-3d"))]
fn moves_on(
    _: &World,
    _: Entity,
    _: &Voxels,
    _: &Affine3A,
    _: Option<Vec3>,
    velocity: Velocity,
) -> (Velocity, f32) {
    (velocity, 0.0)
}

fn spawn(world: &mut World, from: Entity, piece: Voxels, center: Option<Vec3>) -> Entity {
    let at = crate::global(world, from);
    let (scale, rotation, translation) = at.to_scale_rotation_translation();
    let transform = Transform {
        translation,
        rotation,
        scale,
    };
    let above = |e: &Entity| world.get::<ChildOf>(*e).map(ChildOf::parent);
    let level =
        std::iter::successors(above(&from), above).find(|e| world.get::<Level>(*e).is_some());
    let in_level = world.get::<InLevel>(from).copied().unwrap_or_default();
    // Its exact place, unless it is part of something else.
    let position = world.get::<WorldPosition>(from).copied();
    let position = position.filter(|_| above(&from) == level);
    let body = body_of(world, from);
    let mut whole = std::iter::successors(Some(from), above);
    let saved = whole.any(|e| world.get::<Persistent>(e).is_some());
    let mut whole = std::iter::successors(Some(from), above);
    let shared = whole.find_map(|e| world.get::<Shared>(e).cloned());
    let settings = world.get::<VoxelWorld>(from).map(|w| VoxelWorld {
        changes: String::new(),
        whole: true,
        ..w.clone()
    });
    let started = world.get::<Started>(from).zip(settings.as_ref());
    let started = started.map(|(old, settings)| Started {
        from: settings.clone(),
        blocks: old.blocks,
        listed: old.listed.clone(),
        looked: Instant::now(),
    });
    let mut moving = None;
    if let Some(e) = body {
        let mut own = world.get::<Body>(e).copied().unwrap_or_default();
        let velocity = world.get::<Velocity>(e).copied().unwrap_or_default();
        let (velocity, share) = moves_on(world, from, &piece, &at, center, velocity);
        if own.mass > 0.0
            && let Some(mut left) = world.get_mut::<Body>(e)
        {
            own.mass *= share;
            left.mass -= own.mass;
        }
        moving = Some((own, velocity));
    }
    let mut new = world.spawn((transform, GlobalTransform(at), in_level, piece));
    if let Some(level) = level {
        new.insert(ChildOf(level));
    }
    if let Some(position) = position {
        new.insert(position);
    }
    if let Some(moving) = moving {
        new.insert(moving);
    }
    if let Some(settings) = settings {
        new.insert(settings);
    }
    if let Some(started) = started {
        new.insert(started);
    }
    // Who saves or shares the whole does so with its pieces.
    if saved {
        new.insert(Persistent);
    }
    if let Some(shared) = shared {
        new.insert(shared);
    }
    let piece = new.id();
    world.trigger(VoxelSplit { from, piece });
    piece
}
