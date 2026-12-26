//! Recording a frame: one encoder and one pass for neighbours that can share
//! them, and the window's image only once something draws to it.
use crate::RenderSnapshot;
use quasar_frame::{
    CompletionPolicy, FrameReport, FrameSurface, Gpu, GpuStepTimes, GpuSteps, GraphicsResult,
    PassFormats, RenderTarget, StepStart, SurfaceFrame, TargetInfo, nanos,
};
use std::{fmt::Display, time::Instant};
use vulkanic_gal::*;

/// Where the frame ends up.
enum Image {
    Ready(RenderTarget),
    /// The window's, which nothing has drawn to yet.
    Waiting,
    Acquired(SurfaceFrame),
    /// The window has none for this frame.
    Missing,
}

/// A pass that the next feature may go on with.
pub(crate) struct OpenPass {
    pass: RenderPass<'static>,
    pub(crate) colors: Vec<TextureView>,
    pub(crate) depth: Option<TextureView>,
}

impl OpenPass {
    fn draws_to(&self, colors: &[&TextureView], depth: Option<&TextureView>) -> bool {
        self.colors.iter().eq(colors.iter().copied()) && self.depth.as_ref() == depth
    }

    fn textures(&self) -> impl Iterator<Item = &Texture> {
        let views = self.colors.iter().chain(&self.depth);
        views.map(TextureView::texture)
    }

    /// Whether it draws to any part of `texture`.
    pub(crate) fn has(&self, texture: &Texture) -> bool {
        self.textures().any(|t| t == texture)
    }

    /// `None` if a view may be of a smaller level, which it doesn't tell.
    pub(crate) fn size(&self) -> Option<(u32, u32)> {
        let texture = self.textures().next()?;
        (texture.mip_level_count() == 1).then(|| (texture.width(), texture.height()))
    }

    pub(crate) fn has_formats(&self, formats: &PassFormats) -> bool {
        let format = |view: &TextureView| view.texture().format();
        let samples = self.textures().next().map(Texture::sample_count);
        self.colors
            .iter()
            .map(format)
            .eq(formats.colors.iter().copied())
            && self.depth.as_ref().map(format) == formats.depth
            && samples == Some(formats.samples)
    }
}

/// The state that a feature finds in a pass.
fn reset(pass: &mut RenderPass<'_>, (width, height): (u32, u32)) {
    pass.set_viewport(0.0, 0.0, width as f32, height as f32, 0.0, 1.0);
    pass.set_scissor_rect(0, 0, width, height);
    pass.set_stencil_reference(0);
    pass.set_blend_constant(Color::TRANSPARENT);
}

/// Clears with the value, or keeps what is there.
fn starting_with<V>(clear: Option<V>) -> Operations<V> {
    Operations {
        load: clear.map_or(LoadOp::Load, LoadOp::Clear),
        store: StoreOp::Store,
    }
}

/// Begins a pass over what the textures hold, or over the values they are
/// cleared with.
fn begin(
    encoder: &mut CommandEncoder,
    colors: &[(&TextureView, Option<Color>)],
    depth: Option<(&TextureView, Option<f32>)>,
) -> RenderPass<'static> {
    let colors: Vec<_> = colors
        .iter()
        .map(|&(view, clear)| {
            Some(RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: starting_with(clear),
            })
        })
        .collect();
    let pass = encoder.begin_render_pass(&RenderPassDescriptor {
        label: Some("frame"),
        color_attachments: &colors,
        depth_stencil_attachment: depth.map(|(view, clear)| {
            let format = view.texture().format();
            RenderPassDepthStencilAttachment {
                view,
                depth_ops: format.has_depth_aspect().then(|| starting_with(clear)),
                // It goes with the depth.
                stencil_ops: format
                    .has_stencil_aspect()
                    .then(|| starting_with(clear.map(|_| 0))),
            }
        }),
        ..Default::default()
    });
    pass.forget_lifetime()
}

/// What was recorded [without a target](FrameRecorder::without_target).
pub struct RecordedWork {
    /// To submit, in this order.
    pub commands: Vec<CommandBuffer>,
    /// How long the GPU takes for each [step](FrameRecorder::end_step), as in
    /// [`ComposeReport::gpu_steps`](crate::ComposeReport::gpu_steps).
    pub gpu_steps: Option<GpuStepTimes>,
}

/// Takes the work of a frame, feature by feature
/// ([`RenderFeature::record`](crate::RenderFeature::record)). In order of
/// what they cost:
///
/// * [`pass`](Self::pass) and [`color_pass`](Self::color_pass) draw over the
///   frame's target, and [`pass_into`](Self::pass_into) over textures of the
///   game, which [`clear_into`](Self::clear_into) clears first. Neighbours
///   that draw to the same ones share one render pass.
/// * [`encoder`](Self::encoder) is for uploads, compute and passes of the
///   feature's own. Neighbours share it.
/// * [`push`](Self::push) takes finished command buffers.
///
/// All of it runs in the order of the calls. When the frame goes to a
/// window, its image is waited for only at the first [`target`](Self::target),
/// `pass` or `color_pass`, and the work before that is on its way to the graphics card by
/// then. So a feature that draws into textures of its own does that first.
pub struct FrameRecorder<'f> {
    pub gpu: &'f Gpu,
    pub snapshot: &'f RenderSnapshot<'f>,
    /// Frames composed before this one.
    pub frame: u64,
    /// Times this frame's steps on the GPU. A feature is one step, unless it
    /// ends steps of its own, here or with [`end_step`](Self::end_step); then
    /// it does so for all of its work.
    pub steps: &'f GpuSteps,
    info: TargetInfo,
    /// Drawn into in place of the image, until the post-process runs.
    scene: Option<RenderTarget>,
    image: Image,
    surface: Option<&'f mut FrameSurface>,
    started: Instant,
    commands: Vec<CommandBuffer>,
    encoder: Option<CommandEncoder>,
    pass: Option<OpenPass>,
    /// The open pass is from an earlier feature.
    inherited: bool,
    /// Buffers pushed so far.
    pub(crate) pushed: usize,
    step: StepStart,
}

impl<'f> FrameRecorder<'f> {
    fn new(
        gpu: &'f Gpu,
        snapshot: &'f RenderSnapshot<'f>,
        frame: u64,
        steps: &'f GpuSteps,
        commands: Vec<CommandBuffer>,
        info: TargetInfo,
        image: Image,
    ) -> Self {
        Self {
            gpu,
            snapshot,
            frame,
            steps,
            info,
            scene: None,
            image,
            surface: None,
            started: Instant::now(),
            step: steps.start(&commands),
            commands,
            encoder: None,
            pass: None,
            inherited: false,
            pushed: 0,
        }
    }

    /// Records work outside a frame, with the code that records it in one:
    /// atlas pages while a level loads, icons of items, or a renderer that a
    /// test looks at. No [`Composer`](crate::Composer) is needed, and those
    /// there are take no notice.
    ///
    /// As with a window that has no image, [`target`](Self::target),
    /// [`pass`](Self::pass) and [`color_pass`](Self::color_pass) are `None`, so
    /// features that only have `prepare` draw nothing. The size in
    /// [`info`](Self::info) is 0, and so is [`frame`](Self::frame), unless
    /// `record` sets it.
    ///
    /// ```no_run
    /// # use quasar_frame::{Gpu, GraphicsResult};
    /// # use quasar_render_graph::{FrameRecorder, RenderSnapshot};
    /// # use vulkanic_gal::{Color, TextureView};
    /// # fn f(gpu: &Gpu, icon: &TextureView) -> GraphicsResult<()> {
    /// let snapshot = RenderSnapshot::new(0);
    /// let work = FrameRecorder::without_target(gpu, &snapshot, |frame| {
    ///     let pass = frame.clear_into(&[(icon, Some(Color::TRANSPARENT))], None);
    ///     // Draw with `pass`.
    ///     Ok(())
    /// })?;
    /// gpu.queue.submit(work.commands);
    /// # Ok(()) }
    /// ```
    pub fn without_target(
        gpu: &Gpu,
        snapshot: &RenderSnapshot<'_>,
        record: impl FnOnce(&mut FrameRecorder<'_>) -> GraphicsResult<()>,
    ) -> GraphicsResult<RecordedWork> {
        let mut commands = Vec::new();
        let steps = GpuSteps::begin(gpu, &mut commands);
        let info = TargetInfo {
            depth: None,
            format: TextureFormat::Rgba8Unorm,
            usage: TextureUsages::empty(),
            width: 0,
            height: 0,
        };
        let snapshot = crate::shorten(snapshot);
        let mut frame =
            FrameRecorder::new(gpu, snapshot, 0, &steps, commands, info, Image::Missing);
        record(&mut frame)?;
        let (commands, gpu_steps) = frame.finish();
        Ok(RecordedWork {
            commands,
            gpu_steps,
        })
    }

    /// A frame that goes into `target`.
    pub(crate) fn into_target(
        gpu: &'f Gpu,
        target: &RenderTarget,
        snapshot: &'f RenderSnapshot<'f>,
        frame: u64,
        steps: &'f GpuSteps,
        commands: Vec<CommandBuffer>,
    ) -> Self {
        let image = Image::Ready(target.clone());
        let info = target.info();
        Self::new(gpu, snapshot, frame, steps, commands, info, image)
    }

    /// A frame that goes to a window whose next target is `info`.
    pub(crate) fn into_window(
        gpu: &'f Gpu,
        (surface, info): (&'f mut FrameSurface, TargetInfo),
        snapshot: &'f RenderSnapshot<'f>,
        frame: u64,
        steps: &'f GpuSteps,
        commands: Vec<CommandBuffer>,
    ) -> Self {
        let mut new = Self::new(gpu, snapshot, frame, steps, commands, info, Image::Waiting);
        new.surface = Some(surface);
        new
    }

    /// Size and format of the target, and its depth. Doesn't wait for a
    /// window's image.
    pub fn info(&self) -> TargetInfo {
        self.scene
            .as_ref()
            .map_or_else(|| self.info.clone(), RenderTarget::info)
    }

    /// What the frame is drawn into. `None` if a window has no image for
    /// this frame: there is nothing more to draw then.
    pub fn target(&mut self) -> GraphicsResult<Option<RenderTarget>> {
        let target = self.find_target()?;
        self.steps.set_target(target.as_ref());
        Ok(target)
    }

    fn find_target(&mut self) -> GraphicsResult<Option<RenderTarget>> {
        if let Some(scene) = &self.scene {
            return Ok(Some(scene.clone()));
        }
        if let Image::Waiting = self.image {
            self.close();
            let surface = self.surface.as_mut().expect("a window's frame");
            if !self.commands.is_empty() {
                let early = std::mem::take(&mut self.commands);
                surface.submit_early(self.gpu, early, self.started);
                self.step.submitted();
            }
            self.image = match surface.acquire(self.gpu)? {
                Some(frame) => Image::Acquired(frame),
                None => Image::Missing,
            };
        }
        Ok(match &self.image {
            Image::Ready(target) => Some(target.clone()),
            Image::Acquired(frame) => Some(frame.target.clone()),
            Image::Waiting | Image::Missing => None,
        })
    }

    /// An encoder that is open, which neighbours share. It ends an open
    /// [`pass`](Self::pass).
    pub fn encoder(&mut self) -> &mut CommandEncoder {
        self.pass = None;
        self.encoder
            .get_or_insert_with(|| self.gpu.encoder("frame"))
    }

    /// A pass that draws over what is in the [`target`](Self::target), and
    /// tests against its depth if it has one. `None` as there.
    ///
    /// A feature finds the viewport, scissor rectangle, stencil reference
    /// and blend constant of a new pass, but has to set its pipeline, bind
    /// groups and buffers.
    pub fn pass(&mut self) -> GraphicsResult<Option<&mut RenderPass<'static>>> {
        let Some(target) = self.target()? else {
            return Ok(None);
        };
        let size = target.size();
        Ok(Some(self.pass_into(
            &[&target.color],
            target.depth.as_ref(),
            size,
        )))
    }

    /// [`pass`](Self::pass) without the depth, as for an interface.
    pub fn color_pass(&mut self) -> GraphicsResult<Option<&mut RenderPass<'static>>> {
        let Some(target) = self.target()? else {
            return Ok(None);
        };
        let size = target.size();
        Ok(Some(self.pass_into(&[&target.color], None, size)))
    }

    /// A pass that draws over what is in textures of the game, such as a
    /// G-buffer, which are `size` large. Neighbours that name the same ones
    /// share it, as with [`pass`](Self::pass). A depth texture whose format has
    /// a stencil brings that along: draws can test it and write to it.
    ///
    /// [`clear_into`](Self::clear_into) clears them first.
    pub fn pass_into(
        &mut self,
        colors: &[&TextureView],
        depth: Option<&TextureView>,
        size: (u32, u32),
    ) -> &mut RenderPass<'static> {
        if self
            .pass
            .as_ref()
            .is_some_and(|p| !p.draws_to(colors, depth))
        {
            self.pass = None;
        }
        if self.pass.is_none() {
            let colors: Vec<_> = colors.iter().map(|&view| (view, None)).collect();
            self.open(&colors, depth.map(|view| (view, None)));
        }
        let inherited = std::mem::take(&mut self.inherited);
        let pass = &mut self.pass.as_mut().expect("just opened").pass;
        if inherited {
            reset(pass, size);
        }
        pass
    }

    /// The pass that is open.
    pub(crate) fn open_pass(&self) -> Option<&OpenPass> {
        self.pass.as_ref()
    }

    /// The open pass, for someone who draws in between: both they and those
    /// after them find its state as in a new one.
    pub(crate) fn share_pass(&mut self, size: (u32, u32)) -> Option<&mut RenderPass<'static>> {
        self.inherited = true;
        let pass = &mut self.pass.as_mut()?.pass;
        reset(pass, size);
        Some(pass)
    }

    /// A new pass into textures of the game that starts by clearing those
    /// with a value, and draws over what is in the others. Neighbours after
    /// it that name the same textures in [`pass_into`](Self::pass_into) go on
    /// in it, and clear nothing. A stencil is cleared to 0 along with its depth.
    ///
    /// This costs less than a pass of its own for the clear, most of all on
    /// graphics cards that draw in tiles.
    pub fn clear_into(
        &mut self,
        colors: &[(&TextureView, Option<Color>)],
        depth: Option<(&TextureView, Option<f32>)>,
    ) -> &mut RenderPass<'static> {
        self.open(colors, depth);
        &mut self.pass.as_mut().expect("just opened").pass
    }

    /// Opens a pass in place of the one that is open.
    fn open(
        &mut self,
        colors: &[(&TextureView, Option<Color>)],
        depth: Option<(&TextureView, Option<f32>)>,
    ) {
        let pass = begin(self.encoder(), colors, depth);
        let views: Vec<_> = colors.iter().map(|&(view, _)| view).collect();
        self.steps.draws_to(&views, depth.map(|(view, _)| view));
        self.pass = Some(OpenPass {
            pass,
            colors: colors.iter().map(|&(view, _)| view.clone()).collect(),
            depth: depth.map(|(view, _)| view.clone()),
        });
        self.inherited = false;
    }

    /// Everything that the feature recorded since its last step was `name`.
    /// While the GPU isn't timed and no [pictures](Gpu::picture_steps) are
    /// taken, this does nothing, and an open pass goes on.
    pub fn end_step(&mut self, name: impl Display) {
        let steps = self.steps;
        if steps.is_timing() {
            steps.end_in(self.encoder(), name);
        }
    }

    /// Adds finished command buffers after everything so far.
    pub fn push(&mut self, commands: impl IntoIterator<Item = CommandBuffer>) {
        let mut commands = commands.into_iter().peekable();
        if commands.peek().is_none() {
            return;
        }
        self.close();
        let before = self.commands.len();
        self.commands.extend(commands);
        self.pushed += self.commands.len() - before;
    }

    /// Ends the open pass and encoder.
    fn close(&mut self) {
        self.pass = None;
        if let Some(encoder) = self.encoder.take() {
            self.commands.push(encoder.finish());
        }
    }

    /// Everything goes into `scene` from now on, or into the frame's image
    /// again.
    pub(crate) fn set_scene(&mut self, scene: Option<RenderTarget>) {
        self.pass = None;
        self.scene = scene;
    }

    pub(crate) fn start_step(&mut self) {
        self.inherited = true;
        self.steps.set_target(None);
        self.step = self.steps.start(&self.commands);
    }

    /// Ends the step. Only what is in an encoder of its own can be timed, so
    /// features share none while they are.
    pub(crate) fn end_feature(&mut self, name: &str) {
        if self.steps.is_timing() {
            self.close();
            self.steps.end(self.step, &mut self.commands, name);
        }
    }

    /// What is to be submitted, and the times of the steps.
    pub(crate) fn finish(mut self) -> (Vec<CommandBuffer>, Option<GpuStepTimes>) {
        self.close();
        let times = self.steps.finish(&mut self.commands);
        (self.commands, times)
    }

    /// Submits the rest and shows the frame. Returns the times of the steps
    /// too.
    pub(crate) fn present(
        mut self,
        policy: CompletionPolicy,
    ) -> GraphicsResult<(Option<FrameReport>, Option<GpuStepTimes>)> {
        // Also when nothing drew to the window.
        self.target()?;
        self.close();
        let times = self.steps.finish(&mut self.commands);
        let recorded = nanos(self.started.elapsed());
        let surface = self.surface.take().expect("a window's frame");
        let Image::Acquired(frame) = self.image else {
            self.gpu.queue.submit(self.commands);
            return Ok((None, times));
        };
        let waited = frame.waited_nanos();
        let mut report = surface.present(self.gpu, frame, self.commands, policy)?;
        report.prepare_nanos = recorded.saturating_sub(waited);
        Ok((Some(report), times))
    }
}
