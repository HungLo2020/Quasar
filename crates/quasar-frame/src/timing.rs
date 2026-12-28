//! How long the GPU takes, for whole frames and for the steps in them.
use crate::step_pictures::Taking;
use crate::{Gpu, RenderTarget};
use std::cell::RefCell;
use std::fmt::Display;
use std::sync::{Arc, OnceLock};
use vulkanic_gal::*;

/// Resolves asynchronously when the caller polls the native device. It belongs to one frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GpuTiming(Arc<OnceLock<Option<u64>>>);
impl GpuTiming {
    pub fn nanos(&self) -> Option<u64> {
        self.0.get().copied().flatten()
    }
}

#[derive(Debug, Default, Clone)]
pub struct FrameReport {
    pub prepare_nanos: u64,
    pub submit_nanos: u64,
    /// Waiting for the window's image, and for the frame before to be presented.
    pub acquire_nanos: u64,
    /// Handing the frame to the system. With
    /// [`Presentation::own_thread`](crate::Presentation::own_thread) this and
    /// the next one are of the frame before, and no part of
    /// [`Self::cpu_frame_nanos`].
    pub present_nanos: u64,
    /// Polling the device or waiting for it.
    pub wait_nanos: u64,
    pub cpu_frame_nanos: u64,
    pub blocking_waits: u64,
    /// GPU time of the frame's command buffers. `None` unless timestamp
    /// queries are on: call [`Gpu::set_gpu_timestamps`]`(true)` (off by
    /// default, so ordinary rendering pays nothing) on a GPU that supports
    /// `TIMESTAMP_QUERY` and `TIMESTAMP_QUERY_INSIDE_ENCODERS`. Applies to
    /// surface frames and [`OffscreenTarget::render`](crate::OffscreenTarget::render) alike.
    pub gpu_frame_nanos: Option<u64>,
    /// Raw timestamps behind [`Self::gpu_frame_nanos`].
    pub gpu_timing: Option<GpuTiming>,
    /// The frame's last submission, for
    /// [`wait_until_done`](crate::wait_until_done).
    pub submission: Option<SubmissionIndex>,
}

pub fn nanos(duration: std::time::Duration) -> u64 {
    duration.as_nanos().min(u64::MAX as u128) as u64
}

/// How long the GPU took for one step of a frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GpuStep {
    pub name: String,
    pub nanos: u64,
}

/// The times of one frame's steps, from [`GpuSteps::finish`]. They arrive
/// when the GPU is done and the device is polled, like [`GpuTiming`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GpuStepTimes(Arc<OnceLock<Vec<GpuStep>>>);
impl GpuStepTimes {
    /// The steps in the order they ran, or `None` while the GPU is not done.
    /// Steps of the same name are added up.
    pub fn get(&self) -> Option<&[GpuStep]> {
        self.0.get().map(Vec::as_slice)
    }
}

/// Most steps in one frame. Later ones are left out.
const MAX_STEPS: u32 = 511;

struct Active {
    device: Device,
    names: RefCell<Vec<String>>,
    clock: Option<Clock>,
    pictures: Option<Taking>,
}

struct Clock {
    queries: QuerySet,
    period: f64,
}

/// Times the steps of one frame on the GPU: shadows, water, bloom. It also
/// takes [pictures](Gpu::picture_steps) of what they draw.
///
/// While [`Gpu::set_gpu_timestamps`] is off, or where the graphics card
/// can't time, and nobody asked for pictures, it records nothing and every
/// call returns at once.
///
/// A step lasts from the end of the one before it to its own end, so work
/// that no step names counts towards the next one.
///
/// ```no_run
/// # use quasar_frame::{Gpu, GpuSteps, GraphicsResult, record_and_submit};
/// # use vulkanic_gal::CommandBuffer;
/// # fn shadows(_: &Gpu) -> CommandBuffer { todo!() }
/// # fn world(_: &Gpu) -> CommandBuffer { todo!() }
/// # fn f(gpu: &Gpu) -> GraphicsResult<()> {
/// gpu.set_gpu_timestamps(true);
/// let mut times = None;
/// record_and_submit(gpu, |gpu| {
///     let mut commands = Vec::new();
///     let steps = GpuSteps::begin(gpu, &mut commands);
///     for (name, draw) in [("shadows", shadows as fn(&Gpu) -> _), ("world", world)] {
///         let start = steps.start(&commands);
///         commands.push(draw(gpu));
///         steps.end(start, &mut commands, name);
///     }
///     times = steps.finish(&mut commands);
///     Ok(commands)
/// })?;
/// gpu.wait()?; // or some frames later
/// for step in times.iter().flat_map(|t| t.get()).flatten() {
///     println!("{}: {} ns", step.name, step.nanos);
/// }
/// # Ok(()) }
/// ```
#[derive(Default)]
pub struct GpuSteps(Option<Active>);

/// Where a step began, from [`GpuSteps::start`].
#[derive(Debug, Clone, Copy)]
pub struct StepStart {
    commands: usize,
    steps: usize,
}

impl StepStart {
    /// What was recorded so far is submitted, so the step goes on in an
    /// empty list of commands.
    pub fn submitted(&mut self) {
        self.commands = 0;
    }
}

impl GpuSteps {
    /// Starts timing a frame whose work goes into `commands`, if the GPU can
    /// and [`Gpu::set_gpu_timestamps`] is on, or if somebody asked for
    /// [pictures](Gpu::picture_steps). [`Self::default`] never does either.
    pub fn begin(gpu: &Gpu, commands: &mut Vec<CommandBuffer>) -> Self {
        let pictures = Taking::begin(gpu);
        let clock = times(gpu).then(|| {
            let queries = query_set(gpu, "step timestamps", MAX_STEPS + 1);
            commands.push(stamp(&gpu.device, &queries, 0));
            Clock {
                queries,
                period: f64::from(gpu.queue.get_timestamp_period()),
            }
        });
        if clock.is_none() && pictures.is_none() {
            return Self(None);
        }
        Self(Some(Active {
            device: gpu.device.clone(),
            names: RefCell::default(),
            clock,
            pictures,
        }))
    }

    /// What the current step draws to, for its [picture](Gpu::picture_steps).
    /// A step can tell in several calls. The render passes of a frame recorder
    /// and of game passes tell it by themselves.
    pub fn draws_to(&self, colors: &[&TextureView], depth: Option<&TextureView>) {
        if let Some(pictures) = self.pictures() {
            pictures.draws_to(colors, depth);
        }
    }

    /// What steps from here on draw to if they don't tell. With `None`, as at
    /// first, they have no picture, and what was told so far is forgotten.
    pub fn set_target(&self, target: Option<&RenderTarget>) {
        if let Some(pictures) = self.pictures() {
            pictures.set_target(target);
        }
    }

    fn pictures(&self) -> Option<&Taking> {
        self.0.as_ref()?.pictures.as_ref()
    }

    /// Whether this frame's steps are timed or have their picture taken, so
    /// that each needs render passes of its own.
    pub fn is_timing(&self) -> bool {
        self.0.is_some()
    }

    /// Whether this frame's steps have their picture taken. Draw what you kept
    /// from earlier frames again then, so that it is among them.
    pub fn takes_pictures(&self) -> bool {
        self.pictures().is_some()
    }

    /// Marks where a step begins, for [`Self::end`].
    pub fn start(&self, commands: &[CommandBuffer]) -> StepStart {
        StepStart {
            commands: commands.len(),
            steps: self.len(),
        }
    }

    /// Ends the step that began at `start`. It is left out if it added no
    /// commands, or if it was already split into steps of its own.
    pub fn end(&self, start: StepStart, commands: &mut Vec<CommandBuffer>, name: impl Display) {
        if let Some(active) = &self.0
            && commands.len() != start.commands
            && self.len() == start.steps
        {
            let mut encoder = active
                .device
                .create_command_encoder(&CommandEncoderDescriptor {
                    label: Some("step end"),
                });
            active.end(&mut encoder, name);
            commands.push(encoder.finish());
        }
    }

    /// Ends a step inside an encoder, between two passes.
    pub fn end_in(&self, encoder: &mut CommandEncoder, name: impl Display) {
        if let Some(active) = &self.0 {
            active.end(encoder, name);
        }
    }

    fn len(&self) -> usize {
        self.0.as_ref().map_or(0, |a| a.names.borrow().len())
    }

    /// Ends the frame. `commands` must be submitted after all other work of
    /// the frame. `None` if nothing is timed.
    pub fn finish(&self, commands: &mut Vec<CommandBuffer>) -> Option<GpuStepTimes> {
        let active = self.0.as_ref()?;
        let names = active.names.take();
        let mut encoder = active
            .device
            .create_command_encoder(&CommandEncoderDescriptor {
                label: Some("steps"),
            });
        if let Some(pictures) = &active.pictures {
            pictures.finish(&mut encoder);
        }
        let times = active.clock.as_ref().map(|clock| {
            let times = GpuStepTimes(Arc::default());
            let result = times.0.clone();
            let count = names.len() as u32 + 1;
            let period = clock.period;
            let done = move |ticks: Option<Vec<u64>>| {
                let _ = result.set(ticks.map_or_else(Vec::new, |t| add_up(names, &t, period)));
            };
            read(&active.device, &mut encoder, &clock.queries, count, done);
            times
        });
        commands.push(encoder.finish());
        times
    }
}

impl Active {
    /// Ends a step, if there is room for one more.
    fn end(&self, encoder: &mut CommandEncoder, name: impl Display) {
        let mut names = self.names.borrow_mut();
        let step = names.len() as u32;
        if step == MAX_STEPS {
            return;
        }
        let name = name.to_string();
        if let Some(clock) = &self.clock {
            encoder.write_timestamp(&clock.queries, step + 1);
        }
        if let Some(pictures) = &self.pictures {
            pictures.take(encoder, step, &name);
        }
        names.push(name);
    }
}

/// The steps between `ticks`, those of the same name as one.
fn add_up(names: Vec<String>, ticks: &[u64], period: f64) -> Vec<GpuStep> {
    let mut steps: Vec<GpuStep> = Vec::new();
    for (name, t) in names.into_iter().zip(ticks.windows(2)) {
        let nanos = elapsed(t[0], t[1], period);
        match steps.iter_mut().find(|s| s.name == name) {
            Some(step) => step.nanos += nanos,
            None => steps.push(GpuStep { name, nanos }),
        }
    }
    steps
}

/// Some cards' clocks can step back a little between two stamps.
fn elapsed(start: u64, end: u64, period: f64) -> u64 {
    (end.saturating_sub(start) as f64 * period) as u64
}

fn times(gpu: &Gpu) -> bool {
    gpu.gpu_timestamps_enabled() && gpu.gpu_timestamps_supported()
}

fn query_set(gpu: &Gpu, label: &str, count: u32) -> QuerySet {
    gpu.device.create_query_set(&QuerySetDescriptor {
        label: Some(label),
        ty: QueryType::Timestamp,
        count,
    })
}

fn stamp(device: &Device, queries: &QuerySet, query: u32) -> CommandBuffer {
    let mut encoder = device.create_command_encoder(&CommandEncoderDescriptor {
        label: Some("timestamp"),
    });
    encoder.write_timestamp(queries, query);
    encoder.finish()
}

/// Records reading the first `count` queries back. `done` gets them once the
/// GPU has run `encoder`'s commands, or `None` if they can't be read.
fn read(
    device: &Device,
    encoder: &mut CommandEncoder,
    queries: &QuerySet,
    count: u32,
    done: impl FnOnce(Option<Vec<u64>>) + Send + 'static,
) {
    let size = u64::from(count) * 8;
    let buffer = |label, usage| {
        device.create_buffer(&BufferDescriptor {
            label: Some(label),
            size,
            usage,
            mapped_at_creation: false,
        })
    };
    let resolved = buffer(
        "timestamp resolve",
        BufferUsages::QUERY_RESOLVE | BufferUsages::COPY_SRC,
    );
    let readable = buffer(
        "timestamp readback",
        BufferUsages::COPY_DST | BufferUsages::MAP_READ,
    );
    encoder.resolve_query_set(queries, 0..count, &resolved, 0);
    encoder.copy_buffer_to_buffer(&resolved, 0, &readable, 0, size);
    let mapped = readable.clone();
    encoder.map_buffer_on_submit(&readable, MapMode::Read, .., move |result| {
        let ticks = result.ok().and_then(|()| {
            let bytes = mapped.get_mapped_range(..).ok()?;
            let (ticks, _) = bytes.as_chunks::<8>();
            let ticks = ticks.iter().map(|b| u64::from_le_bytes(*b)).collect();
            drop(bytes);
            mapped.unmap();
            Some(ticks)
        });
        done(ticks);
    });
}

/// Times all of `commands` together.
pub(crate) fn time_frame(gpu: &Gpu, commands: &mut Vec<CommandBuffer>) -> Option<GpuTiming> {
    let queries = start_frame(gpu, commands);
    end_frame(gpu, queries, commands)
}

/// Starts to time a frame with the first of `commands`.
pub(crate) fn start_frame(gpu: &Gpu, commands: &mut Vec<CommandBuffer>) -> Option<QuerySet> {
    times(gpu).then(|| {
        let queries = query_set(gpu, "frame timestamps", 2);
        commands.insert(0, stamp(&gpu.device, &queries, 0));
        queries
    })
}

/// The frame that was started with `queries` ends with `commands`.
pub(crate) fn end_frame(
    gpu: &Gpu,
    queries: Option<QuerySet>,
    commands: &mut Vec<CommandBuffer>,
) -> Option<GpuTiming> {
    let queries = queries?;
    let timing = GpuTiming(Arc::default());
    let result = timing.0.clone();
    let period = f64::from(gpu.queue.get_timestamp_period());
    let mut last = gpu.encoder("frame timestamp end");
    last.write_timestamp(&queries, 1);
    read(&gpu.device, &mut last, &queries, 2, move |ticks| {
        let _ = result.set(ticks.map(|t| elapsed(t[0], t[1], period)));
    });
    commands.push(last.finish());
    Some(timing)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_of_one_name_add_up_in_the_order_they_first_ran() {
        let names = ["shadows", "water", "shadows", "bloom"].map(String::from);
        let steps = add_up(names.into(), &[100, 110, 130, 135, 134], 2.0);
        let steps: Vec<_> = steps.iter().map(|s| (s.name.as_str(), s.nanos)).collect();
        assert_eq!(steps, [("shadows", 30), ("water", 40), ("bloom", 0)]);
    }
}
