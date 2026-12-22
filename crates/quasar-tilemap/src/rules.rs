//! Tiles that pick their own edges and corners from what is beside them.
//!
//! A map names its rules in the property `autotile`: a readable JSON file
//! beside it. The same rules work while a map is painted in the editor, while
//! a world is generated and while the game is played.
use crate::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

/// The map property with the path of its rules.
pub const RULES: &str = "autotile";

/// What stands on the ground of a map: each kind joins with itself.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TileRules {
    pub terrains: BTreeMap<String, Terrain>,
}

/// One material, such as dirt.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Terrain {
    /// The tileset its tiles are in.
    pub tileset: String,
    pub tiles: TerrainTiles,
    /// Other terrains it has no edge toward, such as the ore in the dirt.
    pub joins: Vec<String>,
    /// Tiles to use instead where all that it doesn't join with is one other
    /// terrain, to blend into it. In these, the edges are toward that one.
    pub beside: BTreeMap<String, TerrainTiles>,
}

/// Which tile goes where. Tiles are numbers in the tileset, from 0.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TerrainTiles {
    pub layout: TileLayout,
    /// The first tile of the layout; the others follow it in order.
    pub first: u32,
    /// The tiles of the layout one by one, when they don't follow each other.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub list: Vec<u32>,
    /// For the layout `rules`: the first that fits is used.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub rules: Vec<TileRule>,
    /// More tiles that look different but fit in the same place, by the tile
    /// they can stand in for. Each place always gets the same one.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub random: BTreeMap<u32, Vec<u32>>,
}

/// The order of the tiles on a sheet. A side is joined when the same terrain
/// is there.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TileLayout {
    /// One tile for every place.
    #[default]
    Single,
    /// 9 tiles, three rows of three, that make a box: corners, sides and a
    /// middle.
    Box,
    /// 16 tiles. The number of each is the sum of its joined sides: 1 up, 2
    /// right, 4 down, 8 left.
    Edges,
    /// 16 tiles. The number of each is the sum of its joined corners: 1 top
    /// right, 2 bottom right, 4 bottom left, 8 top left. A corner is joined
    /// when the three places around it are.
    Corners,
    /// 47 tiles for every mix of sides and corners, in the usual order: by
    /// the sum of 1 up, 2 top right, 4 right, 8 bottom right, 16 down, 32
    /// bottom left, 64 left and 128 top left, where a corner counts only
    /// between two joined sides.
    Blob,
    /// Whatever `rules` says.
    Rules,
}

/// A tile and where it fits.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TileRule {
    pub tile: u32,
    /// Sides that have to be joined.
    pub joined: Vec<Side>,
    /// Sides that must not be.
    pub apart: Vec<Side>,
}

/// A side or corner of a tile.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    Up,
    UpRight,
    Right,
    DownRight,
    Down,
    DownLeft,
    Left,
    UpLeft,
}

/// The way to each side, by its bit.
const SIDES: [(i32, i32); 8] = [
    (0, -1),
    (1, -1),
    (1, 0),
    (1, 1),
    (0, 1),
    (-1, 1),
    (-1, 0),
    (-1, -1),
];
const UP: u8 = 1;
const RIGHT: u8 = 4;
const DOWN: u8 = 16;
const LEFT: u8 = 64;

/// The corners that lie between two joined sides, and the sides.
fn reduced(mask: u8) -> u8 {
    let mut out = mask & (UP | RIGHT | DOWN | LEFT);
    for corner in [1, 3, 5, 7] {
        let (before, after) = (1 << (corner - 1), 1 << ((corner + 1) % 8));
        if mask & before != 0 && mask & after != 0 {
            out |= mask & (1 << corner);
        }
    }
    out
}

impl TerrainTiles {
    /// The place in the layout for a mix of joined sides, or the tile for the
    /// layout `rules`.
    fn index(&self, mask: u8) -> Option<usize> {
        let has = |bit: u8| usize::from(mask & bit != 0);
        let part = |before: u8, after: u8| match (has(before), has(after)) {
            (0, 1) => 0,
            (1, 0) => 2,
            _ => 1,
        };
        Some(match self.layout {
            TileLayout::Single => 0,
            TileLayout::Box => part(UP, DOWN) * 3 + part(LEFT, RIGHT),
            TileLayout::Edges => has(UP) + has(RIGHT) * 2 + has(DOWN) * 4 + has(LEFT) * 8,
            TileLayout::Corners => {
                let mask = reduced(mask);
                [1, 3, 5, 7]
                    .iter()
                    .enumerate()
                    .map(|(i, corner)| usize::from(mask >> corner & 1) << i)
                    .sum()
            }
            TileLayout::Blob => {
                let mask = reduced(mask);
                (0..mask).filter(|m| reduced(*m) == *m).count()
            }
            TileLayout::Rules => {
                let all = |sides: &[Side], joined: bool| {
                    sides.iter().all(|s| (mask >> *s as u8 & 1 != 0) == joined)
                };
                let fits = |r: &TileRule| all(&r.joined, true) && all(&r.apart, false);
                return self.rules.iter().position(fits);
            }
        })
    }

    fn count(&self) -> usize {
        match self.layout {
            TileLayout::Single => 1,
            TileLayout::Box => 9,
            TileLayout::Edges | TileLayout::Corners => 16,
            TileLayout::Blob => 47,
            TileLayout::Rules => self.rules.len(),
        }
    }

    /// The tile at a place in the layout.
    fn tile(&self, index: usize) -> u32 {
        if self.layout == TileLayout::Rules {
            self.rules[index].tile
        } else if self.list.is_empty() {
            self.first.saturating_add(index as u32)
        } else {
            self.list[index]
        }
    }
}

/// The GIDs for every mix of joined sides.
type Table = Box<[u32; 256]>;

struct Made {
    joins: Vec<bool>,
    table: Table,
    beside: Vec<(usize, Table)>,
}

/// [`TileRules`] worked out for the tilesets of a map.
#[derive(Clone)]
pub struct Autotile(Arc<Tables>);

struct Tables {
    names: Vec<String>,
    /// The terrain of each GID, from 1; 0 for none.
    kinds: Vec<u16>,
    terrains: Vec<Made>,
    random: HashMap<u32, Vec<u32>>,
}

impl std::fmt::Debug for Autotile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Autotile").field(&self.0.names).finish()
    }
}

impl TileRules {
    pub fn parse(text: &str) -> Result<Self> {
        serde_json::from_str(text).map_err(json_error)
    }

    /// Works the rules out for a map's tilesets.
    pub fn for_tilesets(&self, tilesets: &[Tileset]) -> Result<Autotile> {
        let wrong = |name: &str, why: String| error("autotile", format!("{name}: {why}"));
        let end = tilesets.last().map_or(1, |s| s.first_gid + s.tile_count);
        let mut kinds = vec![0u16; end as usize];
        let mut random = HashMap::new();
        let names: Vec<String> = self.terrains.keys().cloned().collect();
        let number = |of: &str, name: &String| {
            names
                .iter()
                .position(|n| n == name)
                .ok_or_else(|| wrong(of, format!("there is no terrain {name}")))
        };
        let mut terrains = Vec::with_capacity(names.len());
        for (index, (name, terrain)) in self.terrains.iter().enumerate() {
            let set = tilesets
                .iter()
                .find(|s| s.name == terrain.tileset)
                .ok_or_else(|| wrong(name, format!("there is no tileset {}", terrain.tileset)))?;
            let gid = |tile: u32| {
                if tile < set.tile_count {
                    Ok(set.first_gid + tile)
                } else {
                    Err(wrong(name, format!("{} has no tile {tile}", set.name)))
                }
            };
            let mut table_of = |tiles: &TerrainTiles| -> Result<Table> {
                let count = tiles.count();
                if !tiles.list.is_empty() && tiles.list.len() != count {
                    let why = format!("the list needs {count} tiles, not {}", tiles.list.len());
                    return Err(wrong(name, why));
                }
                let mut own = (0..count)
                    .map(|i| gid(tiles.tile(i)))
                    .collect::<Result<Vec<_>>>()?;
                let mut table = Box::new([0; 256]);
                for (mask, slot) in table.iter_mut().enumerate() {
                    let fits = tiles.index(mask as u8);
                    *slot = own[fits.ok_or_else(|| {
                        wrong(name, "the last rule has to fit everywhere".into())
                    })?];
                }
                for (tile, more) in &tiles.random {
                    let mut all = vec![gid(*tile)?];
                    for tile in more {
                        all.push(gid(*tile)?);
                    }
                    own.extend(&all);
                    random.insert(all[0], all);
                }
                for gid in own {
                    let kind = &mut kinds[gid as usize];
                    let this = index as u16 + 1;
                    if *kind != 0 && *kind != this {
                        let other = &names[*kind as usize - 1];
                        return Err(wrong(name, format!("{other} has the same tile")));
                    }
                    *kind = this;
                }
                Ok(table)
            };
            let table = table_of(&terrain.tiles)?;
            let mut beside = Vec::with_capacity(terrain.beside.len());
            for (other, tiles) in &terrain.beside {
                beside.push((number(name, other)?, table_of(tiles)?));
            }
            let mut joins = vec![false; names.len()];
            joins[index] = true;
            for other in &terrain.joins {
                joins[number(name, other)?] = true;
            }
            terrains.push(Made {
                joins,
                table,
                beside,
            });
        }
        Ok(Autotile(Arc::new(Tables {
            names,
            kinds,
            terrains,
            random,
        })))
    }
}

impl Autotile {
    /// The rules that `map` names, whose file is in `root`.
    pub fn of(map: &Map, root: &AssetRoot) -> Result<Option<Self>> {
        let Some(path) = property(&map.properties, RULES) else {
            return Ok(None);
        };
        let path = path
            .as_str()
            .ok_or_else(|| error("autotile", "the property autotile is not a path"))?;
        if path.is_empty() {
            return Ok(None);
        }
        let file = root.resolve(path)?;
        let text = std::fs::read_to_string(&file)
            .map_err(|e| error("autotile", format!("{path}: {e}")))?;
        let rules = TileRules::parse(&text)
            .map_err(|e| error("autotile", format!("{path}: {}", e.message)))?;
        rules.for_tilesets(&map.tilesets).map(Some)
    }

    /// The names of the terrains.
    pub fn terrains(&self) -> &[String] {
        &self.0.names
    }

    /// A tile of a terrain, to put on a map: which one doesn't matter, since
    /// the rules pick the right one.
    pub fn terrain(&self, name: &str) -> Option<u32> {
        let index = self.0.names.iter().position(|n| n == name)?;
        Some(self.0.terrains[index].table[255])
    }

    fn kind(&self, gid: u32) -> Option<usize> {
        let kind = *self.0.kinds.get((gid & GID_MASK) as usize)?;
        usize::from(kind).checked_sub(1)
    }

    /// The name of the terrain that a tile belongs to.
    pub fn terrain_of(&self, gid: u32) -> Option<&str> {
        Some(&self.0.names[self.kind(gid)?])
    }

    /// Whether two tiles are the same as far as the rules are concerned.
    pub fn alike(&self, a: u32, b: u32) -> bool {
        a == b || self.kind(a).is_some_and(|k| self.kind(b) == Some(k))
    }

    /// The tile that belongs at a place, or `None` if what is there follows no
    /// rules. `tile` tells what is where, with `None` for places nobody knows,
    /// beyond the end of the map; there the terrain goes on.
    pub fn pick(&self, x: i32, y: i32, tile: impl Fn(i32, i32) -> Option<u32>) -> Option<u32> {
        let kind = self.kind(tile(x, y)?)?;
        let terrain = &self.0.terrains[kind];
        let mut mask = 0;
        let mut others = [None; 8];
        for (bit, (dx, dy)) in SIDES.into_iter().enumerate() {
            let Some(there) = tile(x.wrapping_add(dx), y.wrapping_add(dy)) else {
                mask |= 1 << bit;
                continue;
            };
            others[bit] = Some(self.kind(there));
            if self.kind(there).is_some_and(|k| terrain.joins[k]) {
                mask |= 1 << bit;
            }
        }
        let mut gid = terrain.table[mask as usize];
        if mask != 255 && !terrain.beside.is_empty() {
            let mut apart = (0..8).filter(|bit| mask >> bit & 1 == 0);
            let first = apart.next().and_then(|bit| others[bit]).flatten();
            let blends = first.and_then(|k| terrain.beside.iter().find(|(other, _)| *other == k));
            if let Some((other, table)) = blends {
                if apart.all(|bit| others[bit] == Some(Some(*other))) {
                    gid = table[mask as usize];
                } else {
                    // Open air counts more than the blend.
                    let same = (0..8)
                        .filter(|bit| others[*bit] == Some(Some(*other)))
                        .fold(mask, |m, bit| m | 1 << bit);
                    gid = terrain.table[same as usize];
                }
            }
        }
        match self.0.random.get(&gid) {
            Some(all) => Some(all[scatter(x, y) as usize % all.len()]),
            None => Some(gid),
        }
    }
}

/// A number that looks random, always the same for a place.
fn scatter(x: i32, y: i32) -> u32 {
    let mut h = (x as u32).wrapping_mul(0x85eb_ca6b) ^ (y as u32).wrapping_mul(0xc2b2_ae35);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2c1b_3c6d);
    h ^ (h >> 13)
}

/// The places whose tile can change when the one at `x`, `y` does.
pub fn around(x: i32, y: i32) -> impl Iterator<Item = (i32, i32)> {
    let own = std::iter::once((x, y));
    own.chain(SIDES.map(|(dx, dy)| (x.wrapping_add(dx), y.wrapping_add(dy))))
}

impl Map {
    /// `edits`, with the tiles that `rules` pick for them and for what is
    /// beside them.
    pub fn joined(&self, rules: &Autotile, edits: &[TileEdit]) -> Vec<TileEdit> {
        let mut now: BTreeMap<(u32, i32, i32), u32> = BTreeMap::new();
        for e in edits {
            now.insert((e.layer, e.x, e.y), e.gid);
        }
        let mut places: Vec<_> = now
            .keys()
            .flat_map(|&(layer, x, y)| around(x, y).map(move |(x, y)| (layer, x, y)))
            .collect();
        places.sort_unstable();
        places.dedup();
        let size = (!self.infinite).then_some((self.width as i32, self.height as i32));
        let tile = |layer: u32, x: i32, y: i32| {
            if size.is_some_and(|(w, h)| x < 0 || y < 0 || x >= w || y >= h) {
                return None;
            }
            let edited = now.get(&(layer, x, y)).copied();
            Some(edited.unwrap_or_else(|| self.tile(layer, x, y)))
        };
        let picked: Vec<_> = places
            .into_iter()
            .filter_map(|(layer, x, y)| {
                let gid = rules.pick(x, y, |x, y| tile(layer, x, y))?;
                (tile(layer, x, y) != Some(gid)).then_some(((layer, x, y), gid))
            })
            .collect();
        now.extend(picked);
        now.into_iter()
            .map(|((layer, x, y), gid)| TileEdit { layer, x, y, gid })
            .collect()
    }

    /// The tile there, with its flip bits; 0 for none.
    pub fn tile(&self, layer: u32, x: i32, y: i32) -> u32 {
        let Some(LayerContent::Tiles { chunks }) = self.layer(layer).map(|l| &l.content) else {
            return 0;
        };
        let place = |c: &Chunk| {
            let dx = u32::try_from(i64::from(x) - i64::from(c.x)).ok()?;
            let dy = u32::try_from(i64::from(y) - i64::from(c.y)).ok()?;
            (dx < c.width && dy < c.height).then(|| c.cells[(dy * c.width + dx) as usize])
        };
        chunks.iter().find_map(place).unwrap_or(0)
    }
}
