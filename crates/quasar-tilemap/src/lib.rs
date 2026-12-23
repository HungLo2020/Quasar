//! Tile maps: [`Map`] is the document, read from Tiled or Quasar files, and
//! [`Grid`] the tiles of a running game.
//! Optional 2D drawing and previews never require a GPU or a GUI.
mod chunk;
mod edit;
mod format;
mod grid;
mod io;
#[cfg(feature = "lights")]
mod lights;
mod liquid;
#[cfg(feature = "render-2d")]
pub mod render;
mod rows;
mod rules;
pub use chunk::TileChunk;
pub use edit::{EditStats, TileEdit};
pub use format::*;
pub use grid::{CHUNK_SIZE, CLIMB, Grid, GridChanges, GridChunk, GridLayer, PLATFORM};
pub use io::{AssetRoot, load, load_from, parse, to_tiled_json, write_bundle};
#[cfg(feature = "lights")]
pub use lights::GridLight;
pub use liquid::{LIQUIDS, LiquidChunk};
pub use quasar_liquid::{Layout, Liquid, LiquidKind, LiquidRules, Liquids};
pub use rules::{Autotile, RULES, Side, Terrain, TerrainTiles, TileLayout, TileRule, TileRules};
use std::fmt;
#[derive(Debug, Clone, serde::Serialize)]
pub struct Error {
    pub code: &'static str,
    pub message: String,
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}
impl std::error::Error for Error {}
pub type Result<T> = std::result::Result<T, Error>;
pub(crate) fn error(code: &'static str, message: impl Into<String>) -> Error {
    Error {
        code,
        message: message.into(),
    }
}
pub(crate) fn json_error(e: serde_json::Error) -> Error {
    error("json", e.to_string())
}
