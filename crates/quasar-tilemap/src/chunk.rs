//! One chunk of a world too big to keep in memory: what a world generator
//! fills in, and what is saved.
use crate::grid::{CELLS, CHUNK_SIZE, GridChunk, Info, empty, split};
use crate::*;
use quasar_liquid::{FULL, Liquid};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::Arc;

/// [`CHUNK_SIZE`] by [`CHUNK_SIZE`] tiles of every layer of a [`Grid`]. X and
/// Y are those of the world, not counted from the chunk's corner.
#[derive(Clone, Debug)]
pub struct TileChunk {
    pub(crate) info: Arc<Info>,
    pub(crate) at: (i32, i32),
    pub(crate) layers: Vec<Option<Arc<GridChunk>>>,
    pub(crate) liquid: Option<Arc<LiquidChunk>>,
    pub(crate) problem: Option<String>,
}

/// A chunk in a file.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    /// The first GID of each tileset when it was saved, so that the tiles
    /// are still the right ones after the map got more of them.
    tilesets: BTreeMap<String, u32>,
    /// Each row as `count*gid` for tiles that are the same, left to right.
    layers: BTreeMap<String, Vec<String>>,
    /// How much of each liquid there is, in thousandths of a tile.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    liquids: BTreeMap<String, Vec<String>>,
}

impl TileChunk {
    /// The chunk's own position, in chunks.
    pub fn at(&self) -> (i32, i32) {
        self.at
    }

    /// Every place in the chunk, row by row from the top left. A place
    /// beyond the end of the world is left out.
    pub fn places(&self) -> impl Iterator<Item = (i32, i32)> + use<> {
        let (left, top) = (self.at.0 * CHUNK_SIZE, self.at.1 * CHUNK_SIZE);
        let size = self.info.size;
        (0..CHUNK_SIZE)
            .flat_map(move |y| (0..CHUNK_SIZE).map(move |x| (left + x, top + y)))
            .filter(move |&(x, y)| {
                size.is_none_or(|[w, h]| (0..w).contains(&x) && (0..h).contains(&y))
            })
    }

    /// How many tiles wide and high the world is, if it ends.
    pub fn world_size(&self) -> Option<[i32; 2]> {
        self.info.size
    }

    /// The number of the layer called `name`.
    pub fn layer(&self, name: &str) -> Option<usize> {
        self.info.layers.iter().position(|l| l.name == name)
    }

    /// The GID of a tile by its number in a tileset.
    pub fn gid(&self, tileset: &str, tile: u32) -> Option<u32> {
        let set = self.info.tilesets.iter().find(|s| s.name == tileset)?;
        (tile < set.tile_count).then_some(set.first_gid + tile)
    }

    /// The tile there, or 0 for none and for places in another chunk.
    pub fn tile(&self, layer: usize, x: i32, y: i32) -> u32 {
        let (at, cell) = split(x, y);
        match self.layers.get(layer) {
            Some(Some(chunk)) if at == self.at => chunk.cells[cell],
            _ => 0,
        }
    }

    /// Puts a tile there (0 takes it away). Places in another chunk are
    /// passed over, so a tree or a house can be drawn whole into every chunk
    /// it touches. What can't be, such as a layer that isn't there, is kept
    /// as the chunk's [`problem`](Self::problem).
    pub fn set(&mut self, layer: usize, x: i32, y: i32, gid: u32) {
        let (at, cell) = split(x, y);
        let outside = |[w, h]: [i32; 2]| x < 0 || y < 0 || x >= w || y >= h;
        if at != self.at || self.info.size.is_some_and(outside) {
            return;
        }
        let gid = if gid & GID_MASK == 0 { 0 } else { gid };
        let stands = self.info.kind_of(gid);
        if stands != 0 {
            self.set_liquid(x, y, Liquid::new(stands, FULL));
            return;
        }
        let wrong = match self.info.layers.get(layer) {
            None => Some(format!("the map has no layer {layer}")),
            Some(l) if l.objects.is_some() => Some(format!("{} has objects, not tiles", l.name)),
            _ if gid != 0 && resolve(&self.info.tilesets, gid).is_none() => {
                Some(format!("the map has no tile {}", gid & GID_MASK))
            }
            _ => None,
        };
        if let Some(wrong) = wrong {
            self.problem.get_or_insert(wrong);
            return;
        }
        let slot = &mut self.layers[layer];
        if gid == 0 && slot.is_none() {
            return;
        }
        let chunk = Arc::make_mut(slot.get_or_insert_with(|| Arc::new(empty())));
        let old = std::mem::replace(&mut chunk.cells[cell], gid);
        chunk.filled = chunk.filled + u32::from(gid != 0) - u32::from(old != 0);
    }

    /// A tile of a terrain in the map's rules.
    pub fn terrain(&self, name: &str) -> Option<u32> {
        self.info.rules.as_ref()?.terrain(name)
    }

    /// Lets the tiles pick their own edges and corners, if the map has rules
    /// for that. What is in other chunks is seen to when the chunk is put in
    /// a [`Grid`].
    pub fn join(&mut self) {
        let Some(rules) = self.info.rules.clone() else {
            return;
        };
        let places: Vec<_> = self.places().collect();
        let (size, own) = (self.info.size, self.at);
        for slot in &mut self.layers {
            let Some(chunk) = slot else { continue };
            let known = |x: i32, y: i32| {
                let outside = |[w, h]: [i32; 2]| x < 0 || y < 0 || x >= w || y >= h;
                let (at, cell) = split(x, y);
                (at == own && !size.is_some_and(outside)).then(|| chunk.cells[cell])
            };
            let picked: Vec<_> = places
                .iter()
                .filter_map(|&(x, y)| {
                    let gid = rules.pick(x, y, known)?;
                    (known(x, y) != Some(gid)).then_some((split(x, y).1, gid))
                })
                .collect();
            if !picked.is_empty() {
                let chunk = Arc::make_mut(chunk);
                for (cell, gid) in picked {
                    chunk.cells[cell] = gid;
                }
            }
        }
    }

    /// The first thing that went wrong in [`set`](Self::set).
    pub fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    /// Puts the tiles and the liquid that `map` has here over the chunk's own.
    pub fn lay_over(&mut self, map: &Grid) {
        let over = map.chunk(self.at);
        let places: Vec<_> = self.places().collect();
        for &(x, y) in &places {
            let liquid = over.liquid(x, y);
            if !liquid.is_none() {
                self.set_liquid(x, y, liquid);
            }
        }
        for (layer, over) in over.layers.into_iter().enumerate() {
            let Some(over) = over else { continue };
            for &(x, y) in &places {
                let gid = over.cells[split(x, y).1];
                if gid != 0 {
                    self.set(layer, x, y, gid);
                }
            }
        }
    }

    /// The chunk as readable JSON.
    pub fn to_json(&self) -> String {
        let layers = self.info.layers.iter().zip(&self.layers);
        let saved = Saved {
            tilesets: self
                .info
                .tilesets
                .iter()
                .map(|s| (s.name.clone(), s.first_gid))
                .collect(),
            layers: layers
                .filter_map(|(info, chunk)| {
                    let chunk = chunk.as_ref().filter(|c| c.filled > 0)?;
                    let rows = chunk.cells.chunks(CHUNK_SIZE as usize).map(pack).collect();
                    Some((info.name.clone(), rows))
                })
                .collect(),
            liquids: self.liquid_rows(),
        };
        let mut text = serde_json::to_string_pretty(&saved).expect("text and numbers");
        text.push('\n');
        text
    }

    /// Fills the chunk with what [`to_json`](Self::to_json) wrote. Layers
    /// and tilesets are found by name; tiles that the map no longer has are
    /// left out.
    pub fn read_json(&mut self, text: &str) -> Result<()> {
        let saved: Saved = serde_json::from_str(text).map_err(json_error)?;
        // From the last to the first, to find which one a GID was in.
        let mut sets: Vec<(u32, Option<&Tileset>)> = saved
            .tilesets
            .iter()
            .map(|(name, first)| {
                let set = self.info.tilesets.iter().find(|s| s.name == *name);
                (*first, set)
            })
            .collect();
        sets.sort_by_key(|(first, _)| std::cmp::Reverse(*first));
        let renumber = |gid: u32| {
            let number = gid & GID_MASK;
            let (first, set) = sets.iter().find(|(first, _)| *first <= number)?;
            let set = (*set)?;
            let tile = number - first;
            (tile < set.tile_count).then(|| (gid & !GID_MASK) | (set.first_gid + tile))
        };
        let mut layers = vec![None; self.info.layers.len()];
        for (name, rows) in &saved.layers {
            let mut chunk = empty();
            if rows.len() != CHUNK_SIZE as usize {
                return Err(error("chunk", format!("{name} needs {CHUNK_SIZE} rows")));
            }
            for (row, cells) in rows.iter().zip(chunk.cells.chunks_mut(CHUNK_SIZE as usize)) {
                unpack(row, cells).ok_or_else(|| {
                    error("chunk", format!("{name} has a row that is wrong: {row}"))
                })?;
            }
            for cell in &mut chunk.cells[..] {
                if *cell != 0 {
                    *cell = renumber(*cell).unwrap_or(0);
                    chunk.filled += u32::from(*cell != 0);
                }
            }
            let own = self.info.layers.iter().position(|l| l.name == *name);
            if let Some(own) = own.filter(|&l| self.info.layers[l].objects.is_none()) {
                layers[own] = Some(Arc::new(chunk));
            }
        }
        self.layers = layers;
        self.read_liquids(&saved.liquids)
    }

    /// Whether no layer has a tile here, and there is no liquid.
    pub fn is_empty(&self) -> bool {
        self.liquid.is_none() && self.layers.iter().flatten().all(|c| c.filled == 0)
    }

    /// About how much memory it takes.
    pub fn bytes(&self) -> usize {
        self.layers.iter().flatten().count() * CELLS * size_of::<u32>()
            + self.liquid.iter().count() * CELLS * size_of::<Liquid>()
    }
}

/// The tileset and the tile in it that a GID means.
pub(crate) fn resolve(sets: &[Tileset], gid: u32) -> Option<(usize, u32)> {
    let gid = gid & GID_MASK;
    let set = sets
        .partition_point(|s| s.first_gid <= gid)
        .checked_sub(1)?;
    let tile = gid - sets[set].first_gid;
    (tile < sets[set].tile_count).then_some((set, tile))
}

pub(crate) fn pack(row: &[u32]) -> String {
    let runs = row.chunk_by(|a, b| a == b).map(|run| match run.len() {
        1 => run[0].to_string(),
        n => format!("{n}*{}", run[0]),
    });
    runs.collect::<Vec<_>>().join(" ")
}

pub(crate) fn unpack(row: &str, cells: &mut [u32]) -> Option<()> {
    let mut left = cells;
    for run in row.split_whitespace() {
        let (n, gid) = match run.split_once('*') {
            Some((n, gid)) => (n.parse().ok()?, gid),
            None => (1, run),
        };
        let (now, rest) = left.split_at_mut_checked(n)?;
        now.fill(gid.parse().ok()?);
        left = rest;
    }
    left.is_empty().then_some(())
}
