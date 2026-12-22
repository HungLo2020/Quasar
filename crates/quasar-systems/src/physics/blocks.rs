//! Block worlds as something to collide with, in 3D.
//!
//! `quasar_physics::voxel3` does the work. This finds the worlds, tells it
//! what changed in them, and knows which are near a ray or a box.
use super::near::{Mover, Style};
use super::{BodyOf, RayHit, close};
use quasar_components::voxel::VoxelWorld;
use quasar_components::{GlobalTransform, InLevel};
use quasar_ecs::prelude::*;
use quasar_math::{IVec3, Quat, Vec3};
use quasar_physics::dim3::{PhysicsWorld, Pose};
use quasar_physics::rapier3d::dynamics::{
    MassProperties, RigidBody, RigidBodyHandle, RigidBodySet,
};
use quasar_physics::rapier3d::geometry::{ColliderSet, SharedShape};
use quasar_physics::voxel3::{Cell, Followed, Solid, VoxelGrid, VoxelMass, set_weight};
use quasar_voxel::GridIndex;
use quasar_voxel_world::live::{EDGE, MeshFeed, Voxels};
use std::collections::{BTreeMap, BTreeSet};

use crate::voxel::{CellSpace, VoxelProblem, VoxelTerrains};

/// How solid the cells of a chunk are, and how much a full one weighs.
/// `None` if nothing is loaded there.
fn cells(voxels: &Voxels, chunk: IVec3) -> Option<impl Fn(IVec3) -> (Cell, f32)> {
    let channel = voxels.channels().block;
    let cells = voxels.volume().chunk(chunk)?;
    let catalog = &voxels.blocks().catalog;
    Some(move |at: IVec3| {
        let Some(def) = catalog
            .get(cells.get(channel, at.as_uvec3()))
            .filter(|def| def.collision)
        else {
            return (Cell::Open, 0.0);
        };
        let cell = if def.is_partial() {
            let part = voxels.solid_box(chunk * EDGE + at);
            part.map_or(Cell::Open, Cell::Part)
        } else {
            Cell::Full
        };
        (cell, def.density)
    })
}

/// The block that all of a chunk is made of, if it is open or full.
fn all_alike(voxels: &Voxels, chunk: IVec3) -> Option<(Cell, f32)> {
    let cells = voxels.volume().chunk(chunk)?;
    let block = cells.storage(voxels.channels().block).uniform()?;
    match voxels.blocks().catalog.get(block) {
        Some(def) if def.collision && def.is_partial() => None,
        Some(def) if def.collision => Some((Cell::Full, def.density)),
        _ => Some((Cell::Open, 0.0)),
    }
}

/// What is solid in a chunk of `voxels`.
fn solid_of(voxels: &Voxels, chunk: IVec3) -> Option<Solid> {
    match all_alike(voxels, chunk) {
        Some((Cell::Full, _)) => Some(Solid::FULL),
        Some(_) => None,
        None => {
            let cells = cells(voxels, chunk)?;
            Solid::of(|at| cells(at).0)
        }
    }
}

/// What the solid blocks of a chunk weigh.
fn weight_of(voxels: &Voxels, chunk: IVec3) -> VoxelMass {
    let mut mass = VoxelMass::default();
    if let Some((_, density)) = all_alike(voxels, chunk) {
        let corner = chunk * EDGE;
        mass.add_box(corner.as_vec3(), (corner + EDGE).as_vec3(), density);
    } else if let Some(cells) = cells(voxels, chunk) {
        mass.add_chunk(chunk, cells);
    }
    mass
}

/// What all solid blocks of a grid weigh.
pub(crate) fn weight(voxels: &Voxels) -> VoxelMass {
    let chunks = voxels.volume().chunk_coords();
    chunks.into_iter().map(|c| weight_of(voxels, c)).sum()
}

/// One block world.
struct Terrain {
    /// Tells it from another world that took its place.
    feed: MeshFeed,
    version: u64,
    /// The body it is on.
    body: Option<Entity>,
    grid: VoxelGrid<Entity>,
}

impl Terrain {
    /// Tells the grid what changed in the world's blocks.
    fn follow(&mut self, voxels: &Voxels) {
        if self.version == voxels.version() {
            return;
        }
        let changed: Vec<IVec3> = match voxels.changed_since(self.version) {
            Some(changed) => changed.collect(),
            None => {
                let mut all: BTreeSet<[i32; 3]> = self.grid.chunks().collect();
                all.extend(voxels.volume().chunk_coords().iter().map(|c| c.to_array()));
                all.into_iter().map(IVec3::from).collect()
            }
        };
        self.version = voxels.version();
        for chunk in changed {
            let weight = match self.body {
                Some(_) => weight_of(voxels, chunk),
                None => VoxelMass::default(),
            };
            let missing = voxels.is_missing(chunk.x, chunk.z);
            let solid = solid_of(voxels, chunk);
            self.grid.set_chunk(chunk, solid, weight, missing);
        }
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
    &'static Voxels,
    &'static GlobalTransform,
    &'static InLevel,
);

/// Where a block world is.
struct Here<'a> {
    voxels: &'a Voxels,
    place: Pose,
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
                now.voxels.feed().is_same(&terrain.feed)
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
            let voxels = now.voxels;
            if !self.all.contains_key(&entity) {
                let body = now.body.map(|b| b.0);
                self.on.entry(body).or_default().insert(entity);
            }
            let terrain = self.all.entry(entity).or_insert_with(|| Terrain {
                feed: voxels.feed().clone(),
                version: 0,
                body: now.body.map(|b| b.0),
                grid: match now.body {
                    Some((_, handle, from)) => VoxelGrid::on_body(now.scale, handle, from),
                    None => VoxelGrid::in_world(now.scale, now.place, now.base),
                },
            });
            let raw = sim.raw_mut();
            let grid = &mut terrain.grid;
            let moved = grid.set_place(raw, now.place, now.base);
            if let Some((.., from)) = now.body {
                grid.set_from(raw, from);
            }
            let version = terrain.version;
            terrain.follow(voxels);
            let grid = &mut terrain.grid;
            let missing = |chunk: IVec3| voxels.is_missing(chunk.x, chunk.z);
            if terrain.body.is_none() {
                grid.follow(movers, voxels.layers(), missing, &mut follows);
            }
            grid.build(raw, missing, |shape| style.collider(shape, entity));
            if voxels.is_whole() && (moved || version != terrain.version) {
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

    /// Gives a body the weight of its blocks, times `share`, and `extra`
    /// where it is. Returns false for one without blocks.
    pub fn weigh(
        &self,
        entity: Entity,
        share: f32,
        extra: f32,
        body: &mut RigidBody,
        colliders: &ColliderSet,
    ) -> bool {
        let mut weights = self.of(Some(entity)).map(|t| t.grid.weight()).peekable();
        if weights.peek().is_none() {
            return false;
        }
        let mut weight = weights.fold(MassProperties::default(), |sum, one| sum + one);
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
