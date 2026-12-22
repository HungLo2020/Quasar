//! Draws tile maps: a mesh for every chunk of every layer that is in view,
//! made again when a tile in it changes. Its liquid is drawn in front of them.
mod liquid;

use super::objects::{Image, Pictures, Placed, draw, surface, unlit};
use super::{SeeThrough, StandardPart, Step, StepContext, order};
use quasar_components::{DrawnTransforms, GlobalTransform, InLevel, TileMap, ViewedLevel};
use quasar_ecs::prelude::*;
use quasar_frame::{Gpu, GraphicsResult};
use quasar_math::{DMat4, DVec3, Mat4 as GMat4, Vec4};
use quasar_render_3d::{
    Mat4, Material, Mesh as GpuMesh, MeshFacePolicy, SurfaceRenderState3D, Vertex,
};
use quasar_runtime::FrameTime;
use quasar_systems::tilemap::{Grid, TileGrid};
use quasar_tilemap::{CHUNK_SIZE, FLIP_X, FLIP_Y, TRANSPOSE, Tileset};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

/// A tile map to draw.
#[derive(Clone, Debug)]
pub struct TileMapItem {
    pub entity: Entity,
    pub map: TileMap,
    pub grid: Grid,
    /// Which [`TileGrid`] it is; another one after its file was read again.
    pub id: u64,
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
    viewed: Option<Res<ViewedLevel>>,
    maps: Query<(Entity, &TileMap, &TileGrid, &GlobalTransform, &InLevel)>,
) {
    let viewed = viewed.map_or_else(ViewedLevel::default, |v| *v);
    let elapsed_ms = time.map_or(0, |t| t.elapsed.as_millis() as u64);
    let mut items: Vec<_> = maps
        .iter()
        .filter(|(.., level)| viewed.shows(Some(level)))
        .map(|(entity, map, grid, place, _)| TileMapItem {
            entity,
            map: map.clone(),
            grid: Grid::clone(grid),
            id: grid.id(),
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
    made_of: MadeOf,
    /// What its animated tiles show.
    frames: Vec<u32>,
    parts: Vec<Part>,
    seen: u64,
}

/// Which grid a chunk is of, its version, and how large tiles are: when to
/// make its mesh again.
type MadeOf = (u64, u64, u32);

/// The liquid in a chunk.
struct Pool {
    grid: u64,
    versions: [u64; 4],
    /// Each with its color.
    parts: Vec<(GpuMesh, [u8; 4])>,
    seen: u64,
}

type Key = (Entity, usize, (i32, i32));

/// Draws a [`TileMapFrame`].
pub(super) struct TileMaps {
    surface: SurfaceRenderState3D,
    /// Doesn't blend between pixels.
    sharp: vulkanic_gal::Sampler,
    /// For a picture that is missing.
    white: Image,
    chunks: HashMap<Key, Drawn>,
    pools: HashMap<(Entity, (i32, i32)), Pool>,
    pictures: Pictures,
    /// The chunks in view, further layers of a map first.
    shown: Vec<(SeeThrough, Placed)>,
    frame: u64,
}

/// Frames a chunk is kept after it was last seen.
const KEEP: u64 = 240;

pub(super) fn linear(c: u8) -> f32 {
    let c = f32::from(c) / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// The top left corner of a chunk with tiles of a size, on a map that is
/// moved. In 64-bit numbers, because a map can be very large.
fn corner_of(map: DMat4, (x, y): (i32, i32), [wide, high]: [f32; 2], moved: DVec3) -> GMat4 {
    let corner = DVec3::new(
        f64::from(x * CHUNK_SIZE) * f64::from(wide),
        f64::from(-y * CHUNK_SIZE) * f64::from(high),
        0.0,
    );
    (map * DMat4::from_translation(corner + moved)).as_mat4()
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
    pub fn new(gpu: &Gpu, root: PathBuf) -> GraphicsResult<Self> {
        Ok(Self {
            surface: surface(gpu)?,
            sharp: gpu.device.create_sampler(&vulkanic_gal::SamplerDescriptor {
                label: Some("sharp pixels"),
                ..Default::default()
            }),
            white: Image::new(gpu, "tiles white", (1, 1), &[255; 4])?,
            chunks: HashMap::new(),
            pools: HashMap::new(),
            pictures: Pictures::new(root),
            shown: Vec::new(),
            frame: 0,
        })
    }

    /// Makes ready what is in view.
    fn arrange(&mut self, frame: &TileMapFrame, ctx: &StepContext<'_>) -> GraphicsResult<()> {
        let gpu = ctx.gpu;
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
            for set in item.grid.tilesets() {
                self.pictures.need(gpu, &path(item, set), item.map.smooth);
            }
            // The camera's place on the map, which layers that are further
            // away follow.
            let exact = world.as_dmat4();
            let camera = exact.inverse().transform_point3(ctx.view.eye.as_dvec3());
            for (index, layer) in item.grid.layers().iter().enumerate() {
                if !layer.visible || layer.opacity <= 0.0 {
                    continue;
                }
                let moved = DVec3::new(
                    f64::from(layer.offset[0] * unit)
                        + camera.x * (1.0 - f64::from(layer.parallax[0])),
                    f64::from(-layer.offset[1] * unit)
                        + camera.y * (1.0 - f64::from(layer.parallax[1])),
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
                    let model = corner_of(exact, at, [wide, high], moved);
                    let size = CHUNK_SIZE as f32;
                    let (w, h) = (size * wide, -size * high);
                    if !in_view(ctx.view.view_projection * model, [0.0, 0.0], [w, h]) {
                        continue;
                    }
                    let key = (item.entity, index, at);
                    self.mesh(gpu, item, key, chunk.version(), chunk.cells())?;
                    let at = SeeThrough {
                        layer: item.map.layer.saturating_add(index as i32),
                        distance: ctx.view.distance(world.w_axis.truncate()),
                    };
                    let parts = self.chunks.get(&key).map_or(&[][..], |c| &c.parts);
                    for part in parts {
                        let picture = self.pictures.get(&part.picture, item.map.smooth);
                        let material = Material {
                            tint,
                            transparent: true,
                            depth_write: false,
                            ..Material::textured(&picture.unwrap_or(&self.white).view)
                        };
                        let placed = Placed {
                            mesh: part.mesh.clone(),
                            model: Mat4::from_glam(model),
                            material: unlit(material),
                            casts_shadow: false,
                            closed: false,
                        };
                        self.shown.push((at, placed));
                    }
                }
            }
        }
        for item in &frame.0 {
            self.liquids(item, ctx)?;
        }
        let now = self.frame;
        for (_, old) in self.pools.extract_if(|_, p| now - p.seen > KEEP) {
            for (mut mesh, _) in old.parts {
                mesh.release(gpu)?;
            }
        }
        for (_, mut old) in self.chunks.extract_if(|_, c| now - c.seen > KEEP) {
            for part in &mut old.parts {
                part.mesh.release(gpu)?;
            }
        }
        for (picture, smooth) in self.pictures.all() {
            if !smooth {
                self.surface
                    .set_texture_sampler(gpu, picture, &self.sharp, false)?;
            }
        }
        Ok(())
    }

    /// Makes the liquid of a map ready, in front of its layers.
    fn liquids(&mut self, item: &TileMapItem, ctx: &StepContext<'_>) -> GraphicsResult<()> {
        let world = GMat4::from_cols_array_2d(&item.world);
        let [tw, th] = item.grid.tile_size();
        let size = [
            item.map.tile_size,
            item.map.tile_size * th as f32 / tw as f32,
        ];
        let Some(rules) = item.grid.liquid_rules().filter(|_| world.is_finite()) else {
            return Ok(());
        };
        let (gpu, exact) = (ctx.gpu, world.as_dmat4());
        for (at, _) in item.grid.liquid_chunks() {
            let model = corner_of(exact, at, size, DVec3::ZERO);
            let most = [size[0], -size[1]].map(|v| v * CHUNK_SIZE as f32);
            if !in_view(ctx.view.view_projection * model, [0.0, 0.0], most) {
                continue;
            }
            let versions = liquid::versions(&item.grid, at);
            let key = (item.entity, at);
            if self
                .pools
                .get(&key)
                .is_none_or(|p| (p.grid, p.versions) != (item.id, versions))
            {
                let mut parts = Vec::new();
                for (kind, [body, surface]) in liquid::shapes(&item.grid, at, size) {
                    let Some((_, look)) = rules.kind(kind) else {
                        continue;
                    };
                    let color = look.color();
                    let line = look.surface().unwrap_or(color);
                    for (shape, color) in [(body, color), (surface, line)] {
                        if shape.indices.is_empty() {
                            continue;
                        }
                        let mut mesh = GpuMesh::upload(gpu, &shape.vertices, &shape.indices)?;
                        mesh.set_face_policy(MeshFacePolicy::DoubleSided);
                        parts.push((mesh, color));
                    }
                }
                let new = Pool {
                    grid: item.id,
                    versions,
                    parts,
                    seen: self.frame,
                };
                if let Some(old) = self.pools.insert(key, new) {
                    for (mut mesh, _) in old.parts {
                        mesh.release(gpu)?;
                    }
                }
            }
            let Some(pool) = self.pools.get_mut(&key) else {
                continue;
            };
            pool.seen = self.frame;
            let order = SeeThrough {
                layer: item
                    .map
                    .layer
                    .saturating_add(item.grid.layers().len() as i32),
                distance: ctx.view.distance(world.w_axis.truncate()),
            };
            for (mesh, color) in &pool.parts {
                let tint = [0, 1, 2, 3].map(|i| {
                    let own = if i == 3 {
                        f32::from(color[3]) / 255.0
                    } else {
                        linear(color[i])
                    };
                    item.map.tint[i] * own
                });
                let material = Material {
                    tint,
                    transparent: true,
                    depth_write: false,
                    ..Material::textured(&self.white.view)
                };
                let placed = Placed {
                    mesh: mesh.clone(),
                    model: Mat4::from_glam(model),
                    material: unlit(material),
                    casts_shadow: false,
                    closed: false,
                };
                self.shown.push((order, placed));
            }
        }
        Ok(())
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
        let made_of = (item.id, version, item.map.tile_size.to_bits());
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
            if old.made_of == made_of {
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
            made_of,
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
}

impl StandardPart for TileMaps {
    fn name(&self) -> &str {
        "tile maps"
    }

    fn problems(&self) -> &[String] {
        &self.pictures.problems
    }

    fn draw(&mut self, step: Step, ctx: &mut StepContext<'_>) -> GraphicsResult<()> {
        if step == Step::Prepare {
            let empty = TileMapFrame::default();
            self.arrange(ctx.snapshot.get().unwrap_or(&empty), ctx)?;
        }
        Ok(())
    }

    fn see_through(&self, _view: &super::SceneView) -> Vec<SeeThrough> {
        self.shown.iter().map(|(at, _)| *at).collect()
    }

    fn draw_see_through(
        &mut self,
        items: &[usize],
        ctx: &mut StepContext<'_>,
    ) -> GraphicsResult<()> {
        let draws: Vec<_> = items.iter().map(|&i| self.shown[i].1.draw()).collect();
        draw(&mut self.surface, &draws, ctx)
    }

    fn release(&mut self, gpu: &Gpu) -> GraphicsResult<()> {
        self.shown.clear();
        for (_, mut chunk) in self.chunks.drain() {
            for part in &mut chunk.parts {
                part.mesh.release(gpu)?;
            }
        }
        for (_, pool) in self.pools.drain() {
            for (mut mesh, _) in pool.parts {
                mesh.release(gpu)?;
            }
        }
        self.pictures.clear();
        self.surface.release(gpu)
    }
}

fn path(item: &TileMapItem, set: &Tileset) -> String {
    let path = item.folder.join(&set.image);
    let path = path.to_string_lossy().replace('\\', "/");
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        if part == ".." && parts.last().is_some_and(|p| *p != "..") {
            parts.pop();
        } else if part != "." {
            parts.push(part);
        }
    }
    parts.join("/")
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
