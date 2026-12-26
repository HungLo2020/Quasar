//! Runtime integration: `Extract` systems fill [`Extracted`], and the
//! `Render` schedule composes it.
//!
//! Insert a [`Renderer`] (non-send: it owns the GPU objects) with a
//! composer and an output, inline or on a submit thread, and add
//! [`RenderGraphPlugin`]. Each frame, systems in `Extract` add values to
//! `ResMut<Extracted>`; [`render_frame`] (in `Render`) takes the snapshot,
//! composes it and stores the outcome in [`LastFrame`]. [`RenderDevice`]
//! gives any system the `Gpu`.

use crate::{ComposeReport, Composer, FrameResult, OwnedSnapshot, SubmitThread};
use quasar_ecs::prelude::*;
#[cfg(feature = "window")]
use quasar_frame::GpuOptions;
use quasar_frame::{FrameReport, Gpu, GraphicsResult, OffscreenTarget, Presentation};
use quasar_runtime::{App, Plugin, Render};
use std::any::Any;

/// The snapshot being extracted this frame.
#[derive(Resource, Default)]
pub struct Extracted(pub OwnedSnapshot);

impl Extracted {
    pub fn insert<T: Any + Send + Sync>(&mut self, value: T) -> &mut Self {
        self.0.insert(value);
        self
    }
}

/// How a game builds its renderer: a [`Composer`] for a GPU device.
///
/// A game's plugin inserts it next to its `Extract` systems, so everything
/// that draws the game uses the same features: the game's own window or
/// offscreen [`Renderer`], and tools such as the editor's viewport, which
/// builds the composer on its own device, runs `Extract` over the edited
/// scene and composes into the viewport (with a [`crate::CameraOverride`]
/// in the snapshot).
///
/// ```
/// use quasar_render_graph::{Composer, RawPass, runtime::RenderSetup};
/// let setup = RenderSetup::new(|_gpu| {
///     let mut composer = Composer::new();
///     composer.add(0, RawPass::new("world", |_ctx| Ok(Vec::new())));
///     Ok(composer)
/// });
/// # let _ = setup;
/// ```
#[derive(Resource, Clone)]
pub struct RenderSetup {
    build: std::sync::Arc<BuildComposer>,
}

/// Builds a game's composer on a device.
pub type BuildComposer = dyn Fn(&Gpu) -> GraphicsResult<Composer> + Send + Sync;

impl RenderSetup {
    pub fn new(build: impl Fn(&Gpu) -> GraphicsResult<Composer> + Send + Sync + 'static) -> Self {
        Self {
            build: std::sync::Arc::new(build),
        }
    }

    /// Builds the game's composer on `gpu`.
    pub fn build(&self, gpu: &Gpu) -> GraphicsResult<Composer> {
        (self.build)(gpu)
    }
}

impl std::fmt::Debug for RenderSetup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RenderSetup")
    }
}

/// The [`Renderer`]'s own [`Gpu`], for systems that create GPU resources, also
/// in jobs: clone it. It is there from the first frame that a renderer draws,
/// and changes when there is a new one (after a suspend, for example).
#[derive(Resource, Clone)]
pub struct RenderDevice(pub Gpu);

impl std::ops::Deref for RenderDevice {
    type Target = Gpu;

    fn deref(&self) -> &Gpu {
        &self.0
    }
}

/// Requests for the next frames.
#[derive(Resource, Debug, Default, Clone, Copy)]
pub struct RenderRequests {
    /// Read the pixels of every frame back (offscreen outputs).
    pub readback: bool,
    /// Measure how long the GPU takes for each frame
    /// ([`FrameReport::gpu_timing`]) and for each step in it
    /// ([`ComposeReport::gpu_steps`]), where it can.
    pub gpu_times: bool,
    /// Also draws the next frame in that size, without the on-screen UI, into
    /// [`LastFrame::picture`]: for a list of saved games, or to share. It
    /// takes a moment, and is off again after that frame. Effects that build
    /// on earlier frames start again after it. Not on a submit thread.
    pub picture: Option<(u32, u32)>,
}

/// In the snapshot of a frame that is drawn for [`RenderRequests::picture`]:
/// a feature that draws the on-screen UI leaves it out.
pub struct ForPicture;

/// How the game's window shows its frames (a resource that can change at any
/// time). A game's settings screen can offer it.
#[derive(Resource, Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct WindowPresentation(pub Presentation);

/// What the game chooses about the graphics of its window (a resource).
/// Insert it before the window opens.
#[cfg(feature = "window")]
#[derive(Resource, Debug, Clone)]
pub struct WindowGraphics {
    /// Device features for the game's own shaders, and how memory is
    /// allocated.
    pub gpu: GpuOptions,
    /// Whether the window has a depth texture for the features that draw
    /// into it ([`FrameSurface::set_depth`](quasar_frame::FrameSurface::set_depth)).
    pub depth: bool,
    /// Where compiled shaders are kept, so that the next start is faster
    /// ([`Gpu::keep_pipelines`]). By default a folder in the player's cache
    /// folder, named after the program
    /// ([`ProgramPaths::of_this_program`](quasar_storage::ProgramPaths::of_this_program)).
    /// `None`: nothing is kept.
    pub pipelines: Option<std::path::PathBuf>,
}

#[cfg(feature = "window")]
impl Default for WindowGraphics {
    fn default() -> Self {
        Self {
            gpu: GpuOptions::default(),
            depth: true,
            pipelines: quasar_storage::ProgramPaths::of_this_program()
                .ok()
                .map(|paths| paths.cache.join("pipelines")),
        }
    }
}

/// The most recent finished frame.
#[derive(Resource, Debug, Default, Clone)]
pub struct LastFrame {
    pub frame: u64,
    pub report: FrameReport,
    pub compose: ComposeReport,
    pub rgba: Option<Vec<u8>>,
    /// What [`RenderRequests::picture`] asked for last.
    pub picture: Option<quasar_frame::Image>,
    /// Frames finished so far.
    pub finished: u64,
}

impl LastFrame {
    fn record(&mut self, r: FrameResult) {
        self.frame = r.frame;
        self.report = r.report;
        self.compose = r.compose;
        if r.rgba.is_some() {
            self.rgba = r.rgba;
        }
        self.finished += 1;
    }
}

struct Inline {
    gpu: Gpu,
    composer: Composer,
    target: OffscreenTarget,
}

#[cfg(feature = "window")]
struct Windowed {
    gpu: Gpu,
    composer: Composer,
    surface: quasar_frame::FrameSurface,
    /// What it was last asked for.
    presentation: Presentation,
}

enum Mode {
    Inline(Box<Inline>),
    #[cfg(feature = "window")]
    Window(Box<Windowed>),
    Thread(SubmitThread),
    Stopped,
}

/// Owns the GPU work. Non-send: insert with `insert_non_send`.
pub struct Renderer {
    mode: Mode,
    frame: u64,
}

impl Renderer {
    /// Composes inline (in the `Render` schedule) into an offscreen target.
    pub fn inline_offscreen(
        gpu: Gpu,
        composer: Composer,
        width: u32,
        height: u32,
    ) -> GraphicsResult<Self> {
        let target = OffscreenTarget::new(&gpu, width, height)?;
        Ok(Self {
            mode: Mode::Inline(Box::new(Inline {
                gpu,
                composer,
                target,
            })),
            frame: 0,
        })
    }

    /// Composes on a submit thread; the `Render` schedule only hands over
    /// the snapshot and collects finished frames.
    pub fn threaded(thread: SubmitThread) -> Self {
        Self {
            mode: Mode::Thread(thread),
            frame: 0,
        }
    }

    /// Composes inline into the window `window` (feature `window`),
    /// presenting each frame.
    #[cfg(feature = "window")]
    pub fn window(
        window: &quasar_runtime::PrimaryWindow,
        setup: &RenderSetup,
        graphics: &WindowGraphics,
    ) -> GraphicsResult<Self> {
        let window = window.0.clone();
        let size = window.inner_size();
        let (gpu, mut surface) = quasar_frame::FrameSurface::for_window_with(
            window,
            size.width.max(1),
            size.height.max(1),
            vulkanic_gal::InstanceDescriptor::new_without_display_handle_from_env(),
            &graphics.gpu,
        )?;
        surface.set_depth(graphics.depth);
        if let Some(directory) = &graphics.pipelines
            && let Err(e) = gpu.keep_pipelines(directory)
        {
            eprintln!("compiled shaders are not kept: {e}");
        }
        let composer = setup.build(&gpu)?;
        Ok(Self {
            mode: Mode::Window(Box::new(Windowed {
                gpu,
                composer,
                surface,
                presentation: Presentation::default(),
            })),
            frame: 0,
        })
    }

    fn gpu(&self) -> Option<&Gpu> {
        match &self.mode {
            Mode::Inline(i) => Some(&i.gpu),
            #[cfg(feature = "window")]
            Mode::Window(w) => Some(&w.gpu),
            Mode::Thread(t) => Some(t.gpu()),
            Mode::Stopped => None,
        }
    }

    /// Whether it heeds [`RenderRequests::picture`].
    pub fn takes_pictures(&self) -> bool {
        !matches!(self.mode, Mode::Thread(_) | Mode::Stopped)
    }

    fn take_picture(
        &mut self,
        (width, height): (u32, u32),
        snapshot: &OwnedSnapshot,
    ) -> GraphicsResult<quasar_frame::Image> {
        let (gpu, composer, size) = match &mut self.mode {
            Mode::Inline(i) => {
                let t = i.target.target();
                (&i.gpu, &mut i.composer, (t.width, t.height))
            }
            #[cfg(feature = "window")]
            Mode::Window(w) => (&w.gpu, &mut w.composer, w.surface.size()),
            _ => return Err(quasar_frame::error("it takes no pictures")),
        };
        let target = OffscreenTarget::new(gpu, width, height)?;
        composer.resize(gpu, width, height)?;
        let drawn = composer.render_offscreen(gpu, &target, &snapshot.view());
        composer.resize(gpu, size.0, size.1)?;
        target.release(gpu)?;
        quasar_frame::Image::new(width, height, drawn?.rgba)
    }

    /// Changes the size of an offscreen renderer from the next frame on. One
    /// that draws into a window follows its size by itself.
    pub fn resize(&mut self, width: u32, height: u32) -> GraphicsResult<()> {
        match &mut self.mode {
            Mode::Inline(i) if width > 0 && height > 0 => {
                i.target.resize(&i.gpu, width, height)?;
                i.composer.resize(&i.gpu, width, height)
            }
            Mode::Thread(thread) if thread.surface().is_none() => thread.resize(width, height),
            _ => Ok(()),
        }
    }

    /// The composer of an inline renderer.
    pub fn composer_mut(&mut self) -> Option<&mut Composer> {
        match &mut self.mode {
            Mode::Inline(inline) => Some(&mut inline.composer),
            #[cfg(feature = "window")]
            Mode::Window(w) => Some(&mut w.composer),
            _ => None,
        }
    }

    /// Finishes outstanding frames and releases every GPU resource.
    pub fn shutdown(&mut self) -> GraphicsResult<Vec<FrameResult>> {
        if let Some(gpu) = self.gpu()
            && let Err(e) = gpu.save_kept_pipelines()
        {
            eprintln!("compiled shaders are not kept: {e}");
        }
        match std::mem::replace(&mut self.mode, Mode::Stopped) {
            Mode::Inline(inline) => {
                let Inline {
                    gpu,
                    mut composer,
                    target,
                } = *inline;
                composer.release(&gpu)?;
                target.release(&gpu)?;
                gpu.wait()?;
                Ok(Vec::new())
            }
            #[cfg(feature = "window")]
            Mode::Window(w) => {
                let Windowed {
                    gpu,
                    mut composer,
                    mut surface,
                    ..
                } = *w;
                surface.finish(&gpu)?;
                composer.release(&gpu)?;
                drop(surface);
                gpu.wait()?;
                Ok(Vec::new())
            }
            Mode::Thread(thread) => {
                let (gpu, output, rest) = thread.finish()?;
                if let crate::Output::Offscreen(t) = output {
                    t.release(&gpu)?;
                }
                gpu.wait()?;
                Ok(rest)
            }
            Mode::Stopped => Ok(Vec::new()),
        }
    }
}

/// The size of the game's window, unless it is minimized.
fn window_size(world: &World) -> Option<(u32, u32)> {
    let size = world.get_resource::<quasar_runtime::WindowSize>()?;
    (size.width > 0 && size.height > 0).then_some((size.width, size.height))
}

/// The `Render` system: composes the extracted snapshot.
pub fn render_frame(world: &mut World) {
    let mut snapshot = std::mem::take(&mut world.resource_mut::<Extracted>().0);
    let RenderRequests {
        readback,
        gpu_times,
        picture,
    } = *world.resource::<RenderRequests>();
    let Some(mut renderer) = world.remove_non_send::<Renderer>() else {
        return;
    };
    if let Some(gpu) = renderer.gpu()
        && (world.get_resource::<RenderDevice>()).is_none_or(|d| d.device != gpu.device)
    {
        world.insert_resource(RenderDevice(gpu.clone()));
    }
    snapshot.frame = renderer.frame;
    renderer.frame += 1;
    let mut finished = Vec::new();
    let mut error = None;
    match &mut renderer.mode {
        Mode::Inline(inline) => {
            let Inline {
                gpu,
                composer,
                target,
            } = &mut **inline;
            gpu.set_gpu_timestamps(gpu_times);
            let view = snapshot.view();
            let result = if readback {
                composer
                    .render_offscreen(gpu, target, &view)
                    .map(|r| FrameResult {
                        frame: snapshot.frame,
                        report: r.profile,
                        compose: composer.last_report().clone(),
                        rgba: Some(r.rgba),
                        presented: false,
                    })
            } else {
                let t = target.target();
                quasar_frame::record_and_submit(gpu, |gpu| composer.compose(gpu, t, &view)).map(
                    |(_, report)| FrameResult {
                        frame: snapshot.frame,
                        report,
                        compose: composer.last_report().clone(),
                        rgba: None,
                        presented: false,
                    },
                )
            };
            match result {
                Ok(r) => finished.push(r),
                Err(e) => error = Some(e),
            }
        }
        #[cfg(feature = "window")]
        Mode::Window(w) => {
            let Windowed {
                gpu,
                composer,
                surface,
                presentation,
            } = &mut **w;
            gpu.set_gpu_timestamps(gpu_times);
            let wanted = world.get_resource::<WindowPresentation>();
            let wanted = wanted.copied().unwrap_or_default().0;
            if wanted != *presentation {
                *presentation = wanted;
                if let Err(e) = surface.set_presentation(gpu, wanted) {
                    eprintln!("the window can't change how it shows frames: {e}");
                }
            }
            let view = snapshot.view();
            let resized = match window_size(world).filter(|size| surface.size() != *size) {
                Some((width, height)) => surface.finish(gpu).and_then(|_| {
                    surface.resize(width, height);
                    composer.resize(gpu, width, height)
                }),
                None => Ok(()),
            };
            match resized.and_then(|()| {
                composer.render_window(gpu, surface, &view, quasar_frame::CompletionPolicy::Poll)
            }) {
                Ok(Some(report)) => finished.push(FrameResult {
                    frame: snapshot.frame,
                    report,
                    compose: composer.last_report().clone(),
                    rgba: None,
                    presented: true,
                }),
                Ok(None) => {}
                Err(e) => error = Some(e),
            }
        }
        Mode::Thread(thread) => {
            thread.gpu().set_gpu_timestamps(gpu_times);
            let mut ask = || {
                if let Some((size, last)) = thread.surface() {
                    if let Some((width, height)) = window_size(world).filter(|s| *s != size) {
                        thread.resize(width, height)?;
                    }
                    if let Some(WindowPresentation(wanted)) = world.get_resource()
                        && *wanted != last
                    {
                        thread.set_presentation(*wanted)?;
                    }
                }
                thread.submit(std::mem::take(&mut snapshot), readback)
            };
            if let Err(e) = ask() {
                error = Some(e);
            }
            while let Some(r) = thread.try_result() {
                match r {
                    Ok(r) => finished.push(r),
                    Err(e) => error = Some(e),
                }
            }
        }
        Mode::Stopped => {}
    }
    if let Some(size) = picture
        && error.is_none()
        && renderer.takes_pictures()
    {
        snapshot.insert(ForPicture);
        world.resource_mut::<RenderRequests>().picture = None;
        match renderer.take_picture(size, &snapshot) {
            Ok(image) => world.resource_mut::<LastFrame>().picture = Some(image),
            Err(e) => error = Some(e),
        }
    }
    world.insert_non_send(renderer);
    let mut last = world.resource_mut::<LastFrame>();
    for r in finished {
        last.record(r);
    }
    if let Some(e) = error {
        world.resource_mut::<quasar_runtime::AppExit>().fail(e);
    }
}

/// Waits for every frame still on the submit thread and records it.
pub fn flush(world: &mut World) -> GraphicsResult<()> {
    let Some(mut renderer) = world.remove_non_send::<Renderer>() else {
        return Ok(());
    };
    let mut finished = Vec::new();
    if let Mode::Thread(thread) = &mut renderer.mode {
        while thread.pending() > 0 {
            finished.push(thread.wait_result()?);
        }
    }
    world.insert_non_send(renderer);
    let mut last = world.resource_mut::<LastFrame>();
    for r in finished {
        last.record(r);
    }
    Ok(())
}

/// With feature `window`: makes a [`Renderer`] for the app's window
/// from its [`RenderSetup`] once the window exists (`run_windowed`), and
/// drops it when the app is suspended (the window goes away).
#[cfg(feature = "window")]
pub fn window_renderer(world: &mut World) {
    if world.get_non_send::<Renderer>().is_some() {
        return;
    }
    let (Some(window), Some(setup)) = (
        world
            .get_resource::<quasar_runtime::PrimaryWindow>()
            .cloned(),
        world.get_resource::<RenderSetup>().cloned(),
    ) else {
        return;
    };
    let graphics = world.get_resource::<WindowGraphics>().cloned();
    match Renderer::window(&window, &setup, &graphics.unwrap_or_default()) {
        Ok(renderer) => world.insert_non_send(renderer),
        Err(e) => world.resource_mut::<quasar_runtime::AppExit>().fail(e),
    }
}

#[cfg(feature = "window")]
fn release_window_renderer(world: &mut World) {
    if let Some(mut renderer) = world.remove_non_send::<Renderer>() {
        if matches!(renderer.mode, Mode::Window(_)) {
            let _ = renderer.shutdown();
        } else {
            world.insert_non_send(renderer);
        }
    }
}

/// Adds the extraction resources and the `Render` system. With feature
/// `window`, an app run with `quasar_runtime::run_windowed` that has a
/// [`RenderSetup`] and no [`Renderer`] draws into its window.
#[derive(Default)]
pub struct RenderGraphPlugin;

impl Plugin for RenderGraphPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Extracted>()
            .init_resource::<RenderRequests>()
            .init_resource::<LastFrame>();
        #[cfg(feature = "window")]
        app.add_systems(Render, (window_renderer, render_frame).chain())
            .add_systems(quasar_runtime::Suspend, release_window_renderer)
            .add_systems(quasar_runtime::Shutdown, release_window_renderer);
        #[cfg(not(feature = "window"))]
        app.add_systems(Render, render_frame);
    }
}
