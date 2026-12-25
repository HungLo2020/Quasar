//! Writing, copying and reading parts of textures of any color format.
use crate::{Gpu, GraphicsResult, error};
use vulkanic_gal::*;

/// The most bytes that one staging or readback buffer may take.
const MOST_BYTES: u64 = 256 * 1024 * 1024;

/// A box of texels in one mip level of a texture.
///
/// ```
/// use quasar_frame::TextureRegion;
/// // A 16x16 tile of the second mip level, in the fourth layer.
/// let tile = TextureRegion::part((32, 0), (16, 16)).in_level(1).in_layer(3);
/// assert_eq!(tile.origin, [32, 0, 3]);
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TextureRegion {
    pub level: u32,
    /// Its corner. The third number is the array layer or, in a 3D texture,
    /// the slice.
    pub origin: [u32; 3],
    /// Width, height, and layers or slices.
    pub size: [u32; 3],
}

impl TextureRegion {
    /// A rectangle of the first level and layer.
    pub fn part((x, y): (u32, u32), (width, height): (u32, u32)) -> Self {
        Self {
            level: 0,
            origin: [x, y, 0],
            size: [width, height, 1],
        }
    }

    /// A whole mip level of `texture`, with all its layers.
    pub fn level(texture: &Texture, level: u32) -> Self {
        let size = mip_size(texture, level);
        Self {
            level,
            origin: [0; 3],
            size: [size.width, size.height, size.depth_or_array_layers],
        }
    }

    /// The same rectangle in another mip level.
    pub fn in_level(self, level: u32) -> Self {
        Self { level, ..self }
    }

    /// The same rectangle in one layer or slice.
    pub fn in_layer(mut self, layer: u32) -> Self {
        self.origin[2] = layer;
        self.size[2] = 1;
        self
    }

    fn extent(&self) -> Extent3d {
        let [width, height, depth_or_array_layers] = self.size;
        Extent3d {
            width,
            height,
            depth_or_array_layers,
        }
    }

    fn place<'a>(&self, texture: &'a Texture) -> TexelCopyTextureInfo<'a> {
        let [x, y, z] = self.origin;
        TexelCopyTextureInfo {
            texture,
            mip_level: self.level,
            origin: Origin3d { x, y, z },
            aspect: TextureAspect::All,
        }
    }

    /// Whether it lies in `texture`, which has to allow `usage`.
    fn check(&self, texture: &Texture, usage: TextureUsages) -> GraphicsResult<()> {
        if !texture.usage().contains(usage) {
            return Err(error(format!("the texture was made without {usage:?}")));
        }
        if self.level >= texture.mip_level_count() || texture.sample_count() != 1 {
            return Err(error(
                "the texture has no such mip level, or is multisampled",
            ));
        }
        let (block_width, block_height) = texture.format().block_dimensions();
        let most = mip_size(texture, self.level);
        let sides = [
            (most.width, block_width),
            (most.height, block_height),
            (most.depth_or_array_layers, 1),
        ];
        for ((origin, size), (most, block)) in self.origin.iter().zip(self.size).zip(sides) {
            let fits = origin.checked_add(size).is_some_and(|end| end <= most);
            let whole = origin.is_multiple_of(block) && size.is_multiple_of(block);
            if size == 0 || !fits || !whole {
                return Err(error(format!("{self:?} is not in the texture")));
            }
        }
        Ok(())
    }
}

/// The size of a level, in whole blocks for a compressed format.
fn mip_size(texture: &Texture, level: u32) -> Extent3d {
    let size = texture
        .size()
        .mip_level_size(level.min(31), texture.dimension());
    size.physical_size(texture.format())
}

/// How the bytes of a region lie in memory.
#[derive(Debug)]
struct Rows {
    /// Bytes in a row of the caller's.
    row: u32,
    /// Bytes from row to row in a buffer.
    stride: u32,
    /// Rows in a layer.
    rows: u32,
    layers: u32,
}

impl Rows {
    fn of(format: TextureFormat, region: &TextureRegion) -> GraphicsResult<Self> {
        let block = format
            .block_copy_size(None)
            .ok_or_else(|| error(format!("{format:?} can't be copied to or from memory")))?;
        let (block_width, block_height) = format.block_dimensions();
        let row = (region.size[0] / block_width)
            .checked_mul(block)
            .ok_or_else(|| error("a row of texels is too long"))?;
        Ok(Self {
            row,
            stride: row.next_multiple_of(COPY_BYTES_PER_ROW_ALIGNMENT),
            rows: region.size[1] / block_height,
            layers: region.size[2],
        })
    }

    fn count(&self) -> u64 {
        u64::from(self.rows) * u64::from(self.layers)
    }

    /// Bytes without padding.
    fn packed(&self) -> u64 {
        u64::from(self.row) * self.count()
    }

    /// Bytes in a buffer.
    fn padded(&self) -> u64 {
        u64::from(self.stride) * self.count()
    }

    fn layout(&self, offset: u64, stride: u32) -> TexelCopyBufferLayout {
        TexelCopyBufferLayout {
            offset,
            bytes_per_row: Some(stride),
            rows_per_image: Some(self.rows),
        }
    }

    fn check(&self, bytes: &[u8]) -> GraphicsResult<()> {
        if bytes.len() as u64 != self.packed() {
            return Err(error(format!(
                "{} bytes for texels that take {}",
                bytes.len(),
                self.packed()
            )));
        }
        Ok(())
    }
}

fn check_write(texture: &Texture, region: &TextureRegion, bytes: &[u8]) -> GraphicsResult<Rows> {
    region.check(texture, TextureUsages::COPY_DST)?;
    if texture.format() == TextureFormat::Depth32Float {
        return Err(error("Depth32Float can only be drawn to"));
    }
    let rows = Rows::of(texture.format(), region)?;
    rows.check(bytes)?;
    Ok(rows)
}

/// Fills `region` with `bytes`: rows without padding, from the top, layer
/// after layer. It happens before all work that is submitted after this
/// call. To write between two steps of a frame, use
/// [`StagingBatch::write_texture`](crate::StagingBatch::write_texture).
pub fn write_texels(
    gpu: &Gpu,
    texture: &Texture,
    region: &TextureRegion,
    bytes: &[u8],
) -> GraphicsResult<()> {
    let rows = check_write(texture, region, bytes)?;
    gpu.queue.write_texture(
        region.place(texture),
        bytes,
        rows.layout(0, rows.row),
        region.extent(),
    );
    Ok(())
}

/// Copies `region` of `from` to `to`, where its corner goes to `origin` of
/// `level`. Both have the same format, but one may be sRGB. Depth can only be
/// copied as whole levels.
pub fn copy_texels(
    encoder: &mut CommandEncoder,
    (from, region): (&Texture, &TextureRegion),
    to: &Texture,
    (level, origin): (u32, [u32; 3]),
) -> GraphicsResult<()> {
    let target = TextureRegion {
        level,
        origin,
        size: region.size,
    };
    region.check(from, TextureUsages::COPY_SRC)?;
    target.check(to, TextureUsages::COPY_DST)?;
    if from.format().remove_srgb_suffix() != to.format().remove_srgb_suffix() {
        return Err(error("only textures of the same format can be copied"));
    }
    let whole = |texture: &Texture, region: &TextureRegion| {
        let level = mip_size(texture, region.level);
        region.size[..2] == [level.width, level.height]
    };
    if from.format().is_depth_stencil_format() && !(whole(from, region) && whole(to, &target)) {
        return Err(error("depth can only be copied as whole levels"));
    }
    if from.dimension() == to.dimension() {
        encoder.copy_texture_to_texture(region.place(from), target.place(to), region.extent());
        return Ok(());
    }
    // Between slices and layers, wgpu 30 copies only the first on Vulkan.
    for i in 0..region.size[2] {
        let region = region.in_layer(region.origin[2] + i);
        let target = target.in_layer(target.origin[2] + i);
        encoder.copy_texture_to_texture(region.place(from), target.place(to), region.extent());
    }
    Ok(())
}

/// Waits for the graphics card and returns the bytes of `region`, as
/// [`write_texels`] takes them. For pictures and tests, not for every frame.
pub fn read_texels(
    gpu: &Gpu,
    texture: &Texture,
    region: &TextureRegion,
) -> GraphicsResult<Vec<u8>> {
    let buffer = readback_buffer(gpu, texture, region)?;
    read_texels_with(gpu, texture, region, &buffer)
}

fn check_read(texture: &Texture, region: &TextureRegion) -> GraphicsResult<Rows> {
    region.check(texture, TextureUsages::COPY_SRC)?;
    let rows = Rows::of(texture.format(), region)?;
    if rows.padded() > MOST_BYTES {
        return Err(error("more than 256 MiB to read back"));
    }
    Ok(rows)
}

/// A buffer for [`read_texels_with`].
pub(crate) fn readback_buffer(
    gpu: &Gpu,
    texture: &Texture,
    region: &TextureRegion,
) -> GraphicsResult<Buffer> {
    Ok(gpu.device.create_buffer(&BufferDescriptor {
        label: Some("texture readback"),
        size: check_read(texture, region)?.padded(),
        usage: BufferUsages::COPY_DST | BufferUsages::MAP_READ,
        mapped_at_creation: false,
    }))
}

/// [`read_texels`] through a buffer that is kept, so that reading the same
/// region again allocates nothing on the graphics card.
pub(crate) fn read_texels_with(
    gpu: &Gpu,
    texture: &Texture,
    region: &TextureRegion,
    buffer: &Buffer,
) -> GraphicsResult<Vec<u8>> {
    let rows = check_read(texture, region)?;
    let mut encoder = gpu.encoder("texture readback");
    encoder.copy_texture_to_buffer(
        region.place(texture),
        TexelCopyBufferInfo {
            buffer,
            layout: rows.layout(0, rows.stride),
        },
        region.extent(),
    );
    let index = gpu.queue.submit([encoder.finish()]);
    let (send, recv) = std::sync::mpsc::sync_channel(1);
    let slice = buffer.slice(..rows.padded());
    slice.map_async(MapMode::Read, move |result| {
        let _ = send.send(result);
    });
    let most = std::time::Duration::from_secs(30);
    gpu.device
        .poll(PollType::Wait {
            submission_index: Some(index),
            timeout: Some(most),
        })
        .map_err(error)?;
    recv.recv_timeout(most).map_err(error)?.map_err(error)?;
    let mapped = slice.get_mapped_range().map_err(error)?;
    let mut bytes = Vec::with_capacity(rows.packed() as usize);
    if rows.row == rows.stride {
        bytes.extend_from_slice(&mapped);
    } else {
        for line in mapped.chunks_exact(rows.stride as usize) {
            bytes.extend_from_slice(&line[..rows.row as usize]);
        }
    }
    drop(mapped);
    buffer.unmap();
    Ok(bytes)
}

/// A queued write to a texture, whose rows lie in the staging buffer.
///
/// Copies need [`COPY_BYTES_PER_ROW_ALIGNMENT`] bytes from row to row. That is
/// far more than the texels of a narrow region, such as the side of a volume,
/// so its parts lie next to each other: the rows of one are in the padding of
/// the others.
#[derive(Debug)]
pub(crate) struct TextureCopy {
    texture: Texture,
    region: TextureRegion,
    start: u64,
    rows: Rows,
    /// How many layers or, if there are more of those, rows a part has.
    each: u32,
    /// Bytes from one part to the next.
    beside: u32,
}

impl TextureCopy {
    /// Bytes that each further part has to save, since it is a copy of its own.
    /// Measured: writing as many takes about as long as recording a copy.
    const WORTH: u64 = 4 << 10;

    /// Checks a write of `bytes`, which are still to be [written](Self::write).
    pub(crate) fn new(
        texture: &Texture,
        region: &TextureRegion,
        bytes: &[u8],
    ) -> GraphicsResult<Self> {
        let rows = check_write(texture, region, bytes)?;
        // Some formats are only copied from multiples of it.
        let beside = rows.row.next_multiple_of(COPY_BUFFER_ALIGNMENT as u32);
        let long = rows.layers.max(rows.rows);
        let most = (rows.stride / beside).min(long);
        let padded = rows.padded();
        let mut parts = 1;
        while parts * 2 <= most && padded / u64::from(parts * 2) >= u64::from(parts) * Self::WORTH {
            parts *= 2;
        }
        let copy = Self {
            texture: texture.clone(),
            region: *region,
            start: 0,
            each: long.div_ceil(parts),
            beside,
            rows,
        };
        if copy.size() > MOST_BYTES {
            return Err(error("more than 256 MiB in one write to a texture"));
        }
        Ok(copy)
    }

    fn by_layers(&self) -> bool {
        self.rows.layers >= self.rows.rows
    }

    fn parts(&self) -> u32 {
        self.rows.layers.max(self.rows.rows).div_ceil(self.each)
    }

    /// Rows in a layer of a part, and its layers.
    fn part(&self) -> (u32, u32) {
        if self.by_layers() {
            (self.rows.rows, self.each)
        } else {
            (self.each, self.rows.layers)
        }
    }

    /// Bytes in the staging buffer.
    pub(crate) fn size(&self) -> u64 {
        let (rows, layers) = self.part();
        u64::from(self.rows.stride) * u64::from(rows) * u64::from(layers)
    }

    /// Where in the staging buffer they start.
    pub(crate) fn start_at(&mut self, offset: u64) {
        self.start = offset;
    }

    /// Copies the rows to their part of the staging buffer.
    pub(crate) fn write(&self, mut staged: WriteOnly<'_, [u8]>, bytes: &[u8]) {
        let (row, stride) = (self.rows.row as usize, self.rows.stride as usize);
        if row == stride {
            staged.copy_from_slice(bytes);
            return;
        }
        let (rows, layers) = (self.rows.rows as usize, self.rows.layers as usize);
        let (part_rows, part_layers) = self.part();
        let (part_rows, part_layers) = (part_rows as usize, part_layers as usize);
        // From the first byte to the last, a line of all parts at a time: memory
        // that the graphics card reads can be slow to write here and there.
        let mut all = vec![0; self.parts() as usize * self.beside as usize];
        for line in 0..part_rows * part_layers {
            let (layer, y) = (line / part_rows, line % part_rows);
            for (part, beside) in all.chunks_exact_mut(self.beside as usize).enumerate() {
                let (layer, y) = if self.by_layers() {
                    (part * part_layers + layer, y)
                } else {
                    (layer, part * part_rows + y)
                };
                // The last part can be smaller.
                if layer < layers && y < rows {
                    let from = (layer * rows + y) * row;
                    beside[..row].copy_from_slice(&bytes[from..from + row]);
                }
            }
            let at = line * stride;
            staged.slice(at..at + all.len()).copy_from_slice(&all);
        }
    }

    pub(crate) fn encode(&self, encoder: &mut CommandEncoder, staging: &Buffer) {
        let (axis, block, long) = if self.by_layers() {
            (2, 1, self.rows.layers)
        } else {
            let (_, height) = self.texture.format().block_dimensions();
            (1, height, self.rows.rows)
        };
        for part in 0..self.parts() {
            let before = part * self.each;
            let mut region = self.region;
            region.origin[axis] += before * block;
            region.size[axis] = self.each.min(long - before) * block;
            let layout = TexelCopyBufferLayout {
                offset: self.start + u64::from(part * self.beside),
                bytes_per_row: Some(self.rows.stride),
                rows_per_image: Some(self.part().0),
            };
            encoder.copy_buffer_to_texture(
                TexelCopyBufferInfo {
                    buffer: staging,
                    layout,
                },
                region.place(&self.texture),
                region.extent(),
            );
        }
    }
}
