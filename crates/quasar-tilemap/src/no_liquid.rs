//! What `liquid.rs` is without the feature `liquid`: maps have none, and one
//! that names some does not load.
use crate::grid::{Grid, Info};
use crate::*;
use std::collections::BTreeMap;
use std::sync::Arc;

/// The map property with the path of its liquids.
pub const LIQUIDS: &str = "liquids";

#[derive(Clone, Debug)]
pub(crate) enum LiquidChunk {}

impl LiquidChunk {
    pub const BYTES: usize = 0;
}

pub(crate) type LiquidChunks = BTreeMap<(i32, i32), Arc<LiquidChunk>>;
type Rows = BTreeMap<String, Vec<String>>;

fn missing() -> Error {
    error("liquids", "liquid needs the feature `liquid`")
}

impl Info {
    pub(crate) fn kind_of(&self, _: u32) -> u8 {
        0
    }
}

impl Grid {
    /// Fails if `map` names liquids: they need the feature `liquid`.
    pub fn with_liquids_of(self, map: &Map, _: &AssetRoot) -> Result<Self> {
        match property(&map.properties, LIQUIDS) {
            Some(path) if path != "" => Err(missing()),
            _ => Ok(self),
        }
    }
    /// Always 0 without the feature `liquid`.
    pub fn liquid_version(&self) -> u64 {
        self.liquid_version
    }
    pub(crate) fn pour(&mut self, _: i32, _: i32, _: u8) -> Result<bool> {
        Err(missing())
    }
    pub(crate) fn liquids_since(&self, _: &Self) -> BTreeMap<String, Rows> {
        BTreeMap::new()
    }
    pub(crate) fn put_liquids(&mut self, liquids: &BTreeMap<String, Rows>) -> usize {
        liquids.len()
    }
    pub(crate) fn insert_liquid(&mut self, _: (i32, i32), _: Option<Arc<LiquidChunk>>) {}
}

impl TileChunk {
    pub(crate) fn pour(&mut self, _: i32, _: i32, _: u8) {}
    pub(crate) fn lay_liquid_over(&mut self, _: &TileChunk) {}
    pub(crate) fn liquid_rows(&self) -> Rows {
        BTreeMap::new()
    }
    pub(crate) fn read_liquids(&mut self, saved: &Rows) -> Result<()> {
        if saved.is_empty() {
            Ok(())
        } else {
            Err(missing())
        }
    }
}
