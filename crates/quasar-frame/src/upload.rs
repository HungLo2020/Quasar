//! Copying bytes and pixels to the GPU in command order.
use crate::texels::TextureCopy;
use crate::{Gpu, GraphicsResult, TextureRegion, error};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use vulkanic_gal::*;

/// Grow a native COPY_DST buffer without invalidating references held by older commands.
/// Returns true when bindings must be recreated. Callers encode their writes in command order.
pub fn grow_buffer(
    gpu: &Gpu,
    slot: &mut Option<Buffer>,
    label: &str,
    size: u64,
    usage: BufferUsages,
) -> GraphicsResult<bool> {
    let limit = if usage.contains(BufferUsages::STORAGE) {
        gpu.device
            .limits()
            .max_storage_buffer_binding_size
            .min(gpu.device.limits().max_buffer_size)
    } else {
        gpu.device.limits().max_buffer_size
    };
    if size == 0 || !size.is_multiple_of(COPY_BUFFER_ALIGNMENT) || size > limit {
        return Err(error("buffer size exceeds native limits or copy alignment"));
    }
    let usage = usage | BufferUsages::COPY_DST;
    if slot
        .as_ref()
        .is_some_and(|b| b.size() >= size && b.usage() == usage)
    {
        return Ok(false);
    }
    let aligned_limit = limit / COPY_BUFFER_ALIGNMENT * COPY_BUFFER_ALIGNMENT;
    let mut capacity = size
        .checked_next_power_of_two()
        .unwrap_or(size)
        .min(aligned_limit);
    let bound = gpu.device.limits().max_uniform_buffer_binding_size;
    if usage.contains(BufferUsages::UNIFORM) && size <= bound {
        // Still small enough to be bound whole.
        capacity = capacity.min(bound);
    }
    *slot = Some(gpu.device.create_buffer(&BufferDescriptor {
        label: Some(label),
        size: capacity,
        usage,
        mapped_at_creation: false,
    }));
    Ok(true)
}
/// Buffers for uploads that are kept from frame to frame. Each [`Gpu`] has one,
/// for all renderers on it.
///
/// A buffer comes back when the graphics card is done with the commands that
/// read it, at the next submission or poll after that. One whose commands are
/// never submitted is freed with them.
#[derive(Debug, Default)]
pub(crate) struct StagingPool(Mutex<Vec<Buffer>>);

impl StagingPool {
    /// The most bytes to keep while no commands use them. What a loading screen
    /// needs beyond that is freed again.
    const KEPT: u64 = 8 << 20;
    /// Small enough for the few numbers of most passes.
    const SMALLEST: u64 = 16 << 10;

    fn free(&self) -> MutexGuard<'_, Vec<Buffer>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn clear(&self) {
        self.free().clear();
    }

    /// A mapped buffer with room for `size` bytes.
    fn take(&self, device: &Device, size: u64) -> Buffer {
        let mut free = self.free();
        let fitting = free.iter().enumerate().filter(|(_, b)| b.size() >= size);
        if let Some((i, _)) = fitting.min_by_key(|(_, b)| b.size()) {
            return free.swap_remove(i);
        }
        drop(free);
        device.create_buffer(&BufferDescriptor {
            label: Some("uploads"),
            size: size
                .max(Self::SMALLEST)
                .checked_next_power_of_two()
                .unwrap_or(size),
            usage: BufferUsages::MAP_WRITE | BufferUsages::COPY_SRC,
            mapped_at_creation: true,
        })
    }

    /// Takes a mapped buffer back. If that is too much to keep, the largest
    /// ones go: small ones are needed again in every frame, while one for a
    /// large texture would keep the room for itself.
    fn give(&self, buffer: Buffer) {
        let mut free = self.free();
        free.push(buffer);
        let mut kept: u64 = free.iter().map(Buffer::size).sum();
        while kept > Self::KEPT {
            let sizes = free.iter().enumerate();
            let Some((largest, _)) = sizes.max_by_key(|(_, b)| b.size()) else {
                break;
            };
            kept -= free.swap_remove(largest).size();
        }
    }

    /// Lets the commands in `encoder` read a buffer that is written, and takes
    /// it back after them.
    fn lend(self: &Arc<Self>, encoder: &CommandEncoder, buffer: &Buffer) {
        buffer.unmap();
        let (pool, back) = (Arc::downgrade(self), buffer.clone());
        encoder.map_buffer_on_submit(buffer, MapMode::Write, .., move |mapped| {
            if let (Ok(()), Some(pool)) = (mapped, pool.upgrade()) {
                pool.give(back);
            }
        });
    }
}

/// Copies `data` to a buffer that commands in `encoder` can copy from: its
/// first bytes are those of `data`. Only `encoder` may use it, since the next
/// upload gets it when these commands are done.
///
/// For uploads to several places, a [`StagingBatch`] is simpler.
pub fn staging_buffer(gpu: &Gpu, encoder: &CommandEncoder, data: &[u8]) -> Buffer {
    let buffer = gpu.staging.take(&gpu.device, data.len() as u64);
    fill(&buffer, 0, data);
    gpu.staging.lend(encoder, &buffer);
    buffer
}

/// Writes to a mapped buffer. Only a lost device has none, and says so itself.
fn fill(buffer: &Buffer, start: u64, data: &[u8]) {
    if data.is_empty() {
        return;
    }
    let padded = (data.len() as u64).next_multiple_of(COPY_BUFFER_ALIGNMENT);
    if let Ok(mut mapped) = buffer.get_mapped_range_mut(start..start + padded) {
        mapped.slice(..data.len()).copy_from_slice(data);
    }
}

/// Several uploads to buffers and textures, copied in command order.
///
/// Queue the writes, then [`encode`](StagingBatch::encode) them before the first
/// pass that reads any of the targets. The bytes go straight into memory that
/// the graphics card reads, which [`Gpu`] keeps for later frames. Commands that
/// wait or run in another order still find exactly the bytes written for them.
///
/// Offsets and lengths must be multiples of [`COPY_BUFFER_ALIGNMENT`] (4),
/// as for any buffer copy.
#[derive(Debug)]
pub struct StagingBatch {
    device: Device,
    pool: Arc<StagingPool>,
    /// The ones written so far, and how many bytes of each.
    buffers: Vec<(Buffer, u64)>,
    /// Each from one of `buffers`.
    copies: Vec<(usize, Copy)>,
    receipt: Receipt,
}

/// Goes with writes until they arrive. If it is dropped before that, they never
/// will.
#[derive(Debug, Default)]
struct Receipt(Vec<Arc<AtomicBool>>);

impl Receipt {
    fn arrived(mut self) {
        self.0.clear();
    }
}

impl Drop for Receipt {
    fn drop(&mut self) {
        for lost in &self.0 {
            lost.store(true, Ordering::Release);
        }
    }
}

#[derive(Debug)]
enum Copy {
    Buffer {
        target: Buffer,
        source: u64,
        offset: u64,
        size: u64,
    },
    Texture(TextureCopy),
    /// From another buffer.
    From(Buffer, Buffer, u64),
}

impl StagingBatch {
    pub fn new(gpu: &Gpu) -> Self {
        Self {
            device: gpu.device.clone(),
            pool: gpu.staging.clone(),
            buffers: Vec::new(),
            copies: Vec::new(),
            receipt: Receipt::default(),
        }
    }

    /// Makes room for `size` bytes from a multiple of `align`. Returns where
    /// they start in the last buffer.
    fn room(&mut self, size: u64, align: u64) -> u64 {
        if let Some((buffer, used)) = self.buffers.last_mut() {
            let start = used.next_multiple_of(align);
            if start + size <= buffer.size() {
                *used = start + size;
                return start;
            }
        }
        // Twice as large as the one before, so that many small writes end up
        // in few buffers.
        let before = self.buffers.last().map_or(0, |(b, _)| b.size());
        let least = size.max((before * 2).min(1 << 20));
        self.buffers
            .push((self.pool.take(&self.device, least), size));
        0
    }

    /// Queues `data` to land at `offset` in `target`. Empty writes are ignored.
    pub fn write(&mut self, target: &Buffer, offset: u64, data: &[u8]) {
        if data.is_empty() {
            return;
        }
        let size = data.len() as u64;
        debug_assert_eq!(offset % COPY_BUFFER_ALIGNMENT, 0, "unaligned copy offset");
        debug_assert_eq!(size % COPY_BUFFER_ALIGNMENT, 0, "unaligned copy size");
        // Mapped ranges start at multiples of it.
        let source = self.room(size, MAP_ALIGNMENT);
        let last = self.buffers.len() - 1;
        fill(&self.buffers[last].0, source, data);
        let copy = Copy::Buffer {
            target: target.clone(),
            source,
            offset,
            size,
        };
        self.copies.push((last, copy));
    }

    /// Queues `texels` for `region` of `texture`, such as a tile of an atlas
    /// that moves: rows without padding, from the top, layer after layer.
    ///
    /// The graphics card copies rows that are 256 bytes apart. A narrow region
    /// with many rows, such as the side of a volume that follows the camera, is
    /// copied in up to 64 parts that share that space.
    pub fn write_texture(
        &mut self,
        texture: &Texture,
        region: &TextureRegion,
        texels: &[u8],
    ) -> GraphicsResult<()> {
        let mut copy = TextureCopy::new(texture, region, texels)?;
        if copy.size() == 0 {
            return Ok(());
        }
        // Copies start at a multiple of a block's bytes too, at most 16.
        let start = self.room(copy.size(), MAP_ALIGNMENT.max(16));
        let last = self.buffers.len() - 1;
        let end = start + copy.size();
        if let Ok(mut mapped) = self.buffers[last].0.get_mapped_range_mut(start..end) {
            copy.write(mapped.slice(..), texels);
        }
        copy.start_at(start);
        self.copies.push((last, Copy::Texture(copy)));
        Ok(())
    }

    /// Queues a copy of the first `size` bytes of `from` to `to`, after the
    /// writes so far and before later ones: for a buffer that has to grow.
    pub fn copy(&mut self, from: &Buffer, to: &Buffer, size: u64) {
        let copy = Copy::From(from.clone(), to.clone(), size);
        self.copies.push((0, copy));
    }

    /// Sets `lost` if what is written so far never gets to the graphics card,
    /// because the batch is dropped, or the commands that it was encoded into
    /// are never submitted. Whoever writes only what changed then has to write
    /// everything again, as a [`DiffBuffer`](crate::DiffBuffer) does.
    pub fn set_if_lost(&mut self, lost: Arc<AtomicBool>) {
        self.receipt.0.push(lost);
    }

    pub fn is_empty(&self) -> bool {
        self.copies.is_empty()
    }

    /// Total staged bytes, including alignment padding.
    pub fn len(&self) -> usize {
        self.buffers.iter().map(|(_, used)| *used as usize).sum()
    }

    /// Encodes every queued copy, in the order they were written. Leaves the
    /// batch empty for reuse.
    pub fn encode(&mut self, encoder: &mut CommandEncoder) {
        for (buffer, _) in &self.buffers {
            self.pool.lend(encoder, buffer);
        }
        for (from, copy) in self.copies.drain(..) {
            let staging = self.buffers.get(from).map(|(buffer, _)| buffer);
            match (copy, staging) {
                (
                    Copy::Buffer {
                        target,
                        source,
                        offset,
                        size,
                    },
                    Some(staging),
                ) => encoder.copy_buffer_to_buffer(staging, source, &target, offset, size),
                (Copy::Texture(copy), Some(staging)) => copy.encode(encoder, staging),
                (Copy::From(from, to, size), _) => {
                    encoder.copy_buffer_to_buffer(&from, 0, &to, 0, size);
                }
                (_, None) => unreachable!("a write has its buffer"),
            }
        }
        self.buffers.clear();
        if !self.receipt.0.is_empty() {
            let receipt = std::mem::take(&mut self.receipt);
            encoder.on_submitted_work_done(move || receipt.arrived());
        }
    }
}

impl Drop for StagingBatch {
    /// Those that were not encoded are still mapped.
    fn drop(&mut self) {
        for (buffer, _) in self.buffers.drain(..) {
            self.pool.give(buffer);
        }
    }
}

/// Encodes an RGBA8 upload of a whole texture in command order. Unlike
/// `Queue::write_texture`, it is inside the timestamps of the encoder. A
/// [`StagingBatch`] writes parts, other formats and several textures at once.
pub fn upload_rgba8(
    gpu: &Gpu,
    encoder: &mut CommandEncoder,
    texture: &Texture,
    pixels: &[u8],
) -> GraphicsResult<()> {
    if !matches!(
        texture.format(),
        TextureFormat::Rgba8Unorm | TextureFormat::Rgba8UnormSrgb
    ) {
        return Err(error("upload_rgba8 takes an RGBA8 texture"));
    }
    let mut batch = StagingBatch::new(gpu);
    batch.write_texture(texture, &TextureRegion::level(texture, 0), pixels)?;
    batch.encode(encoder);
    Ok(())
}
