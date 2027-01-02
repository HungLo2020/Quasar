//! The part `ambient occlusion`: less light from all around in corners and
//! under things, in scenes with `Lighting3d`.
use super::looks::LookFrame;
use super::{StandardPart, Step, StepContext, lighting_of};
use quasar_components::LookQuality;
use quasar_frame::GraphicsResult;
use quasar_render_3d::{AmbientOcclusion, OcclusionSettings};
use quasar_render_graph::RenderSnapshot;

pub(super) const NAME: &str = "ambient occlusion";

/// What the scene asks for, or `None` for nothing.
pub(super) fn settings(snapshot: &RenderSnapshot<'_>) -> Option<OcclusionSettings> {
    let lighting = lighting_of(snapshot)?;
    let quality = snapshot.get::<LookFrame>();
    let (directions, steps) = match quality.map_or_else(LookQuality::default, |f| f.quality) {
        LookQuality::Low => return None,
        LookQuality::Medium => (2, 4),
        LookQuality::High => (3, 6),
    };
    let settings = OcclusionSettings {
        strength: lighting.occlusion.min(1.0),
        reach: lighting.occlusion_reach,
        directions,
        steps,
    };
    // False for NaN too.
    let some = settings.strength > 0.0 && settings.reach > 0.0 && settings.reach.is_finite();
    some.then_some(settings)
}

#[derive(Default)]
pub(super) struct Occlusion {
    renderer: Option<AmbientOcclusion>,
}

impl StandardPart for Occlusion {
    fn name(&self) -> &str {
        NAME
    }

    fn draw(&mut self, step: Step, ctx: &mut StepContext<'_>) -> GraphicsResult<()> {
        if step != Step::AfterSolid || ctx.is_picture() {
            return Ok(());
        }
        let wanted = ctx.indirect.is_some_and(|i| i.ambient_alpha);
        let Some(settings) = settings(ctx.snapshot).filter(|_| wanted) else {
            self.renderer = None;
            return Ok(());
        };
        let renderer = match &mut self.renderer {
            Some(renderer) => renderer,
            None => self.renderer.insert(AmbientOcclusion::new(ctx.gpu)?),
        };
        let (view, eye) = (ctx.view.view_projection, ctx.view.eye);
        let work = renderer.prepare(ctx.gpu, ctx.target, view, eye, &settings)?;
        ctx.submit(work);
        ctx.count(3, 0);
        Ok(())
    }
}
