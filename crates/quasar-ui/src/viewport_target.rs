//! GPU viewports (feature `viewport-gpu`): an offscreen color and depth
//! target, sized to a viewport cell, that any Quasar renderer draws into
//! and the 2D renderer shows as an image inside the UI.
//!
//! The target lives on the caller's one [`Gpu`]: no second device, no
//! copies. Each frame:
//!
//! 1. [`ViewportTarget::fit`] the cell's rectangle (resizes when the cell
//!    or the DPI scale changed),
//! 2. record the scene into [`ViewportTarget::target`] with any renderer
//!    (`quasar-render-3d`, a `quasar-render-graph` composer, raw passes),
//! 3. draw [`ViewportTarget::sprite`] on the UI canvas, clipped to the cell,
//! 4. submit the scene's command buffers before the UI's.
//!
//! Several viewports can share one device and one frame; each has its own
//! target. Mapping between cell coordinates (logical units, from
//! [`crate::viewport::viewport_events`]) and target pixels is [`ViewportTarget::to_pixels`].
use crate::Rect as UiRect;
use quasar_frame::{Gpu, GraphicsResult, RenderTarget, error, texture_2d};
use quasar_render_2d::{Rect, RenderState2D, Sprite, TextureId, Textures};
use vulkanic_gal as gal;

/// Largest side of a viewport target in pixels.
pub const MAX_VIEWPORT_SIDE: u32 = 8192;

/// The pixel size of a cell of `rect` logical units at `scale` pixels per
/// unit: at least 1 by 1, at most [`MAX_VIEWPORT_SIDE`] a side.
pub fn pixel_size(rect: UiRect, scale: f32) -> (u32, u32) {
    let side = |v: f32| {
        let v = (v * scale).round();
        if v.is_finite() {
            (v as u32).clamp(1, MAX_VIEWPORT_SIDE)
        } else {
            1
        }
    };
    (side(rect.width), side(rect.height))
}

/// An offscreen target for one viewport cell, registered with a
/// [`RenderState2D`] so the UI can draw it.
pub struct ViewportTarget {
    _color: gal::Texture,
    _depth: gal::Texture,
    target: RenderTarget,
    texture: TextureId,
    scale: f32,
    rect: UiRect,
    resizes: u64,
}

impl ViewportTarget {
    /// Color format of every viewport target.
    pub const FORMAT: gal::TextureFormat = gal::TextureFormat::Rgba8Unorm;
    /// Depth format of every viewport target.
    pub const DEPTH: gal::TextureFormat = gal::TextureFormat::Depth32Float;

    /// A target for a cell of `rect` at `scale` pixels per logical unit.
    pub fn new(
        gpu: &Gpu,
        state: &mut RenderState2D,
        textures: &mut Textures,
        rect: UiRect,
        scale: f32,
    ) -> GraphicsResult<Self> {
        let (width, height) = pixel_size(rect, scale);
        let color = texture_2d(
            &gpu.device,
            "viewport color",
            width,
            height,
            Self::FORMAT,
            gal::TextureUsages::RENDER_ATTACHMENT
                | gal::TextureUsages::TEXTURE_BINDING
                | gal::TextureUsages::COPY_SRC,
        )?;
        let depth = texture_2d(
            &gpu.device,
            "viewport depth",
            width,
            height,
            Self::DEPTH,
            gal::TextureUsages::RENDER_ATTACHMENT,
        )?;
        let mut target = RenderTarget::from_texture(&color);
        target.depth = Some(depth.create_view(&Default::default()));
        let texture = state.register_texture(gpu, textures, &target.color)?;
        Ok(Self {
            _color: color,
            _depth: depth,
            target,
            texture,
            scale,
            rect,
            resizes: 0,
        })
    }

    /// Follows the cell: a new target (and texture ID) when its pixel size
    /// changed, otherwise only the new position. Returns whether it was
    /// recreated. The old target stays alive until frames using it finish.
    pub fn fit(
        &mut self,
        gpu: &Gpu,
        state: &mut RenderState2D,
        textures: &mut Textures,
        rect: UiRect,
        scale: f32,
    ) -> GraphicsResult<bool> {
        if !(scale.is_finite() && scale > 0.0) {
            return Err(error("viewport scale must be positive"));
        }
        if pixel_size(rect, scale) == self.size() {
            self.rect = rect;
            self.scale = scale;
            return Ok(false);
        }
        let resizes = self.resizes + 1;
        let next = Self::new(gpu, state, textures, rect, scale)?;
        let old = std::mem::replace(self, next);
        self.resizes = resizes;
        old.release(state, textures)?;
        Ok(true)
    }

    /// Where renderers draw: color, depth, format and pixel size.
    pub fn target(&self) -> &RenderTarget {
        &self.target
    }

    /// The image the 2D renderer samples.
    pub fn texture(&self) -> TextureId {
        self.texture
    }

    /// Pixel size.
    pub fn size(&self) -> (u32, u32) {
        (self.target.width, self.target.height)
    }

    /// The cell this target was last fitted to (logical units).
    pub fn rect(&self) -> UiRect {
        self.rect
    }

    /// How many times [`Self::fit`] recreated the target.
    pub fn resizes(&self) -> u64 {
        self.resizes
    }

    /// The target drawn over its cell (on a canvas in logical units).
    pub fn sprite(&self) -> Sprite {
        let r = self.rect;
        Sprite::new(self.texture, Rect::new(r.x, r.y, r.width, r.height))
    }

    /// Cell-local logical coordinates to target pixels (for picking and
    /// camera rays), or `None` outside the cell.
    pub fn to_pixels(&self, local: [f32; 2]) -> Option<[f32; 2]> {
        let r = self.rect;
        if !(0.0..=r.width).contains(&local[0]) || !(0.0..=r.height).contains(&local[1]) {
            return None;
        }
        let (w, h) = self.size();
        Some([
            local[0] / r.width.max(1e-6) * w as f32,
            local[1] / r.height.max(1e-6) * h as f32,
        ])
    }

    /// Unregisters the image. Frames already recorded keep the textures
    /// alive until the GPU finishes them.
    pub fn release(self, state: &mut RenderState2D, textures: &mut Textures) -> GraphicsResult<()> {
        state.unregister_texture(textures, self.texture)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pixel_sizes_follow_scale_and_clamp() {
        assert_eq!(
            pixel_size(UiRect::new(5.0, 5.0, 100.0, 50.0), 1.0),
            (100, 50)
        );
        assert_eq!(
            pixel_size(UiRect::new(0.0, 0.0, 100.0, 50.0), 2.0),
            (200, 100)
        );
        assert_eq!(pixel_size(UiRect::new(0.0, 0.0, 0.0, -4.0), 1.0), (1, 1));
        assert_eq!(
            pixel_size(UiRect::new(0.0, 0.0, 1e9, f32::NAN), 1.0),
            (MAX_VIEWPORT_SIDE, 1)
        );
        assert_eq!(pixel_size(UiRect::new(0.0, 0.0, 33.3, 10.6), 1.5), (50, 16));
    }
}
