//! Draws tile maps: a mesh for every chunk of every layer that is in view,
//! made again when a tile in it changes.
use super::{GpuMesh, Image, order};
use crate::pipeline::read_png;
use quasar_components::{DrawnTransforms, GlobalTransform, TileMap};
use quasar_ecs::prelude::*;
use quasar_frame::{Gpu, GraphicsResult};
use quasar_math::{Mat4 as GMat4, Vec3, Vec4};
use quasar_render_3d::{Mat4, Material, MeshFacePolicy, Vertex};
use quasar_runtime::FrameTime;
use quasar_systems::tilemap::{Grid, TileGrid};
use quasar_tilemap::{CHUNK_SIZE, FLIP_X, FLIP_Y, TRANSPOSE, Tileset};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::time::Instant;

/// A tile map to draw.
#[derive(Clone, Debug)]
pub struct TileMapItem {
    pub entity: Entity,
    pub map: TileMap,
    pub grid: Grid,
    /// Where its tilesets' pictures are found from, in the asset folder.
    pub folder: PathBuf,
    /// Time since the game started, for animated tiles.
    pub elapsed_ms: u64,
    pub world: [[f32; 4]; 4],
}

/// The tile maps of this frame (in the extracted snapshot).
#[derive(Clone, Debug, Default)]
pub struct TileMapFrame(pub Vec<TileMapItem>);

/// `Extract`: copies the tile maps into a [`TileMapFrame`].
pub fn extract_tile_maps(
    mut out: ResMut<crate::runtime::Extracted>,
    drawn: Option<Res<DrawnTransforms>>,
    time: Option<Res<FrameTime>>,
    maps: Query<(Entity, &TileMap, &TileGrid, &GlobalTransform)>,
) {
    let elapsed_ms = time.map_or(0, |t| t.elapsed.as_millis() as u64);
    let mut items: Vec<_> = maps
        .iter()
        .map(|(entity, map, grid, place)| TileMapItem {
            entity,
            map: map.clone(),
            grid: Grid::clone(grid),
            folder: grid.folder().to_owned(),
            elapsed_ms,
            world: super::cols(&drawn.as_ref().map_or(*place, |d| d.get(entity, place))),
        })
        .collect();
    items.sort_by(|a, b| order(&a.world, &b.world).then(a.entity.cmp(&b.entity)));
    out.insert(TileMapFrame(items));
}

/// Tiles of one picture in a chunk.
struct Part {
    mesh: GpuMesh,
    picture: String,
}

struct Drawn {
    version: u64,
    /// What its animated tiles show.
    frames: Vec<u32>,
    parts: Vec<Part>,
    seen: u64,
}

type Key = (Entity, usize, (i32, i32));

/// A chunk in view, ready to draw.
pub(super) struct TileDraw<'a> {
    pub mesh: &'a GpuMesh,
    pub model: Mat4,
    pub material: Material,
    pub layer: i32,
}

/// One [`TileDraw`] by where its parts are kept.
struct Shown {
    key: Key,
    model: GMat4,
    tint: [f32; 4],
    layer: i32,
    smooth: bool,
}

/// The pictures and meshes of tile maps on the GPU.
#[derive(Default)]
pub(super) struct TileMaps {
    chunks: HashMap<Key, Drawn>,
    /// By path, and whether they are smoothed.
    pictures: HashMap<(String, bool), Result<Image, Instant>>,
    shown: Vec<Shown>,
    frame: u64,
    pub problems: Vec<String>,
}

/// Frames a chunk is kept after it was last seen.
const KEEP: u64 = 240;

fn linear(c: u8) -> f32 {
    let c = f32::from(c) / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// Whether a box in the plane Z = 0 of `to_clip`'s space can be seen.
fn in_view(to_clip: GMat4, min: [f32; 2], max: [f32; 2]) -> bool {
    let corners = [
        [min[0], min[1]],
        [max[0], min[1]],
        [min[0], max[1]],
        [max[0], max[1]],
    ]
    .map(|[x, y]| to_clip * Vec4::new(x, y, 0.0, 1.0));
    let outside = |f: fn(Vec4) -> f32| corners.iter().all(|c| f(*c) < 0.0);
    !(outside(|c| c.w + c.x)
        || outside(|c| c.w - c.x)
        || outside(|c| c.w + c.y)
        || outside(|c| c.w - c.y)
        || outside(|c| c.z)
        || outside(|c| c.w - c.z))
}

/// Where a tile is in its tileset's picture: left, top, right, bottom.
fn area(set: &Tileset, tile: u32) -> [f32; 4] {
    let (column, row) = (tile % set.columns, tile / set.columns);
    let x = set.margin + column * (set.tile_width + set.spacing);
    let y = set.margin + row * (set.tile_height + set.spacing);
    // A hair inside, so rounding never picks up the tile beside it.
    let hair = 1.0 / 64.0;
    [
        (x as f32 + hair) / set.image_width as f32,
        (y as f32 + hair) / set.image_height as f32,
        ((x + set.tile_width) as f32 - hair) / set.image_width as f32,
        ((y + set.tile_height) as f32 - hair) / set.image_height as f32,
    ]
}

/// A tile's corners in the picture, in the order top left, top right,
/// bottom right, bottom left of where it is drawn.
fn corners(gid: u32, [left, top, right, bottom]: [f32; 4]) -> [[f32; 2]; 4] {
    [[0, 0], [1, 0], [1, 1], [0, 1]].map(|[mut u, mut v]| {
        if gid & FLIP_X != 0 {
            u = 1 - u;
        }
        if gid & FLIP_Y != 0 {
            v = 1 - v;
        }
        if gid & TRANSPOSE != 0 {
            (u, v) = (v, u);
        }
        [[left, right][u], [top, bottom][v]]
    })
}

impl TileMaps {
    /// Makes ready what is in view.
    pub fn prepare(
        &mut self,
        gpu: &Gpu,
        frame: &TileMapFrame,
        root: &std::path::Path,
        view_projection: GMat4,
        eye: [f32; 3],
    ) -> GraphicsResult<()> {
        self.frame += 1;
        self.shown.clear();
        for item in &frame.0 {
            let world = GMat4::from_cols_array_2d(&item.world);
            let [tw, th] = item.grid.tile_size();
            // World units for a pixel of the map.
            let unit = item.map.tile_size / tw as f32;
            let (wide, high) = (item.map.tile_size, th as f32 * unit);
            if !(unit.is_finite() && unit != 0.0 && world.is_finite()) {
                continue;
            }
            // The camera's place on the map, which layers that are further
            // away follow.
            let camera = world.inverse().transform_point3(Vec3::from_array(eye));
            for (index, layer) in item.grid.layers().iter().enumerate() {
                if !layer.visible || layer.opacity <= 0.0 {
                    continue;
                }
                let moved = Vec3::new(
                    layer.offset[0] * unit + camera.x * (1.0 - layer.parallax[0]),
                    -layer.offset[1] * unit + camera.y * (1.0 - layer.parallax[1]),
                    0.0,
                );
                if !moved.is_finite() {
                    continue;
                }
                let tint = [0, 1, 2, 3].map(|i| {
                    item.map.tint[i]
                        * if i == 3 {
                            f32::from(layer.tint[3]) / 255.0 * layer.opacity
                        } else {
                            linear(layer.tint[i])
                        }
                });
                for (at, chunk) in item.grid.chunks(index) {
                    let corner = Vec3::new(
                        (at.0 * CHUNK_SIZE) as f32 * wide,
                        -((at.1 * CHUNK_SIZE) as f32) * high,
                        0.0,
                    );
                    let model = world * GMat4::from_translation(corner + moved);
                    let size = CHUNK_SIZE as f32;
                    let (w, h) = (size * wide, -size * high);
                    if !in_view(view_projection * model, [0.0, 0.0], [w, h]) {
                        continue;
                    }
                    let key = (item.entity, index, at);
                    self.mesh(gpu, item, key, chunk.version(), chunk.cells())?;
                    self.shown.push(Shown {
                        key,
                        model,
                        tint,
                        layer: item.map.layer.saturating_add(index as i32),
                        smooth: item.map.smooth,
                    });
                }
            }
            for set in item.grid.tilesets() {
                self.picture(gpu, root, &path(item, set), item.map.smooth);
            }
        }
        let now = self.frame;
        for (_, mut old) in self.chunks.extract_if(|_, c| now - c.seen > KEEP) {
            for part in &mut old.parts {
                part.mesh.release(gpu)?;
            }
        }
        Ok(())
    }

    /// The sampled pictures, for the pass that draws them.
    pub fn pictures(&self) -> impl Iterator<Item = (&vulkanic_gal::TextureView, bool)> {
        self.pictures
            .iter()
            .filter_map(|((_, smooth), p)| Some((&p.as_ref().ok()?.view, *smooth)))
    }

    /// What to draw, further layers of a map first.
    pub fn draws<'a>(
        &'a self,
        white: &'a vulkanic_gal::TextureView,
    ) -> impl Iterator<Item = TileDraw<'a>> {
        self.shown.iter().flat_map(move |s| {
            let parts = self.chunks.get(&s.key).map_or(&[][..], |c| &c.parts);
            parts.iter().filter_map(move |part| {
                let picture = self.pictures.get(&(part.picture.clone(), s.smooth))?;
                let view = picture.as_ref().map_or(white, |p| &p.view);
                Some(TileDraw {
                    mesh: &part.mesh,
                    model: Mat4::from_glam(s.model),
                    material: Material {
                        tint: s.tint,
                        transparent: true,
                        depth_write: false,
                        ..Material::textured(view)
                    },
                    layer: s.layer,
                })
            })
        })
    }

    fn mesh(
        &mut self,
        gpu: &Gpu,
        item: &TileMapItem,
        key: Key,
        version: u64,
        cells: &[u32],
    ) -> GraphicsResult<()> {
        let grid = &item.grid;
        // Which picture each animated tile shows now, in order.
        let mut frames = Vec::new();
        let old = self.chunks.get_mut(&key);
        let resolved = |gid: u32| {
            let (set, tile) = grid.resolve(gid)?;
            let animated = grid.tilesets()[set]
                .tiles
                .get(&tile)
                .is_some_and(|t| !t.animation.is_empty());
            Some((set, tile, animated))
        };
        if let Some(old) = old {
            old.seen = self.frame;
            if old.version == version {
                if old.frames.is_empty() {
                    return Ok(());
                }
                for &gid in cells.iter().filter(|g| **g != 0) {
                    if let Some((set, tile, true)) = resolved(gid) {
                        frames.push(grid.frame(set, tile, item.elapsed_ms));
                    }
                }
                if frames == old.frames {
                    return Ok(());
                }
                frames.clear();
            }
        }
        let [_, th] = grid.tile_size();
        let wide = item.map.tile_size;
        let high = wide * th as f32 / grid.tile_size()[0] as f32;
        let mut sets: BTreeMap<usize, (Vec<Vertex>, Vec<u32>)> = BTreeMap::new();
        for (i, &gid) in cells.iter().enumerate().filter(|(_, g)| **g != 0) {
            let Some((set, mut tile, animated)) = resolved(gid) else {
                continue;
            };
            if animated {
                tile = grid.frame(set, tile, item.elapsed_ms);
                frames.push(tile);
            }
            let i = i as i32;
            let (x, y) = ((i % CHUNK_SIZE) as f32, (i / CHUNK_SIZE) as f32);
            let uv = corners(gid, area(&grid.tilesets()[set], tile));
            let (vertices, indices) = sets.entry(set).or_default();
            let first = vertices.len() as u32;
            for ([dx, dy], uv) in [[0., 0.], [1., 0.], [1., 1.], [0., 1.]].into_iter().zip(uv) {
                vertices.push(Vertex {
                    position: [(x + dx) * wide, -(y + dy) * high, 0.0],
                    normal: [0.0, 0.0, 1.0],
                    uv,
                });
            }
            indices.extend([0, 2, 1, 0, 3, 2].map(|i| first + i));
        }
        let mut parts = Vec::with_capacity(sets.len());
        for (set, (vertices, indices)) in sets {
            let mut mesh = GpuMesh::upload(gpu, &vertices, &indices)?;
            mesh.set_face_policy(MeshFacePolicy::DoubleSided);
            parts.push(Part {
                mesh,
                picture: path(item, &grid.tilesets()[set]),
            });
        }
        let new = Drawn {
            version,
            frames,
            parts,
            seen: self.frame,
        };
        if let Some(mut old) = self.chunks.insert(key, new) {
            for part in &mut old.parts {
                part.mesh.release(gpu)?;
            }
        }
        Ok(())
    }

    fn picture(&mut self, gpu: &Gpu, root: &std::path::Path, path: &str, smooth: bool) {
        let key = (path.to_owned(), smooth);
        match self.pictures.get(&key) {
            Some(Err(at)) if at.elapsed() >= super::models::RETRY => {}
            Some(_) => return,
            None => {}
        }
        let loaded = read_png(&root.join(path)).and_then(|(w, h, rgba)| {
            let (texture, view) =
                quasar_frame::rgba8_texture(gpu, path, w, h, &rgba).map_err(|e| e.to_string())?;
            Ok(Image {
                _texture: texture,
                view,
                size: (w, h),
            })
        });
        let own = format!("{path}: ");
        self.problems.retain(|p| !p.starts_with(&own));
        let picture = loaded.map_err(|e| {
            if !self.pictures.contains_key(&key) {
                eprintln!("standard renderer: {e}");
            }
            self.problems.push(own + &e);
            Instant::now()
        });
        self.pictures.insert(key, picture);
    }

    pub fn release(&mut self, gpu: &Gpu) -> GraphicsResult<()> {
        for (_, mut chunk) in self.chunks.drain() {
            for part in &mut chunk.parts {
                part.mesh.release(gpu)?;
            }
        }
        self.pictures.clear();
        self.shown.clear();
        Ok(())
    }
}

fn path(item: &TileMapItem, set: &Tileset) -> String {
    let path = item.folder.join(&set.image);
    path.to_string_lossy().replace('\\', "/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tiles_are_turned_as_tiled_turns_them() {
        let at = [0.0, 0.0, 1.0, 1.0];
        assert_eq!(corners(0, at), [[0., 0.], [1., 0.], [1., 1.], [0., 1.]]);
        assert_eq!(corners(FLIP_X, at)[0], [1., 0.]);
        assert_eq!(corners(FLIP_Y, at)[0], [0., 1.]);
        // Turned a quarter clockwise: the picture's bottom left comes on top
        // at the left.
        assert_eq!(corners(TRANSPOSE | FLIP_X, at)[0], [0., 1.]);
        assert_eq!(corners(TRANSPOSE | FLIP_X, at)[1], [0., 0.]);
    }

    #[test]
    fn only_what_is_in_view_counts() {
        let all = GMat4::IDENTITY;
        assert!(in_view(all, [0.5, 0.5], [3.0, 3.0]));
        assert!(!in_view(all, [1.5, 0.5], [3.0, 3.0]));
        assert!(in_view(all, [-9.0, -9.0], [9.0, 9.0]));
    }
}
