//! Block worlds as something to collide with, in 3D.
//!
//! `quasar_physics::voxel3` does the work. This finds the worlds, tells it
//! what changed in them, and knows which are near a ray or a box.
use super::near::{Mover, Style};
use super::{BodyOf, RayHit, close};
use quasar_components::voxel::VoxelWorld;
use quasar_components::{GlobalTransform, InLevel, Transform};
use quasar_ecs::prelude::*;
use quasar_math::{IVec3, Quat, Vec3};
use quasar_physics::dim3::{Moved, PhysicsWorld, Pose};
use quasar_physics::rapier3d::dynamics::{
    MassProperties, RigidBody, RigidBodyHandle, RigidBodySet,
};
use quasar_physics::rapier3d::geometry::{Aabb, Collider, ColliderSet, SharedShape};
use quasar_physics::voxel3::{Followed, VoxelGrid, VoxelMass, set_weight};
use quasar_voxel::{AIR, ChunkLayout, Cube16, GridIndex, Orientation};
use quasar_voxel_world::live::{EDGE, MeshFeed, Voxels};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::sync::{Arc, Mutex, PoisonError};

use crate::voxel::{CellSpace, VoxelProblem, VoxelTerrains};

pub use quasar_physics::voxel3::{BlockSource, Cell, Solid};

/// Ground made of blocks that the game keeps in its own way, instead of in a
/// [`VoxelWorld`]. Bodies, characters and ships collide with it, and rays
/// and searches find it.
///
/// Its entity's transform places it, and its scale is the size of a block.
/// It is ground of the level that its entity is in. Nothing is copied ahead:
/// physics asks the [`BlockSource`] about what is near something that moves.
/// Say which chunks [`changed`](Self::changed); for other blocks altogether,
/// insert a new one.
///
/// Physics only: Quasar doesn't draw, light, save or share these blocks.
#[derive(Component)]
#[require(Transform)]
pub struct SolidBlocks {
    source: Arc<dyn BlockSource>,
    /// Those that physics doesn't know about yet.
    changed: Mutex<BTreeSet<[i32; 3]>>,
}

impl SolidBlocks {
    pub fn new(source: Arc<dyn BlockSource>) -> Self {
        Self {
            source,
            changed: Mutex::default(),
        }
    }

    pub fn source(&self) -> &Arc<dyn BlockSource> {
        &self.source
    }

    /// Blocks in this chunk of 16³ changed, or it was loaded or is gone.
    /// Physics looks at it in its next step, if anything is near.
    pub fn changed(&self, chunk: IVec3) {
        let mut changed = self.changed.lock().unwrap_or_else(PoisonError::into_inner);
        changed.insert(chunk.to_array());
    }

    fn take_changed(&self) -> BTreeSet<[i32; 3]> {
        std::mem::take(&mut self.changed.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

/// How solid the cells of a chunk are, and how much a full or open one weighs.
struct Cells<'a> {
    voxels: &'a Voxels,
    chunk: IVec3,
    blocks: Vec<u16>,
    /// Turned blocks of the same shape share their boxes.
    turned: Vec<((u16, Orientation), Cell)>,
    /// Mostly it is the same block again. `None`: it depends on the cell.
    last: (u16, Option<Cell>, f32),
}

impl<'a> Cells<'a> {
    /// `None` if nothing is loaded there.
    fn of(voxels: &'a Voxels, chunk: IVec3) -> Option<Self> {
        let mut blocks = vec![AIR; Cube16::VOLUME];
        let cells = voxels.volume().chunk(chunk)?;
        let cells = cells.storage(voxels.channels().block);
        cells.decode_into(&mut blocks);
        Some(Self {
            voxels,
            chunk,
            blocks,
            turned: Vec::new(),
            last: (AIR, Some(Cell::Open), 0.0),
        })
    }

    #[inline]
    fn at(&mut self, at: IVec3) -> (Cell, f32) {
        let block = self.blocks[Cube16::index_of(at.as_uvec3())];
        if self.last.0 != block {
            self.look_up(block);
        }
        let cell = match &self.last.1 {
            Some(cell) => cell.clone(),
            None => self.boxes(at),
        };
        (cell, self.last.2)
    }

    #[cold]
    fn look_up(&mut self, block: u16) {
        let def = self.voxels.blocks().catalog.get(block);
        let cell = match def {
            Some(def) if def.collision => def.is_solid_cube().then_some(Cell::Full),
            _ => Some(Cell::Open),
        };
        self.last = (block, cell, def.map_or(0.0, |def| def.solid_density()));
    }

    #[cold]
    fn boxes(&mut self, at: IVec3) -> Cell {
        let at = self.chunk * EDGE + at;
        let shape = (self.last.0, self.voxels.orientation(at));
        if let Some((_, cell)) = self.turned.iter().find(|(s, _)| *s == shape) {
            return cell.clone();
        }
        let cell = boxes_in(self.voxels, at);
        self.turned.push((shape, cell.clone()));
        cell
    }
}

/// The block that all of a chunk is made of, if it is open or full.
fn all_alike(voxels: &Voxels, chunk: IVec3) -> Option<(Cell, f32)> {
    let cells = voxels.volume().chunk(chunk)?;
    let block = cells.storage(voxels.channels().block).uniform()?;
    match voxels.blocks().catalog.get(block) {
        Some(def) if def.collision && !def.is_solid_cube() => None,
        Some(def) if def.collision => Some((Cell::Full, def.solid_density())),
        Some(def) => Some((Cell::Open, def.solid_density())),
        None => Some((Cell::Open, 0.0)),
    }
}

/// What is solid in a chunk of 16³ blocks of `voxels`. With [`solid_cell`],
/// a [`BlockSource`] over blocks that several levels share is a few lines:
///
/// ```
/// use quasar_math::IVec3;
/// use quasar_systems::physics::{BlockSource, Cell, Solid, SolidBlocks, solid_cell, solid_chunk};
/// use quasar_systems::voxel::Voxels;
/// use std::sync::{Arc, RwLock};
///
/// struct Shared(RwLock<Voxels>);
///
/// impl BlockSource for Shared {
///     fn layers(&self) -> std::ops::Range<i32> {
///         self.0.read().unwrap().layers()
///     }
///     fn is_loaded(&self, chunk: IVec3) -> bool {
///         !self.0.read().unwrap().is_missing(chunk.x, chunk.z)
///     }
///     fn chunk(&self, chunk: IVec3) -> Solid {
///         solid_chunk(&self.0.read().unwrap(), chunk)
///     }
///     fn cell(&self, cell: IVec3) -> Cell {
///         solid_cell(&self.0.read().unwrap(), cell)
///     }
/// }
///
/// /// Puts the same ground into another level.
/// fn ground(shared: &Arc<Shared>) -> SolidBlocks {
///     SolidBlocks::new(shared.clone())
/// }
/// ```
pub fn solid_chunk(voxels: &Voxels, chunk: IVec3) -> Solid {
    let solid = match all_alike(voxels, chunk) {
        Some((Cell::Full, _)) => Solid::FULL,
        Some(_) => return Solid::OPEN,
        None => {
            Cells::of(voxels, chunk).map_or(Solid::OPEN, |mut cells| Solid::of(|at| cells.at(at).0))
        }
    };
    let friction = |block| voxels.blocks().catalog.get(block)?.friction;
    let Some(cells) = voxels.volume().chunk(chunk) else {
        return solid;
    };
    let cells = cells.storage(voxels.channels().block);
    if let Some(block) = cells.uniform() {
        return match friction(block) {
            Some(value) => solid.with_friction(|_| Some(value)),
            None => solid,
        };
    }
    let mut blocks = vec![AIR; Cube16::VOLUME];
    cells.decode_into(&mut blocks);
    let mut last = AIR;
    let mut any = false;
    for block in &blocks {
        // Mostly it is the same block again.
        if *block != last {
            last = *block;
            any |= friction(last).is_some();
        }
    }
    if !any {
        return solid;
    }
    solid.with_friction(|at| friction(blocks[Cube16::index_of(at.as_uvec3())]))
}

/// How solid a cell of `voxels` is. Open where nothing is loaded.
pub fn solid_cell(voxels: &Voxels, cell: IVec3) -> Cell {
    match voxels.blocks().catalog.get(voxels.block(cell)) {
        Some(def) if def.collision && !def.is_solid_cube() => boxes_in(voxels, cell),
        Some(def) if def.collision => Cell::Full,
        _ => Cell::Open,
    }
}

fn boxes_in(voxels: &Voxels, cell: IVec3) -> Cell {
    let boxes: Vec<_> = voxels.solid_boxes(cell).collect();
    match boxes[..] {
        [one] => Cell::Part(one),
        _ => Cell::Parts(boxes.into()),
    }
}

/// What the blocks of a chunk weigh.
fn weight_of(voxels: &Voxels, chunk: IVec3) -> VoxelMass {
    let mut mass = VoxelMass::default();
    if let Some((_, density)) = all_alike(voxels, chunk) {
        let corner = chunk * EDGE;
        mass.add_box(corner.as_vec3(), (corner + EDGE).as_vec3(), density);
    } else if let Some(mut cells) = Cells::of(voxels, chunk) {
        mass.add_chunk(chunk, |at| match cells.at(at) {
            // Something to walk through that has a weight.
            (Cell::Open, density) if density > 0.0 => (Cell::Full, density),
            other => other,
        });
    }
    mass
}

/// What all blocks of a grid weigh.
pub(crate) fn weight(voxels: &Voxels) -> VoxelMass {
    let chunks = voxels.volume().chunk_coords();
    chunks.into_iter().map(|c| weight_of(voxels, c)).sum()
}

/// Where the blocks of a grid are kept.
#[derive(Clone, Copy)]
enum Kept<'a> {
    Quasar(&'a Voxels),
    Game(&'a SolidBlocks),
}

impl Kept<'_> {
    fn is_whole(self) -> bool {
        match self {
            Self::Quasar(voxels) => voxels.is_whole(),
            Self::Game(_) => false,
        }
    }

    fn layers(self) -> Range<i32> {
        match self {
            Self::Quasar(voxels) => voxels.layers(),
            Self::Game(blocks) => blocks.source.layers(),
        }
    }

    fn is_missing(self, chunk: IVec3) -> bool {
        match self {
            Self::Quasar(voxels) => voxels.is_missing(chunk.x, chunk.z),
            Self::Game(blocks) => !blocks.source.is_loaded(chunk),
        }
    }
}

/// Which of Quasar's block worlds a grid follows.
struct Seen {
    /// Tells it from another world that took its place.
    feed: MeshFeed,
    version: u64,
}

/// One block world.
struct Terrain {
    /// `None` for blocks that the game keeps.
    seen: Option<Seen>,
    /// The body it is on.
    body: Option<Entity>,
    grid: VoxelGrid<Entity>,
}

impl Terrain {
    /// Whether it still is about these blocks.
    fn is_of(&self, blocks: Kept) -> bool {
        match (blocks, &self.seen, self.grid.source()) {
            (Kept::Quasar(voxels), Some(seen), _) => voxels.feed().is_same(&seen.feed),
            (Kept::Game(blocks), _, Some(source)) => Arc::ptr_eq(&blocks.source, source),
            _ => false,
        }
    }

    /// Tells the grid what changed in the blocks. Returns whether anything
    /// did.
    fn follow(&mut self, blocks: Kept) -> bool {
        let voxels = match blocks {
            Kept::Quasar(voxels) => voxels,
            Kept::Game(blocks) => {
                let changed = blocks.take_changed();
                for chunk in &changed {
                    self.grid.changed(IVec3::from(*chunk));
                }
                return !changed.is_empty();
            }
        };
        let Some(seen) = self.seen.as_mut().filter(|s| s.version != voxels.version()) else {
            return false;
        };
        let changed: Vec<IVec3> = match voxels.changed_since(seen.version) {
            Some(changed) => changed.collect(),
            None => {
                let mut all: BTreeSet<[i32; 3]> = self.grid.chunks().collect();
                all.extend(voxels.volume().chunk_coords().iter().map(|c| c.to_array()));
                all.into_iter().map(IVec3::from).collect()
            }
        };
        seen.version = voxels.version();
        // A whole ship at once is worth more threads.
        let threads = (changed.len() < 64).then_some(1);
        let is_on_body = self.body.is_some();
        let read = quasar_jobs::parallel(threads, changed, |chunk| {
            let weight = match is_on_body {
                true => weight_of(voxels, chunk),
                false => VoxelMass::default(),
            };
            (chunk, solid_chunk(voxels, chunk), weight)
        });
        for (chunk, solid, weight) in read {
            let missing = voxels.is_missing(chunk.x, chunk.z);
            self.grid.set_chunk(chunk, solid, weight, missing);
        }
        true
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
pub(super) struct Asked {
    /// What has to stay where it is, because the ground there is missing.
    pub held: BTreeSet<Entity>,
    /// Who rested on something that changed.
    pub wake: BTreeSet<Entity>,
    /// Bodies whose blocks weigh something else now.
    pub weigh: BTreeSet<Entity>,
}

type Found = (
    Entity,
    Option<&'static VoxelWorld>,
    AnyOf<(&'static Voxels, &'static SolidBlocks)>,
    &'static GlobalTransform,
    &'static InLevel,
);

/// Where a block world is.
struct Here<'a> {
    blocks: Kept<'a>,
    place: Pose,
    base: IVec3,
    scale: Vec3,
    /// The body it is on, and where it is from there.
    body: Option<(Entity, RigidBodyHandle, Pose)>,
}

impl Blocks {
    /// The box around what a collider is made of.
    pub fn bounds(collider: &Collider) -> Option<Aabb> {
        Some(quasar_physics::voxel3::bounds(collider))
    }

    /// Whether there is any block world to collide with.
    pub fn is_needed(&self, world: &mut World) -> bool {
        !self.all.is_empty()
            || world
                .query_filtered::<(), Or<(With<Voxels>, With<VoxelWorld>, With<SolidBlocks>)>>()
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
    ) -> Asked {
        let mut found = Asked::default();
        let mut follows = Followed::default();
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
                    follows.held.extend(body_of(world, entity).map(|(e, _)| e));
                } else {
                    follows.held.extend(movers.iter().map(|m| m.id));
                }
            }
        }
        let mut query = world.query::<Found>();
        let mut here = BTreeMap::new();
        for (entity, settings, blocks, at, in_level) in query.iter(world) {
            if *in_level != level {
                continue;
            }
            let blocks = match blocks {
                (Some(voxels), _) => Kept::Quasar(voxels),
                (None, Some(blocks)) => Kept::Game(blocks),
                (None, None) => continue,
            };
            let space = CellSpace::of(at);
            let (scale, turn, from) = space.place.to_scale_rotation_translation();
            let scale = scale.abs();
            let fits = scale.is_finite() && scale.min_element() > 1e-6;
            if settings.is_none_or(|w| w.solid) && fits && from.is_finite() && turn.is_finite() {
                let body = blocks.is_whole().then(|| body_of(world, entity)).flatten();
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
                        blocks,
                        place: Pose::from_parts(from, turn),
                        base: space.base,
                        scale,
                        body,
                    },
                );
            }
        }
        self.all.retain(|entity, terrain| {
            let stays = here.get(entity).is_some_and(|now| {
                terrain.is_of(now.blocks)
                    && close(now.scale, terrain.grid.scale())
                    && now.body.map(|b| b.1) == terrain.grid.body()
            });
            if !stays {
                terrain.grid.clear(sim.raw_mut());
                self.index.remove(*entity);
                let body = terrain.body;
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
            let blocks = now.blocks;
            if !self.all.contains_key(&entity) {
                let body = now.body.map(|b| b.0);
                self.on.entry(body).or_default().insert(entity);
            }
            let terrain = self.all.entry(entity).or_insert_with(|| Terrain {
                seen: match blocks {
                    Kept::Quasar(voxels) => Some(Seen {
                        feed: voxels.feed().clone(),
                        version: 0,
                    }),
                    Kept::Game(_) => None,
                },
                body: now.body.map(|b| b.0),
                grid: match (now.body, blocks) {
                    (Some((_, handle, from)), _) => VoxelGrid::on_body(now.scale, handle, from),
                    (None, Kept::Quasar(_)) => VoxelGrid::in_world(now.scale, now.place, now.base),
                    (None, Kept::Game(blocks)) => {
                        VoxelGrid::over(blocks.source.clone(), now.scale, now.place, now.base)
                    }
                },
            });
            let raw = sim.raw_mut();
            let grid = &mut terrain.grid;
            let moved = grid.set_place(raw, now.place, now.base);
            if let Some((.., from)) = now.body {
                grid.set_from(raw, from);
            }
            let changed = terrain.follow(blocks);
            let grid = &mut terrain.grid;
            let missing = |chunk: IVec3| blocks.is_missing(chunk);
            if terrain.body.is_none() {
                grid.follow(raw, movers, blocks.layers(), missing, &mut follows);
            }
            grid.build(raw, missing, |shape| style.collider(shape, entity));
            if blocks.is_whole() && (moved || changed) {
                self.index.set(entity, grid.around());
            }
            if let Some(body) = terrain.body {
                if grid.take_weight_changed() {
                    found.weigh.insert(body);
                }
                if grid.take_shape_changed() {
                    follows.wake.insert(body);
                }
            }
        }
        (found.held, found.wake) = (follows.held, follows.wake);
        found
    }

    /// Hands over those on `body`, which went to another level.
    pub fn hand_over(&mut self, to: &mut Self, body: Entity, moved: &Moved) {
        for entity in self.on.remove(&Some(body)).into_iter().flatten() {
            self.index.remove(entity);
            if let Some(mut terrain) = self.all.remove(&entity) {
                terrain.grid.go_along(moved);
                to.index.set(entity, terrain.grid.around());
                to.on.entry(Some(body)).or_default().insert(entity);
                to.all.insert(entity, terrain);
            }
        }
    }

    /// Whether every block world knows which of its chunks something needs.
    pub fn knows(&self, entity: Entity) -> bool {
        let mut free = self.of(None);
        free.all(|t| t.grid.knows(entity))
    }

    /// Those on a body, or on none.
    fn of(&self, body: Option<Entity>) -> impl Iterator<Item = &Terrain> {
        let on = self.on.get(&body).into_iter().flatten();
        on.map(|entity| &self.all[entity])
    }

    /// What the blocks on a body weigh.
    pub fn mass(&self, body: Entity) -> f32 {
        self.of(Some(body)).map(|t| t.grid.mass()).sum()
    }

    /// Gives a body the weight of its blocks and wheels, times `share`, and `extra`
    /// where it is. Returns false for one without blocks.
    pub fn weigh(
        &self,
        entity: Entity,
        share: f32,
        extra: f32,
        wheels: Option<MassProperties>,
        body: &mut RigidBody,
        colliders: &ColliderSet,
    ) -> bool {
        let mut weights = self.of(Some(entity)).map(|t| t.grid.weight()).peekable();
        if weights.peek().is_none() {
            return false;
        }
        let mut weight = weights.fold(wheels.unwrap_or_default(), |sum, one| sum + one);
        weight.set_mass(weight.mass() * share, true);
        if extra > 0.0 {
            weight += SharedShape::ball(0.5).mass_properties(extra / std::f32::consts::FRAC_PI_6);
        }
        set_weight(body, colliders, weight);
        true
    }

    /// After a step: the grids are where their bodies went.
    pub fn settle(&mut self, bodies: &RigidBodySet) {
        for (entity, terrain) in &mut self.all {
            if terrain.grid.settle(bodies) {
                self.index.set(*entity, terrain.grid.around());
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
            terrain.grid.shift(by);
            // The streamed ones are not in it: they can be anywhere.
            if self.index.get(*entity).is_some() {
                self.index.set(*entity, terrain.grid.around());
            }
        }
    }

    /// The streamed worlds, which can be anywhere.
    fn streamed(&self) -> impl Iterator<Item = (Entity, &Terrain)> {
        let all = self.all.iter().map(|(e, t)| (*e, t));
        all.filter(|(e, _)| self.index.get(*e).is_none())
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
            let entity = terrain.body.unwrap_or(collider);
            if !wanted(entity) {
                continue;
            }
            if let Some((distance, normal)) = terrain.grid.cast(from, direction, reach)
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
            .map(|(e, t)| t.body.unwrap_or(e))
    }

    pub fn within(&self, center: Vec3, radius: f32) -> impl Iterator<Item = Entity> + '_ {
        self.which(center, radius, move |t| t.grid.is_near(center, radius))
    }

    pub fn within_box(
        &self,
        center: Vec3,
        half: Vec3,
        turn: Quat,
    ) -> impl Iterator<Item = Entity> + '_ {
        let touches = move |t: &Terrain| t.grid.is_in_box(center, half, turn);
        self.which(center, half.length(), touches)
    }
}
