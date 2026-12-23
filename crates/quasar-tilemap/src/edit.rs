//! Edits of a [`Map`]: all of a batch, or none.
use crate::*;
use std::collections::BTreeMap;

/// One cell mutation in map coordinates (including negative infinite-map cells).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TileEdit {
    pub layer: u32,
    pub x: i32,
    pub y: i32,
    pub gid: u32,
}
/// Work done by an edit, whatever the size of the map.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
pub struct EditStats {
    /// Stored cells that became different.
    pub changed_cells: usize,
    /// Cells that are stored from now on: whole chunks where there was none.
    pub inserted_cells: usize,
}
/// Cells along each side of the chunks that are made for new tiles.
const NEW_CHUNK: i32 = CHUNK_SIZE;
struct Planned {
    layer: usize,
    chunk: usize,
    cell: usize,
    gid: u32,
}
#[derive(Default)]
struct Plan {
    /// Cells that are stored already.
    cells: Vec<Planned>,
    /// By layer: chunks for tiles where nothing is stored.
    chunks: Vec<(usize, Chunk)>,
}
/// The chunks for new tiles (`y`, `x` and GID) of one square of a layer: one
/// for the whole square, or one for each tile if a stored chunk is in the way.
fn new_chunks(
    map: &Map,
    stored: &[Chunk],
    square: (i32, i32),
    tiles: &[(i32, i32, u32)],
) -> Vec<Chunk> {
    let (mut left, mut top) = (square.0 * NEW_CHUNK, square.1 * NEW_CHUNK);
    let (mut right, mut bottom) = (left + NEW_CHUNK, top + NEW_CHUNK);
    if !map.infinite {
        (left, top) = (left.max(0), top.max(0));
        (right, bottom) = (right.min(map.width as i32), bottom.min(map.height as i32));
    }
    let taken = stored.iter().any(|c| {
        i64::from(c.x) < i64::from(right)
            && i64::from(c.y) < i64::from(bottom)
            && i64::from(c.x) + i64::from(c.width) > i64::from(left)
            && i64::from(c.y) + i64::from(c.height) > i64::from(top)
    });
    let chunk = |x, y, width: i32, height: i32| Chunk {
        x,
        y,
        width: width as u32,
        height: height as u32,
        cells: vec![0; (width * height) as usize],
    };
    if taken {
        let one = |&(y, x, gid)| Chunk {
            cells: vec![gid],
            ..chunk(x, y, 1, 1)
        };
        return tiles.iter().map(one).collect();
    }
    let mut whole = chunk(left, top, right - left, bottom - top);
    for &(y, x, gid) in tiles {
        whole.cells[((y - top) * (right - left) + x - left) as usize] = gid;
    }
    vec![whole]
}
fn plan_edits(
    map: &Map,
    layers: &BTreeMap<u32, usize>,
    stored: usize,
    edits: &[TileEdit],
    mut locate: impl FnMut(u32, i32, i32) -> Option<(usize, u32, i32)>,
) -> Result<Plan> {
    if edits.len() > MAX_CELLS {
        return Err(error("bounds", "edit batch exceeds cell budget"));
    }
    let mut unique = BTreeMap::new();
    for e in edits {
        map.resolve(e.gid)?;
        if e.gid & TRANSPOSE != 0 && map.tile_width != map.tile_height {
            return Err(error(
                "unsupported",
                "diagonal tile transforms require square tiles",
            ));
        }
        if !map.infinite
            && (e.x < 0 || e.y < 0 || e.x as u32 >= map.width || e.y as u32 >= map.height)
        {
            return Err(error("bounds", "edit exceeds map coordinate bounds"));
        }
        let &layer = layers
            .get(&e.layer)
            .ok_or_else(|| error("layer", "unknown edit layer"))?;
        let LayerContent::Tiles { chunks } = &map.layers[layer].content else {
            return Err(error("layer", "expected tile layer"));
        };
        let cell = locate(e.layer, e.x, e.y)
            .map(|(c, row, x)| (c, (row * chunks[c].width + (e.x - x) as u32) as usize));
        // The schema bounds chunk origins, not every cell in an existing chunk.
        if cell.is_none() && (e.x.abs_diff(0) > 1_000_000 || e.y.abs_diff(0) > 1_000_000) {
            return Err(error("bounds", "new cell exceeds chunk origin bounds"));
        }
        unique.insert((layer, e.y, e.x), (e.gid, cell));
    }
    let mut plan = Plan::default();
    let mut new = BTreeMap::<_, Vec<_>>::new();
    for ((layer, y, x), (gid, cell)) in unique {
        if let Some((chunk, cell)) = cell {
            plan.cells.push(Planned {
                layer,
                chunk,
                cell,
                gid,
            });
        } else if gid & GID_MASK != 0 {
            let square = (x.div_euclid(NEW_CHUNK), y.div_euclid(NEW_CHUNK));
            new.entry((layer, square)).or_default().push((y, x, gid));
        }
    }
    let mut stored = stored;
    let mut counts = BTreeMap::<usize, usize>::new();
    for ((layer, square), tiles) in new {
        let LayerContent::Tiles { chunks } = &map.layers[layer].content else {
            unreachable!()
        };
        let made = new_chunks(map, chunks, square, &tiles);
        stored += made.iter().map(|c| c.cells.len()).sum::<usize>();
        if stored > MAX_CELLS {
            return Err(error("bounds", "map exceeds stored cell budget"));
        }
        let count = counts.entry(layer).or_insert(chunks.len());
        *count += made.len();
        if *count > 65536 {
            return Err(error("bounds", "too many chunks"));
        }
        plan.chunks.extend(made.into_iter().map(|c| (layer, c)));
    }
    Ok(plan)
}
fn apply_plan(map: &mut Map, plan: Plan) -> EditStats {
    let mut stats = EditStats::default();
    for p in plan.cells {
        let LayerContent::Tiles { chunks } = &mut map.layers[p.layer].content else {
            unreachable!()
        };
        let old = std::mem::replace(&mut chunks[p.chunk].cells[p.cell], p.gid);
        stats.changed_cells += usize::from(old != p.gid);
    }
    for (layer, chunk) in plan.chunks {
        let LayerContent::Tiles { chunks } = &mut map.layers[layer].content else {
            unreachable!()
        };
        stats.inserted_cells += chunk.cells.len();
        chunks.push(chunk);
    }
    stats
}
/// Validates an editable public Map once, then commits a batch without cloning it.
pub(crate) fn edit_map(map: &mut Map, edits: &[TileEdit]) -> Result<EditStats> {
    map.validate()?;
    let stored = map
        .layers
        .iter()
        .map(|l| match &l.content {
            LayerContent::Tiles { chunks } => chunks.iter().map(|c| c.cells.len()).sum(),
            _ => 0,
        })
        .sum();
    let layers = map
        .layers
        .iter()
        .enumerate()
        .map(|(i, l)| (l.id, i))
        .collect();
    let plan = plan_edits(map, &layers, stored, edits, |id, x, y| {
        let LayerContent::Tiles { chunks } = &map.layer(id)?.content else {
            return None;
        };
        chunks.iter().enumerate().find_map(|(i, c)| {
            let dx = i64::from(x) - i64::from(c.x);
            let dy = i64::from(y) - i64::from(c.y);
            (dx >= 0 && dy >= 0 && dx < i64::from(c.width) && dy < i64::from(c.height))
                .then_some((i, dy as u32, c.x))
        })
    })?;
    Ok(apply_plan(map, plan))
}
