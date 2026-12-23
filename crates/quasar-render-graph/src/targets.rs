//! Textures for the targets of [`crate::pipeline`] and [`crate::passes`].
use quasar_frame::{Gpu, GraphicsResult, error, validation_scope};
use vulkanic_gal::*;

/// One copy of a target.
pub(crate) struct Copy {
    pub texture: Texture,
    /// All levels, for reading.
    pub view: TextureView,
    /// One view for each level, for writing.
    pub levels: Vec<TextureView>,
}

/// What a target's textures are made from.
pub(crate) struct Copies<'a> {
    pub name: &'a str,
    pub format: TextureFormat,
    pub usage: TextureUsages,
    /// The depth of a 3D texture; `None` for a flat one.
    pub depth: Option<u32>,
    /// Has a full mip chain.
    pub mipmaps: bool,
    /// Two copies instead of one.
    pub ping_pong: bool,
}

impl Copies<'_> {
    pub fn create(&self, gpu: &Gpu, (width, height): (u32, u32)) -> GraphicsResult<Vec<Copy>> {
        let limits = gpu.device.limits();
        let limit = match self.depth {
            Some(_) => limits.max_texture_dimension_3d,
            None => limits.max_texture_dimension_2d,
        };
        let depth = self.depth.unwrap_or(1);
        if width.max(height).max(depth) > limit {
            return Err(error(format!(
                "target {}: larger than the device allows",
                self.name
            )));
        }
        let mip_level_count = if self.mipmaps {
            32 - width.max(height).leading_zeros()
        } else {
            1
        };
        let count = if self.ping_pong { 2 } else { 1 };
        let copy = |_| {
            let texture = gpu.device.create_texture(&TextureDescriptor {
                label: Some(self.name),
                size: Extent3d {
                    width,
                    height,
                    depth_or_array_layers: depth,
                },
                mip_level_count,
                sample_count: 1,
                dimension: match self.depth {
                    Some(_) => TextureDimension::D3,
                    None => TextureDimension::D2,
                },
                format: self.format,
                usage: self.usage,
                view_formats: &[],
            });
            let level = |level| {
                texture.create_view(&TextureViewDescriptor {
                    base_mip_level: level,
                    mip_level_count: Some(1),
                    ..Default::default()
                })
            };
            Copy {
                view: texture.create_view(&Default::default()),
                levels: (0..mip_level_count).map(level).collect(),
                texture,
            }
        };
        validation_scope(gpu, || (0..count).map(copy).collect())
            .map_err(|e| error(format!("target {}: {e}", self.name)))
    }
}

/// `scale` of a frame's size, at least one texel.
pub(crate) fn scaled((width, height): (u32, u32), scale: f32) -> (u32, u32) {
    (
        ((width as f32 * scale).round() as u32).max(1),
        ((height as f32 * scale).round() as u32).max(1),
    )
}
