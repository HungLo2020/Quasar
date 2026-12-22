//! 2D cameras that keep up with what they are in: [`FollowCameraPlugin`]
//! moves every [`FollowCamera`]. The standard renderer adds it.
pub use quasar_components::FollowCamera;

use crate::tilemap::TileGrid;
use quasar_components::physics::Collider;
use quasar_components::{
    Camera, GlobalTransform, InLevel, Motion, Projection, TileMap, Transform, propagate_transforms,
};
use quasar_ecs::prelude::*;
use quasar_math::{Affine3A, Vec3};
use quasar_runtime::{App, Clock, Plugin, PostTick, WindowSize};
use quasar_tilemap::CHUNK_SIZE;
use std::collections::HashMap;

/// Moves [`FollowCamera`]s after every tick.
pub struct FollowCameraPlugin;

/// The maps' extents in tiles, by [`TileGrid::id`] and version (a resource).
#[derive(Resource, Default)]
struct Extents(HashMap<u64, (u64, Option<[i32; 4]>)>);

/// Where the camera is, and how often what it follows had jumped.
#[derive(Component, Clone, Copy)]
struct Following {
    at: [f32; 2],
    jumps: u8,
}

/// The systems that move cameras, in `PostTick` after physics.
#[derive(SystemSet, Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FollowSystems;

impl FollowCameraPlugin {
    /// Adds it, unless the app has it already.
    pub fn ensure(app: &mut App) {
        if !app.world().contains_resource::<Extents>() {
            app.add_plugins(Self);
        }
    }
}

impl Plugin for FollowCameraPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Extents>().add_systems(
            PostTick,
            follow.in_set(FollowSystems).before(propagate_transforms),
        );
        #[cfg(any(feature = "physics-2d", feature = "physics-3d"))]
        app.configure_sets(
            PostTick,
            FollowSystems.after(crate::physics::PhysicsSystems),
        );
    }
}

/// Left, top, right and bottom of the tiles of `grid`, unless it has no end.
fn extent(grid: &TileGrid) -> Option<[i32; 4]> {
    if let Some([w, h]) = grid.size() {
        return Some([0, 0, w, h]);
    }
    if grid.is_open() {
        return None;
    }
    let mut all: Option<[i32; 4]> = None;
    for layer in 0..grid.layers().len() {
        for ((cx, cy), chunk) in grid.chunks(layer) {
            let cells = (0i32..).zip(chunk.cells());
            for (i, _) in cells.filter(|(_, gid)| **gid != 0) {
                let x = cx * CHUNK_SIZE + i % CHUNK_SIZE;
                let y = cy * CHUNK_SIZE + i / CHUNK_SIZE;
                let [l, t, r, b] = all.unwrap_or([x, y, x + 1, y + 1]);
                all = Some([l.min(x), t.min(y), r.max(x + 1), b.max(y + 1)]);
            }
        }
    }
    all
}

/// Left, bottom, right and top of a level's tile maps in the world.
fn around_maps(world: &mut World, level: InLevel) -> Option<[f32; 4]> {
    let mut maps = world.query::<(
        &TileMap,
        &TileGrid,
        &GlobalTransform,
        Option<&InLevel>,
        Has<Collider>,
    )>();
    world.resource_scope(|world, mut known: Mut<Extents>| {
        let mut ids = Vec::new();
        let mut around = [None::<[f32; 4]>; 2];
        for (map, grid, place, within, solid) in maps.iter(world) {
            let (id, version) = (grid.id(), grid.version());
            ids.push(id);
            if within.copied().unwrap_or_default() != level {
                continue;
            }
            let extent = match known.0.get(&id) {
                Some((v, extent)) if *v == version => *extent,
                _ => extent(grid),
            };
            known.0.insert(id, (version, extent));
            let Some(extent) = extent else {
                continue;
            };
            let [l, t, r, b] = extent.map(|n| n as f32 * map.tile_size);
            let shape = grid.shape();
            for (x, y) in [(l, t), (r, t), (l, b), (r, b)] {
                let p = place.0.transform_point3(Vec3::new(x, -y * shape, 0.0));
                let all = &mut around[usize::from(!solid)];
                let [l, b, r, t] = all.unwrap_or([p.x, p.y, p.x, p.y]);
                *all = Some([l.min(p.x), b.min(p.y), r.max(p.x), t.max(p.y)]);
            }
        }
        known.0.retain(|id, _| ids.contains(id));
        around[0].or(around[1])
    })
}

/// Where an entity is after this tick.
fn place_of(world: &World, entity: Entity) -> Affine3A {
    let own = world.get::<Transform>(entity).copied().unwrap_or_default();
    match world.get::<ChildOf>(entity) {
        Some(above) => place_of(world, above.parent()) * own.affine(),
        None => own.affine(),
    }
}

fn follow(world: &mut World) {
    let mut all = world.query::<(
        Entity,
        &FollowCamera,
        Option<&Camera>,
        &ChildOf,
        Option<&InLevel>,
        Option<&Following>,
    )>();
    let all: Vec<_> = all
        .iter(world)
        .map(|(e, f, c, above, level, before)| {
            let level = level.copied().unwrap_or_default();
            let lens = c.map(|c| c.projection);
            (e, *f, lens, above.parent(), level, before.copied())
        })
        .collect();
    if all.is_empty() {
        return;
    }
    let seconds = world.resource::<Clock>().step_duration().as_secs_f32();
    let window = world.get_resource::<WindowSize>().copied();
    let shape = match window {
        Some(w) if w.width > 0 && w.height > 0 => w.width as f32 / w.height as f32,
        _ => 16.0 / 9.0,
    };
    for (entity, camera, lens, target, level, before) in all {
        let view = match lens {
            Some(Projection::Orthographic { height, .. }) => [height * shape, height],
            _ => [0.0; 2],
        };
        let [left, bottom, width, height] = camera.area;
        let own = width > 0.0 && height > 0.0;
        let area = match (own, camera.inside_maps) {
            (true, _) => Some([left, bottom, left + width, bottom + height]),
            (false, true) => around_maps(world, level).map(|[l, b, r, t]| {
                let top = if camera.open_sky { f32::MAX } else { t };
                [l, b, r, top]
            }),
            (false, false) => None,
        };
        let above = place_of(world, target);
        let at = above.translation;
        let jumps = world.get::<Motion>(target).map_or(0, Motion::jumps);
        let now = before.filter(|b| b.jumps == jumps).map(|b| b.at);
        let at = camera.step(now, [at.x, at.y], view, area, seconds);
        world.entity_mut(entity).insert(Following { at, jumps });
        let old = place_of(world, entity).translation;
        let new = above
            .inverse()
            .transform_point3(Vec3::new(at[0], at[1], old.z));
        if new.is_finite()
            && let Some(mut t) = world.get_mut::<Transform>(entity)
        {
            t.set_if_neq(Transform {
                translation: new,
                ..*t
            });
            if now.is_none()
                && let Some(mut motion) = world.get_mut::<Motion>(entity)
            {
                motion.jump();
            }
        }
    }
}
