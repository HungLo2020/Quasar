//! Light per cell for uploaded geometry ([`VoxelRenderer::set_chunk_light`]).
use super::*;
use quasar_voxel::LightBrick;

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

    fn drop_slot(&mut self, key: ChunkKey, frame: u64) -> bool {
        let Some(slot) = self.slots.remove(&key) else {
            return false;
        };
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

    fn make_room(&mut self, gpu: &Gpu) -> GraphicsResult<()> {
        let need = u64::from(self.end) * 4;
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
        if let Some(old) = &self.buffer {
            let mut encoder = gpu.encoder("voxel cell light");
            encoder.copy_buffer_to_buffer(old, 0, &buffer, 0, have);
            gpu.queue.submit([encoder.finish()]);
        }
        self.buffer = Some(buffer);
        Ok(())
    }
}

impl VoxelRenderer {
    /// Lights the geometry of `key` by the cells of `light`, instead of the
    /// light that was baked into it when it was meshed. New light is only
    /// this call: the geometry stays as it is, so light can follow a grid
    /// that moves. `quasar-voxel-world`'s `GridLight::brick` makes it for a
    /// moving grid, `LightEngine::brick` for the world around it.
    ///
    /// The light counts for one unit of the geometry each (a cell, or 2, 4,
    /// ... in a [coarser level](ChunkPlacement::scale)), from the chunk's
    /// corner. It may come before the geometry, and stays when that is
    /// uploaded again. [`remove`](Self::remove) and
    /// [`clear_chunk_light`](Self::clear_chunk_light) take it away.
    ///
    /// The built-in shading and all [programs](VoxelPrograms) see it in the
    /// same places as baked light: see [`VoxelPrograms`]. As with baked
    /// light, the built-in shading needs [`VoxelShading::voxel_light`].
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
                lights.drop_slot(key, self.frame);
                let first = lights.free.get_mut(&size).and_then(Vec::pop);
                let first = first.unwrap_or_else(|| {
                    lights.end += size;
                    lights.end - size
                });
                let had = lights.buffer.clone();
                if let Err(e) = lights.make_room(gpu) {
                    lights.free.entry(size).or_default().push(first);
                    return Err(e);
                }
                if had != lights.buffer {
                    self.resources_generation += 1;
                }
                let slot = Slot { first, edge };
                lights.slots.insert(key, slot);
                slot
            }
        };
        let bytes = &mut lights.bytes;
        bytes.clear();
        bytes.extend(light.words().iter().flat_map(|w| w.to_ne_bytes()));
        if let Some(buffer) = &lights.buffer {
            let at = u64::from(slot.first) * 4;
            gpu.queue.write_buffer(buffer, at, bytes);
        }
        self.point_to_light(key);
        Ok(())
    }

    /// Goes back to the light baked into the geometry of `key`. Returns
    /// whether it had other light.
    pub fn clear_chunk_light(&mut self, key: ChunkKey) -> bool {
        let had = self.cell_lights.drop_slot(key, self.frame);
        if had {
            self.point_to_light(key);
        }
        had
    }

    /// Whether the geometry of `key` has light of its own
    /// ([`set_chunk_light`](Self::set_chunk_light)).
    pub fn has_chunk_light(&self, key: ChunkKey) -> bool {
        self.cell_lights.slots.contains_key(&key)
    }

    fn point_to_light(&mut self, key: ChunkKey) {
        let light = self.cell_lights.instance(key);
        if let Some(chunk) = self.chunks.get(&key) {
            let instance = &mut self.instances[chunk.instance as usize];
            if instance[6..8] != light {
                instance[6..8].copy_from_slice(&light);
                self.instances_dirty = true;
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
        }
    }
}
