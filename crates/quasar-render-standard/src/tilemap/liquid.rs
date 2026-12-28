//! The shapes of liquid in a chunk of a tile map.
use super::*;
use quasar_systems::tilemap::Liquid;
use std::collections::BTreeMap;

/// How much of a tile the line on top of a liquid takes.
const LINE: f32 = 0.12;

/// Corners and the order they are drawn in.
#[derive(Default)]
pub(super) struct Shape {
    pub vertices: Vec<Vertex>,
    pub indices: Vec<u32>,
}

impl Shape {
    /// The area from `left` to `right` between a top and a bottom that are
    /// given for both ends. In tiles, y grows downwards.
    fn add(&mut self, [left, right]: [f32; 2], top: [f32; 2], bottom: [f32; 2], size: [f32; 2]) {
        let first = self.vertices.len() as u32;
        let corners = [
            (left, top[0]),
            (right, top[1]),
            (right, bottom[1]),
            (left, bottom[0]),
        ];
        self.vertices.extend(corners.map(|(x, y)| Vertex {
            position: [x * size[0], -y * size[1], 0.0],
            normal: [0.0, 0.0, 1.0],
            uv: [0.0; 2],
        }));
        self.indices.extend([0, 2, 1, 0, 3, 2].map(|i| first + i));
    }
}

/// What a chunk's shapes depend on: its own liquid and that beside it, both
/// with the liquid above.
pub(super) fn versions(grid: &Grid, (x, y): (i32, i32)) -> [u64; 6] {
    std::array::from_fn(|i| {
        let at = (x - 1 + i as i32 % 3, y - i as i32 / 3);
        grid.liquid_chunk(at).map_or(0, |c| c.version())
    })
}

/// The shapes in a chunk by kind, each with the line on top of it. `size` is
/// that of a tile.
pub(super) fn shapes(grid: &Grid, at: (i32, i32), size: [f32; 2]) -> BTreeMap<u8, [Shape; 2]> {
    let mut out: BTreeMap<u8, [Shape; 2]> = BTreeMap::new();
    let (left, top) = (at.0 * CHUNK_SIZE, at.1 * CHUNK_SIZE);
    // How high the liquid stands in a place, and whether there is more above.
    let stands = |x: i32, y: i32, kind: u8| -> Option<(f32, bool)> {
        let own = grid.liquid(x, y);
        if own.is_none() || own.kind() != kind {
            return None;
        }
        let deep = grid.liquid(x, y - 1).kind() == kind;
        Some(if deep {
            (1.0, true)
        } else {
            (own.part(), false)
        })
    };
    for y in 0..CHUNK_SIZE {
        // A row of whole tiles is one shape.
        let mut whole: Option<(u8, i32)> = None;
        for x in 0..=CHUNK_SIZE {
            let liquid = if x < CHUNK_SIZE {
                grid.liquid(left + x, top + y)
            } else {
                Liquid::NONE
            };
            let kind = liquid.kind();
            let own = stands(left + x, top + y, kind).filter(|_| kind != 0);
            let is_whole = own.is_some_and(|(_, deep)| deep);
            if let Some((of, from)) = whole
                && !(is_whole && of == kind)
            {
                let y = y as f32;
                let shape = &mut out.entry(of).or_default()[0];
                shape.add([from as f32, x as f32], [y; 2], [y + 1.0; 2], size);
                whole = None;
            }
            let Some((high, deep)) = own else { continue };
            if deep {
                whole.get_or_insert((kind, x));
                continue;
            }
            // The surface goes over into that of the tiles beside it.
            let ends = [-1, 1].map(|side| match stands(left + x + side, top + y, kind) {
                Some((other, _)) => (high + other) / 2.0,
                None => high,
            });
            let (across, bottom) = ([x as f32, x as f32 + 1.0], y as f32 + 1.0);
            let top = ends.map(|high| bottom - high);
            let line = ends.map(|high| bottom - (high - LINE).max(0.0));
            let [body, surface] = out.entry(kind).or_default();
            body.add(across, line, [bottom; 2], size);
            surface.add(across, top, line, size);
        }
    }
    out
}

/// The liquid in a chunk.
pub(super) struct Pool {
    /// The grid, the size of a tile and [`versions`].
    made_of: (u64, [u32; 2], [u64; 6]),
    /// Each with its color.
    parts: Vec<(GpuMesh, [u8; 4])>,
    seen: u64,
}

pub(super) type Pools = HashMap<(Entity, (i32, i32)), Pool>;

impl TileMaps {
    pub(super) fn release_liquids(&mut self, gpu: &Gpu) -> GraphicsResult<()> {
        for (_, pool) in self.pools.drain() {
            for (mut mesh, _) in pool.parts {
                mesh.release(gpu)?;
            }
        }
        Ok(())
    }

    /// Makes the liquid of maps ready, in front of their layers.
    pub(super) fn liquids(
        &mut self,
        maps: &[TileMapItem],
        ctx: &StepContext<'_>,
    ) -> GraphicsResult<()> {
        for item in maps {
            self.liquid(item, ctx)?;
        }
        let now = self.frame;
        for (_, old) in self.pools.extract_if(|_, p| now - p.seen > KEEP) {
            for (mut mesh, _) in old.parts {
                mesh.release(ctx.gpu)?;
            }
        }
        Ok(())
    }

    /// Makes the liquid of a map ready, in front of its layers.
    fn liquid(&mut self, item: &TileMapItem, ctx: &StepContext<'_>) -> GraphicsResult<()> {
        let world = item.world;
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
            let made_of = (item.id, size.map(f32::to_bits), versions(&item.grid, at));
            let key = (item.entity, at);
            if self.pools.get(&key).is_none_or(|p| p.made_of != made_of) {
                let mut parts = Vec::new();
                for (kind, [body, surface]) in shapes(&item.grid, at, size) {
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
                    made_of,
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
                    before: None,
                    mesh: mesh.clone(),
                    model,
                    material: unlit(material),
                    casts_shadow: false,
                    pose: 0,
                    closed: false,
                };
                self.shown.push((order, placed));
            }
        }
        Ok(())
    }
}
