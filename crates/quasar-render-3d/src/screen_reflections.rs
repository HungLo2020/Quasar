//! Reflections of what the camera sees: smooth things mirror the last frame.
use super::*;
use crate::scene_copy::{SceneCopy, lens};
use quasar_math::Mat4;

/// The sharp picture and its smaller copies, for rougher surfaces.
const LEVELS: u32 = 6;

/// The last frame, for [`IndirectLight::screen`].
#[derive(Clone, Debug, PartialEq)]
pub struct ScreenReflectionsBinding {
    pub picture: TextureView,
    /// World to clip space of the frame it shows.
    pub view_projection: Mat4,
    /// How much it replaces rooms and the sky, from 0 to 1.
    pub strength: f32,
    /// How many places each pixel looks at on the way, up to 64.
    pub steps: u32,
    /// How far away things are mirrored, in units.
    pub reach: f32,
}

/// Remembers finished frames for the next one to mirror.
pub struct ScreenReflections {
    copy: SceneCopy,
    view_projection: Option<Mat4>,
}

impl ScreenReflections {
    pub fn new(gpu: &Gpu) -> GraphicsResult<Self> {
        Ok(Self {
            copy: SceneCopy::with_levels(gpu, LEVELS)?,
            view_projection: None,
        })
    }

    /// Whether it can remember `target`: its color has to be light in fine
    /// steps, and shaders have to be able to read it and its depth.
    pub fn fits(target: &RenderTarget) -> bool {
        target.format == TextureFormat::Rgba16Float && SceneCopy::fits(target)
    }

    /// Remembers `target`, drawn with `view_projection`. A view without
    /// perspective is forgotten.
    pub fn remember(
        &mut self,
        gpu: &Gpu,
        target: &RenderTarget,
        view_projection: Mat4,
    ) -> GraphicsResult<Option<CommandBuffer>> {
        if !Self::fits(target) {
            return Err(error("reflections need light and a depth to read"));
        }
        if lens(&view_projection).is_none() {
            self.forget();
            return Ok(None);
        }
        let work = self.copy.take(gpu, target, &view_projection)?;
        self.view_projection = Some(view_projection);
        Ok(Some(work))
    }

    /// The last frame that was remembered, if any.
    pub fn binding(&self, strength: f32, steps: u32) -> Option<ScreenReflectionsBinding> {
        Some(ScreenReflectionsBinding {
            picture: self.copy.picture()?.clone(),
            view_projection: self.view_projection?,
            strength,
            steps,
            reach: 100.0,
        })
    }

    /// Forgets the last frame, such as when the next one shows another place.
    pub fn forget(&mut self) {
        self.copy.forget();
        self.view_projection = None;
    }
}
