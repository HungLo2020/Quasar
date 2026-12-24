//! Textures for the targets of [`crate::pipeline`] and [`crate::passes`].
use quasar_frame::{Gpu, GraphicsResult, TextureDesc, error, validation_scope};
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
        let mut desc = TextureDesc::new(self.name, self.format, (width, height));
        desc.usage = self.usage;
        if self.mipmaps {
            desc = desc.all_levels();
        }
        if let Some(depth) = self.depth {
            desc = desc.volume(depth);
        }
        let count = if self.ping_pong { 2 } else { 1 };
        let copy = |_| {
            let texture = desc.create(&gpu.device)?;
            let level = |level| {
                texture.create_view(&TextureViewDescriptor {
                    base_mip_level: level,
                    mip_level_count: Some(1),
                    ..Default::default()
                })
            };
            Ok(Copy {
                view: texture.create_view(&Default::default()),
                levels: (0..desc.mip_levels).map(level).collect(),
                texture,
            })
        };
        validation_scope(gpu, || (0..count).map(copy).collect::<GraphicsResult<_>>())
            .and_then(|copies| copies)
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
