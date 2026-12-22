//! Light between the block grids of a level: ships and other whole ones get
//! the light of the world they are in, and light and shade it.
use super::{VoxelSystems, Voxels, is_still};
use quasar_components::{GlobalTransform, InLevel};
use quasar_ecs::prelude::*;
use quasar_math::{IVec3, Vec3};
use quasar_runtime::{App, Extract, TickEnd};
use quasar_voxel::{Cube16, GridId, GridTransform};
use quasar_voxel_world::live::{EDGE, MeshFeed};
use quasar_voxel_world::{GridLight, GridPlace, LightHost, OpenSpace, light_grids};
use std::collections::{BTreeMap, HashMap};

pub(super) fn add(app: &mut App) {
    app.init_resource::<VoxelLighting>()
        .init_resource::<Known>()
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
                show.after(VoxelSystems::Mesh)
                    .after(light)
                    .run_if(any_with_component::<VoxelLight>),
            ),
        );
}

/// How the light between block grids is worked out (a resource).
#[derive(Resource, Clone, Copy, Debug, PartialEq)]
pub struct VoxelLighting {
    /// Without it, ships and other [whole](super::VoxelWorld::whole) grids
    /// look as if they were outdoors, and don't light or shade the world.
    pub on: bool,
    /// How far a grid moves, in blocks of the world, before its light is
    /// worked out again. More is less work for large ships in flight.
    pub slack: f32,
}

impl Default for VoxelLighting {
    fn default() -> Self {
        Self {
            on: true,
            slack: 0.25,
        }
    }
}

/// The light in the cells of a [whole](super::VoxelWorld::whole) grid, from
/// the world around it and from its own lamps. Each one has it, as of the
/// last tick; [`Voxels::light`] there only knows its own lamps.
///
/// The world is the one in the same level that loads around who looks. A
/// level without one is open space with full sky light.
#[derive(Component, Debug)]
pub struct VoxelLight(GridLight<Cube16>);

impl VoxelLight {
    /// Red, green, blue and sky light of a cell, 0 to 15; `None` for cells
    /// away from its blocks.
    pub fn level(&self, cell: IVec3) -> Option<[u8; 4]> {
        self.0.level(cell)
    }

    /// The same at a point of the level, for a character on deck. `None`
    /// where the grid has no open cell.
    pub fn at(&self, point: Vec3) -> Option<[u8; 4]> {
        self.0.light_at(point.as_dvec3())
    }
}

/// Which world each grid is in, to take it out of there.
#[derive(Resource, Default)]
struct Known(HashMap<Entity, InWorld>);

struct InWorld {
    /// Of the grid itself: another one when its blocks were read again.
    feed: MeshFeed,
    world: Option<(Entity, MeshFeed)>,
}

fn place(at: &GlobalTransform) -> Option<GridPlace> {
    let (scale, rotation, position) = at.0.to_scale_rotation_translation();
    let fine = at.0.is_finite() && scale.x > 0.0;
    let transform = GridTransform::new(position.as_dvec3(), rotation.as_dquat().normalize());
    fine.then(|| GridPlace::new(transform, f64::from(scale.x)))
}

fn id(entity: Entity) -> GridId {
    GridId(entity.to_bits())
}

/// Takes the shadows and lamps of `grid` out of `world`.
fn leave(world: &mut Voxels, grid: Entity) {
    let cells = world.covered().uncover(id(grid));
    if !cells.is_empty() {
        world.relight(&cells);
    }
}

type Grids<'a> = (
    Entity,
    &'a mut Voxels,
    &'a GlobalTransform,
    &'a InLevel,
    Option<&'a mut VoxelLight>,
);

enum Light<'a> {
    Has(&'a mut VoxelLight),
    New(Box<GridLight<Cube16>>),
}

fn light(
    mut commands: Commands,
    settings: Res<VoxelLighting>,
    mut known: ResMut<Known>,
    mut all: Query<Grids>,
    without: Query<Entity, (With<VoxelLight>, Without<Voxels>)>,
) {
    for entity in &without {
        commands.entity(entity).remove::<VoxelLight>();
    }
    let any = settings.on && all.iter().any(|(_, v, ..)| v.is_whole());
    if !any && known.0.is_empty() {
        return;
    }
    let (mut worlds, mut grids) = (Vec::new(), Vec::new());
    for (entity, voxels, at, level, light) in &mut all {
        // Nothing that looks for changed blocks has to look at these.
        let voxels = voxels.into_inner();
        let place = place(at);
        if !voxels.is_whole() {
            worlds.push((entity, *level, place.unwrap_or_default(), voxels));
        } else if let Some(place) = place.filter(|_| settings.on) {
            grids.push((entity, *level, place, voxels, light));
        } else if light.is_some() {
            commands.entity(entity).remove::<VoxelLight>();
        }
    }
    // The same whatever order the entities are stored in.
    worlds.sort_by_key(|w| w.0);
    grids.sort_by_key(|g| g.0);

    let mut before = std::mem::take(&mut known.0);
    let mut in_world: BTreeMap<Option<Entity>, Vec<_>> = BTreeMap::new();
    for (entity, level, place, voxels, light) in grids {
        let was = before.remove(&entity);
        let around = worlds.iter().filter(|w| w.1 == level);
        let middle = voxels.bounds().map_or(place.transform.position, |(a, b)| {
            let middle = (a + b + 1).as_dvec3() / 2.0;
            place.transform.position + place.transform.rotation * middle * place.cell_size
        });
        let holds = |w: &&(Entity, InLevel, GridPlace, &mut Voxels)| {
            let cell = w.2.cell_at(middle).div_euclid(IVec3::splat(EDGE));
            w.3.has_column(cell.x, cell.z)
        };
        let old = was.as_ref().and_then(|w| w.world.as_ref()).map(|w| w.0);
        // Where it was, if two are in the same place or none.
        let best = around.min_by_key(|w| (!holds(w), Some(w.0) != old, w.0));
        let world = best.map(|w| (w.0, w.3.feed().clone()));
        let same_blocks = was.as_ref().is_some_and(|w| w.feed.is_same(voxels.feed()));
        let same_world = was.as_ref().is_some_and(|w| match (&w.world, &world) {
            (Some(a), Some(b)) => a.0 == b.0 && a.1.is_same(&b.1),
            (a, b) => a.is_none() && b.is_none(),
        });
        if let Some((old, _)) = was
            .and_then(|w| w.world)
            .filter(|_| !same_blocks || !same_world)
            && let Some(old) = worlds.iter_mut().find(|w| w.0 == old)
        {
            leave(old.3, entity);
        }
        let light = match light.filter(|_| same_blocks).map(Mut::into_inner) {
            Some(light) => {
                if !same_world {
                    light.0.remove(id(entity), &mut OpenSpace::default());
                }
                Light::Has(light)
            }
            None => Light::New(Box::new(GridLight::new(voxels.light_config()))),
        };
        let name = world.as_ref().map(|w| w.0);
        let feed = voxels.feed().clone();
        known.0.insert(entity, InWorld { feed, world });
        let voxels: &Voxels = voxels;
        let list = in_world.entry(name).or_default();
        list.push((entity, place, voxels, light));
    }
    // Those that are gone.
    let mut gone: Vec<(Entity, InWorld)> = before.into_iter().collect();
    gone.sort_by_key(|g| g.0);
    for (entity, was) in gone {
        if let Some(world) = worlds
            .iter_mut()
            .find(|w| Some(w.0) == was.world.as_ref().map(|o| o.0))
        {
            leave(world.3, entity);
        }
    }

    for (world, mut grids) in in_world {
        let mut lit = Vec::with_capacity(grids.len());
        for (entity, place, voxels, light) in &mut grids {
            let light = match light {
                Light::Has(light) => &mut light.0,
                Light::New(light) => &mut **light,
            };
            light.slack = f64::from(settings.slack.max(0.0));
            lit.push(voxels.lit(id(*entity), light, *place));
        }
        match worlds.iter_mut().find(|w| Some(w.0) == world) {
            Some((_, _, at, world)) => light_grids(&mut **world, *at, &mut lit),
            None => light_grids(&mut OpenSpace::default(), GridPlace::default(), &mut lit),
        };
        for (entity, .., light) in grids {
            if let Light::New(light) = light {
                commands.entity(entity).insert(VoxelLight(*light));
            }
        }
    }
}

/// Hands new light to those who draw it.
fn show(mut grids: Query<(&mut Voxels, &mut VoxelLight)>) {
    for (mut voxels, mut light) in &mut grids {
        voxels.show_light(&mut light.0);
    }
}
