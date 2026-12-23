//! What tools ask about a running block world.
use super::{CellSpace, ChunkState, Voxels};
use quasar_components::GlobalTransform;
use quasar_ecs::prelude::*;
use quasar_math::{Affine3A, IVec3, Vec3};
use quasar_voxel::Chunk;
use quasar_voxel_world::live::EDGE;

/// What a tool wants to know about one cell of a block world, as JSON. As
/// the remote query `voxel.inspect` (feature `voxel-tools`) it works in any
/// running game.
///
/// `args` has a `cell`, or a ray from `origin` along `direction` for the
/// block it hits; and the `node` of the world when there are several.
pub fn inspect(world: &mut World, args: &serde_json::Value) -> Result<serde_json::Value, String> {
    let node = args.get("node").and_then(serde_json::Value::as_str);
    let mut found = world.query::<(
        Entity,
        &Voxels,
        &GlobalTransform,
        Option<&quasar_scene::ecs::SceneId>,
    )>();
    let mut worlds = found
        .iter(world)
        .filter(|(.., id)| node.is_none_or(|n| id.is_some_and(|i| i.0 == n)));
    let (_, voxels, at, _) = worlds
        .next()
        .ok_or("there is no such block world running")?;
    if worlds.next().is_some() {
        return Err("there are several block worlds: name the 'node' of one".into());
    }
    inspect_in(voxels, &at.0, args)
}

/// [`inspect`] for one block world that is at `at`.
pub fn inspect_in(
    voxels: &Voxels,
    at: &Affine3A,
    args: &serde_json::Value,
) -> Result<serde_json::Value, String> {
    use serde_json::json;
    let cell = match args.get("cell") {
        Some(cell) => {
            let cell = serde_json::from_value::<[i32; 3]>(cell.clone());
            IVec3::from(cell.map_err(|_| "'cell' must be [x, y, z] integers")?)
        }
        None => {
            let mut ray = [Vec3::ZERO; 2];
            for (value, key) in ray.iter_mut().zip(["origin", "direction"]) {
                let numbers = args.get(key).cloned().unwrap_or_default();
                let numbers = serde_json::from_value::<[f32; 3]>(numbers)
                    .ok()
                    .ok_or("give a 'cell', or 'origin' and 'direction' [x, y, z]")?;
                *value = numbers.into();
            }
            let space = CellSpace::of(&GlobalTransform(*at));
            match space.raycast(voxels, ray[0], ray[1], 4096.0, |_| true) {
                Some(hit) => hit.voxel,
                None => return Ok(serde_json::Value::Null),
            }
        }
    };
    let chunk = cell.div_euclid(IVec3::splat(EDGE));
    let light = voxels.light(cell);
    let def = voxels.blocks().catalog.get(voxels.block(cell));
    let anchor =
        voxels
            .blocks()
            .catalog
            .anchor_of(voxels.volume(), voxels.channels().blocks(), cell);
    let stats = voxels.stats();
    let data = voxels.volume().chunk(chunk);
    Ok(json!({
        "cell": cell.to_array(),
        "block": voxels.name(cell),
        "turn": voxels.orientation(cell).0,
        "anchor": anchor.map(|a| a.to_array()),
        "solid": def.is_some_and(|d| d.collision),
        "light": {"block": light.block, "color": light.color, "sky": light.sky},
        "chunk": {
            "at": chunk.to_array(),
            "state": match voxels.chunk_state(chunk) {
                ChunkState::NotLoaded => "not loaded",
                ChunkState::Loading => "loading",
                ChunkState::Loaded => "loaded",
            },
            "edited": data.is_some_and(Chunk::is_edited),
        },
        "world": {"columns": stats.columns, "chunks": stats.chunks, "waiting": stats.pending_meshes},
    }))
}
