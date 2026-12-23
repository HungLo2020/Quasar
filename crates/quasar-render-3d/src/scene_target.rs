//! The linear HDR colour and depth textures that a 3D scene is drawn into.
use super::*;

/// Colour format of [`SceneTarget`]: linear, HDR, blendable and filterable.
pub const SCENE_FORMAT: TextureFormat = TextureFormat::Rgba16Float;

/// Caller-owned linear HDR colour + depth target for a 3D scene.
pub struct SceneTarget {
    color: Texture,
    _depth: Texture,
    target: RenderTarget,
}

impl SceneTarget {
    pub fn new(gpu: &Gpu, width: u32, height: u32) -> GraphicsResult<Self> {
        let color = texture_2d(
            &gpu.device,
            "HDR scene color",
            width,
            height,
            SCENE_FORMAT,
            TextureUsages::RENDER_ATTACHMENT
                | TextureUsages::TEXTURE_BINDING
                | TextureUsages::COPY_SRC,
        )?;
        let depth = texture_2d(
            &gpu.device,
            "HDR scene depth",
            width,
            height,
            TextureFormat::Depth32Float,
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
        )?;
        let mut target = RenderTarget::from_texture(&color);
        target.depth = Some(depth.create_view(&Default::default()));
        Ok(Self {
            color,
            _depth: depth,
            target,
        })
    }
    /// Recreates the textures when the size changes; returns whether it did.
    pub fn resize(&mut self, gpu: &Gpu, width: u32, height: u32) -> GraphicsResult<bool> {
        if self.size() == (width, height) {
            return Ok(false);
        }
        *self = Self::new(gpu, width, height)?;
        Ok(true)
    }
    /// Render target for 3D passes (colour plus this scene's depth).
    pub fn target(&self) -> &RenderTarget {
        &self.target
    }
    /// Sampled view for [`PostChain`] or custom passes.
    pub fn color_view(&self) -> &TextureView {
        &self.target.color
    }
    pub fn color_texture(&self) -> &Texture {
        &self.color
    }
    /// Depth view, e.g. for soft particles or custom fog passes.
    pub fn depth_view(&self) -> &TextureView {
        self.target.depth.as_ref().expect("scene targets own depth")
    }
    pub fn size(&self) -> (u32, u32) {
        self.target.size()
    }
}
