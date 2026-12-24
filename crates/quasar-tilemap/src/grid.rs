//! A tile map to play on: its tiles in square chunks that are cheap to
//! change, share and look at one by one.
//!
//! A [`Map`] is the document. A [`Grid`] is for a game that draws the map,
//! collides with it and changes it while playing. Cloning one is cheap: copies share chunks until
//! one of them is changed, so a renderer can hold on to last frame's.
use crate::liquid::LiquidChunks;
use crate::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::sync::Arc;

/// The tile property for what can be stood on but is no obstacle from below.
pub const PLATFORM: &str = "platform";
/// The tile property for ladders and ropes.
pub const CLIMB: &str = "climb";

/// Tiles along each side of a chunk.
pub const CHUNK_SIZE: i32 = 32;
pub(crate) const CELLS: usize = (CHUNK_SIZE * CHUNK_SIZE) as usize;

/// `CHUNK_SIZE` by `CHUNK_SIZE` tiles of one layer.
#[derive(Clone, Debug)]
pub struct GridChunk {
    pub(crate) cells: Box<[u32; CELLS]>,
    pub(crate) filled: u32,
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
    /// Light passes every tile in it, daylight too: a painted sky, a fence.
    pub see_through: bool,
    /// What is in it, if it has objects instead of tiles.
    pub objects: Option<Vec<Object>>,
}

/// What does not change while playing.
#[derive(Clone, Debug)]
pub(crate) struct Info {
    pub(crate) tile_size: [u32; 2],
    pub(crate) tilesets: Vec<Tileset>,
    pub(crate) layers: Vec<GridLayer>,
    /// By GID.
    pub(crate) solid: Vec<bool>,
    /// By GID: can be stood on, but not bumped into from below.
    pub(crate) platform: Vec<bool>,
    /// By GID: a ladder or a rope.
    pub(crate) climb: Vec<bool>,
    /// The end of the coordinates that may be edited, if the map ends.
    pub(crate) size: Option<[i32; 2]>,
    pub(crate) rules: Option<Autotile>,
    pub(crate) liquids: Option<crate::liquid::Kinds>,
}

impl Info {
    /// Whether a tile is solid in a layer.
    pub(crate) fn is_solid(&self, layer: usize, gid: u32) -> bool {
        let number = (gid & GID_MASK) as usize;
        number != 0
            && (self.layers.get(layer).is_some_and(|l| l.solid)
                || self.solid.get(number) == Some(&true))
    }
}

/// `x`, `y`, how many tiles to the right, and what they are now.
type Run = (i32, i32, i32, u32);

/// The tiles that differ between two [`Grid`]s of one map: what was dug and
/// built, and where liquid went. It goes in a save as readable text, with a
/// line of tiles in each entry.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GridChanges {
    layers: BTreeMap<String, Vec<Run>>,
    /// The chunks whose liquid differs, by place, with all of it as it is
    /// now: rows for each liquid.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) liquids: BTreeMap<String, BTreeMap<String, Vec<String>>>,
}

impl GridChanges {
    pub fn is_empty(&self) -> bool {
        self.layers.is_empty() && self.liquids.is_empty()
    }
}

pub(crate) type Chunks = BTreeMap<(i32, i32), Arc<GridChunk>>;

/// The tiles of a map, by layer and position. X grows to the right and Y
/// down, as in the map file.
#[derive(Clone, Debug)]
pub struct Grid {
    pub(crate) info: Arc<Info>,
    pub(crate) chunks: Vec<Arc<Chunks>>,
    pub(crate) liquids: Arc<LiquidChunks>,
    version: u64,
    pub(crate) liquid_version: u64,
    pub(crate) edited: bool,
    /// The chunk places that are there, if the grid is only part of a world.
    pub(crate) loaded: Option<Arc<BTreeSet<(i32, i32)>>>,
    /// Chunk places changed since [`Self::take_changed`].
    pub(crate) changed: Arc<BTreeSet<(i32, i32)>>,
}

fn truth(properties: &[Property], name: &str) -> Option<bool> {
    property(properties, name).and_then(serde_json::Value::as_bool)
}

fn unique<'a>(what: &str, names: impl Iterator<Item = &'a String>) -> Result<()> {
    let mut seen = BTreeSet::new();
    for name in names {
        if !seen.insert(name) {
            let why = format!("two {what} are called '{name}'; each needs a name of its own");
            return Err(error("name", why));
        }
    }
    Ok(())
}

/// The chunk a tile is in, and its place there.
pub(crate) fn split(x: i32, y: i32) -> ((i32, i32), usize) {
    let at = (x.div_euclid(CHUNK_SIZE), y.div_euclid(CHUNK_SIZE));
    let cell = y.rem_euclid(CHUNK_SIZE) * CHUNK_SIZE + x.rem_euclid(CHUNK_SIZE);
    (at, cell as usize)
}

impl Grid {
    /// The grid of `map`. Tiles and layers whose boolean property `solid`
    /// is true count as solid. Tilesets need different names, and so do layers
    /// with tiles.
    pub fn new(map: &Map, solid: &str) -> Result<Self> {
        map.validate()?;
        // Saves find layers and tilesets by name.
        let tiles = |l: &&Layer| matches!(l.content, LayerContent::Tiles { .. });
        unique("layers", map.layers.iter().filter(tiles).map(|l| &l.name))?;
        unique("tilesets", map.tilesets.iter().map(|s| &s.name))?;
        let end = map
            .tilesets
            .last()
            .map_or(1, |s| s.first_gid + s.tile_count);
        let mut solids = vec![false; end as usize];
        let mut platform = vec![false; end as usize];
        let mut climb = vec![false; end as usize];
        for set in &map.tilesets {
            for (id, tile) in &set.tiles {
                let gid = (set.first_gid + id) as usize;
                let has = |name| truth(&tile.properties, name) == Some(true);
                solids[gid] = has(solid);
                platform[gid] = has(PLATFORM);
                climb[gid] = has(CLIMB);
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
                see_through: truth(&layer.properties, "see_through") == Some(true),
                objects,
            });
        }
        Ok(Self {
            info: Arc::new(Info {
                tile_size: [map.tile_width, map.tile_height],
                tilesets: map.tilesets.clone(),
                layers,
                solid: solids,
                platform,
                climb,
                size: (!map.infinite).then_some([map.width as i32, map.height as i32]),
                rules: None,
                liquids: None,
            }),
            chunks,
            liquids: Arc::default(),
            version,
            liquid_version: 0,
            edited: false,
            loaded: None,
            changed: Arc::default(),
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
    /// The tiles of the chunk at a chunk position, row by row, if it has any
    /// in that layer.
    pub fn chunk_tiles(&self, layer: usize, at: (i32, i32)) -> Option<&[u32]> {
        Some(self.chunks.get(layer)?.get(&at)?.cells())
    }
    /// Changes whenever a tile does.
    pub fn version(&self) -> u64 {
        self.version
    }
    /// Whether it still is what `other` is a copy of, with no tile changed
    /// on either side. Liquid doesn't count.
    pub fn same(&self, other: &Self) -> bool {
        let chunks = self.chunks.iter().zip(&other.chunks);
        Arc::ptr_eq(&self.info, &other.info) && chunks.into_iter().all(|(a, b)| Arc::ptr_eq(a, b))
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
    /// different before. A tile that stands for a liquid fills the place
    /// with it.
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
        let (at, cell) = split(x, y);
        if self.loaded.as_ref().is_some_and(|l| !l.contains(&at)) {
            return Err(error("loaded", format!("{x}, {y} is not loaded")));
        }
        let number = gid & GID_MASK;
        if number != 0 && self.resolve(gid).is_none() {
            return Err(error("tile", format!("the map has no tile {number}")));
        }
        if gid & TRANSPOSE != 0 && self.info.tile_size[0] != self.info.tile_size[1] {
            return Err(error("tile", "only square tiles can be turned"));
        }
        let liquid = self.info.kind_of(gid);
        if liquid != 0 {
            let was_there = self.set_tile(layer, x, y, 0)?;
            return Ok(self.pour(x, y, liquid)? || was_there);
        }
        let gid = if number == 0 { 0 } else { gid };
        let old = self.tile(layer, x, y);
        let rules = self.info.rules.clone();
        if old == gid || rules.as_ref().is_some_and(|r| r.alike(old, gid)) {
            return Ok(false);
        }
        self.put(layer, at, cell, gid);
        if rules.is_some() {
            self.join(layer, crate::rules::around(x, y));
        }
        self.edited = true;
        if !self.changed.contains(&at) {
            Arc::make_mut(&mut self.changed).insert(at);
        }
        Ok(true)
    }

    pub(crate) fn put(&mut self, layer: usize, at: (i32, i32), cell: usize, gid: u32) {
        let chunks = Arc::make_mut(&mut self.chunks[layer]);
        let chunk = chunks.entry(at).or_insert_with(|| Arc::new(empty()));
        let chunk = Arc::make_mut(chunk);
        let old = std::mem::replace(&mut chunk.cells[cell], gid);
        chunk.filled = chunk.filled + u32::from(gid != 0) - u32::from(old != 0);
        self.version += 1;
        chunk.version = self.version;
        if chunk.filled == 0 {
            chunks.remove(&at);
        }
    }

    /// Lets the tiles at some places pick how they look.
    fn join(&mut self, layer: usize, places: impl Iterator<Item = (i32, i32)>) {
        let Some(rules) = self.info.rules.clone() else {
            return;
        };
        for (x, y) in places {
            let Some(old) = self.known(layer, x, y).filter(|old| *old != 0) else {
                continue;
            };
            let gid = rules.pick(x, y, |x, y| self.known(layer, x, y));
            if let Some(gid) = gid.filter(|gid| *gid != old) {
                let (at, cell) = split(x, y);
                self.put(layer, at, cell, gid);
            }
        }
    }

    /// The tile there, or `None` outside the map and what is loaded of it.
    fn known(&self, layer: usize, x: i32, y: i32) -> Option<u32> {
        let outside = |[w, h]: [i32; 2]| x < 0 || y < 0 || x >= w || y >= h;
        if self.info.size.is_some_and(outside) || !self.is_loaded(x, y) {
            return None;
        }
        Some(self.tile(layer, x, y))
    }

    /// The same grid with tiles that pick their own edges and corners, now
    /// and whenever something beside them changes.
    pub fn with_rules(mut self, rules: Autotile) -> Self {
        self.info = Arc::new(Info {
            rules: Some(rules),
            ..Info::clone(&self.info)
        });
        for layer in 0..self.chunks.len() {
            let all: Vec<_> = self.chunks[layer].keys().copied().collect();
            for (cx, cy) in all {
                let places = (0..CHUNK_SIZE * CHUNK_SIZE).map(|i| {
                    let (x, y) = (i % CHUNK_SIZE, i / CHUNK_SIZE);
                    (cx * CHUNK_SIZE + x, cy * CHUNK_SIZE + y)
                });
                self.join(layer, places);
            }
        }
        self
    }

    /// The rules it was given.
    pub fn rules(&self) -> Option<&Autotile> {
        self.info.rules.as_ref()
    }

    /// A tile of a terrain in the [rules](Self::rules), for
    /// [`set_tile`](Self::set_tile).
    pub fn terrain(&self, name: &str) -> Option<u32> {
        self.rules()?.terrain(name)
    }

    /// An empty grid with this one's layers and tilesets, to put the
    /// [`TileChunk`]s of a big world in as they are needed. `size` is how
    /// many tiles wide and high that world is, if it ends.
    pub fn open(&self, size: Option<[i32; 2]>) -> Self {
        Self {
            info: Arc::new(Info {
                size,
                ..Info::clone(&self.info)
            }),
            chunks: vec![Arc::default(); self.chunks.len()],
            liquids: Arc::default(),
            version: self.version,
            liquid_version: self.liquid_version,
            edited: false,
            loaded: Some(Arc::default()),
            changed: Arc::default(),
        }
    }

    /// Whether the grid holds only the chunks put in it.
    pub fn is_open(&self) -> bool {
        self.loaded.is_some()
    }

    /// Whether the chunk that a tile is in is there. Always true for a whole
    /// map.
    pub fn is_loaded(&self, x: i32, y: i32) -> bool {
        self.has_chunk(split(x, y).0)
    }

    /// As [`is_loaded`](Self::is_loaded), by the chunk's position.
    pub fn has_chunk(&self, at: (i32, i32)) -> bool {
        self.loaded.as_ref().is_none_or(|l| l.contains(&at))
    }

    /// The positions of the chunks in an [open](Self::open) grid.
    pub fn loaded(&self) -> impl Iterator<Item = (i32, i32)> {
        self.loaded.iter().flat_map(|l| l.iter().copied())
    }

    /// The tiles of all layers in one chunk's area. Cheap: it shares them.
    pub fn chunk(&self, at: (i32, i32)) -> TileChunk {
        TileChunk {
            info: self.info.clone(),
            at,
            layers: self.chunks.iter().map(|c| c.get(&at).cloned()).collect(),
            liquid: self.liquids.get(&at).cloned(),
            problem: None,
        }
    }

    /// Puts a chunk in, instead of what is there. It has to be one of this
    /// grid or of the one it was [opened](Self::open) from.
    pub fn insert_chunk(&mut self, chunk: TileChunk) {
        let at = chunk.at;
        for (own, new) in self.chunks.iter_mut().zip(chunk.layers) {
            match new.filter(|c| c.filled > 0) {
                Some(mut new) => {
                    self.version += 1;
                    Arc::make_mut(&mut new).version = self.version;
                    Arc::make_mut(own).insert(at, new);
                }
                None if own.contains_key(&at) => {
                    self.version += 1;
                    Arc::make_mut(own).remove(&at);
                }
                None => {}
            }
        }
        self.insert_liquid(at, chunk.liquid);
        if let Some(loaded) = &mut self.loaded {
            Arc::make_mut(loaded).insert(at);
        }
        if self.info.rules.is_some() {
            // The rows and columns on both sides of its edges.
            let (left, top) = (at.0 * CHUNK_SIZE, at.1 * CHUNK_SIZE);
            let ends = [-1, 0, CHUNK_SIZE - 1, CHUNK_SIZE];
            let rows = ends.map(|y| (-1..=CHUNK_SIZE).map(move |x| (left + x, top + y)));
            let columns = ends.map(|x| (1..CHUNK_SIZE - 1).map(move |y| (left + x, top + y)));
            let seam: Vec<_> = (rows.into_iter().flatten())
                .chain(columns.into_iter().flatten())
                .collect();
            for layer in 0..self.chunks.len() {
                self.join(layer, seam.iter().copied());
            }
        }
    }

    /// Takes a chunk out of an [open](Self::open) grid.
    pub fn remove_chunk(&mut self, at: (i32, i32)) -> Option<TileChunk> {
        let loaded = self.loaded.as_mut().filter(|l| l.contains(&at))?;
        Arc::make_mut(loaded).remove(&at);
        let chunk = self.chunk(at);
        self.insert_liquid(at, None);
        for own in &mut self.chunks {
            if own.contains_key(&at) {
                self.version += 1;
                Arc::make_mut(own).remove(&at);
            }
        }
        Some(chunk)
    }

    /// The chunk positions where a tile or liquid changed since this was last asked, for saving.
    pub fn take_changed(&mut self) -> BTreeSet<(i32, i32)> {
        Arc::unwrap_or_clone(std::mem::take(&mut self.changed))
    }

    /// Whether [`take_changed`](Self::take_changed) has something.
    pub fn has_changed(&self) -> bool {
        !self.changed.is_empty()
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
        out.liquids = self.liquids_since(before);
        out
    }

    /// Makes changes from [`changes_since`](Self::changes_since). What has
    /// no place in the map any more is left out; returns how many tiles and
    /// chunks of liquid that were.
    pub fn apply_changes(&mut self, changes: &GridChanges) -> usize {
        let mut lost = 0;
        for (name, runs) in &changes.layers {
            let layer = self.layer(name);
            for &(x, y, count, gid) in runs {
                // A run never goes on into the next chunk.
                if !(1..=CHUNK_SIZE).contains(&count) {
                    lost += count.max(0) as usize;
                    continue;
                }
                for i in 0..count {
                    let place = layer.zip(x.checked_add(i));
                    let set = place.map(|(layer, x)| self.set_tile(layer, x, y, gid));
                    if !matches!(set, Some(Ok(_))) {
                        lost += 1;
                    }
                }
            }
        }
        lost + self.put_liquids(&changes.liquids)
    }

    /// The tileset and the tile in it that a GID means.
    pub fn resolve(&self, gid: u32) -> Option<(usize, u32)> {
        crate::chunk::resolve(&self.info.tilesets, gid)
    }

    /// The tile's own property, such as the damage it does.
    pub fn property(&self, gid: u32, name: &str) -> Option<&serde_json::Value> {
        let (set, tile) = self.resolve(gid)?;
        property(&self.info.tilesets[set].tiles.get(&tile)?.properties, name)
    }

    /// Whether a tile is solid in a layer.
    pub fn solid(&self, layer: usize, gid: u32) -> bool {
        self.info.is_solid(layer, gid)
    }

    /// Whether it has layers or kinds of tiles that are solid.
    pub fn has_solid(&self) -> bool {
        self.info.layers.iter().any(|l| l.solid) || self.info.solid.contains(&true)
    }

    /// Whether any layer has a solid tile there.
    pub fn is_solid(&self, x: i32, y: i32) -> bool {
        (0..self.chunks.len()).any(|l| self.solid(l, self.tile(l, x, y)))
    }

    /// Whether there is something to stand on that can be jumped through from
    /// below: a tile with the property `platform`, or the top of a ladder.
    pub fn is_platform(&self, x: i32, y: i32) -> bool {
        self.any(&self.info.platform, x, y)
            || (self.is_climbable(x, y) && !self.is_climbable(x, y - 1) && !self.is_solid(x, y - 1))
    }

    /// Whether there is something to climb: a tile with the property `climb`.
    pub fn is_climbable(&self, x: i32, y: i32) -> bool {
        self.any(&self.info.climb, x, y)
    }

    fn any(&self, kind: &[bool], x: i32, y: i32) -> bool {
        (0..self.chunks.len()).any(|l| kind[(self.tile(l, x, y) & GID_MASK) as usize])
    }

    /// The [platforms](Self::is_platform) in a chunk's area as rows: the
    /// place of the first tile and how many there are.
    ///
    /// The top row also depends on the chunk above, where a ladder may go on.
    pub fn platforms_in_chunk(&self, at: (i32, i32)) -> Vec<(i32, i32, i32)> {
        let mut out: Vec<(i32, i32, i32)> = Vec::new();
        let any = self.info.platform.contains(&true) || self.info.climb.contains(&true);
        if !any || !self.has_tiles(at) {
            return out;
        }
        let (left, top) = (at.0 * CHUNK_SIZE, at.1 * CHUNK_SIZE);
        for i in 0..CHUNK_SIZE * CHUNK_SIZE {
            let (x, y) = (left + i % CHUNK_SIZE, top + i / CHUNK_SIZE);
            if !self.is_platform(x, y) || self.is_solid(x, y) {
                continue;
            }
            match out.last_mut() {
                Some((from, row, count)) if *row == y && *from + *count == x => *count += 1,
                _ => out.push((x, y, 1)),
            }
        }
        out
    }

    /// The [ladders](Self::is_climbable) in a chunk's area as columns: the
    /// place of the topmost tile and how many there are.
    pub fn ladders_in_chunk(&self, at: (i32, i32)) -> Vec<(i32, i32, i32)> {
        let mut out: Vec<(i32, i32, i32)> = Vec::new();
        if !self.info.climb.contains(&true) || !self.has_tiles(at) {
            return out;
        }
        let (left, top) = (at.0 * CHUNK_SIZE, at.1 * CHUNK_SIZE);
        for i in 0..CHUNK_SIZE * CHUNK_SIZE {
            let (x, y) = (left + i / CHUNK_SIZE, top + i % CHUNK_SIZE);
            if !self.is_climbable(x, y) {
                continue;
            }
            match out.last_mut() {
                Some((column, from, count)) if *column == x && *from + *count == y => *count += 1,
                _ => out.push((x, y, 1)),
            }
        }
        out
    }

    fn has_tiles(&self, at: (i32, i32)) -> bool {
        self.chunks.iter().any(|c| c.contains_key(&at))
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
    /// was made from, to write it to a file. Liquid is left out.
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

pub(crate) fn empty() -> GridChunk {
    GridChunk {
        cells: Box::new([0; CELLS]),
        filled: 0,
        version: 0,
    }
}
