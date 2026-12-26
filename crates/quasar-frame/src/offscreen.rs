//! Drawing without a window, and reading the pixels back.
use crate::texels::{read_texels_with, readback_buffer};
use crate::{
    FrameReport, Gpu, GpuTiming, GraphicsResult, RenderTarget, TextureRegion, error, nanos,
    record_and_submit, texture_2d,
};
use std::time::Instant;
use vulkanic_gal::*;

/// A CPU-readable owned color target, with a depth attachment for 3D composition.
///
/// [`Self::render`] reuses one readback buffer across frames. Its report
/// carries GPU time when [`Gpu::set_gpu_timestamps`] is on.
pub struct OffscreenTarget {
    pub texture: Texture,
    pub target: RenderTarget,
    _depth: Texture,
    readback: Buffer,
}
pub struct OffscreenReport {
    pub rgba: Vec<u8>,
    pub profile: FrameReport,
    pub cpu_nanos: u64,
}
impl OffscreenTarget {
    pub fn new(gpu: &Gpu, width: u32, height: u32) -> GraphicsResult<Self> {
        Self::with_format(gpu, width, height, TextureFormat::Rgba8Unorm)
    }
    /// One in another format, such as that of the game's window, so that the
    /// same pipelines draw into both. It takes RGBA8 and BGRA8, with or
    /// without sRGB. The pixels that it reads back are RGBA all the same.
    pub fn with_format(
        gpu: &Gpu,
        width: u32,
        height: u32,
        format: TextureFormat,
    ) -> GraphicsResult<Self> {
        let texture = texture_2d(
            &gpu.device,
            "offscreen color",
            width,
            height,
            format,
            TextureUsages::RENDER_ATTACHMENT
                | TextureUsages::TEXTURE_BINDING
                | TextureUsages::COPY_SRC
                | TextureUsages::COPY_DST,
        )?;
        let depth = texture_2d(
            &gpu.device,
            "offscreen depth",
            width,
            height,
            TextureFormat::Depth32Float,
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
        )?;
        let mut target = RenderTarget::from_texture(&texture);
        target.depth = Some(depth.create_view(&Default::default()));
        let readback = rgba_buffer(gpu, &texture)?;
        Ok(Self {
            texture,
            target,
            _depth: depth,
            readback,
        })
    }
    /// Makes its textures anew, empty, if the size is another one. The format
    /// stays.
    pub fn resize(&mut self, gpu: &Gpu, width: u32, height: u32) -> GraphicsResult<()> {
        if self.size() != (width, height) {
            *self = Self::with_format(gpu, width, height, self.target.format)?;
        }
        Ok(())
    }
    pub fn release(self, _gpu: &Gpu) -> GraphicsResult<()> {
        Ok(())
    }
    pub fn target(&self) -> &RenderTarget {
        &self.target
    }
    pub fn size(&self) -> (u32, u32) {
        self.target.size()
    }
    /// Renders one frame, waits for it and reads the pixels back.
    /// `profile.gpu_frame_nanos` is set when [`Gpu::set_gpu_timestamps`] is
    /// on and supported.
    pub fn render(
        &self,
        gpu: &Gpu,
        prepare: impl FnOnce(&Gpu, &RenderTarget) -> GraphicsResult<Vec<CommandBuffer>>,
    ) -> GraphicsResult<OffscreenReport> {
        let start = Instant::now();
        let (_, mut profile) = record_and_submit(gpu, |gpu| prepare(gpu, &self.target))?;
        let rgba = read_rgba_with(gpu, &self.texture, &self.readback)?;
        profile.gpu_frame_nanos = profile.gpu_timing.as_ref().and_then(GpuTiming::nanos);
        profile.cpu_frame_nanos = nanos(start.elapsed());
        Ok(OffscreenReport {
            rgba,
            cpu_nanos: profile.cpu_frame_nanos,
            profile,
        })
    }
}
/// Tightly packed RGBA8 pixels read back from an offscreen render.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    /// Row-major, top row first, 4 bytes per pixel.
    pub rgba: Vec<u8>,
}

impl Image {
    /// Wraps packed RGBA8 data, checking its length.
    pub fn new(width: u32, height: u32, rgba: Vec<u8>) -> GraphicsResult<Self> {
        if u64::from(width) * u64::from(height) * 4 != rgba.len() as u64 {
            return Err(error("RGBA length does not match image dimensions"));
        }
        Ok(Self {
            width,
            height,
            rgba,
        })
    }
    /// The pixel at `(x, y)`, or `None` outside the image.
    pub fn pixel(&self, x: u32, y: u32) -> Option<[u8; 4]> {
        if x >= self.width || y >= self.height {
            return None;
        }
        let start = (y as usize * self.width as usize + x as usize) * 4;
        self.rgba
            .get(start..start + 4)
            .map(|p| [p[0], p[1], p[2], p[3]])
    }
    /// Encodes the image as a PNG.
    #[cfg(feature = "png")]
    pub fn encode_png(&self) -> GraphicsResult<Vec<u8>> {
        if self.width == 0 || self.height == 0 {
            return Err(error("PNG dimensions must be nonzero"));
        }
        let mut bytes = Vec::new();
        let mut encoder = png::Encoder::new(&mut bytes, self.width, self.height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder
            .write_header()
            .and_then(|mut writer| writer.write_image_data(&self.rgba))
            .map_err(|e| error(format!("PNG encode: {e}")))?;
        Ok(bytes)
    }
    /// Writes the image as a PNG file.
    #[cfg(feature = "png")]
    pub fn write_png(&self, path: impl AsRef<std::path::Path>) -> GraphicsResult<()> {
        let bytes = self.encode_png()?;
        std::fs::write(path.as_ref(), bytes)
            .map_err(|e| error(format!("{}: {e}", path.as_ref().display())))
    }
}

/// Renders one frame into a temporary RGBA8 + depth target and reads it
/// back: the screenshot/cover-render/golden-image boilerplate in one call.
///
/// `prepare` records command buffers against the target exactly as a live
/// frame would (2D canvas passes, 3D passes, raw GAL work); they are
/// submitted, waited on and read back before the target is released.
///
/// ```no_run
/// # use quasar_frame::{Gpu, render_offscreen};
/// let gpu = Gpu::headless()?;
/// let image = render_offscreen(&gpu, 320, 180, |gpu, target| {
///     // record passes that draw into `target` and return their buffers
///     Ok(Vec::new())
/// })?;
/// assert_eq!(image.rgba.len(), 320 * 180 * 4);
/// # Ok::<(), quasar_frame::GraphicsError>(())
/// ```
pub fn render_offscreen(
    gpu: &Gpu,
    width: u32,
    height: u32,
    prepare: impl FnOnce(&Gpu, &RenderTarget) -> GraphicsResult<Vec<CommandBuffer>>,
) -> GraphicsResult<Image> {
    let target = OffscreenTarget::new(gpu, width, height)?;
    let report = target.render(gpu, prepare)?;
    target.release(gpu)?;
    Image::new(width, height, report.rgba)
}

/// Waits for the graphics card and returns the first level of an RGBA8 or
/// BGRA8 texture as RGBA. [`read_texels`](crate::read_texels) reads parts and
/// other formats.
pub fn read_rgba(gpu: &Gpu, texture: &Texture) -> GraphicsResult<Vec<u8>> {
    let buffer = rgba_buffer(gpu, texture)?;
    read_rgba_with(gpu, texture, &buffer)
}

fn rgba_buffer(gpu: &Gpu, texture: &Texture) -> GraphicsResult<Buffer> {
    if !matches!(
        texture.format().remove_srgb_suffix(),
        TextureFormat::Rgba8Unorm | TextureFormat::Bgra8Unorm
    ) {
        return Err(error("read_rgba takes an RGBA8 or BGRA8 texture"));
    }
    readback_buffer(gpu, texture, &TextureRegion::level(texture, 0))
}

/// [`read_rgba`] through the buffer that [`rgba_buffer`] made.
fn read_rgba_with(gpu: &Gpu, texture: &Texture, buffer: &Buffer) -> GraphicsResult<Vec<u8>> {
    let region = TextureRegion::level(texture, 0);
    let mut rgba = read_texels_with(gpu, texture, &region, buffer)?;
    if texture.format().remove_srgb_suffix() == TextureFormat::Bgra8Unorm {
        swap_red_blue(&mut rgba);
    }
    Ok(rgba)
}

/// BGRA8 <-> RGBA8 in place, one `u32` per pixel (vectorises).
fn swap_red_blue(pixels: &mut [u8]) {
    for pixel in pixels.as_chunks_mut::<4>().0 {
        let value = u32::from_le_bytes(*pixel);
        let swapped = (value & 0xff00_ff00) | ((value >> 16) & 0xff) | ((value & 0xff) << 16);
        pixel.copy_from_slice(&swapped.to_le_bytes());
    }
}
