//! Liquid in the tiles of a map: water, lava, honey.
//!
//! A map names its kinds of liquid in the property `liquids`: a readable
//! JSON file beside it, see [`LiquidRules`]. A tile with the property
//! `liquid`, such as `"water"`, stands for a cell full of it, so lakes can be
//! painted like any tile.
use crate::chunk::{pack, unpack};
use crate::grid::{CELLS, CHUNK_SIZE, Grid, Info, split};
use crate::*;
use quasar_liquid::{FULL, Liquid, LiquidRules, LiquidSpace, Liquids};
use std::collections::BTreeMap;
use std::sync::Arc;

/// The map property with the path of its liquids.
pub const LIQUIDS: &str = "liquids";

/// The liquid in [`CHUNK_SIZE`] by [`CHUNK_SIZE`] places.
#[derive(Clone, Debug)]
pub struct LiquidChunk {
    cells: Box<[Liquid; CELLS]>,
    wet: u32,
    version: u64,
}

impl LiquidChunk {
    pub(crate) const BYTES: usize = CELLS * size_of::<Liquid>();

    /// Row by row from the top left.
    pub fn cells(&self) -> &[Liquid] {
        &self.cells[..]
    }
    /// Changes whenever some of it moves.
    pub fn version(&self) -> u64 {
        self.version
    }

    fn empty() -> Self {
        Self {
            cells: Box::new([Liquid::NONE; CELLS]),
            wet: 0,
            version: 0,
        }
    }

    fn put(&mut self, cell: usize, liquid: Liquid) {
        let old = std::mem::replace(&mut self.cells[cell], liquid);
        self.wet = self.wet + u32::from(!liquid.is_none()) - u32::from(!old.is_none());
    }
}

pub(crate) type LiquidChunks = BTreeMap<(i32, i32), Arc<LiquidChunk>>;

/// The liquids that a map has.
#[derive(Clone, Debug)]
pub(crate) struct Kinds {
    pub rules: Arc<LiquidRules>,
    /// By GID: the liquid that a tile stands for, or 0.
    stands: Vec<u8>,
}

fn liquids_of(map: &Map, root: &AssetRoot) -> Result<Option<LiquidRules>> {
    let Some(path) = property(&map.properties, LIQUIDS) else {
        return Ok(None);
    };
    let path = path
        .as_str()
        .ok_or_else(|| error("liquids", "the property liquids is not a path"))?;
    if path.is_empty() {
        return Ok(None);
    }
    let wrong = |e: String| error("liquids", format!("{path}: {e}"));
    let text = root.read_text(path)?;
    LiquidRules::parse(&text)
        .map(Some)
        .map_err(|e| wrong(e.to_string()))
}

impl Info {
    pub(crate) fn kind_of(&self, gid: u32) -> u8 {
        let number = (gid & GID_MASK) as usize;
        let kinds = self.liquids.as_ref();
        kinds.map_or(0, |k| k.stands.get(number).copied().unwrap_or(0))
    }
}

impl Grid {
    /// The same grid with the liquids that `map` names, if it does; their
    /// file is in `root`.
    pub fn with_liquids_of(self, map: &Map, root: &AssetRoot) -> Result<Self> {
        match liquids_of(map, root)? {
            Some(rules) => self.with_liquids(rules),
            None => Ok(self),
        }
    }

    /// The same grid with liquids. Tiles that stand for one become it.
    pub fn with_liquids(mut self, rules: LiquidRules) -> Result<Self> {
        let end = self.info.tilesets.last();
        let mut stands = vec![0; end.map_or(1, |s| s.first_gid + s.tile_count) as usize];
        for set in &self.info.tilesets {
            for (id, tile) in &set.tiles {
                let Some(name) = property(&tile.properties, "liquid") else {
                    continue;
                };
                let kind = name.as_str().and_then(|name| rules.number(name));
                stands[(set.first_gid + id) as usize] = kind.ok_or_else(|| {
                    let what = format!("tile {id} of {}: there is no liquid {name}", set.name);
                    error("liquids", what)
                })?;
            }
        }
        self.info = Arc::new(Info {
            liquids: Some(Kinds {
                rules: Arc::new(rules),
                stands,
            }),
            ..Info::clone(&self.info)
        });
        let mut found = Vec::new();
        for (layer, chunks) in self.chunks.iter().enumerate() {
            for (&(cx, cy), chunk) in chunks.iter() {
                for (i, gid) in chunk.cells.iter().enumerate() {
                    let kind = self.info.kind_of(*gid);
                    if kind != 0 {
                        let (x, y) = (i as i32 % CHUNK_SIZE, i as i32 / CHUNK_SIZE);
                        found.push((layer, cx * CHUNK_SIZE + x, cy * CHUNK_SIZE + y, kind));
                    }
                }
            }
        }
        for (layer, x, y, kind) in found {
            let (at, cell) = split(x, y);
            self.put(layer, at, cell, 0);
            self.put_liquid(x, y, Liquid::new(kind, FULL));
        }
        Ok(self)
    }

    /// The liquids it was given.
    pub fn liquid_rules(&self) -> Option<&LiquidRules> {
        self.info.liquids.as_ref().map(|k| &*k.rules)
    }

    /// The liquid there.
    pub fn liquid(&self, x: i32, y: i32) -> Liquid {
        let (at, cell) = split(x, y);
        self.liquids
            .get(&at)
            .map_or(Liquid::NONE, |c| c.cells[cell])
    }

    /// Changes the liquid there, and says whether it was different before.
    /// It flows on by itself, also from places next to it.
    pub fn set_liquid(&mut self, x: i32, y: i32, liquid: Liquid) -> Result<bool> {
        let outside = |[w, h]: [i32; 2]| x < 0 || y < 0 || x >= w || y >= h;
        if self.info.size.is_some_and(outside) {
            return Err(error("bounds", format!("{x}, {y} is outside the map")));
        }
        if !self.is_loaded(x, y) {
            return Err(error("loaded", format!("{x}, {y} is not loaded")));
        }
        let kinds = self.liquid_rules().map_or(0, |r| r.kinds.len());
        if usize::from(liquid.kind()) > kinds {
            let what = format!("the map has no liquid {}", liquid.kind());
            return Err(error("liquids", what));
        }
        let new = self.liquid(x, y) != liquid;
        if new {
            self.put_liquid(x, y, liquid);
            self.edited = true;
        }
        Ok(new)
    }

    /// Fills a place with a kind of liquid.
    pub(crate) fn pour(&mut self, x: i32, y: i32, kind: u8) -> Result<bool> {
        self.set_liquid(x, y, Liquid::new(kind, FULL))
    }

    fn put_liquid(&mut self, x: i32, y: i32, liquid: Liquid) {
        let (at, cell) = split(x, y);
        let chunks = Arc::make_mut(&mut self.liquids);
        let chunk = chunks
            .entry(at)
            .or_insert_with(|| Arc::new(LiquidChunk::empty()));
        let chunk = Arc::make_mut(chunk);
        chunk.put(cell, liquid);
        self.liquid_version += 1;
        chunk.version = self.liquid_version;
        if chunk.wet == 0 {
            chunks.remove(&at);
        }
        if !self.changed.contains(&at) {
            Arc::make_mut(&mut self.changed).insert(at);
        }
    }

    /// The chunks that have liquid, by chunk position.
    pub fn liquid_chunks(&self) -> impl Iterator<Item = ((i32, i32), &Arc<LiquidChunk>)> {
        self.liquids.iter().map(|(at, c)| (*at, c))
    }

    /// The liquid in the chunk at a chunk position, if it has any.
    pub fn liquid_chunk(&self, at: (i32, i32)) -> Option<&Arc<LiquidChunk>> {
        self.liquids.get(&at)
    }

    /// Changes whenever some liquid does. [`version`](Self::version) is only
    /// for tiles.
    pub fn liquid_version(&self) -> u64 {
        self.liquid_version
    }

    /// Wakes the liquid wherever something changed since the grid was as
    /// `before`: a tile was dug or placed, liquid was poured or taken, a
    /// chunk came in. Without `before`, all of it looks whether it can move.
    pub fn wake_since(&self, before: Option<&Self>, liquids: &mut Liquids) {
        let there = |grid: &Self, at| grid.has_chunk(at);
        let mut places: Vec<(i32, i32)> = match (&self.loaded, before) {
            // All chunks with tiles or liquid, now or then.
            (None, _) | (_, None) => {
                let old = before.into_iter().flat_map(|b| b.chunks.iter());
                let tiles = self.chunks.iter().chain(old).flat_map(|c| c.keys());
                tiles.chain(self.liquids.keys()).copied().collect()
            }
            (Some(loaded), Some(_)) => loaded.iter().copied().collect(),
        };
        if let Some(before) = before {
            places.extend(before.liquids.keys());
        }
        places.sort_unstable();
        places.dedup();
        let same = |a: Option<&Arc<_>>, b: Option<&Arc<_>>| match (a, b) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        for at in places.into_iter().filter(|at| there(self, *at)) {
            let (left, top) = (at.0 * CHUNK_SIZE, at.1 * CHUNK_SIZE);
            let Some(before) = before.filter(|b| there(b, at)) else {
                // It is new: its own liquid, and what waited beside it.
                if self.liquids.contains_key(&at) {
                    for i in 0..CHUNK_SIZE * CHUNK_SIZE {
                        let (x, y) = (left + i % CHUNK_SIZE, top + i / CHUNK_SIZE);
                        liquids.check(self, [x, y, 0]);
                    }
                }
                for i in 0..CHUNK_SIZE {
                    for (x, y) in [(-1, i), (CHUNK_SIZE, i), (i, -1)] {
                        liquids.check(self, [left + x, top + y, 0]);
                    }
                }
                continue;
            };
            let tiles = |grid: &Self, layer: usize| grid.chunks[layer].get(&at).cloned();
            let mut wake = [false; CELLS];
            for layer in 0..self.chunks.len().min(before.chunks.len()) {
                let (new, old) = (tiles(self, layer), tiles(before, layer));
                if new.as_ref().map(|c| c.version()) == old.as_ref().map(|c| c.version()) {
                    continue;
                }
                let gid = |chunk: &Option<Arc<GridChunk>>, i: usize| {
                    chunk.as_ref().map_or(0, |c| c.cells[i])
                };
                for (i, wake) in wake.iter_mut().enumerate() {
                    *wake |= self.solid(layer, gid(&new, i)) != self.solid(layer, gid(&old, i));
                }
            }
            let (new, old) = (self.liquids.get(&at), before.liquids.get(&at));
            if !same(new, old) {
                let get = |chunk: Option<&Arc<LiquidChunk>>, i: usize| {
                    chunk.map_or(Liquid::NONE, |c| c.cells[i])
                };
                for (i, wake) in wake.iter_mut().enumerate() {
                    *wake |= get(new, i) != get(old, i);
                }
            }
            for i in (0..CHUNK_SIZE * CHUNK_SIZE).filter(|i| wake[*i as usize]) {
                let (x, y) = (left + i % CHUNK_SIZE, top + i / CHUNK_SIZE);
                liquids.wake(self, [x, y, 0]);
            }
        }
    }

    /// The liquid of all chunks where it isn't as in `before`, by place.
    pub(crate) fn liquids_since(
        &self,
        before: &Self,
    ) -> BTreeMap<String, BTreeMap<String, Vec<String>>> {
        if Arc::ptr_eq(&self.liquids, &before.liquids) {
            return BTreeMap::new();
        }
        let mut places: Vec<_> = self.liquids.keys().chain(before.liquids.keys()).collect();
        places.sort_unstable();
        places.dedup();
        let same = |at| match (self.liquids.get(at), before.liquids.get(at)) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b) || a.cells == b.cells,
            (a, b) => a.is_none() && b.is_none(),
        };
        places
            .into_iter()
            .filter(|at| !same(*at))
            .map(|at| (format!("{},{}", at.0, at.1), self.chunk(*at).liquid_rows()))
            .collect()
    }

    /// Puts in what [`liquids_since`](Self::liquids_since) found. Returns
    /// how many chunks have no place.
    pub(crate) fn put_liquids(
        &mut self,
        liquids: &BTreeMap<String, BTreeMap<String, Vec<String>>>,
    ) -> usize {
        let mut lost = 0;
        for (at, rows) in liquids {
            let place = at.split_once(',');
            let place = place.and_then(|(x, y)| Some((x.parse().ok()?, y.parse().ok()?)));
            let Some(place) = place.filter(|at| self.has_room(*at)) else {
                lost += 1;
                continue;
            };
            let mut chunk = self.chunk(place);
            if chunk.read_liquids(rows).is_err() {
                lost += 1;
                continue;
            }
            self.insert_liquid(place, chunk.liquid);
        }
        lost
    }

    /// Whether the map has places in a chunk.
    fn has_room(&self, (x, y): (i32, i32)) -> bool {
        // No tile's place is further away than that.
        let far = i32::MAX / CHUNK_SIZE;
        let ends = |[w, h]: [i32; 2]| [w, h].map(|v| (v - 1).div_euclid(CHUNK_SIZE));
        let inside = |[w, h]: [i32; 2]| (0..=w).contains(&x) && (0..=h).contains(&y);
        x.unsigned_abs().max(y.unsigned_abs()) < far as u32
            && self.info.size.map(ends).is_none_or(inside)
            && self.has_chunk((x, y))
    }

    pub(crate) fn insert_liquid(&mut self, at: (i32, i32), chunk: Option<Arc<LiquidChunk>>) {
        let chunk = chunk.filter(|c| c.wet > 0);
        if chunk.is_none() && !self.liquids.contains_key(&at) {
            return;
        }
        self.liquid_version += 1;
        let chunks = Arc::make_mut(&mut self.liquids);
        match chunk {
            Some(mut chunk) => {
                Arc::make_mut(&mut chunk).version = self.liquid_version;
                chunks.insert(at, chunk);
            }
            None => {
                chunks.remove(&at);
            }
        }
    }
}

/// Liquid can be wherever no tile is solid.
impl LiquidSpace for Grid {
    fn liquid(&self, [x, y, _]: [i32; 3]) -> Liquid {
        Grid::liquid(self, x, y)
    }
    fn set_liquid(&mut self, [x, y, _]: [i32; 3], liquid: Liquid) {
        self.put_liquid(x, y, liquid);
    }
    fn open(&self, [x, y, _]: [i32; 3]) -> bool {
        let outside = |[w, h]: [i32; 2]| x < 0 || y < 0 || x >= w || y >= h;
        !self.info.size.is_some_and(outside) && self.is_loaded(x, y) && !self.is_solid(x, y)
    }
}

impl TileChunk {
    /// The number of the liquid called `name`, for
    /// [`set_liquid`](Self::set_liquid).
    pub fn liquid_kind(&self, name: &str) -> Option<u8> {
        self.info.liquids.as_ref()?.rules.number(name)
    }

    /// The liquid there; none for places in another chunk.
    pub fn liquid(&self, x: i32, y: i32) -> Liquid {
        let (at, cell) = split(x, y);
        match &self.liquid {
            Some(chunk) if at == self.at => chunk.cells[cell],
            _ => Liquid::NONE,
        }
    }

    /// Puts liquid there. Places in another chunk are passed over, as in
    /// [`set`](Self::set).
    pub fn set_liquid(&mut self, x: i32, y: i32, liquid: Liquid) {
        let (at, cell) = split(x, y);
        let outside = |[w, h]: [i32; 2]| x < 0 || y < 0 || x >= w || y >= h;
        if at != self.at || self.info.size.is_some_and(outside) {
            return;
        }
        let kinds = self
            .info
            .liquids
            .as_ref()
            .map_or(0, |k| k.rules.kinds.len());
        if usize::from(liquid.kind()) > kinds {
            let wrong = format!("the map has no liquid {}", liquid.kind());
            self.problem.get_or_insert(wrong);
            return;
        }
        if liquid.is_none() && self.liquid.is_none() {
            return;
        }
        let chunk = self
            .liquid
            .get_or_insert_with(|| Arc::new(LiquidChunk::empty()));
        Arc::make_mut(chunk).put(cell, liquid);
    }

    /// Fills a place with a kind of liquid.
    pub(crate) fn pour(&mut self, x: i32, y: i32, kind: u8) {
        self.set_liquid(x, y, Liquid::new(kind, FULL));
    }

    /// Puts the liquid of `over`, a chunk of the same place, over its own.
    pub(crate) fn lay_liquid_over(&mut self, over: &TileChunk) {
        let places: Vec<_> = self.places().collect();
        for (x, y) in places {
            let liquid = over.liquid(x, y);
            if !liquid.is_none() {
                for layer in 0..self.layers.len() {
                    if self.info.is_solid(layer, self.tile(layer, x, y)) {
                        self.set(layer, x, y, 0);
                    }
                }
                self.set_liquid(x, y, liquid);
            }
        }
    }

    /// Its liquids by name, as rows for a file.
    pub(crate) fn liquid_rows(&self) -> BTreeMap<String, Vec<String>> {
        let (Some(chunk), Some(kinds)) = (&self.liquid, &self.info.liquids) else {
            return BTreeMap::new();
        };
        let named = (1..).zip(kinds.rules.kinds.keys());
        named
            .filter(|(kind, _)| chunk.cells.iter().any(|c| c.kind() == *kind))
            .map(|(kind, name)| {
                let amounts: Vec<u32> = chunk
                    .cells
                    .iter()
                    .map(|c| {
                        if c.kind() == kind {
                            u32::from(c.amount())
                        } else {
                            0
                        }
                    })
                    .collect();
                let rows = amounts.chunks(CHUNK_SIZE as usize).map(pack).collect();
                (name.clone(), rows)
            })
            .collect()
    }

    /// The opposite of [`liquid_rows`](Self::liquid_rows). Liquids that the
    /// map no longer has are left out, and what is beyond its end.
    pub(crate) fn read_liquids(&mut self, saved: &BTreeMap<String, Vec<String>>) -> Result<()> {
        let mut chunk = LiquidChunk::empty();
        let (left, top) = (self.at.0 * CHUNK_SIZE, self.at.1 * CHUNK_SIZE);
        let size = self.info.size;
        let inside = |x: usize, y: usize| {
            size.is_none_or(|[w, h]| left + (x as i32) < w && top + (y as i32) < h)
        };
        for (name, rows) in saved {
            let wrong = |what: String| error("chunk", format!("{name} {what}"));
            if rows.len() != CHUNK_SIZE as usize {
                return Err(wrong(format!("needs {CHUNK_SIZE} rows")));
            }
            let kind = self.liquid_kind(name);
            for (y, row) in rows.iter().enumerate() {
                let mut amounts = [0; CHUNK_SIZE as usize];
                let read = unpack(row, &mut amounts);
                if read.is_none() || amounts.iter().any(|a| *a > u32::from(FULL)) {
                    return Err(wrong(format!("has a row that is wrong: {row}")));
                }
                for (x, amount) in amounts.into_iter().enumerate() {
                    if let Some(kind) = kind.filter(|_| amount > 0 && inside(x, y)) {
                        let cell = y * CHUNK_SIZE as usize + x;
                        chunk.put(cell, Liquid::new(kind, amount as u16));
                    }
                }
            }
        }
        self.liquid = (chunk.wet > 0).then(|| Arc::new(chunk));
        Ok(())
    }
}
