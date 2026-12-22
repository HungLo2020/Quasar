//! Light between the block grids of a level: ships and other whole ones are
//! lit by the world and each other, and light and shade it. The light is
//! `quasar-voxel-world`'s and is put together by the voxel renderer; this
//! gives them the grids.
use super::{CellSpace, VoxelSystems, Voxels, is_still};
use quasar_components::{GlobalTransform, InLevel};
use quasar_ecs::prelude::*;
use quasar_jobs::{JobError, JobHandle, JobPriority};
use quasar_math::{IVec3, Vec3};
use quasar_runtime::{App, Extract, TickEnd};
use quasar_voxel::Cube16;
use quasar_voxel_world::live::{EDGE, MeshFeed};
use quasar_voxel_world::{GridLight, LightAt};
use std::collections::{BTreeMap, BTreeSet};

/// A grid with more chunks than this gets its first light on another thread.
const MANY: i32 = 4;
/// The most chunks of a ship, and of a world near ships, that get new light
/// to draw in one frame.
const MOST: usize = 8;

pub(super) fn add(app: &mut App) {
    app.init_resource::<VoxelLighting>()
        .add_systems(
            TickEnd,
            light.in_set(VoxelSystems::Light).after(VoxelSystems::Load),
        )
        .add_systems(
            Extract,
            (
                light
                    .run_if(is_still)
                    .in_set(VoxelSystems::Light)
                    .after(VoxelSystems::Load)
                    .before(VoxelSystems::Mesh),
                show.after(VoxelSystems::Mesh).after(light),
            ),
        );
}

/// Whether ships and other block grids light and shade each other (a
/// resource).
#[derive(Resource, Clone, Copy, Debug, PartialEq, Eq)]
pub struct VoxelLighting {
    /// Without it, [whole](super::VoxelWorld::whole) grids look as if they
    /// were outdoors, and don't light or shade anything.
    pub on: bool,
}

impl Default for VoxelLighting {
    fn default() -> Self {
        Self { on: true }
    }
}

/// The light of a [whole](super::VoxelWorld::whole) grid by itself: its
/// lamps, the sky above it and what gets in from outside. Each one has it.
/// [`light_at`] puts it together with that of the world.
#[derive(Component)]
pub struct VoxelLight {
    /// Not here while [`job`](Self::job) has it.
    light: Option<GridLight<Cube16>>,
    job: Option<JobHandle<GridLight<Cube16>>>,
    /// Chunks with light that is not shown yet.
    new: BTreeSet<[i32; 3]>,
    /// Another one when the blocks were read again.
    feed: MeshFeed,
    /// The way to the sky, in its own space.
    up: Vec3,
    /// The first and one past the last of its cells, in whole chunks.
    cells: (IVec3, IVec3),
    /// The world it is in, and the chunks of that around it.
    world: Option<(Entity, (IVec3, IVec3))>,
}

impl VoxelLight {
    fn new(voxels: &Voxels) -> Self {
        Self {
            light: Some(GridLight::new(voxels.light_config())),
            job: None,
            new: BTreeSet::new(),
            feed: voxels.feed().clone(),
            up: Vec3::Y,
            cells: (IVec3::ZERO, IVec3::ZERO),
            world: None,
        }
    }

    /// The light itself. `None` for a moment after a large ship came or
    /// tipped over.
    pub fn grid(&self) -> Option<&GridLight<Cube16>> {
        self.light.as_ref()
    }

    /// The way to the sky, in the grid's own space.
    pub fn up(&self) -> Vec3 {
        self.up
    }

    /// The world it is in, with the first chunk of that around the grid and
    /// one past the last.
    pub fn world(&self) -> Option<(Entity, (IVec3, IVec3))> {
        self.world
    }

    fn follow(&mut self, voxels: &Voxels) {
        if let Some(done) = self.job.as_ref().and_then(JobHandle::try_take) {
            self.job = None;
            self.light = done.ok();
            self.take_changed();
        }
        if self.job.is_some() {
            return;
        }
        // One that failed begins again.
        let mut light =
            (self.light.take()).unwrap_or_else(|| GridLight::new(voxels.light_config()));
        let much = voxels.read_light(&mut light, self.up);
        // Without those around it, which have light, too.
        let (min, max) = light.chunks();
        let (min, max) = (min + 1, (max - 1).max(min + 1));
        self.cells = (min * EDGE, max * EDGE);
        let pool = voxels.jobs();
        if much && (max - min).element_product() > MANY && !pool.is_manual() {
            let work = move |_: &_| {
                light.spread();
                Ok::<_, JobError>(light)
            };
            self.job = pool.spawn_with_priority(JobPriority::new(1), work).ok();
            return;
        }
        light.spread();
        self.light = Some(light);
        self.take_changed();
    }

    fn take_changed(&mut self) {
        let changed = self.light.iter_mut().flat_map(GridLight::take_changed);
        self.new.extend(changed.map(|c| c.to_array()));
    }
}

/// The light at `point` of a level: that of the world there with that of the
/// ships around it, as it is drawn. Red, green, blue and sky light, 0 to 15.
/// `grids` are the block worlds and ships of the level, usually from a query.
/// Where no world is loaded it is that of an open sky.
///
/// ```
/// use quasar_components::GlobalTransform;
/// use quasar_math::Vec3;
/// use quasar_runtime::prelude::*;
/// use quasar_systems::voxel::{VoxelLight, Voxels, light_at};
///
/// fn moths(grids: Query<(&Voxels, &GlobalTransform, Option<&VoxelLight>)>) {
///     let [red, green, blue, _] = light_at(Vec3::new(4.5, 2.5, 0.5), &grids);
///     if red.max(green).max(blue) > 7 { /* they come */ }
/// }
/// # let _ = moths;
/// ```
pub fn light_at<'a>(
    point: Vec3,
    grids: impl IntoIterator<Item = (&'a Voxels, &'a GlobalTransform, Option<&'a VoxelLight>)>,
) -> [u8; 4] {
    const FULL: u8 = 15;
    let mut all: Vec<LightAt> = Vec::new();
    for (voxels, at, light) in grids {
        let space = CellSpace::of(at);
        let local = space.inside.transform_point3(point);
        if !local.is_finite() {
            continue;
        }
        let here = if voxels.is_whole() {
            let Some(light) = light.and_then(VoxelLight::grid) else {
                continue;
            };
            light.at(local + space.base.as_vec3())
        } else {
            let cell = space.base + local.floor().as_ivec3();
            if !voxels.height().contains(&cell.y) || !voxels.is_loaded(cell) {
                continue;
            }
            let light = voxels.light(cell);
            let [r, g, b] = light.color;
            LightAt::baked([r, g, b, light.sky])
        };
        all.push(here);
    }
    // Inside of a ship, light from elsewhere comes through its openings.
    let inmost = (0..all.len()).min_by_key(|i| all[*i].open);
    let Some(inmost) = inmost else {
        return [0, 0, 0, FULL];
    };
    let own = all.swap_remove(inmost);
    all.iter().fold(own, |sum, l| sum.with(l, FULL)).light
}

type Grids<'a> = (
    Entity,
    &'a Voxels,
    &'a GlobalTransform,
    &'a InLevel,
    Option<&'a mut VoxelLight>,
);

/// A world that ships can be in.
struct World<'a> {
    entity: Entity,
    level: InLevel,
    voxels: &'a Voxels,
    space: CellSpace,
    up: Vec3,
}

fn light(
    mut commands: Commands,
    settings: Res<VoxelLighting>,
    mut all: Query<Grids>,
    without: Query<Entity, (With<VoxelLight>, Without<Voxels>)>,
) {
    for entity in &without {
        commands.entity(entity).remove::<VoxelLight>();
    }
    if !all.iter().any(|(_, v, ..)| v.is_whole()) {
        return;
    }
    let mut worlds: Vec<World> = Vec::new();
    let mut ships = Vec::new();
    for (entity, voxels, at, level, light) in &mut all {
        if voxels.is_whole() {
            ships.push((entity, voxels, at, *level, light));
            continue;
        }
        let up = at.0.transform_vector3(Vec3::Y).try_normalize();
        worlds.push(World {
            entity,
            level: *level,
            voxels,
            space: CellSpace::of(at),
            up: up.unwrap_or(Vec3::Y),
        });
    }
    // The same whatever order the entities are stored in.
    worlds.sort_by_key(|w| w.entity);
    for (entity, voxels, at, level, light) in ships {
        if !settings.on || !at.0.is_finite() {
            if light.is_some() {
                commands.entity(entity).remove::<VoxelLight>();
            }
            continue;
        }
        let mut new = None;
        let light = match light.map(Mut::into_inner) {
            Some(light) if light.feed.is_same(voxels.feed()) => light,
            _ => new.insert(VoxelLight::new(voxels)),
        };
        let (min, max) = light.cells;
        let middle = (min + max).as_vec3() / 2.0;
        let middle = at.0.transform_point3(middle);
        let old = light.world.map(|(e, _)| e);
        let holds = |w: &World| {
            let p = w.space.inside.transform_point3(middle).floor().as_ivec3();
            let chunk = (w.space.base + p).div_euclid(IVec3::splat(EDGE));
            w.voxels.has_column(chunk.x, chunk.z)
        };
        // Where it was, if two are in the same place or none.
        let world = worlds
            .iter()
            .filter(|w| w.level == level)
            .min_by_key(|w| (!holds(w), Some(w.entity) != old, w.entity));
        let up = world.map_or(Vec3::Y, |w| w.up);
        let own = at.0.matrix3.transpose() * quasar_math::Vec3A::from(up);
        light.up = Vec3::from(own).try_normalize().unwrap_or(Vec3::Y);
        light.follow(voxels);
        let (min, max) = light.cells;
        let corner = |i: i32| {
            let pick = IVec3::new(i & 1, i >> 1 & 1, i >> 2);
            let cell = min + (max - min) * pick;
            at.0.transform_point3(cell.as_vec3())
        };
        light.world = world.filter(|_| max != min).map(|w| {
            let corners = (0..8).map(|i| w.space.inside.transform_point3(corner(i)));
            let around = corners.fold((Vec3::INFINITY, Vec3::NEG_INFINITY), |(a, b), p| {
                (a.min(p), b.max(p))
            });
            // Faces look half a cell further, and are drawn between ticks.
            let chunk = |p: Vec3| {
                let cell = w.space.base + p.floor().as_ivec3();
                cell.div_euclid(IVec3::splat(EDGE))
            };
            (w.entity, (chunk(around.0 - 2.0), chunk(around.1 + 2.0) + 1))
        });
        if let Some(new) = new {
            commands.entity(entity).insert(new);
        }
    }
}

/// Hands new light to those who draw it.
fn show(
    mut grids: Query<(Entity, &mut Voxels, Option<&mut VoxelLight>)>,
    mut known: Local<BTreeSet<Entity>>,
) {
    let mut boxes: BTreeMap<Entity, Vec<(IVec3, IVec3)>> = BTreeMap::new();
    for (_, _, light) in &grids {
        if let Some((world, around)) = light.and_then(|l| l.world) {
            boxes.entry(world).or_default().push(around);
        }
    }
    for (entity, voxels, light) in &mut grids {
        // Nothing that looks for changed blocks has to look at these.
        let voxels = voxels.into_inner();
        if let Some(light) = light {
            let light = light.into_inner();
            if !voxels.is_drawn() {
                continue;
            }
            if let Some(grid) = &light.light {
                let mut made = 0;
                while made < MOST
                    && let Some(chunk) = light.new.pop_first().map(IVec3::from)
                {
                    let brick = grid.brick(chunk);
                    made += usize::from(brick.is_some());
                    voxels.show_light(chunk, brick);
                }
            }
            voxels.set_light_pending(light.job.is_some() || !light.new.is_empty());
        } else if voxels.is_whole() {
            // Back to how it looks outdoors.
            voxels.clear_light();
            voxels.set_light_pending(false);
        } else if let Some(boxes) = boxes.get_mut(&entity) {
            boxes.sort_by_key(|(a, b)| (a.to_array(), b.to_array()));
            voxels.show_near_light(boxes, MOST);
        } else if known.contains(&entity) {
            voxels.show_near_light(&[], MOST);
        }
    }
    *known = boxes.into_keys().collect();
}
