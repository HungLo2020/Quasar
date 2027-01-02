//! The steps of a standard frame, and the parts that draw in them.
//!
//! The standard renderer draws each frame in the same named [`Step`]s.
//! What draws in them are [`StandardPart`]s: Quasar's own (`objects`, for
//! meshes, models, sprites and text) and any a plugin or a game adds. All
//! parts share one view, one set of lights and shadow maps and one colour
//! and depth target, so what they draw hides, lights and shades each other.
//!
//! Parts are registered in [`StandardParts`], which is also how a game
//! replaces one of Quasar's parts or turns it off.
use super::cameras::{CameraPictures, Cameras};
use super::frames::{self, Frames};
use super::probes::{Probes, ROOMS};
use super::screen::Screen;
use super::surroundings::Around;
use super::{LightItem, LookFrame, StandardFrame, light_of, lighting_of, shadows};
use super::{bounced, occlusion};
use quasar_components::{Lighting3d, ShadowQuality};
use quasar_ecs::prelude::*;
use quasar_frame::{DepthArea, Gpu, GpuSteps, GraphicsResult, RenderTarget, TargetInfo};
use quasar_math::{Mat4, Vec3};
use quasar_render_3d::{
    AmbientOcclusion, BounceThing, ColorSpace, IndirectLight, Light, Lighting, LitCamera3D, Moved,
    ShadowBinding, ShadowCaster, SkyScene, chosen_light,
};
use quasar_render_graph::{FeatureStats, FrameRecorder, RenderFeature, RenderSnapshot};
use std::any::Any;
use std::sync::{Arc, Mutex, MutexGuard};
use vulkanic_gal::{
    CommandBuffer, LoadOp, Operations, RenderPassColorAttachment, RenderPassDepthStencilAttachment,
    RenderPassDescriptor, StoreOp, TextureFormat, TextureUsages, TextureView,
};

/// The format of [`StandardPart::normals`].
pub(super) const NORMALS: TextureFormat = TextureFormat::Rgba16Float;

/// The steps of a frame, in the order they run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Step {
    /// Get ready: load and upload what this frame needs, pose, simulate.
    /// Nothing is drawn yet, and there are no shadow maps yet.
    Prepare,
    /// Get ready for one camera ([`StepContext::view`]): what faces it, what it
    /// can't see. Runs after [`Self::Prepare`], and again each time that the
    /// steps after it are for another camera
    /// ([`StepContext::is_picture`]).
    View,
    /// Draw into the shadow maps ([`StepContext::shadow_maps`]). Runs only
    /// when there are any and something casts shadows, and once more for
    /// those that parts brought ([`StandardPart::shadow_maps`]).
    Shadows,
    /// What is solid and the sky, into a small picture for things to mirror
    /// ([`ReflectionProbe`](quasar_components::ReflectionProbe)), with a view
    /// and a target of its own. Runs only while one is taken.
    Reflections,
    /// Everything solid. Colour and depth start out cleared.
    Solid,
    /// Over what is solid, using its depth: fog, marks on surfaces.
    AfterSolid,
    /// Glass, water, sprites: drawn far to near across all parts, through
    /// [`StandardPart::see_through`] and [`StandardPart::draw_see_through`]
    /// instead of [`StandardPart::draw`].
    SeeThrough,
    /// Over see-through things: rain and snow, outlines.
    AfterSeeThrough,
    /// The finished picture, before the UI: exposure, bloom, a colour look.
    Post,
}

impl Step {
    /// Its name in a frame's times ([`quasar_render_graph::ComposeReport::gpu_steps`]).
    pub fn name(self) -> &'static str {
        match self {
            Self::Prepare => "prepare",
            Self::View => "view",
            Self::Shadows => "shadows",
            Self::Reflections => "reflections",
            Self::Solid => "solid",
            Self::AfterSolid => "after solid",
            Self::SeeThrough => "see-through",
            Self::AfterSeeThrough => "after see-through",
            Self::Post => "post",
        }
    }
}

/// The camera a frame is drawn with.
#[derive(Clone, Copy, Debug)]
pub struct SceneView {
    /// World to clip space, depth 0 to 1.
    pub view_projection: Mat4,
    /// The same without the fraction of a pixel that each frame is moved by
    /// with `EdgeSmoothing::Temporal`: for what must stay the same from frame
    /// to frame.
    pub steady: Mat4,
    /// Where the camera is.
    pub eye: Vec3,
    /// Where it looks, as a unit vector.
    pub forward: Vec3,
    /// The camera's clear colour, as it looks on a screen.
    pub clear: [f32; 4],
    /// The camera's ambient light, as it looks on a screen.
    pub ambient: [f32; 3],
}

impl SceneView {
    /// How far in front of the camera `point` is (negative behind it).
    pub fn distance(&self, point: Vec3) -> f32 {
        (point - self.eye).dot(self.forward)
    }

    /// The camera for `quasar-render-3d` passes.
    pub fn lit_camera(&self) -> LitCamera3D {
        LitCamera3D {
            view_projection: self.view_projection,
            position: self.eye.to_array(),
        }
    }
}

/// One shadow map to draw into in [`Step::Shadows`].
#[derive(Clone, Debug)]
pub struct ShadowMap {
    /// The light it belongs to, an index into [`StepContext::lights`].
    pub light: usize,
    /// World to the map's clip space, depth 0 to 1.
    pub view_projection: Mat4,
    /// Where to draw it. It already holds other parts' shadows, and other maps
    /// lie around it: draw with [`DepthArea::pass`].
    pub depth: DepthArea,
    /// Whether the surfaces that face it are wanted, as for the height of
    /// the ground. Shadow maps may hold the other side of things, which
    /// makes better shadows.
    pub front: bool,
}

/// What a part sees while it draws, the same for every part.
pub struct StepContext<'f> {
    pub gpu: &'f Gpu,
    /// What the game extracted for this frame.
    pub snapshot: &'f RenderSnapshot<'f>,
    /// Frames drawn before this one.
    pub frame: u64,
    pub view: &'f SceneView,
    /// The frame's lights, a default sun if the scene has none.
    pub lights: &'f [Light],
    /// The shadow maps to shade with, from [`Step::Solid`] on.
    pub shadows: Option<&'f ShadowBinding>,
    /// The maps to draw into in [`Step::Shadows`]; empty in other steps. Maps
    /// in which nothing changed are not among them.
    pub shadow_maps: &'f [ShadowMap],
    /// Where solid things write their normals beside their colour, if a part
    /// asked for them ([`StandardPart::normals`]).
    pub normals: Option<&'f TextureView>,
    /// The current colour and depth. In [`Step::Post`], for a part with
    /// its own [`StandardPart::scene_target`], that target.
    pub target: &'f RenderTarget,
    /// In [`Step::Post`], where a part with its own scene target draws its
    /// result. The same as `target` otherwise.
    pub output: &'f RenderTarget,
    /// Light from all around, from [`Step::Solid`] on, in a scene with
    /// `Lighting3d`.
    pub indirect: Option<&'f IndirectLight>,
    /// Times the frame on the GPU. What a part draws in one [`Step`] is one
    /// step there, unless the part ends steps of its own; then it does so
    /// for all of its work.
    pub steps: &'f GpuSteps,
    pictures: &'f CameraPictures,
    is_picture: bool,
    commands: &'f mut Vec<CommandBuffer>,
    stats: &'f mut FeatureStats,
}

impl StepContext<'_> {
    /// Adds recorded work to the frame, after everything added so far.
    pub fn submit(&mut self, commands: CommandBuffer) {
        self.commands.push(commands);
    }

    /// Whether this is for a [`CameraPicture`](quasar_components::CameraPicture),
    /// and not for the frame itself. All parts draw in both. What a part keeps
    /// from frame to frame for its view, or in the size of the frame, is the
    /// frame's own: leave it out of pictures. A part with a
    /// [`StandardPart::scene_target`] gets no [`Step::Post`] in them.
    pub fn is_picture(&self) -> bool {
        self.is_picture
    }

    /// The pictures that cameras draw, for a part that shows pictures.
    pub fn camera_pictures(&self) -> &CameraPictures {
        self.pictures
    }

    /// Counts draws and uploaded bytes in the frame's report.
    pub fn count(&mut self, draws: u64, upload_bytes: u64) {
        self.stats.draws += draws;
        self.stats.upload_bytes += upload_bytes;
    }

    /// Adds to the triangles that the frame's report counts.
    pub fn count_triangles(&mut self, triangles: u64) {
        self.stats.triangles += triangles;
    }

    /// The frame's lighting for `quasar-render-3d` and
    /// `quasar-render-voxel` passes.
    pub fn lighting(&self) -> Lighting<'_> {
        Lighting {
            ambient: self.view.ambient,
            lights: self.lights,
            output_color_space: ColorSpace::Linear,
            decode_colors: self.realistic().is_some(),
            indirect: self.indirect,
        }
    }

    /// The scene's `Lighting3d`, if it has one. The target then holds light
    /// instead of colors as they look on a screen, so a part that draws with
    /// its own shaders decodes its colors ([`Self::light`]).
    pub fn realistic(&self) -> Option<&Lighting3d> {
        lighting_of(self.snapshot)
    }

    /// Whether light bounces off things in this frame
    /// ([`StandardPart::bounces`]).
    pub fn bounces(&self) -> bool {
        bounced::wanted(self.snapshot).is_some()
    }

    /// Whether frames are added up, so that it matters what moved
    /// ([`StandardPart::moved`]).
    pub fn adds_up(&self) -> bool {
        frames::wanted(self.snapshot)
    }

    /// A color that someone chose, as the target needs it.
    pub fn light(&self, color: [f32; 3]) -> [f32; 3] {
        match self.realistic() {
            Some(_) => chosen_light(color),
            None => color,
        }
    }
}

/// Where a see-through thing goes in the order they are drawn in.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SeeThrough {
    /// Higher layers draw over lower ones, whatever their distance. Things
    /// in a 3D world use 0.
    pub layer: i32,
    /// Within a layer, far draws before near: [`SceneView::distance`].
    pub distance: f32,
}

/// A sky that lights a scene with `Lighting3d` and mirrors in it.
#[derive(Clone, Debug)]
pub struct SceneSky {
    pub scene: SkyScene,
    /// The picture that is drawn instead of its colors, once around and from
    /// top to bottom.
    pub picture: Option<TextureView>,
}

/// Something that draws in a standard frame. Everything but
/// [`Self::name`] is optional.
pub trait StandardPart: Any {
    fn name(&self) -> &str;

    /// Called for each [`Step`] but [`Step::SeeThrough`], in order.
    fn draw(&mut self, step: Step, ctx: &mut StepContext<'_>) -> GraphicsResult<()> {
        let _ = (step, ctx);
        Ok(())
    }

    /// Meshes that cast shadows this frame, for Quasar to draw into the
    /// shadow maps. Called after [`Step::Prepare`].
    fn shadow_casters(&self) -> Vec<ShadowCaster<'_>> {
        Vec::new()
    }

    /// Whether this part draws into the shadow maps itself this frame, in
    /// [`Step::Shadows`].
    fn casts_shadows(&self) -> bool {
        false
    }

    /// Stands for all that this part would draw into a shadow map with this
    /// `view_projection`: as long as it is the same, that looks the same, and
    /// the map may be kept as it is. `None`, the default, if that isn't known:
    /// then the map is drawn again in every frame. Called after
    /// [`Step::Prepare`] if [`Self::casts_shadows`].
    fn shadow_stamp(&self, view_projection: Mat4, view: &SceneView) -> Option<u64> {
        let _ = (view_projection, view);
        None
    }

    /// Shadow maps of this part's own, for everything that casts shadows
    /// to be drawn into. Called after [`Step::Prepare`]. The maps are
    /// square; Quasar clears them.
    fn shadow_maps(&self) -> Vec<ShadowMap> {
        Vec::new()
    }

    /// A texture this part needs the world-space normals of solid things in
    /// (`Rgba16Float`, as large as the frame, with an alpha of 1 where
    /// there is one). The part clears it in [`Step::Prepare`]. Block worlds
    /// write to it; models do not yet.
    fn normals(&self) -> Option<TextureView> {
        None
    }

    /// The sky this part draws, for the light and the reflections of a scene
    /// with `Lighting3d`. Called after [`Step::Prepare`]; the first part that
    /// has one counts.
    fn sky(&self, ctx: &StepContext<'_>) -> Option<SceneSky> {
        let _ = ctx;
        None
    }

    /// The solid things of this part that light bounces off, for a scene with a
    /// `BouncedLight`. Called after [`Step::Prepare`]; [`StepContext::bounces`]
    /// tells there whether they will be needed.
    fn bounces(&self) -> Vec<BounceThing> {
        Vec::new()
    }

    /// The solid things of this part that moved by themselves since the last
    /// frame, for `EdgeSmoothing::Temporal`. Without it they get softer while
    /// they move. Called after everything is drawn;
    /// [`StepContext::adds_up`] tells in [`Step::Prepare`] whether it will be.
    fn moved(&self) -> Vec<Moved<'_>> {
        Vec::new()
    }

    /// The see-through things to draw this frame, in any order.
    fn see_through(&self, view: &SceneView) -> Vec<SeeThrough> {
        let _ = view;
        Vec::new()
    }

    /// Draws `items` (indices into what [`Self::see_through`] returned) in
    /// that order. Called once for each run of this part's things with no
    /// other part's thing between them.
    fn draw_see_through(
        &mut self,
        items: &[usize],
        ctx: &mut StepContext<'_>,
    ) -> GraphicsResult<()> {
        let _ = (items, ctx);
        Ok(())
    }

    /// A target of this part's own for the frame to be drawn into, such as
    /// an HDR one. The part then draws it into [`StepContext::output`] in
    /// [`Step::Post`]. `output` is what the frame would be drawn into
    /// otherwise; a target without a depth shares that one's. In
    /// [`Step::Post`] the depth may be of another size than the color, with a
    /// `RenderScale`.
    fn scene_target(
        &mut self,
        gpu: &Gpu,
        snapshot: &RenderSnapshot<'_>,
        output: &TargetInfo,
    ) -> GraphicsResult<Option<RenderTarget>> {
        let _ = (gpu, snapshot, output);
        Ok(None)
    }

    /// Whether something it should draw is still on its way.
    /// [`screenshot`](super::screenshot) waits until nothing is.
    fn is_loading(&self) -> bool {
        false
    }

    /// What it could not draw and why, for people.
    fn problems(&self) -> &[String] {
        &[]
    }

    /// Frees GPU resources.
    fn release(&mut self, gpu: &Gpu) -> GraphicsResult<()> {
        let _ = gpu;
        Ok(())
    }
}

type BuildPart = dyn Fn(&Gpu) -> GraphicsResult<Box<dyn StandardPart>> + Send + Sync;

#[derive(Clone)]
struct Registered {
    id: u64,
    order: i32,
    name: String,
    enabled: bool,
    build: Arc<BuildPart>,
}

#[derive(Default)]
struct Registry {
    next: u64,
    parts: Vec<Registered>,
}

/// The parts of the standard renderer: the resource where plugins and
/// games add, replace and turn off what draws. Changes show in the next
/// frame, also in the editor's viewport.
///
/// ```
/// use quasar_render_standard::{StandardPart, StandardParts};
/// struct Sky;
/// impl StandardPart for Sky {
///     fn name(&self) -> &str {
///         "sky"
///     }
/// }
/// let mut app = quasar_runtime::App::new();
/// let parts = StandardParts::of(app.world_mut());
/// parts.add(10, "sky", |_gpu| Ok(Box::new(Sky)));
/// parts.set_enabled("sky", false);
/// assert_eq!(parts.names(), ["sky"]);
/// ```
#[derive(Resource, Clone, Default)]
pub struct StandardParts(Arc<Mutex<Registry>>);

impl StandardParts {
    /// The world's parts, made if this is the first use. Clones share the
    /// same list.
    pub fn of(world: &mut World) -> Self {
        world.get_resource_or_init::<Self>().clone()
    }

    fn lock(&self) -> MutexGuard<'_, Registry> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Adds a part, or replaces the one called `name`. Within a step,
    /// parts draw by `order`, then in the order they were added; Quasar's
    /// `objects` is at 0. `build` runs where the GPU is.
    pub fn add(
        &self,
        order: i32,
        name: impl Into<String>,
        build: impl Fn(&Gpu) -> GraphicsResult<Box<dyn StandardPart>> + Send + Sync + 'static,
    ) {
        let name = name.into();
        let mut registry = self.lock();
        registry.next += 1;
        let part = Registered {
            id: registry.next,
            order,
            name,
            enabled: true,
            build: Arc::new(build),
        };
        registry.parts.retain(|p| p.name != part.name);
        registry.parts.push(part);
        registry.parts.sort_by_key(|p| (p.order, p.id));
    }

    /// Removes a part; returns whether it was there.
    pub fn remove(&self, name: &str) -> bool {
        let mut registry = self.lock();
        let before = registry.parts.len();
        registry.parts.retain(|p| p.name != name);
        registry.parts.len() != before
    }

    /// Turns a part on or off; returns whether it is there.
    pub fn set_enabled(&self, name: &str, enabled: bool) -> bool {
        let mut registry = self.lock();
        let part = registry.parts.iter_mut().find(|p| p.name == name);
        part.map(|p| p.enabled = enabled).is_some()
    }

    /// The parts in drawing order.
    pub fn names(&self) -> Vec<String> {
        self.lock().parts.iter().map(|p| p.name.clone()).collect()
    }
}

/// Most times the see-through step switches between parts. Beyond it, what
/// is farthest away on each layer is drawn part by part.
const MAX_RUNS: usize = 48;

/// Something see-through: its layer, its part and which of the part's it is.
type Thing = (i32, usize, usize);

/// The see-through things of all `parts`, far to near.
fn see_through_order<'p>(
    parts: impl Iterator<Item = &'p dyn StandardPart>,
    view: &SceneView,
) -> Vec<Thing> {
    let mut things: Vec<(SeeThrough, (usize, usize))> = Vec::new();
    for (p, part) in parts.enumerate() {
        let of_part = part.see_through(view).into_iter().enumerate();
        things.extend(of_part.map(|(i, at)| (at, (p, i))));
    }
    things
        .sort_by(|(a, _), (b, _)| (a.layer.cmp(&b.layer)).then(b.distance.total_cmp(&a.distance)));
    let things = things.into_iter();
    things.map(|(at, (part, i))| (at.layer, part, i)).collect()
}

/// Splits sorted things (by layer, then far to near) into runs of one part.
/// Returns the order to draw them in and where each run ends.
fn runs(sorted: &mut [Thing], max: usize) -> Vec<std::ops::Range<usize>> {
    let mut starts: Vec<usize> = (0..sorted.len())
        .filter(|&i| i == 0 || sorted[i].1 != sorted[i - 1].1)
        .collect();
    if starts.len() > max {
        let near = starts[starts.len() - max];
        sorted[..near].sort_by_key(|(layer, part, _)| (*layer, *part));
        starts = (0..sorted.len())
            .filter(|&i| i == 0 || i == near || sorted[i].1 != sorted[i - 1].1)
            .collect();
    }
    let ends = starts.iter().skip(1).copied().chain([sorted.len()]);
    starts.iter().zip(ends).map(|(a, b)| *a..b).collect()
}

struct Built {
    id: u64,
    enabled: bool,
    part: Box<dyn StandardPart>,
}

/// The standard renderer as a [`RenderFeature`]: runs [`StandardParts`]
/// through the [`Step`]s of a frame.
pub struct StandardFeature {
    registry: StandardParts,
    parts: Vec<Built>,
    shadows: shadows::Shadows,
    /// For the maps that parts bring.
    own_shadows: Vec<shadows::OwnMap>,
    around: Around,
    bounced: bounced::Bounced,
    probes: Probes,
    screen: Screen,
    cameras: Cameras,
    frames: Frames,
    /// For targets that come without a depth.
    depth: Option<vulkanic_gal::Texture>,
    problems: Vec<String>,
}

impl StandardFeature {
    pub fn new(parts: StandardParts) -> Self {
        Self {
            registry: parts,
            parts: Vec::new(),
            shadows: shadows::Shadows::default(),
            own_shadows: Vec::new(),
            around: Around::default(),
            bounced: Default::default(),
            probes: Default::default(),
            screen: Default::default(),
            cameras: Default::default(),
            frames: Default::default(),
            depth: None,
            problems: Vec::new(),
        }
    }

    /// The pictures that cameras draw, for features that show them.
    pub fn camera_pictures(&self) -> CameraPictures {
        self.cameras.pictures.clone()
    }

    /// Builds parts that were added and frees ones that were removed.
    fn sync(&mut self, gpu: &Gpu) -> GraphicsResult<()> {
        let wanted = self.registry.lock().parts.clone();
        let mut old = std::mem::take(&mut self.parts);
        for w in wanted {
            let built = match old.iter().position(|b| b.id == w.id) {
                Some(i) => old.swap_remove(i).part,
                None => (w.build)(gpu)?,
            };
            self.parts.push(Built {
                id: w.id,
                enabled: w.enabled,
                part: built,
            });
        }
        for mut gone in old {
            gone.part.release(gpu)?;
        }
        Ok(())
    }

    /// `target`, with a depth of our own if it has none.
    fn with_depth(&mut self, gpu: &Gpu, mut target: TargetInfo) -> GraphicsResult<TargetInfo> {
        if target.depth.is_some() {
            self.depth = None;
            return Ok(target);
        }
        let fits = |t: &vulkanic_gal::Texture| (t.width(), t.height()) == target.size();
        let depth = match self.depth.take().filter(fits) {
            Some(depth) => depth,
            None => quasar_frame::texture_2d(
                &gpu.device,
                "standard depth",
                target.width,
                target.height,
                TextureFormat::Depth32Float,
                TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
            )?,
        };
        target.depth = Some(depth.create_view(&Default::default()));
        self.depth = Some(depth);
        Ok(target)
    }
}

/// What the frame is drawn into, with the depth of `info`.
fn own_target(
    frame: &mut FrameRecorder<'_>,
    info: &TargetInfo,
) -> GraphicsResult<Option<RenderTarget>> {
    let depth = info.depth.clone();
    Ok(frame.target()?.map(|t| RenderTarget { depth, ..t }))
}

/// Draws the shadow maps that changed: with `casters`, and those that `parts`
/// have to draw into themselves.
fn cast(
    shadows: &mut shadows::Shadows,
    gpu: &Gpu,
    lights: &[LightItem],
    view: &SceneView,
    quality: ShadowQuality,
    casters: &[ShadowCaster<'_>],
    parts: &[&dyn StandardPart],
) -> GraphicsResult<Option<shadows::Prepared>> {
    let own: Vec<_> = parts.iter().filter(|p| p.casts_shadows()).collect();
    if casters.is_empty() && own.is_empty() {
        return Ok(None);
    }
    shadows.prepare(gpu, lights, view, quality, casters, |view_projection| {
        let mut all = 0u64;
        for part in &own {
            let one = part.shadow_stamp(view_projection, view)?;
            all = (all ^ one).wrapping_mul(0x100_0000_01b3).rotate_left(29);
        }
        Some(all)
    })
}

/// The next step draws to these.
fn tell_maps(steps: &GpuSteps, maps: &[ShadowMap]) {
    for map in maps {
        steps.draws_to(&[], Some(&map.depth.view));
    }
}

/// Lets `part` draw, as a step of its own in the frame's times.
fn timed(
    part: &mut Box<dyn StandardPart>,
    step: Step,
    ctx: &mut StepContext<'_>,
) -> GraphicsResult<()> {
    let start = ctx.steps.start(ctx.commands);
    match step {
        Step::Shadows => tell_maps(ctx.steps, ctx.shadow_maps),
        Step::Post => ctx.steps.set_target(Some(ctx.output)),
        _ => {}
    }
    part.draw(step, ctx)?;
    let name = format_args!("{}: {}", step.name(), part.name());
    ctx.steps.end(start, ctx.commands, name);
    Ok(())
}

/// Clears the colour and depth of `target`.
fn clear(gpu: &Gpu, target: &RenderTarget, color: [f32; 4]) -> CommandBuffer {
    let [r, g, b, a] = color.map(f64::from);
    let mut encoder = gpu.encoder("standard clear");
    encoder.begin_render_pass(&RenderPassDescriptor {
        label: Some("standard clear"),
        color_attachments: &[Some(RenderPassColorAttachment {
            view: &target.color,
            resolve_target: None,
            depth_slice: None,
            ops: Operations {
                load: LoadOp::Clear(vulkanic_gal::Color { r, g, b, a }),
                store: StoreOp::Store,
            },
        })],
        depth_stencil_attachment: target.depth.as_ref().map(|view| {
            RenderPassDepthStencilAttachment {
                view,
                depth_ops: Some(Operations {
                    load: LoadOp::Clear(1.0),
                    store: StoreOp::Store,
                }),
                stencil_ops: None,
            }
        }),
        ..Default::default()
    });
    encoder.finish()
}

impl RenderFeature for StandardFeature {
    fn name(&self) -> &str {
        "standard"
    }

    fn problems(&self) -> &[String] {
        &self.problems
    }

    fn is_loading(&self) -> bool {
        self.parts.iter().any(|b| b.enabled && b.part.is_loading())
            || self.bounced.is_loading()
            || self.probes.is_loading()
            || self.screen.loading
            || self.cameras.is_loading()
            || self.frames.is_settling()
    }

    fn record(&mut self, ctx: &mut FrameRecorder<'_>) -> GraphicsResult<FeatureStats> {
        let gpu = ctx.gpu;
        self.sync(gpu)?;
        self.cameras.start(gpu, ctx.snapshot.get())?;
        let pictures = self.cameras.pictures.clone();
        let window = self.with_depth(gpu, ctx.info())?;
        let mut parts: Vec<&mut Box<dyn StandardPart>> = self
            .parts
            .iter_mut()
            .filter(|b| b.enabled)
            .map(|b| &mut b.part)
            .collect();
        let frame = ctx.snapshot.get::<StandardFrame>();
        let aspect = window.width as f32 / window.height.max(1) as f32;
        let mut view = super::view_of(ctx.snapshot, frame, aspect);
        let items = super::lights_of(frame, view.eye);
        let lights: Vec<Light> = {
            let realistic = lighting_of(ctx.snapshot).is_some();
            items.iter().map(|l| light_of(l, realistic)).collect()
        };

        // Targets nest: the first part's post step draws the last output. The
        // first target is the frame's own, which is asked for when something
        // draws to it.
        let mut targets: Vec<Option<RenderTarget>> = vec![None];
        let mut output = window.clone();
        let mut nested = vec![None; parts.len()];
        for (i, part) in parts.iter_mut().enumerate().rev() {
            if let Some(mut target) = part.scene_target(gpu, ctx.snapshot, &output)? {
                target.depth = target.depth.or(output.depth);
                output = target.info();
                nested[i] = Some(targets.len());
                targets.push(Some(target));
            }
        }
        // What is drawn in another size, or added to the last frames, goes to
        // the innermost of them before the first post step.
        let inner = (self.frames).target(gpu, ctx.snapshot, &output, &mut view)?;
        let fits = inner.is_some();
        targets.extend(inner.map(Some));
        if targets.len() == 1 {
            targets[0] = own_target(ctx, &window)?;
        }
        let Some(scene) = targets.last().cloned().flatten() else {
            return Ok(FeatureStats::default());
        };

        let mut commands = Vec::new();
        let steps = ctx.steps;
        // Until the scene is cleared, steps draw to something else.
        steps.set_target(None);
        let mut stats = FeatureStats::default();
        let mut normals: Option<TextureView> = None;
        let mut indirect: Option<IndirectLight> = None;
        macro_rules! step {
            ($target:expr, $output:expr, $shadows:expr, $maps:expr) => {
                &mut StepContext {
                    gpu,
                    snapshot: ctx.snapshot,
                    frame: ctx.frame,
                    view: &view,
                    lights: &lights,
                    shadows: $shadows,
                    shadow_maps: $maps,
                    normals: normals.as_ref(),
                    indirect: indirect.as_ref(),
                    target: $target,
                    output: $output,
                    commands: &mut commands,
                    steps,
                    pictures: &pictures,
                    is_picture: false,
                    stats: &mut stats,
                }
            };
        }
        for part in &mut parts {
            timed(part, Step::Prepare, step!(&scene, &scene, None, &[]))?;
            timed(part, Step::View, step!(&scene, &scene, None, &[]))?;
        }

        normals = parts.iter().find_map(|p| p.normals());
        let sky = {
            let ctx = step!(&scene, &scene, None, &[]);
            let wanted = ctx.realistic().is_some();
            parts.iter().filter(|_| wanted).find_map(|p| p.sky(ctx))
        };
        let lit = lighting_of(ctx.snapshot);
        let shade = parts.iter().any(|p| p.name() == occlusion::NAME)
            && occlusion::settings(ctx.snapshot).is_some()
            && AmbientOcclusion::fits(&scene);
        let around = &mut self.around;
        let rooms = if Probes::wanted(ctx.snapshot) {
            ROOMS as u32
        } else {
            0
        };
        let (around, work) = around.update(gpu, lit, sky, view.ambient, shade, rooms, ctx.frame)?;
        indirect = around;
        let changed = work.is_some();
        let start = steps.start(&commands);
        commands.extend(work);
        steps.end(start, &mut commands, "surroundings");
        let (light, work) = {
            let ctx = step!(&scene, &scene, None, &[]);
            let things = || parts.iter().flat_map(|p| p.bounces()).collect();
            let (seen, eye) = (ctx.snapshot, view.eye);
            let lighting = ctx.lighting();
            (self.bounced).update(gpu, seen, eye, lighting, changed, things)?
        };
        // Also for a scene that isn't lit that way any more.
        let screen = self.screen.before(ctx.snapshot, &scene);
        if let Some(indirect) = &mut indirect {
            indirect.bounced = light;
            indirect.rooms = self.probes.rooms(ctx.snapshot, view.eye);
            indirect.screen = screen;
        }
        let start = steps.start(&commands);
        commands.extend(work);
        steps.end(start, &mut commands, "bounced light");

        // Shadows: meshes through one pass, then parts with their own.
        let casters: Vec<ShadowCaster<'_>> =
            parts.iter().flat_map(|p| p.shadow_casters()).collect();
        let quality = ctx.snapshot.get::<LookFrame>().map(|f| f.shadows);
        let quality = quality.unwrap_or_default();
        let time = frame.map_or(0.0, |f| f.time);
        let shadows = &mut self.shadows;
        shadows.time = time;
        if steps.takes_pictures() {
            shadows.forget();
        }
        let own: Vec<&dyn StandardPart> = parts.iter().map(|p| &***p).collect();
        let prepared = cast(shadows, gpu, &items, &view, quality, &casters, &own)?;
        drop(casters);
        let mut binding = None;
        if let Some(prepared) = prepared {
            stats.draws += prepared.stats.draws as u64;
            stats.triangles += prepared.stats.triangles as u64;
            stats.upload_bytes += prepared.stats.uniform_upload_bytes as u64;
            binding = Some(prepared.binding);
            let maps = prepared.maps;
            if !maps.is_empty() {
                let start = steps.start(&commands);
                commands.push(prepared.commands);
                tell_maps(steps, &maps);
                steps.end(start, &mut commands, "shadows");
                for part in parts.iter_mut().filter(|p| p.casts_shadows()) {
                    timed(part, Step::Shadows, step!(&scene, &scene, None, &maps))?;
                }
            }
        }
        let shadows = binding.as_ref();
        let own: Vec<ShadowMap> = parts.iter().flat_map(|p| p.shadow_maps()).collect();
        self.own_shadows.resize_with(own.len(), Default::default);
        let casters: Vec<ShadowCaster<'_>> = if own.is_empty() {
            Vec::new()
        } else {
            parts.iter().flat_map(|p| p.shadow_casters()).collect()
        };
        for (map, state) in own.iter().zip(&mut self.own_shadows) {
            let (work, draws) = state.prepare(gpu, map, &casters, time)?;
            let start = steps.start(&commands);
            commands.extend(work);
            tell_maps(steps, std::slice::from_ref(map));
            steps.end(start, &mut commands, "shadows");
            stats.draws += draws;
        }
        drop(casters);
        if !own.is_empty() {
            for part in parts.iter_mut().filter(|p| p.casts_shadows()) {
                timed(part, Step::Shadows, step!(&scene, &scene, None, &own))?;
            }
        }

        let mut color = view.clear;
        if lit.is_some() {
            let [r, g, b, a] = color;
            let [r, g, b] = chosen_light([r, g, b]);
            color = [r, g, b, a];
        }

        let loading = parts.iter().any(|p| p.is_loading());
        let shots = self.cameras.shots(gpu, ctx.snapshot, frame)?;
        let plain = indirect.clone().filter(|_| !shots.is_empty());
        let plain = plain.map(|indirect| IndirectLight {
            screen: None,
            ambient_alpha: false,
            ..indirect
        });
        for shot in &shots {
            // Parts draw again for each view, with what they write into the
            // same buffers before the work is done.
            gpu.queue.submit(commands.drain(..));
            // All of it is one step.
            let start = steps.start(&commands);
            let untimed = GpuSteps::default();
            let items = super::lights_of(frame, shot.view.eye);
            let lit = lit.is_some();
            let lights: Vec<Light> = items.iter().map(|l| light_of(l, lit)).collect();
            macro_rules! shot {
                ($shadows:expr, $maps:expr) => {
                    &mut StepContext {
                        gpu,
                        snapshot: ctx.snapshot,
                        frame: ctx.frame,
                        view: &shot.view,
                        lights: &lights,
                        shadows: $shadows,
                        shadow_maps: $maps,
                        normals: None,
                        indirect: plain.as_ref(),
                        target: &shot.target,
                        output: &shot.target,
                        commands: &mut commands,
                        steps: &untimed,
                        pictures: &pictures,
                        is_picture: true,
                        stats: &mut stats,
                    }
                };
            }
            let mut parts: Vec<(&mut Box<dyn StandardPart>, bool)> = (parts.iter_mut())
                .zip(&nested)
                .filter(|(part, _)| !shot.without.iter().any(|name| name == part.name()))
                .map(|(part, nested)| (&mut **part, nested.is_some()))
                .collect();
            // Only what is in the picture can be missing in it: before it is
            // drawn, or once it was looked at from there.
            let before = parts.iter().any(|(p, _)| p.is_loading());
            for (part, _) in &mut parts {
                part.draw(Step::View, shot!(None, &[]))?;
            }
            let mut binding = None;
            if shot.shadows {
                let casters = parts.iter().flat_map(|(p, _)| p.shadow_casters());
                let casters: Vec<ShadowCaster<'_>> = casters.collect();
                let own: Vec<&dyn StandardPart> = parts.iter().map(|(p, _)| &***p).collect();
                let shadows = &mut self.cameras.shadows;
                shadows.time = time;
                let view = &shot.view;
                let prepared = cast(shadows, gpu, &items, view, quality, &casters, &own)?;
                drop(casters);
                if let Some(prepared) = prepared {
                    binding = Some(prepared.binding);
                    let maps = prepared.maps;
                    if !maps.is_empty() {
                        commands.push(prepared.commands);
                        for (part, _) in parts.iter_mut().filter(|(p, _)| p.casts_shadows()) {
                            part.draw(Step::Shadows, shot!(None, &maps))?;
                        }
                    }
                }
            }
            let shadows = binding.as_ref();
            let mut color = shot.view.clear;
            if lit {
                let [r, g, b, a] = color;
                let [r, g, b] = chosen_light([r, g, b]);
                color = [r, g, b, a];
            }
            commands.push(clear(gpu, &shot.target, color));
            for step in [Step::Solid, Step::AfterSolid] {
                for (part, _) in &mut parts {
                    part.draw(step, shot!(shadows, &[]))?;
                }
            }
            let mut order = see_through_order(parts.iter().map(|(p, _)| &***p), &shot.view);
            for run in runs(&mut order, MAX_RUNS) {
                let part = order[run.start].1;
                let items: Vec<usize> = order[run].iter().map(|(.., i)| *i).collect();
                (parts[part].0).draw_see_through(&items, shot!(shadows, &[]))?;
            }
            for (part, _) in &mut parts {
                part.draw(Step::AfterSeeThrough, shot!(shadows, &[]))?;
            }
            for (part, _) in parts.iter_mut().filter(|(_, has_target)| !has_target) {
                part.draw(Step::Post, shot!(shadows, &[]))?;
            }
            let frame = frame.expect("its cameras are in it");
            let missing = before || parts.iter().any(|(p, _)| p.is_loading());
            let work = (self.cameras).finish(gpu, ctx.snapshot, frame, shot, missing)?;
            commands.extend(work);
            steps.end(start, &mut commands, format_args!("camera {}", shot.name));
        }
        if !shots.is_empty() {
            gpu.queue.submit(commands.drain(..));
            for part in &mut parts {
                timed(part, Step::View, step!(&scene, &scene, None, &[]))?;
            }
        }

        // One side of a picture for what mirrors.
        let settled = self.bounced.is_settled();
        let probes = &mut self.probes;
        if let Some(side) = probes.next(gpu, frame, &view, &lights, settled, loading)? {
            let plain = indirect.clone().map(|indirect| IndirectLight {
                rooms: Vec::new(),
                screen: None,
                ambient_alpha: false,
                ..indirect
            });
            // All of it is one step.
            let start = steps.start(&commands);
            let untimed = GpuSteps::default();
            macro_rules! side {
                ($shadows:expr, $maps:expr) => {
                    &mut StepContext {
                        gpu,
                        snapshot: ctx.snapshot,
                        frame: ctx.frame,
                        view: &side.view,
                        lights: &lights,
                        shadows: $shadows,
                        shadow_maps: $maps,
                        normals: None,
                        indirect: plain.as_ref(),
                        target: &side.target,
                        output: &side.target,
                        commands: &mut commands,
                        steps: &untimed,
                        pictures: &pictures,
                        is_picture: false,
                        stats: &mut stats,
                    }
                };
            }
            let casters: Vec<ShadowCaster<'_>> =
                parts.iter().flat_map(|p| p.shadow_casters()).collect();
            let shadows = &mut probes.shadows;
            shadows.time = time;
            let own: Vec<&dyn StandardPart> = parts.iter().map(|p| &***p).collect();
            let prepared = cast(shadows, gpu, &items, &side.view, quality, &casters, &own)?;
            drop(casters);
            let mut binding = None;
            if let Some(prepared) = prepared {
                binding = Some(prepared.binding);
                let maps = prepared.maps;
                if !maps.is_empty() {
                    commands.push(prepared.commands);
                    for part in parts.iter_mut().filter(|p| p.casts_shadows()) {
                        part.draw(Step::Shadows, side!(None, &maps))?;
                    }
                }
            }
            commands.push(clear(gpu, &side.target, color));
            for part in &mut parts {
                part.draw(Step::Reflections, side!(binding.as_ref(), &[]))?;
            }
            if let Some(renderer) = self.around.renderer() {
                commands.extend(probes.drawn(gpu, renderer)?);
            }
            steps.end(start, &mut commands, "reflections");
            // Parts draw again below, with what they write into the same
            // buffers before the work is done.
            gpu.queue.submit(commands.drain(..));
        }
        steps.set_target(Some(&scene));
        let start = steps.start(&commands);
        commands.push(clear(gpu, &scene, color));
        steps.end(start, &mut commands, "clear");
        for part in &mut parts {
            timed(part, Step::Solid, step!(&scene, &scene, shadows, &[]))?;
        }
        for part in &mut parts {
            timed(part, Step::AfterSolid, step!(&scene, &scene, shadows, &[]))?;
        }
        let work = self.screen.after(gpu, &scene, view.view_projection)?;
        let start = steps.start(&commands);
        commands.extend(work);
        steps.end(start, &mut commands, "screen reflections");

        let mut order = see_through_order(parts.iter().map(|p| &***p), &view);
        for run in runs(&mut order, MAX_RUNS) {
            let part = order[run.start].1;
            let items: Vec<usize> = order[run].iter().map(|(.., i)| *i).collect();
            let start = steps.start(&commands);
            let part = &mut parts[part];
            part.draw_see_through(&items, step!(&scene, &scene, shadows, &[]))?;
            let name = format_args!("{}: {}", Step::SeeThrough.name(), part.name());
            steps.end(start, &mut commands, name);
        }

        for part in &mut parts {
            timed(
                part,
                Step::AfterSeeThrough,
                step!(&scene, &scene, shadows, &[]),
            )?;
        }
        let mut current = targets.len() - 1;
        if fits {
            let outer = current - 1;
            if outer == 0 {
                ctx.push(commands.drain(..));
                targets[0] = own_target(ctx, &window)?;
            }
            if let Some(output) = &mut targets[outer] {
                let moved: Vec<Moved<'_>> = parts.iter().flat_map(|p| p.moved()).collect();
                let start = steps.start(&commands);
                steps.set_target(Some(output));
                let loading = loading
                    || self.bounced.is_loading()
                    || self.probes.is_loading()
                    || self.screen.loading;
                let work =
                    (self.frames).finish(gpu, output, &view, &moved, lit.is_some(), loading)?;
                commands.extend(work);
                steps.end(start, &mut commands, "fit to the window");
                if outer > 0 {
                    // Theirs was never drawn to.
                    output.depth.clone_from(&scene.depth);
                }
            }
            current = outer;
        }
        for (part, nested) in parts.iter_mut().zip(nested) {
            let (target, output) = match nested {
                Some(at) => (at, at - 1),
                None => (current, current),
            };
            if output == 0 && targets[0].is_none() {
                ctx.push(commands.drain(..));
                targets[0] = own_target(ctx, &window)?;
            }
            // Without an image for the window there is nothing left to do.
            let (Some(from), Some(to)) = (&targets[target], &targets[output]) else {
                break;
            };
            timed(part, Step::Post, step!(from, to, shadows, &[]))?;
            current = output;
        }

        let problems = || {
            let of_parts = parts.iter().flat_map(|p| p.problems());
            of_parts.chain(&self.cameras.problems)
        };
        if !problems().eq(self.problems.iter()) {
            self.problems = problems().cloned().collect();
        }
        ctx.push(commands);
        Ok(stats)
    }

    fn release(&mut self, gpu: &Gpu) -> GraphicsResult<()> {
        for mut built in self.parts.drain(..) {
            built.part.release(gpu)?;
        }
        for mut map in self.own_shadows.drain(..) {
            map.release(gpu)?;
        }
        self.probes.release(gpu)?;
        self.cameras.release(gpu)?;
        self.frames = Frames::default();
        self.shadows.release();
        gpu.wait()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_keep_the_order_and_merge_only_what_is_far() {
        let mut order = [(0, 0, 0), (0, 0, 1), (0, 1, 0), (0, 0, 2)];
        assert_eq!(runs(&mut order, 8), [0..2, 2..3, 3..4]);
        assert_eq!(runs(&mut [], 8), []);
        // 0 and 1 take turns 20 times: the 4 nearest stay as they are.
        let mut order: Vec<_> = (0..20).map(|i| (0, i % 2, i)).collect();
        let merged = runs(&mut order, 4);
        assert_eq!(merged, [0..8, 8..16, 16..17, 17..18, 18..19, 19..20]);
        assert_eq!(
            order[16..],
            [(0, 0, 16), (0, 1, 17), (0, 0, 18), (0, 1, 19)]
        );
        assert!(order[..8].iter().all(|(_, part, _)| *part == 0));
        // A higher layer stays in front, whatever its part.
        let mut order: Vec<_> = (0..20).map(|i| (i as i32 / 4, i % 2, i)).collect();
        runs(&mut order, 4);
        assert!(order.is_sorted_by_key(|(layer, ..)| *layer), "{order:?}");
    }

    #[test]
    fn parts_are_ordered_replaced_and_removed() {
        struct Nothing;
        impl StandardPart for Nothing {
            fn name(&self) -> &str {
                "nothing"
            }
        }
        let parts = StandardParts::default();
        for (order, name) in [(5, "b"), (0, "a"), (5, "c"), (9, "b")] {
            parts.add(order, name, |_| Ok(Box::new(Nothing)));
        }
        assert_eq!(parts.names(), ["a", "c", "b"]);
        assert!(parts.remove("c") && !parts.remove("c"));
        assert!(parts.set_enabled("a", false) && !parts.set_enabled("z", false));
        assert_eq!(parts.names(), ["a", "b"]);
    }
}
