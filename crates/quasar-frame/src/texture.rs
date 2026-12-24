//! Two-dimensional textures and the views that a frame draws into.
use crate::{Gpu, GraphicsResult, error};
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
/// after a wait ([`FrameSurface::next`](crate::FrameSurface::next_target)).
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
pub fn texture_2d(
    device: &Device,
    label: &str,
    width: u32,
    height: u32,
    format: TextureFormat,
    usage: TextureUsages,
) -> GraphicsResult<Texture> {
    let limit = device.limits().max_texture_dimension_2d;
    if width == 0 || height == 0 || width > limit || height > limit {
        return Err(error("texture dimensions exceed device limits"));
    }
    Ok(device.create_texture(&TextureDescriptor {
        label: Some(label),
        size: Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: TextureDimension::D2,
        format,
        usage,
        view_formats: &[],
    }))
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
    if pixels.len() as u64 != u64::from(width) * u64::from(height) * 4 {
        return Err(error("RGBA8 pixel data does not match the texture size"));
    }
    let texture = texture_2d(
        &gpu.device,
        label,
        width,
        height,
        TextureFormat::Rgba8Unorm,
        TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
    )?;
    gpu.queue.write_texture(
        texture.as_image_copy(),
        pixels,
        TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(width * 4),
            rows_per_image: Some(height),
        },
        texture.size(),
    );
    let view = texture.create_view(&Default::default());
    Ok((texture, view))
}
