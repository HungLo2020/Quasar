//! Atlas loading and ordered tile submission; never creates a graphics device.
use crate::*;
#[cfg(feature = "png")]
use quasar_render_2d::Image;
use quasar_render_2d::{
    Camera2D, Canvas, Color, Filter, Rect, SpriteAtlas, SpriteTransform, Textures,
};
use std::collections::BTreeMap;
#[derive(Debug, Clone, Copy)]
pub struct View {
    pub x: f64,
    pub y: f64,
    pub width: u32,
    pub height: u32,
    pub zoom: f32,
}
pub struct LoadedTilesets {
    atlases: Vec<SpriteAtlas>,
    definitions: Vec<Tileset>,
}
impl LoadedTilesets {
    #[cfg(feature = "png")]
    /// Loads each unique PNG once. Enforces declared image dimensions and a
    /// 256 MiB aggregate RGBA budget. No GPU or window is initialized.
    pub fn load(map: &Map, root: &AssetRoot, textures: &mut Textures) -> Result<Self> {
        map.validate()?;
        let mut images = BTreeMap::new();
        let mut atlases = Vec::new();
        let mut inserted = Vec::new();
        let mut total = 0usize;
        let result = (|| {
            for set in &map.tilesets {
                let path = crate::io::relative("", &set.image)?;
                let (id, width, height) = if let Some(info) = images.get(&path) {
                    *info
                } else {
                    let image = Image::decode(&root.read(&path)?)
                        .map_err(|e| error("image", format!("{path}: {e}")))?;
                    total = total
                        .checked_add(image.rgba().len())
                        .ok_or_else(|| error("bounds", "image budget overflow"))?;
                    if total > 256 * 1024 * 1024 {
                        return Err(error("bounds", "tileset images exceed 256 MiB"));
                    }
                    let width = image.width();
                    let height = image.height();
                    let id = textures.insert(image);
                    inserted.push(id);
                    images.insert(path, (id, width, height));
                    (id, width, height)
                };
                let atlas = tileset_atlas(set, id, (width, height))?;
                atlases.push(atlas);
            }
            Ok(Self {
                atlases,
                definitions: map.tilesets.clone(),
            })
        })();
        if result.is_err() {
            for id in inserted {
                textures.remove(id);
            }
        }
        result
    }
    /// Builds atlas metadata from caller-owned texture identities. No file I/O,
    /// pixel copy, GPU allocation or texture ownership transfer occurs. The resolver
    /// runs once per unique image path; register GAL views with RenderState2D first.
    pub fn from_textures(
        map: &Map,
        textures: &Textures,
        mut resolve: impl FnMut(&str) -> Result<quasar_render_2d::TextureId>,
    ) -> Result<Self> {
        map.validate()?;
        let mut images = BTreeMap::new();
        let mut atlases = Vec::with_capacity(map.tilesets.len());
        for set in &map.tilesets {
            let path = crate::io::relative("", &set.image)?;
            let id = if let Some(&id) = images.get(&path) {
                id
            } else {
                let id = resolve(&path)?;
                images.insert(path, id);
                id
            };
            let (width, height) = textures
                .dimensions(id)
                .ok_or_else(|| error("atlas", "unknown preloaded texture"))?;
            let atlas = tileset_atlas(set, id, (width, height))?;
            atlases.push(atlas);
        }
        Ok(Self {
            atlases,
            definitions: map.tilesets.clone(),
        })
    }
    pub fn atlas(&self, index: usize) -> Option<&SpriteAtlas> {
        self.atlases.get(index)
    }
    /// Draws one layer, by its number in [`Grid::layers`], and returns how many
    /// tiles that were. The canvas keeps its camera, so other things can be
    /// drawn between the layers.
    pub fn draw_layer(
        &self,
        grid: &Grid,
        layer: usize,
        canvas: &mut Canvas,
        view: View,
        elapsed_ms: u64,
        filter: Filter,
    ) -> Result<usize> {
        if !view.x.is_finite()
            || !view.y.is_finite()
            || view.x.abs() > 1e9
            || view.y.abs() > 1e9
            || !view.zoom.is_finite()
            || view.zoom <= 0.
            || view.zoom > 64.
            || canvas.extent() != [view.width as f32, view.height as f32]
        {
            return Err(error("view", "invalid camera or canvas size"));
        }
        if self.definitions != grid.tilesets() {
            return Err(error("atlas", "loaded atlas declarations differ from map"));
        }
        let info = grid
            .layers()
            .get(layer)
            .ok_or_else(|| error("layer", "unknown draw layer"))?;
        if !info.visible || info.opacity == 0. {
            return Ok(0);
        }
        let tile = grid.tile_size().map(f64::from);
        let start = [0, 1].map(|i| [view.x, view.y][i] * f64::from(info.parallax[i]));
        let shown = [view.width, view.height].map(|v| f64::from(v) / f64::from(view.zoom));
        // The columns and rows that the view touches.
        let [columns, rows] = [0, 1].map(|i| {
            let from = start[i] - f64::from(info.offset[i]);
            (from / tile[i]).floor() as i32..((from + shown[i]) / tile[i]).ceil() as i32
        });
        let mut color = info.tint;
        color[3] = (f32::from(color[3]) * info.opacity).round() as u8;
        let previous = canvas.camera();
        canvas.set_camera(Camera2D {
            center: [0, 1].map(|i| (start[i] + shown[i] / 2.) as f32),
            zoom: view.zoom,
            rotation: 0.,
        });
        let mut drawn = 0;
        for ((cx, cy), chunk) in grid.chunks(layer) {
            let (left, top) = (cx * CHUNK_SIZE, cy * CHUNK_SIZE);
            for y in top.max(rows.start)..(top + CHUNK_SIZE).min(rows.end) {
                for x in left.max(columns.start)..(left + CHUNK_SIZE).min(columns.end) {
                    let gid = chunk.cells()[((y - top) * CHUNK_SIZE + x - left) as usize];
                    let Some((set, id)) = grid.resolve(gid) else {
                        continue;
                    };
                    let destination = Rect::new(
                        x as f32 * tile[0] as f32 + info.offset[0],
                        y as f32 * tile[1] as f32 + info.offset[1],
                        tile[0] as f32,
                        tile[1] as f32,
                    );
                    let mut sprite = self.atlases[set]
                        .sprite(grid.frame(set, id, elapsed_ms), destination)
                        .expect("validated atlas region");
                    sprite.tint = Color(color);
                    sprite.filter = Some(filter);
                    let turned = SpriteTransform {
                        transpose: gid & TRANSPOSE != 0,
                        flip_x: gid & FLIP_X != 0,
                        flip_y: gid & FLIP_Y != 0,
                    };
                    canvas.sprite_transformed(sprite, turned);
                    drawn += 1;
                }
            }
        }
        canvas.set_camera(previous);
        Ok(drawn)
    }
}
/// The RGBA pixels of what `view` shows of a map, drawn without a GPU, and how
/// many tiles are in it.
#[cfg(feature = "png")]
pub fn preview(
    map: &Map,
    root: &AssetRoot,
    view: View,
    elapsed_ms: u64,
) -> Result<(Vec<u8>, usize)> {
    if u64::from(view.width) * u64::from(view.height) > 16 * 1024 * 1024 {
        return Err(error("bounds", "preview exceeds 64 MiB"));
    }
    let grid = Grid::new(map, "solid")?;
    let mut textures = Textures::default();
    let atlases = LoadedTilesets::load(map, root, &mut textures)?;
    let mut canvas =
        Canvas::new(view.width, view.height).map_err(|e| error("view", e.to_string()))?;
    canvas.clear = Color(map.background);
    let mut tiles = 0;
    for layer in 0..grid.layers().len() {
        tiles +=
            atlases.draw_layer(&grid, layer, &mut canvas, view, elapsed_ms, Filter::Nearest)?;
    }
    let pixels = quasar_render_2d::reference::rasterize(&canvas, &textures)
        .map_err(|e| error("render", e.to_string()))?;
    Ok((pixels, tiles))
}
fn tileset_atlas(
    set: &Tileset,
    id: quasar_render_2d::TextureId,
    (width, height): (u32, u32),
) -> Result<SpriteAtlas> {
    if (width, height) != (set.image_width, set.image_height) {
        return Err(error(
            "atlas",
            format!("{} image dimensions differ from tileset", set.image),
        ));
    }
    let atlas = SpriteAtlas::grid(
        id,
        [width, height],
        [set.tile_width, set.tile_height],
        set.margin,
        set.spacing,
    )
    .map_err(|e| error("atlas", e.to_string()))?;
    if atlas.columns() != set.columns || atlas.len() < set.tile_count {
        return Err(error("atlas", "atlas metadata mismatch"));
    }
    Ok(atlas)
}
