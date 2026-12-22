//! A tile map to play on: its tiles in square chunks that are cheap to
//! change, share and look at one by one.
//!
//! [`Runtime`](crate::Runtime) answers questions about a map document.
//! A [`Grid`] is for a game that draws the map, collides with it and
//! changes it while playing. Cloning one is cheap: copies share chunks until
//! one of them is changed, so a renderer can hold on to last frame's.
use crate::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::Arc;

/// Tiles along each side of a chunk.
pub const CHUNK_SIZE: i32 = 32;
const CELLS: usize = (CHUNK_SIZE * CHUNK_SIZE) as usize;

/// `CHUNK_SIZE` by `CHUNK_SIZE` tiles of one layer.
#[derive(Clone, Debug)]
pub struct GridChunk {
    cells: Box<[u32; CELLS]>,
    filled: u32,
    version: u64,
}

impl GridChunk {
    /// The tiles, row by row from the top left: a GID with its flip bits,
    /// or 0 for none.
    pub fn cells(&self) -> &[u32] {
        &self.cells[..]
    }
    /// Changes whenever a tile in it does, and is never used twice in a grid.
    pub fn version(&self) -> u64 {
        self.version
    }
}

/// What a [`Grid`] knows about one of its layers.
#[derive(Clone, Debug, PartialEq)]
pub struct GridLayer {
    /// The layer's ID in the map.
    pub id: u32,
    pub name: String,
    pub visible: bool,
    pub opacity: f32,
    /// In pixels, down and to the right.
    pub offset: [f32; 2],
    pub parallax: [f32; 2],
    pub tint: [u8; 4],
    /// Every tile in it is solid.
    pub solid: bool,
    /// What is in it, if it has objects instead of tiles.
    pub objects: Option<Vec<Object>>,
}

/// What does not change while playing.
#[derive(Debug)]
struct Info {
    tile_size: [u32; 2],
    tilesets: Vec<Tileset>,
    layers: Vec<GridLayer>,
    /// By GID.
    solid: Vec<bool>,
    /// The end of the coordinates that may be edited, if the map ends.
    size: Option<[i32; 2]>,
}

/// `x`, `y`, how many tiles to the right, and what they are now.
type Run = (i32, i32, i32, u32);

/// The tiles that differ between two [`Grid`]s of one map: what was dug and
/// built. It goes in a save as readable text, with a line of tiles in each
/// entry.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GridChanges {
    layers: BTreeMap<String, Vec<Run>>,
}

impl GridChanges {
    pub fn is_empty(&self) -> bool {
        self.layers.is_empty()
    }
}

type Chunks = BTreeMap<(i32, i32), Arc<GridChunk>>;

/// The tiles of a map, by layer and position. X grows to the right and Y
/// down, as in the map file.
#[derive(Clone, Debug)]
pub struct Grid {
    info: Arc<Info>,
    chunks: Vec<Arc<Chunks>>,
    version: u64,
    edited: bool,
}

fn truth(properties: &[Property], name: &str) -> Option<bool> {
    property(properties, name).and_then(serde_json::Value::as_bool)
}

/// The chunk a tile is in, and its place there.
fn split(x: i32, y: i32) -> ((i32, i32), usize) {
    let at = (x.div_euclid(CHUNK_SIZE), y.div_euclid(CHUNK_SIZE));
    let cell = y.rem_euclid(CHUNK_SIZE) * CHUNK_SIZE + x.rem_euclid(CHUNK_SIZE);
    (at, cell as usize)
}

impl Grid {
    /// The grid of `map`. Tiles and layers whose boolean property `solid`
    /// is true count as solid.
    pub fn new(map: &Map, solid: &str) -> Result<Self> {
        map.validate()?;
        let end = map
            .tilesets
            .last()
            .map_or(1, |s| s.first_gid + s.tile_count);
        let mut solids = vec![false; end as usize];
        for set in &map.tilesets {
            for (id, tile) in &set.tiles {
                solids[(set.first_gid + id) as usize] =
                    truth(&tile.properties, solid) == Some(true);
            }
        }
        let mut layers = Vec::with_capacity(map.layers.len());
        let mut chunks = Vec::with_capacity(map.layers.len());
        let mut version = 0;
        for layer in &map.layers {
            let mut own: BTreeMap<(i32, i32), GridChunk> = BTreeMap::new();
            let mut objects = None;
            match &layer.content {
                LayerContent::Tiles { chunks } => {
                    for c in chunks {
                        for (i, &gid) in c.cells.iter().enumerate() {
                            if gid & GID_MASK == 0 {
                                continue;
                            }
                            let i = i as u32;
                            let x = c.x + (i % c.width) as i32;
                            let y = c.y + (i / c.width) as i32;
                            let (at, cell) = split(x, y);
                            let chunk = own.entry(at).or_insert_with(empty);
                            chunk.cells[cell] = gid;
                            chunk.filled += 1;
                        }
                    }
                }
                LayerContent::Objects { objects: all } => objects = Some(all.clone()),
            }
            for chunk in own.values_mut() {
                version += 1;
                chunk.version = version;
            }
            chunks.push(Arc::new(
                own.into_iter().map(|(k, c)| (k, Arc::new(c))).collect(),
            ));
            layers.push(GridLayer {
                id: layer.id,
                name: layer.name.clone(),
                visible: layer.visible,
                opacity: layer.opacity,
                offset: layer.offset,
                parallax: layer.parallax,
                tint: layer.tint,
                solid: truth(&layer.properties, solid) == Some(true),
                objects,
            });
        }
        Ok(Self {
            info: Arc::new(Info {
                tile_size: [map.tile_width, map.tile_height],
                tilesets: map.tilesets.clone(),
                layers,
                solid: solids,
                size: (!map.infinite).then_some([map.width as i32, map.height as i32]),
            }),
            chunks,
            version,
            edited: false,
        })
    }

    /// The size of a tile in pixels.
    pub fn tile_size(&self) -> [u32; 2] {
        self.info.tile_size
    }
    /// How many tiles wide and high the map is, unless it has no end.
    pub fn size(&self) -> Option<[i32; 2]> {
        self.info.size
    }
    pub fn tilesets(&self) -> &[Tileset] {
        &self.info.tilesets
    }
    /// The layers, the furthest back first.
    pub fn layers(&self) -> &[GridLayer] {
        &self.info.layers
    }
    /// The number of the layer called `name`.
    pub fn layer(&self, name: &str) -> Option<usize> {
        self.info.layers.iter().position(|l| l.name == name)
    }
    /// The chunks of a layer that have tiles, by chunk position.
    pub fn chunks(&self, layer: usize) -> impl Iterator<Item = ((i32, i32), &Arc<GridChunk>)> {
        self.chunks
            .get(layer)
            .into_iter()
            .flat_map(|c| c.iter().map(|(k, c)| (*k, c)))
    }
    /// Changes whenever a tile does.
    pub fn version(&self) -> u64 {
        self.version
    }
    /// Whether a tile was changed since the map was loaded.
    pub fn edited(&self) -> bool {
        self.edited
    }

    /// The tile there, as a GID with its flip bits; 0 for none.
    pub fn tile(&self, layer: usize, x: i32, y: i32) -> u32 {
        let (at, cell) = split(x, y);
        self.chunks
            .get(layer)
            .and_then(|c| c.get(&at))
            .map_or(0, |c| c.cells[cell])
    }

    /// Changes one tile (`gid` 0 takes it away) and says whether it was
    /// different before.
    pub fn set_tile(&mut self, layer: usize, x: i32, y: i32, gid: u32) -> Result<bool> {
        let info = self
            .info
            .layers
            .get(layer)
            .ok_or_else(|| error("layer", "the map has no such layer"))?;
        if info.objects.is_some() {
            return Err(error(
                "layer",
                format!("{} has objects, not tiles", info.name),
            ));
        }
        if self
            .info
            .size
            .is_some_and(|[w, h]| x < 0 || y < 0 || x >= w || y >= h)
        {
            return Err(error("bounds", format!("{x}, {y} is outside the map")));
        }
        let number = gid & GID_MASK;
        if number != 0 && self.resolve(gid).is_none() {
            return Err(error("tile", format!("the map has no tile {number}")));
        }
        if gid & TRANSPOSE != 0 && self.info.tile_size[0] != self.info.tile_size[1] {
            return Err(error("tile", "only square tiles can be turned"));
        }
        let gid = if number == 0 { 0 } else { gid };
        if self.tile(layer, x, y) == gid {
            return Ok(false);
        }
        let (at, cell) = split(x, y);
        let chunks = Arc::make_mut(&mut self.chunks[layer]);
        let chunk = chunks.entry(at).or_insert_with(|| Arc::new(empty()));
        let chunk = Arc::make_mut(chunk);
        let old = std::mem::replace(&mut chunk.cells[cell], gid);
        chunk.filled = chunk.filled + u32::from(gid != 0) - u32::from(old != 0);
        self.version += 1;
        self.edited = true;
        chunk.version = self.version;
        if chunk.filled == 0 {
            chunks.remove(&at);
        }
        Ok(true)
    }

    /// What it takes to make this grid out of `before`, a grid of the same
    /// map. Quick when `before` is what this one was cloned from.
    pub fn changes_since(&self, before: &Grid) -> GridChanges {
        let mut out = GridChanges::default();
        for (number, layer) in self.info.layers.iter().enumerate() {
            let (Some(now), Some(old)) = (self.chunks.get(number), before.chunks.get(number))
            else {
                continue;
            };
            if Arc::ptr_eq(now, old) {
                continue;
            }
            let mut runs: Vec<Run> = Vec::new();
            let none = [0; CELLS];
            let mut places: Vec<_> = now.keys().chain(old.keys()).collect();
            places.sort_unstable();
            places.dedup();
            for at in places {
                let (a, b) = (now.get(at), old.get(at));
                if matches!((a, b), (Some(a), Some(b)) if Arc::ptr_eq(a, b)) {
                    continue;
                }
                let [a, b] = [a, b].map(|c| c.map_or(&none, |c| &*c.cells));
                for (i, (new, was)) in a.iter().zip(b).enumerate() {
                    if new == was {
                        continue;
                    }
                    let i = i as i32;
                    let x = at.0 * CHUNK_SIZE + i % CHUNK_SIZE;
                    let y = at.1 * CHUNK_SIZE + i / CHUNK_SIZE;
                    match runs.last_mut() {
                        Some(run) if run.1 == y && run.0 + run.2 == x && run.3 == *new => {
                            run.2 += 1;
                        }
                        _ => runs.push((x, y, 1, *new)),
                    }
                }
            }
            if !runs.is_empty() {
                out.layers.insert(layer.name.clone(), runs);
            }
        }
        out
    }

    /// Makes changes from [`changes_since`](Self::changes_since). What has
    /// no place in the map any more is left out; returns how many tiles that
    /// were.
    pub fn apply_changes(&mut self, changes: &GridChanges) -> usize {
        let mut lost = 0;
        for (name, runs) in &changes.layers {
            let layer = self.layer(name);
            for &(x, y, count, gid) in runs {
                for i in 0..count.max(0) {
                    let place = layer.zip(x.checked_add(i));
                    let set = place.map(|(layer, x)| self.set_tile(layer, x, y, gid));
                    if !matches!(set, Some(Ok(_))) {
                        lost += 1;
                    }
                }
            }
        }
        lost
    }

    /// The tileset and the tile in it that a GID means.
    pub fn resolve(&self, gid: u32) -> Option<(usize, u32)> {
        let gid = gid & GID_MASK;
        let sets = &self.info.tilesets;
        let set = sets
            .partition_point(|s| s.first_gid <= gid)
            .checked_sub(1)?;
        let tile = gid - sets[set].first_gid;
        (tile < sets[set].tile_count).then_some((set, tile))
    }

    /// The tile's own property, such as the damage it does.
    pub fn property(&self, gid: u32, name: &str) -> Option<&serde_json::Value> {
        let (set, tile) = self.resolve(gid)?;
        property(&self.info.tilesets[set].tiles.get(&tile)?.properties, name)
    }

    /// Whether a tile is solid in a layer.
    pub fn solid(&self, layer: usize, gid: u32) -> bool {
        let number = (gid & GID_MASK) as usize;
        number != 0
            && (self.info.layers.get(layer).is_some_and(|l| l.solid)
                || self.info.solid.get(number) == Some(&true))
    }

    /// Whether any layer has a solid tile there.
    pub fn is_solid(&self, x: i32, y: i32) -> bool {
        (0..self.chunks.len()).any(|l| self.solid(l, self.tile(l, x, y)))
    }

    /// The solid places in a chunk's area, over all layers, row by row.
    pub fn solid_in_chunk(&self, at: (i32, i32)) -> Vec<bool> {
        let mut all = vec![false; CELLS];
        for (layer, chunks) in self.chunks.iter().enumerate() {
            let Some(chunk) = chunks.get(&at) else {
                continue;
            };
            for (solid, gid) in all.iter_mut().zip(&chunk.cells[..]) {
                *solid |= self.solid(layer, *gid);
            }
        }
        all
    }

    /// Whether there are no tiles at all.
    pub fn is_empty(&self) -> bool {
        self.chunks.iter().all(|c| c.is_empty())
    }

    /// The tile an animated tile shows `elapsed_ms` after the start.
    pub fn frame(&self, set: usize, tile: u32, elapsed_ms: u64) -> u32 {
        let info = self.info.tilesets.get(set).and_then(|s| s.tiles.get(&tile));
        let frames = info.map_or(&[][..], |t| &t.animation);
        let total: u64 = frames.iter().map(|f| u64::from(f.duration_ms)).sum();
        if total == 0 {
            return tile;
        }
        let mut left = elapsed_ms % total;
        for f in frames {
            match left.checked_sub(u64::from(f.duration_ms)) {
                Some(rest) => left = rest,
                None => return f.tile_id,
            }
        }
        tile
    }

    /// Puts the tiles as they are now into `map`, the document this grid
    /// was made from, to write it to a file.
    pub fn write_to(&self, map: &mut Map) -> Result<()> {
        let same = map.layers.len() == self.info.layers.len()
            && map
                .layers
                .iter()
                .zip(&self.info.layers)
                .all(|(a, b)| a.id == b.id);
        if !same {
            return Err(error("layer", "the map has other layers than the grid"));
        }
        for (layer, chunks) in map.layers.iter_mut().zip(&self.chunks) {
            let LayerContent::Tiles { chunks: out } = &mut layer.content else {
                continue;
            };
            *out = chunks
                .iter()
                .map(|(&(cx, cy), c)| {
                    let (x, y) = (cx * CHUNK_SIZE, cy * CHUNK_SIZE);
                    let [w, h] = match self.info.size {
                        Some([w, h]) => [(w - x).min(CHUNK_SIZE), (h - y).min(CHUNK_SIZE)],
                        None => [CHUNK_SIZE; 2],
                    };
                    let row = |r: i32| -> Range<usize> {
                        let start = (r * CHUNK_SIZE) as usize;
                        start..start + w as usize
                    };
                    Chunk {
                        x,
                        y,
                        width: w as u32,
                        height: h as u32,
                        cells: (0..h).flat_map(|r| &c.cells[row(r)]).copied().collect(),
                    }
                })
                .collect();
        }
        map.validate()
    }
}

fn empty() -> GridChunk {
    GridChunk {
        cells: Box::new([0; CELLS]),
        filled: 0,
        version: 0,
    }
}
