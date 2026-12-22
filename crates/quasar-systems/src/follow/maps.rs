//! Where the tile maps of a level end, for cameras that stay inside.
use crate::tilemap::TileGrid;
use quasar_components::physics::Collider;
use quasar_components::{GlobalTransform, InLevel, TileMap};
use quasar_ecs::prelude::*;
use quasar_math::Vec3;
use quasar_tilemap::CHUNK_SIZE;
use std::collections::HashMap;

/// The maps' extents in tiles, by [`TileGrid::id`] and version (a resource).
#[derive(Resource, Default)]
pub(super) struct Extents(HashMap<u64, (u64, Option<[i32; 4]>)>);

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
pub(super) fn around(world: &mut World, level: InLevel) -> Option<[f32; 4]> {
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
