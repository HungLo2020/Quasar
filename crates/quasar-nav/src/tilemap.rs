//! Navigation over the tiles of `quasar-tilemap`, without its drawing.
use crate::error::{NavError, NavResult};
use crate::grid::Grid;

/// Builds a 2D navigation grid from one layer of a map that has an end.
/// `blocked` receives each tile's GID (`0` for none).
pub fn grid_from_tilemap(
    tiles: &quasar_tilemap::Grid,
    layer: usize,
    mut blocked: impl FnMut(u32) -> bool,
) -> NavResult<Grid<2>> {
    let endless = || NavError::Tilemap("a map without an end has no grid size".into());
    let [width, height] = tiles.size().ok_or_else(endless)?;
    let flags = (0..height)
        .flat_map(|y| (0..width).map(move |x| (x, y)))
        .map(|(x, y)| blocked(tiles.tile(layer, x, y)))
        .collect();
    Grid::from_blocked([width as u32, height as u32], flags)
        .map_err(|error| NavError::Tilemap(error.to_string()))
}
