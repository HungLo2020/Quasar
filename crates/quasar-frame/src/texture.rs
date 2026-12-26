//! Textures and the views that a frame draws into.
use crate::{Gpu, GraphicsResult, TextureRegion, error, write_texels};
use vulkanic_gal::*;

/// Explicit attachment views and dimensions. No registry or synthetic resource identity.
#[derive(Debug, Clone)]
pub struct RenderTarget {
    pub color: TextureView,
    /// `Depth32Float`. The depth of [`OffscreenTarget`](crate::OffscreenTarget) and
    /// [`FrameSurface`](crate::FrameSurface) can also be sampled, by passes that don't draw
    /// into it at the same time.
    pub depth: Option<TextureView>,
    pub format: TextureFormat,
    pub width: u32,
    pub height: u32,
}
impl RenderTarget {
    pub fn from_texture(texture: &Texture) -> Self {
        Self {
            color: texture.create_view(&TextureViewDescriptor::default()),
            depth: None,
            format: texture.format(),
            width: texture.width(),
            height: texture.height(),
        }
    }
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }
    pub fn info(&self) -> TargetInfo {
        TargetInfo {
            depth: self.depth.clone(),
            format: self.format,
            usage: self.color.texture().usage(),
            width: self.width,
            height: self.height,
        }
    }
}

/// A [`RenderTarget`] without its color texture, which a window has only
/// after a wait ([`FrameSurface::next_target`](crate::FrameSurface::next_target)).
#[derive(Debug, Clone)]
pub struct TargetInfo {
    pub depth: Option<TextureView>,
    pub format: TextureFormat,
    pub usage: TextureUsages,
    pub width: u32,
    pub height: u32,
}
impl TargetInfo {
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }
}
/// The formats of a render pass's attachments. Pipelines that draw into a pass
/// which is open have to be made for them.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct PassFormats {
    pub colors: Vec<TextureFormat>,
    pub depth: Option<TextureFormat>,
    /// Samples per pixel (1: no multisampling).
    pub samples: u32,
}

/// What a texture is made from. [`new`](Self::new) describes a flat one that
/// is written once and sampled, and the other functions change that.
///
/// ```no_run
/// # use quasar_frame::*;
/// # use vulkanic_gal::{TextureFormat, TextureUsages};
/// # let gpu = Gpu::headless()?;
/// let atlas = TextureDesc::new("atlas", TextureFormat::Rgba8UnormSrgb, (1024, 1024))
///     .levels(5)
///     .also(TextureUsages::RENDER_ATTACHMENT)
///     .create(&gpu.device)?;
/// # Ok::<(), GraphicsError>(())
/// ```
#[derive(Clone, Debug)]
pub struct TextureDesc<'a> {
    pub label: &'a str,
    pub format: TextureFormat,
    pub size: Extent3d,
    /// `D2`, or `D3` for a volume.
    pub dimension: TextureDimension,
    pub mip_levels: u32,
    pub usage: TextureUsages,
}

impl<'a> TextureDesc<'a> {
    pub fn new(label: &'a str, format: TextureFormat, (width, height): (u32, u32)) -> Self {
        Self {
            label,
            format,
            size: Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            dimension: TextureDimension::D2,
            mip_levels: 1,
            usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
        }
    }

    /// The number of mip levels, but at most as many as there can be.
    pub fn levels(mut self, levels: u32) -> Self {
        self.mip_levels = levels.min(self.size.max_mips(self.dimension));
        self
    }

    /// All mip levels, down to a single texel.
    pub fn all_levels(self) -> Self {
        self.levels(u32::MAX)
    }

    /// An array of `layers` pictures.
    pub fn layers(mut self, layers: u32) -> Self {
        self.size.depth_or_array_layers = layers;
        self
    }

    /// A volume with `depth` slices. Before [`levels`](Self::levels).
    pub fn volume(mut self, depth: u32) -> Self {
        self.dimension = TextureDimension::D3;
        self.layers(depth)
    }

    /// Uses besides being written and sampled.
    pub fn also(mut self, usage: TextureUsages) -> Self {
        self.usage |= usage;
        self
    }

    pub fn create(&self, device: &Device) -> GraphicsResult<Texture> {
        let limits = device.limits();
        let Extent3d {
            width,
            height,
            depth_or_array_layers: depth,
        } = self.size;
        let (side, most_layers) = match self.dimension {
            TextureDimension::D3 => {
                let side = limits.max_texture_dimension_3d;
                (side, side)
            }
            _ => (
                limits.max_texture_dimension_2d,
                limits.max_texture_array_layers,
            ),
        };
        if width == 0 || height == 0 || depth == 0 {
            return Err(error(format!("texture {}: it has no size", self.label)));
        }
        if width > side || height > side || depth > most_layers {
            let label = self.label;
            return Err(error(format!(
                "texture {label}: larger than the device allows"
            )));
        }
        Ok(device.create_texture(&TextureDescriptor {
            label: Some(self.label),
            size: self.size,
            mip_level_count: self.mip_levels,
            sample_count: 1,
            dimension: self.dimension,
            format: self.format,
            usage: self.usage,
            view_formats: &[],
        }))
    }

    /// Creates it with `texels` in its first level ([`write_texels`]).
    pub fn filled(&self, gpu: &Gpu, texels: &[u8]) -> GraphicsResult<Texture> {
        let texture = self.create(&gpu.device)?;
        write_texels(gpu, &texture, &TextureRegion::level(&texture, 0), texels)?;
        Ok(texture)
    }
}

/// A flat texture for exactly these uses ([`TextureDesc`]).
pub fn texture_2d(
    device: &Device,
    label: &str,
    width: u32,
    height: u32,
    format: TextureFormat,
    usage: TextureUsages,
) -> GraphicsResult<Texture> {
    TextureDesc {
        usage,
        ..TextureDesc::new(label, format, (width, height))
    }
    .create(device)
}

/// A sampled `Rgba8Unorm` texture filled from tightly packed RGBA8 `pixels`
/// through the queue, with its default view. For procedural and decoded
/// images that are uploaded once; use [`upload_rgba8`](crate::upload_rgba8) to upload in command
/// order instead.
pub fn rgba8_texture(
    gpu: &Gpu,
    label: &str,
    width: u32,
    height: u32,
    pixels: &[u8],
) -> GraphicsResult<(Texture, TextureView)> {
    let desc = TextureDesc::new(label, TextureFormat::Rgba8Unorm, (width, height));
    let texture = desc.filled(gpu, pixels)?;
    let view = texture.create_view(&Default::default());
    Ok((texture, view))
}
