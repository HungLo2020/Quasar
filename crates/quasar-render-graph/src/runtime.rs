//! Runtime integration: `Extract` systems fill [`Extracted`], and the
//! `Render` schedule composes it.
//!
//! Insert a [`Renderer`] (non-send: it owns the GPU objects) with a
//! composer and an output, inline or on a submit thread, and add
//! [`RenderGraphPlugin`]. Each frame, systems in `Extract` add values to
//! `ResMut<Extracted>`; [`render_frame`] (in `Render`) takes the snapshot,
//! composes it and stores the outcome in [`LastFrame`]. [`RenderDevice`]
//! gives any system the wgpu device and queue.

use crate::{ComposeReport, Composer, FrameResult, OwnedSnapshot, SubmitThread};
use quasar_ecs::prelude::*;
use quasar_frame::{FrameReport, Gpu, GraphicsResult, OffscreenTarget};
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

/// The wgpu device and queue, for systems that create GPU resources.
#[derive(Resource, Clone)]
pub struct RenderDevice {
    pub device: vulkanic_gal::Device,
    pub queue: vulkanic_gal::Queue,
}

impl RenderDevice {
    pub fn from_gpu(gpu: &Gpu) -> Self {
        Self {
            device: gpu.device.clone(),
            queue: gpu.queue.clone(),
        }
    }
}

/// Readback requests for the next frames.
#[derive(Resource, Debug, Default, Clone, Copy)]
pub struct RenderRequests {
    /// Read the pixels of every frame back (offscreen outputs).
    pub readback: bool,
}

/// The most recent finished frame.
#[derive(Resource, Debug, Default, Clone)]
pub struct LastFrame {
    pub frame: u64,
    pub report: FrameReport,
    pub compose: ComposeReport,
    pub rgba: Option<Vec<u8>>,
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

enum Mode {
    Inline(Box<Inline>),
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

    /// The composer of an inline renderer.
    pub fn composer_mut(&mut self) -> Option<&mut Composer> {
        match &mut self.mode {
            Mode::Inline(inline) => Some(&mut inline.composer),
            _ => None,
        }
    }

    /// Finishes outstanding frames and releases every GPU resource.
    pub fn shutdown(&mut self) -> GraphicsResult<Vec<FrameResult>> {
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

/// The `Render` system: composes the extracted snapshot.
pub fn render_frame(world: &mut World) {
    let mut snapshot = std::mem::take(&mut world.resource_mut::<Extracted>().0);
    let readback = world.resource::<RenderRequests>().readback;
    let Some(mut renderer) = world.remove_non_send::<Renderer>() else {
        return;
    };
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
        Mode::Thread(thread) => {
            if let Err(e) = thread.submit(snapshot, readback) {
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

/// Adds the extraction resources and the `Render` system.
#[derive(Default)]
pub struct RenderGraphPlugin;

impl Plugin for RenderGraphPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Extracted>()
            .init_resource::<RenderRequests>()
            .init_resource::<LastFrame>()
            .add_systems(Render, render_frame);
    }
}
