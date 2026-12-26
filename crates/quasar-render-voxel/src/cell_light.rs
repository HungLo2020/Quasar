//! Light per cell for uploaded geometry ([`VoxelRenderer::set_chunk_light`])
//! and for other grids ([`VoxelRenderer::set_light_reaches`]).
use crate::upload::send;
use crate::{ChunkKey, VoxelRenderer};
use quasar_frame::{Gpu, GraphicsResult, StagingBatch, error};
use quasar_math::{DMat3, DVec3, IVec3, Vec3};
use quasar_voxel::{FxHashMap, GridId, GridTransform, LightBrick};
use std::collections::HashMap;
use vulkanic_gal::*;

/// The light of one grid as it counts on others: see
/// [`VoxelRenderer::set_light_reaches`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LightReach {
    /// The grid that has the light. It has to be [placed](VoxelRenderer::set_grid).
    pub of: GridId,
    /// The only grid it counts on, or `None` for all others. Of several for
    /// the same grid, the first one in the list counts.
    pub on: Option<GridId>,
    /// Which chunks of `of`, the first one and one past the last. Those
    /// without [light](VoxelRenderer::set_chunk_light) are open sky.
    pub chunks: (IVec3, IVec3),
    /// Where the sky is, in the space of `of`: what is below the chunks is
    /// in their shade. `None` for light that ends with them.
    pub sky: Option<Vec3>,
}

/// Room for what a view needs besides the light of the chunks, in words: how many reaches there
/// are, those (`reach_light` in voxel.wgsl), and their tables of chunks.
const HEAD: u32 = 1 << 16;
const REACH_FIRST: usize = 4;
const REACH_WORDS: usize = 24;
const MOST_REACHES: usize = 128;

/// Where a chunk's light is in the buffer, in words.
#[derive(Clone, Copy, Debug)]
struct Slot {
    first: u32,
    edge: u32,
}

/// The light of all chunks that have it apart from their geometry, in one
/// buffer.
#[derive(Default)]
pub(crate) struct CellLights {
    pub(crate) buffer: Option<Buffer>,
    slots: FxHashMap<ChunkKey, Slot>,
    /// Words in use or free, from the start of the buffer.
    end: u32,
    /// Free places, by size.
    free: HashMap<u32, Vec<u32>>,
    /// Places that become free when a frame is done.
    leaving: std::collections::VecDeque<(u64, u32, u32)>,
    bytes: Vec<u8>,
    /// Those for all grids first.
    reaches: Vec<LightReach>,
    /// Which chunks are where, for all of `reaches`, one after the other,
    /// with where each begins. Made again after `slots` changed.
    tables: Vec<u32>,
    starts: Vec<u32>,
    /// The cells along a chunk's edge, for each of `reaches`.
    edges: Vec<u32>,
    tables_old: bool,
}

fn words(edge: u32) -> u32 {
    LightBrick::len(edge) as u32
}

impl CellLights {
    /// What an instance needs to find a chunk's light: the first word plus
    /// one (0 for none) and the cells along the chunk's edge.
    pub(crate) fn instance(&self, key: ChunkKey) -> [u32; 2] {
        let slot = self.slots.get(&key);
        slot.map_or([0; 2], |s| [s.first + 1, s.edge])
    }

    /// `GridData::light` in voxel.wgsl, when the [head](Self::head) begins at
    /// word `reaches`.
    pub(crate) fn numbers(&self, grid: GridId, reaches: u32) -> [u32; 4] {
        if self.reaches.is_empty() {
            return [0; 4];
        }
        let number = |f: &dyn Fn(&LightReach) -> bool| {
            let at = self.reaches.iter().position(f);
            at.map_or(0, |i| i as u32 + 1)
        };
        let all = self.reaches.iter().filter(|r| r.on.is_none()).count();
        let own = number(&|r| r.on.is_none() && r.of == grid);
        [own, number(&|r| r.on == Some(grid)), all as u32, reaches]
    }

    pub(crate) fn has_reaches(&self) -> bool {
        !self.reaches.is_empty()
    }

    /// Finds the chunks of the reaches again if they changed.
    pub(crate) fn look_up(&mut self) {
        if !self.tables_old {
            return;
        }
        self.tables.clear();
        self.starts.clear();
        self.edges.clear();
        for reach in &self.reaches {
            self.starts.push(self.tables.len() as u32);
            let (min, max) = reach.chunks;
            let mut edge = 0;
            for z in min.z..max.z {
                for y in min.y..max.y {
                    for x in min.x..max.x {
                        let key = ChunkKey::new(reach.of, IVec3::new(x, y, z));
                        let [first, cells] = self.instance(key);
                        self.tables.push(first);
                        edge = edge.max(cells);
                    }
                }
            }
            // Without any light the size makes no difference.
            self.edges.push(edge.max(1));
        }
        self.tables_old = false;
    }

    /// The words from `first` on that tell what [reaches](LightReach) others,
    /// for a camera at `camera`, after [`Self::look_up`]; nothing if no grid's
    /// light does.
    pub(crate) fn head(
        &self,
        camera: DVec3,
        first: u32,
        place: impl Fn(GridId) -> Option<(GridTransform, f64)>,
    ) -> Vec<u32> {
        if self.reaches.is_empty() {
            return Vec::new();
        }
        let tables = REACH_FIRST + MOST_REACHES * REACH_WORDS;
        let mut head = vec![0; tables + self.tables.len()];
        head[tables..].copy_from_slice(&self.tables);
        for (i, (reach, start)) in self.reaches.iter().zip(&self.starts).enumerate() {
            let out = &mut head[REACH_FIRST + i * REACH_WORDS..][..REACH_WORDS];
            let Some((at, cell)) = place(reach.of) else {
                continue;
            };
            let edge = self.edges[i];
            let turn = DMat3::from_quat(at.rotation.inverse()) * cell.recip();
            let from = turn * (camera - at.position) - (reach.chunks.0 * edge as i32).as_dvec3();
            for row in 0..3 {
                let r = turn.row(row);
                let values = [r.x, r.y, r.z, from[row]];
                for (out, v) in out[row * 4..].iter_mut().zip(values) {
                    *out = (v as f32).to_bits();
                }
            }
            let sky = reach.sky.map_or(Vec3::ZERO, |s| s.normalize_or_zero());
            let size = reach.chunks.1 - reach.chunks.0;
            out[12..15].copy_from_slice(&sky.to_array().map(f32::to_bits));
            out[16..19].copy_from_slice(&size.to_array().map(|v| v as u32));
            out[19] = edge;
            out[20] = first + tables as u32 + start;
        }
        head
    }

    fn drop_slot(&mut self, key: ChunkKey, frame: u64) -> bool {
        let Some(slot) = self.slots.remove(&key) else {
            return false;
        };
        self.tables_old = true;
        self.leaving
            .push_back((frame, words(slot.edge), slot.first));
        true
    }

    pub(crate) fn retire(&mut self, completed: u64) {
        while let Some((frame, words, first)) = self.leaving.front().copied()
            && frame <= completed
        {
            self.leaving.pop_front();
            self.free.entry(words).or_default().push(first);
        }
    }

    /// Makes the buffer hold `words` words. What it has is copied over at once,
    /// or in `staged`.
    fn make_room(
        &mut self,
        gpu: &Gpu,
        staged: Option<&mut StagingBatch>,
        words: u32,
    ) -> GraphicsResult<()> {
        let need = u64::from(words) * 4;
        let have = self.buffer.as_ref().map_or(0, |b| b.size());
        if need <= have {
            return Ok(());
        }
        let most = gpu.device.limits().max_storage_buffer_binding_size;
        if need > most {
            return Err(error("too many chunks with light per cell for this GPU"));
        }
        let size = need.next_power_of_two().max(1 << 20).min(most);
        let buffer = gpu.device.create_buffer(&BufferDescriptor {
            label: Some("voxel cell light"),
            size,
            usage: BufferUsages::STORAGE | BufferUsages::COPY_DST | BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        if let (Some(old), Some(staged)) = (&self.buffer, staged) {
            staged.copy(old, &buffer, have);
        } else if let Some(old) = &self.buffer {
            let mut encoder = gpu.encoder("voxel cell light");
            encoder.copy_buffer_to_buffer(old, 0, &buffer, 0, have);
            gpu.queue.submit([encoder.finish()]);
        }
        self.buffer = Some(buffer);
        Ok(())
    }
}

impl VoxelRenderer {
    /// Gives the view of the pass room for its [head](CellLights::head), if it
    /// needs one. The first view has that before the light of the chunks.
    /// Returns whether the buffer is another one now.
    pub(crate) fn make_room_for_reaches(
        &mut self,
        gpu: &Gpu,
        uploads: &mut StagingBatch,
    ) -> GraphicsResult<bool> {
        // The game may have encoded the uploads of this frame before.
        let mut staged = self.staged.is_some().then_some(uploads);
        let lights = &mut self.cell_lights;
        if lights.reaches.is_empty() || self.views.now().reaches.is_some() && lights.end >= HEAD {
            return Ok(false);
        }
        let had = lights.buffer.clone();
        let mut end = lights.end.max(HEAD);
        if self.views.now().reaches.is_none() {
            lights.make_room(gpu, staged.take(), end.saturating_add(HEAD))?;
            self.views.now_mut().reaches = Some(end);
            end += HEAD;
        } else {
            lights.make_room(gpu, staged.take(), end)?;
        }
        lights.end = end;
        Ok(had != lights.buffer)
    }

    /// Lights the geometry of `key` by the cells of `light`, instead of the
    /// light that was baked into it when it was meshed. New light is only
    /// this call: the geometry stays as it is, so light can follow a grid
    /// that moves. `quasar-voxel-world`'s `GridLight::brick` makes it for a
    /// moving grid, `LightEngine::brick` for the world around it.
    ///
    /// The light counts for one unit of the geometry each (a cell, or 2, 4,
    /// ... in a [coarser level](crate::ChunkPlacement::scale)), from the chunk's
    /// corner. It may come before the geometry, and stays when that is
    /// uploaded again. [`remove`](Self::remove) and
    /// [`clear_chunk_light`](Self::clear_chunk_light) take it away.
    ///
    /// It is also what other grids get, if it [reaches](Self::set_light_reaches)
    /// them.
    ///
    /// The built-in shading and all [programs](crate::VoxelPrograms) see it in the
    /// same places as baked light: see [`VoxelPrograms`]. As with baked
    /// light, the built-in shading needs [`VoxelShading::voxel_light`].
    ///
    /// [`VoxelPrograms`]: crate::VoxelPrograms
    /// [`VoxelShading::voxel_light`]: crate::VoxelShading::voxel_light
    pub fn set_chunk_light(
        &mut self,
        gpu: &Gpu,
        key: ChunkKey,
        light: &LightBrick,
    ) -> GraphicsResult<()> {
        let edge = light.edge();
        let size = words(edge);
        let lights = &mut self.cell_lights;
        let slot = match lights.slots.get(&key) {
            Some(slot) if slot.edge == edge => *slot,
            _ => {
                let first = match lights.free.get_mut(&size).and_then(Vec::pop) {
                    Some(first) => first,
                    None => {
                        let first = lights.end.max(HEAD);
                        let had = lights.buffer.clone();
                        lights.make_room(gpu, self.staged.as_mut(), first.saturating_add(size))?;
                        lights.end = first + size;
                        if had != lights.buffer {
                            self.resources_generation += 1;
                        }
                        first
                    }
                };
                if lights.drop_slot(key, self.frame) {
                    self.retirement.wait_for(self.frame);
                }
                let slot = Slot { first, edge };
                lights.slots.insert(key, slot);
                lights.tables_old = true;
                slot
            }
        };
        let bytes = &mut lights.bytes;
        bytes.clear();
        bytes.extend(light.words().iter().flat_map(|w| w.to_ne_bytes()));
        if let Some(buffer) = &lights.buffer {
            let at = u64::from(slot.first) * 4;
            send(gpu, &mut self.staged, buffer, at, bytes);
        }
        self.point_to_light(key);
        Ok(())
    }

    /// Goes back to the light baked into the geometry of `key`. Returns
    /// whether it had other light.
    pub fn clear_chunk_light(&mut self, key: ChunkKey) -> bool {
        let had = self.cell_lights.drop_slot(key, self.frame);
        if had {
            self.retirement.wait_for(self.frame);
            self.point_to_light(key);
        }
        had
    }

    /// Lets the light of grids count on others, for all that is drawn from
    /// now on: a ship in a world, the ground below it, two ships side by
    /// side. Each spot takes the light of the other grids at its place, in
    /// the shader, so grids move and turn without any new light. The list
    /// takes the place of the last one; without it, each grid has only its
    /// own light.
    ///
    /// For each ship, there is one for all other grids, with the chunks that
    /// `quasar-voxel-world`'s `GridLight` has and where the sky is, and one
    /// with the chunks of the world around the ship, only on it. Both take
    /// the light that [`set_chunk_light`](Self::set_chunk_light) gave those
    /// chunks, whether there is geometry in them or not.
    ///
    /// The built-in shading and all programs that call `surface_light` see
    /// it. A frame costs a look at every reach for each spot, so leave out
    /// ships that are far away. The first ones count if there are more than
    /// 128, or too many chunks in them.
    pub fn set_light_reaches(&mut self, mut reaches: Vec<LightReach>) {
        reaches.sort_by_key(|r| r.on.is_some());
        let mut room = HEAD as i64 - (REACH_FIRST + MOST_REACHES * REACH_WORDS) as i64;
        reaches.retain(|r| {
            let size = (r.chunks.1 - r.chunks.0).max(IVec3::ZERO);
            let chunks = size.to_array().iter().map(|v| i64::from(*v)).product();
            let fits = chunks > 0 && chunks <= room;
            room -= if fits { chunks } else { 0 };
            fits
        });
        reaches.truncate(MOST_REACHES);
        let lights = &mut self.cell_lights;
        let same = |a: &LightReach, b: &LightReach| (a.of, a.chunks) == (b.of, b.chunks);
        lights.tables_old |= lights.reaches.len() != reaches.len()
            || !lights.reaches.iter().zip(&reaches).all(|(a, b)| same(a, b));
        lights.reaches = reaches;
    }

    /// Whether the geometry of `key` has light of its own
    /// ([`set_chunk_light`](Self::set_chunk_light)).
    pub fn has_chunk_light(&self, key: ChunkKey) -> bool {
        self.cell_lights.slots.contains_key(&key)
    }

    fn point_to_light(&mut self, key: ChunkKey) {
        let light = self.cell_lights.instance(key);
        if let Some(chunk) = self.chunks.get(&key) {
            for slot in chunk.instances() {
                if self.instances.get(slot)[6..8] != light {
                    self.instances.change(slot)[6..8].copy_from_slice(&light);
                }
            }
        }
    }

    /// Forgets the light of a grid's chunks, also of those without geometry.
    pub(crate) fn clear_grid_light(&mut self, grid: GridId) {
        let keys = self.cell_lights.slots.keys();
        let mut keys: Vec<ChunkKey> = keys.filter(|k| k.grid == grid).copied().collect();
        keys.sort_unstable();
        for key in keys {
            self.cell_lights.drop_slot(key, self.frame);
            self.retirement.wait_for(self.frame);
        }
    }
}
