//! Reflections of what the camera sees, in scenes with `Lighting3d`.
use super::lighting_of;
use super::looks::LookFrame;
use quasar_components::LookQuality;
use quasar_frame::{Gpu, GraphicsResult, RenderTarget};
use quasar_math::Mat4 as GMat4;
use quasar_render_3d::{ScreenReflections, ScreenReflectionsBinding};
use quasar_render_graph::RenderSnapshot;
use vulkanic_gal::CommandBuffer;

/// Keeps each frame for the next one to mirror.
#[derive(Default)]
pub(super) struct Screen {
    renderer: Option<ScreenReflections>,
    wanted: bool,
    /// Whether nothing was mirrored in this frame because it is the first.
    pub loading: bool,
}

impl Screen {
    /// The last frame, for a scene that mirrors it.
    pub fn before(
        &mut self,
        snapshot: &RenderSnapshot<'_>,
        target: &RenderTarget,
    ) -> Option<ScreenReflectionsBinding> {
        let quality = snapshot.get::<LookFrame>().map(|f| f.quality);
        let steps = match quality.unwrap_or_default() {
            LookQuality::Low => 0,
            LookQuality::Medium => 24,
            LookQuality::High => 48,
        };
        let strength = lighting_of(snapshot).map_or(0.0, |l| l.screen_reflections);
        self.wanted = steps > 0 && strength > 0.0 && ScreenReflections::fits(target);
        self.loading = false;
        if !self.wanted {
            self.renderer = None;
            return None;
        }
        let last = self.renderer.as_ref();
        let last = last.and_then(|r| r.binding(strength.min(1.0), steps));
        self.loading = last.is_none();
        last
    }

    /// Keeps the solid things and the sky in `target` for the next frame.
    pub fn after(
        &mut self,
        gpu: &Gpu,
        target: &RenderTarget,
        view_projection: GMat4,
    ) -> GraphicsResult<Option<CommandBuffer>> {
        if !self.wanted {
            return Ok(None);
        }
        let renderer = match &mut self.renderer {
            Some(renderer) => renderer,
            None => self.renderer.insert(ScreenReflections::new(gpu)?),
        };
        let work = renderer.remember(gpu, target, view_projection)?;
        // A view without perspective has nothing to wait for.
        self.loading &= work.is_some();
        Ok(work)
    }
}
