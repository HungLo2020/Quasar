//! Copying bytes and pixels to the GPU in command order.
use crate::{Gpu, GraphicsResult, error};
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
    let capacity = size
        .checked_next_power_of_two()
        .unwrap_or(size)
        .min(aligned_limit);
    *slot = Some(gpu.device.create_buffer(&BufferDescriptor {
        label: Some(label),
        size: capacity,
        usage,
        mapped_at_creation: false,
    }));
    Ok(true)
}
/// Immutable staging data retained by native command buffers. No submission receipts.
pub fn staging_buffer(gpu: &Gpu, label: &str, data: &[u8]) -> Buffer {
    use vulkanic_gal::util::DeviceExt;
    gpu.device.create_buffer_init(&util::BufferInitDescriptor {
        label: Some(label),
        contents: data,
        usage: BufferUsages::MAP_WRITE | BufferUsages::COPY_SRC,
    })
}

/// Several buffer uploads packed into one staging buffer.
///
/// Each [`staging_buffer`] call allocates a mapped GPU buffer; a renderer that
/// uploads several tables per frame (lights, shadows, instances, frame
/// constants) pays that allocation once per table. A batch keeps the same
/// guarantee (the command buffer owns an immutable copy of exactly these
/// bytes, so pending or reordered frames stay valid) with one allocation:
/// queue the writes, then [`StagingBatch::encode`] them into the encoder
/// before the first pass that reads any of the targets.
///
/// Offsets and lengths must be multiples of [`COPY_BUFFER_ALIGNMENT`] (4),
/// as for any buffer copy.
#[derive(Debug, Default)]
pub struct StagingBatch {
    bytes: Vec<u8>,
    copies: Vec<(Buffer, u64, u64, u64)>,
}

impl StagingBatch {
    pub fn new() -> Self {
        Self::default()
    }

    /// Queues `data` to land at `offset` in `target`. Empty writes are ignored.
    pub fn write(&mut self, target: &Buffer, offset: u64, data: &[u8]) {
        if data.is_empty() {
            return;
        }
        debug_assert_eq!(offset % COPY_BUFFER_ALIGNMENT, 0, "unaligned copy offset");
        debug_assert_eq!(
            data.len() as u64 % COPY_BUFFER_ALIGNMENT,
            0,
            "unaligned copy size"
        );
        let source = self.bytes.len() as u64;
        self.bytes.extend_from_slice(data);
        let padded = self
            .bytes
            .len()
            .next_multiple_of(COPY_BUFFER_ALIGNMENT as usize);
        self.bytes.resize(padded, 0);
        self.copies
            .push((target.clone(), source, offset, data.len() as u64));
    }

    pub fn is_empty(&self) -> bool {
        self.copies.is_empty()
    }

    /// Total staged bytes, including alignment padding.
    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    /// Creates one staging buffer and encodes every queued copy, in the order
    /// they were written. Leaves the batch empty for reuse.
    pub fn encode(&mut self, gpu: &Gpu, encoder: &mut CommandEncoder, label: &str) {
        if self.copies.is_empty() {
            self.bytes.clear();
            return;
        }
        let staging = staging_buffer(gpu, label, &self.bytes);
        for (target, source, offset, size) in self.copies.drain(..) {
            encoder.copy_buffer_to_buffer(&staging, source, &target, offset, size);
        }
        self.bytes.clear();
    }
}

/// Encode an RGBA8 upload in command order, including WebGPU row alignment.
/// Unlike Queue::write_texture this transfer is inside caller timestamp intervals.
pub fn upload_rgba8(
    gpu: &Gpu,
    encoder: &mut CommandEncoder,
    texture: &Texture,
    pixels: &[u8],
) -> GraphicsResult<()> {
    let row = texture
        .width()
        .checked_mul(4)
        .ok_or_else(|| error("upload size overflow"))?;
    if texture.dimension() != TextureDimension::D2
        || texture.depth_or_array_layers() != 1
        || texture.sample_count() != 1
        || texture.mip_level_count() != 1
        || !matches!(
            texture.format(),
            TextureFormat::Rgba8Unorm | TextureFormat::Rgba8UnormSrgb
        )
        || !texture.usage().contains(TextureUsages::COPY_DST)
        || pixels.len() as u64 != u64::from(row) * u64::from(texture.height())
    {
        return Err(error(
            "upload requires matching RGBA8 pixels and a single-layer COPY_DST texture",
        ));
    }
    let stride = row.div_ceil(COPY_BYTES_PER_ROW_ALIGNMENT) * COPY_BYTES_PER_ROW_ALIGNMENT;
    let size = u64::from(stride) * u64::from(texture.height());
    if size > gpu.device.limits().max_buffer_size || size > 256 * 1024 * 1024 {
        return Err(error(
            "texture staging upload exceeds native limits or 256 MiB budget",
        ));
    }
    let padded;
    let bytes = if stride == row {
        pixels
    } else {
        padded = pixels
            .chunks_exact(row as usize)
            .flat_map(|r| {
                r.iter()
                    .copied()
                    .chain(std::iter::repeat_n(0, (stride - row) as usize))
            })
            .collect::<Vec<_>>();
        &padded
    };
    let source = staging_buffer(gpu, "RGBA8 upload", bytes);
    encoder.copy_buffer_to_texture(
        TexelCopyBufferInfo {
            buffer: &source,
            layout: TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(stride),
                rows_per_image: Some(texture.height()),
            },
        },
        texture.as_image_copy(),
        texture.size(),
    );
    Ok(())
}
