//! Draws the scene in another size than the window's
//! ([`RenderScale`](quasar_components::RenderScale)), and adds frames up for
//! smooth edges ([`EdgeSmoothing::Temporal`]).
use super::looks::LookFrame;
use super::{SceneView, pack};
use quasar_components::EdgeSmoothing;
use quasar_frame::{Gpu, GraphicsResult, RenderTarget, TargetInfo};
use quasar_math::Mat4;
use quasar_render_3d::{Moved, Rescaler, SceneTarget, Temporal, TemporalFrame};
use quasar_render_graph::RenderSnapshot;
use quasar_render_graph::runtime::ForPicture;
use vulkanic_gal::CommandBuffer;

/// How much an enlarged picture is sharpened.
const SHARPEN: f32 = 0.5;

/// Whether this frame is added to the last ones. The one frame of a picture
/// that the game asks for has none.
pub(super) fn wanted(snapshot: &RenderSnapshot<'_>) -> bool {
    let edges = snapshot.get::<LookFrame>().map(|f| f.edges);
    edges == Some(EdgeSmoothing::Temporal) && !snapshot.contains::<ForPicture>()
}

/// The scene before it is fit to the window.
#[derive(Default)]
pub(super) struct Frames {
    scene: Option<SceneTarget>,
    rescaler: Option<Rescaler>,
    temporal: Option<Temporal>,
    /// Whether this frame is added to the last ones.
    adds: bool,
    /// The view of the last frame.
    view: Option<Mat4>,
    /// How many more frames it takes until the picture is as good as it gets.
    left: u32,
}

impl Frames {
    /// What to draw the scene into, if that is not `output`. Moves `view` for
    /// frames that are added up.
    pub fn target(
        &mut self,
        gpu: &Gpu,
        snapshot: &RenderSnapshot<'_>,
        output: &TargetInfo,
        view: &mut SceneView,
    ) -> GraphicsResult<Option<RenderTarget>> {
        let scale = snapshot.get::<LookFrame>().map_or(1.0, |f| f.scale.of());
        // A shader pack has its own targets and reads their depth.
        let own_way = pack::is_drawn(snapshot);
        self.adds = wanted(snapshot) && !own_way;
        if !self.adds {
            (self.temporal, self.left, self.view) = (None, 0, None);
        }
        if own_way || (scale == 1.0 && !self.adds) {
            self.scene = None;
            return Ok(None);
        }
        let most = gpu.device.limits().max_texture_dimension_2d;
        let scaled = |v: u32| ((v as f32 * scale).round() as u32).clamp(1, most);
        let size = (scaled(output.width), scaled(output.height));
        let scene = match self.scene.take() {
            Some(mut scene) => {
                if scene.resize(gpu, size.0, size.1)? {
                    self.view = None;
                }
                scene
            }
            None => SceneTarget::new(gpu, size.0, size.1)?,
        };
        if self.adds {
            let temporal = match &mut self.temporal {
                Some(temporal) => temporal,
                None => self.temporal.insert(Temporal::new(gpu)?),
            };
            if self.view != Some(view.view_projection) {
                self.view = Some(view.view_projection);
                self.left = Temporal::frames_to_settle(size, output.size());
            }
            view.view_projection = temporal.view(view.view_projection, size, output.size());
        }
        Ok(Some(self.scene.insert(scene).target().clone()))
    }

    /// Draws the scene that [`Self::target`] gave into `output`.
    pub fn finish(
        &mut self,
        gpu: &Gpu,
        output: &RenderTarget,
        view: &SceneView,
        moved: &[Moved<'_>],
        light: bool,
        loading: bool,
    ) -> GraphicsResult<Option<CommandBuffer>> {
        let Some(scene) = &self.scene else {
            return Ok(None);
        };
        if let Some(temporal) = self.temporal.as_mut().filter(|_| self.adds) {
            let frame = TemporalFrame {
                scene: scene.target(),
                view_projection: view.steady,
                moved,
                light,
                output,
            };
            let work = temporal.prepare(gpu, &frame)?;
            self.left = if loading {
                Temporal::frames_to_settle(scene.size(), output.size())
            } else {
                self.left.saturating_sub(1)
            };
            return Ok(Some(work));
        }
        let rescaler = match &mut self.rescaler {
            Some(rescaler) => rescaler,
            None => self.rescaler.insert(Rescaler::new(gpu)?),
        };
        let work = rescaler.prepare(gpu, scene.target(), output, SHARPEN, light)?;
        Ok(Some(work))
    }

    /// Whether the picture still gets better although nothing moves.
    pub fn is_settling(&self) -> bool {
        self.left > 0
    }
}
