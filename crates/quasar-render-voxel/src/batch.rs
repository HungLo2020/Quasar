//! Turns a pass's draws, in their final order, into as few GPU calls as
//! that order allows.
use crate::cull::{Culls, Slots};
use crate::in_order::Steps;
use crate::spaces::Spaces;
use crate::{STREAM_SMOOTH, VoxelRenderer, VoxelStats};
use quasar_frame::{Gpu, GraphicsResult, StagingBatch, error};
use quasar_voxel::FxHashMap;
use quasar_voxel_view::{DrawIndexedIndirect, DrawRecord};
use std::ops::Range;
use std::sync::Arc;
use vulkanic_gal::util::DeviceExt;
use vulkanic_gal::*;

/// Bytes of one [`DrawIndexedIndirect`].
pub(crate) const ARGS_BYTES: u64 = 20;

/// The corners (0 to 3) of a quad's two triangles, in the order they are
/// drawn. The default is `0 1 2, 0 2 3`.
///
/// The first corner of each triangle is its provoking vertex: `flat`
/// varyings take their value from it. On some rasterizers it also decides
/// pixels that lie exactly on the shared diagonal. Change the order to match
/// another renderer pixel for pixel, or for a [`VoxelVertexFormat`] with
/// corners stored in another order.
///
/// [`VoxelVertexFormat`]: crate::VoxelVertexFormat
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct QuadIndices([u32; 6]);

impl Default for QuadIndices {
    fn default() -> Self {
        Self([0, 1, 2, 0, 2, 3])
    }
}

impl QuadIndices {
    /// `None` unless each triangle has three different corners and the two
    /// together have all four. The winding is up to the game: a triangle
    /// that runs the other way round than the quad's corners is a back face.
    pub fn new(corners: [u32; 6]) -> Option<Self> {
        let bits = |triangle: &[u32]| triangle.iter().fold(0u32, |all, c| all | 1 << c.min(&4));
        let (first, second) = (bits(&corners[..3]), bits(&corners[3..]));
        let whole = first.count_ones() == 3 && second.count_ones() == 3;
        (whole && first | second == 0b1111).then_some(Self(corners))
    }

    pub fn corners(self) -> [u32; 6] {
        self.0
    }
}

/// Neighbouring draws with one program (`P`, the pass's own way to name it),
/// stream and page.
pub(crate) struct Run<P> {
    pub program: P,
    pub stream: u8,
    pub page: u32,
    /// Its arguments, and how many of them draw something.
    pub draws: Range<usize>,
    live: usize,
    pub triangles: usize,
}

impl<P> Run<P> {
    /// Whether one call can draw all of it, where the device has such calls.
    fn is_batch(&self) -> bool {
        self.draws.len() > 1
    }
}

/// Draws that end up next to each other: their class, stream and page as one
/// number, in the order of the three.
#[derive(Clone, Copy, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) struct Place(u64);

impl Place {
    fn new(class: u32, stream: u8, page: u32) -> Self {
        Self(u64::from(class) << 40 | u64::from(stream) << 32 | u64::from(page))
    }

    fn stream(self) -> u8 {
        (self.0 >> 32) as u8
    }

    fn page(self) -> u32 {
        self.0 as u32
    }
}

struct LooseDraw {
    /// Its index in [`Loose::places`].
    at: u32,
    /// How many records it draws.
    records: u32,
    args: DrawIndexedIndirect,
}

/// Draws that wait to be put next to others of their [`Place`]. There are far
/// fewer places than draws, so the places are sorted and not the draws.
struct Loose<P> {
    draws: Vec<LooseDraw>,
    /// Draws before this one are of an earlier step, and nothing joins them.
    step: usize,
    /// Each with its program and number of draws, as they came.
    places: Vec<(Place, P, usize)>,
    index: FxHashMap<Place, u32>,
}

/// A pass's draws split into [`Run`]s. Only neighbours share a run, so the
/// order never changes, except for [loose](Self::push_loose) draws.
pub(crate) struct Runs<P> {
    pub runs: Vec<Run<P>>,
    args: Vec<DrawIndexedIndirect>,
    loose: Loose<P>,
    /// `None`: they are drawn as they are. Otherwise their clusters are culled
    /// first, and each has the number of its clusters in place of the
    /// instances, and its first cluster in place of the first index.
    pub culls: Option<Culls>,
    /// The arguments in a buffer of their own, see
    /// [`keep_args`](Self::keep_args).
    pub kept: Option<Buffer>,
    /// For those that the GPU culls.
    pub slots: Option<Slots>,
    /// Draws came or went since `slots` were made.
    pub moved: bool,
    /// Where each draw is, if they can be [changed](Self::patch), and until
    /// they are all there, how many there were after each step.
    spaces: Option<Spaces<P>>,
    ends: Vec<u32>,
    /// What each step drew, if they [keep their order](Self::keep_order).
    pub steps: Option<Steps>,
    /// Records that a draw before them draws too. Without use when there is
    /// room between the draws.
    pub joined: usize,
    /// Quads of the largest draw. It never gets less while draws change.
    most_quads: u32,
}

impl<P> Default for Runs<P> {
    fn default() -> Self {
        Self {
            runs: Vec::new(),
            args: Vec::new(),
            loose: Loose::default(),
            culls: None,
            kept: None,
            slots: None,
            moved: false,
            spaces: None,
            ends: Vec::new(),
            steps: None,
            joined: 0,
            most_quads: 0,
        }
    }
}

impl<P> Default for Loose<P> {
    fn default() -> Self {
        Self {
            draws: Vec::new(),
            step: 0,
            places: Vec::new(),
            index: FxHashMap::default(),
        }
    }
}

impl<P> Loose<P> {
    fn clear(&mut self) {
        self.draws.clear();
        self.step = 0;
        self.places.clear();
        self.index.clear();
    }
}

impl<P> Runs<P> {
    pub fn culled(culls: Option<Culls>) -> Self {
        Self {
            culls,
            ..Self::default()
        }
    }

    pub fn clear(&mut self) {
        self.runs.clear();
        self.args.clear();
        self.loose.clear();
        self.culls = None;
        self.kept = None;
        self.slots = None;
        self.moved = false;
        self.spaces = None;
        self.ends.clear();
        self.steps = None;
        self.joined = 0;
        self.most_quads = 0;
    }

    pub fn args(&self) -> &[DrawIndexedIndirect] {
        &self.args
    }

    pub fn reserve(&mut self, draws: usize, runs: usize) {
        self.args.reserve(draws + draws / 8);
        self.runs.reserve(runs + runs / 8);
    }

    /// Takes the buffer with the arguments of `old`, which these draws are a
    /// new version of.
    pub fn stays_in(&mut self, old: &mut Self) {
        self.kept = old.kept.take();
        self.slots = old.slots.take();
        self.moved = true;
        self.most_quads = self.most_quads.max(old.most_quads);
    }

    /// Makes sure that the indices reach every draw of `others` too.
    pub fn covers(&mut self, others: &Self) {
        self.most_quads = self.most_quads.max(others.most_quads);
    }

    pub fn draw_count(&self) -> usize {
        self.runs.iter().map(|run| run.live).sum()
    }

    /// Records that the draws are made of.
    pub fn records(&self) -> usize {
        match &self.spaces {
            Some(spaces) => spaces.records(),
            None => self.draw_count() + self.joined,
        }
    }

    /// Counts what drawing them all does.
    pub fn count(&self, args: Option<&Args>, stats: &mut VoxelStats) {
        for run in &self.runs {
            if args.is_some_and(|args| args.is_culled || run.is_batch()) {
                stats.indirect_batches += 1;
                stats.batched_draws += run.live;
            } else {
                stats.direct_draws += run.live;
            }
            stats.triangles += run.triangles;
        }
        stats.joined_draws += self.records() - self.draw_count();
    }

    fn arg_bytes(&self, args: Range<usize>) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(args.len() * ARGS_BYTES as usize);
        for a in &self.args[args] {
            let words = [
                a.index_count,
                a.instance_count,
                a.first_index,
                a.base_vertex as u32,
                a.first_instance,
            ];
            let mut draw = [0; ARGS_BYTES as usize];
            for (to, word) in draw.as_chunks_mut().0.iter_mut().zip(words) {
                *to = word.to_ne_bytes();
            }
            bytes.extend_from_slice(&draw);
        }
        bytes
    }
}

impl<P> Runs<P> {
    /// How a record is listed.
    #[inline]
    fn args_of(&self, r: &DrawRecord) -> DrawIndexedIndirect {
        let args = draw_args(r);
        match self.culls {
            None => args,
            Some(_) => DrawIndexedIndirect {
                instance_count: r.clusters,
                first_index: r.first_cluster,
                ..args
            },
        }
    }
}

impl<P: Copy + PartialEq> Runs<P> {
    pub fn new<'a>(draws: impl IntoIterator<Item = (P, &'a DrawRecord)>) -> Self {
        let mut runs = Self::default();
        for (program, record) in draws {
            runs.push(program, record);
        }
        runs
    }

    /// Adds the next draw of the pass, or makes the last one larger.
    #[inline]
    pub fn push(&mut self, program: P, r: &DrawRecord) {
        self.settle();
        let args = self.args_of(r);
        let state = (program, r.key.stream, r.page);
        if let (Some(run), Some(last)) = (self.runs.last_mut(), self.args.last_mut())
            && (run.program, run.stream, run.page) == state
            && join(last, &args, r.key.stream, self.culls)
        {
            self.joined += 1;
            run.triangles += triangles(&args);
            self.most_quads = self.most_quads.max(last.index_count / 6);
            if let Some(steps) = &mut self.steps {
                steps.add(true, self.args.len());
            }
            return;
        }
        self.args.push(args);
        if let Some(steps) = &mut self.steps {
            steps.add(false, self.args.len());
        }
        self.extend(program, r.key.stream, r.page, 1, triangles(&args));
    }

    /// Adds draws of an earlier list that were part of `run`.
    pub fn append(&mut self, run: &Run<P>, args: &[DrawIndexedIndirect], triangles: usize) {
        if args.is_empty() {
            return;
        }
        self.args.extend_from_slice(args);
        self.extend(run.program, run.stream, run.page, args.len(), triangles);
    }

    /// Adds a draw that may change places with the loose ones next to it.
    /// Classes stay in the order of their numbers, and draws of one class and
    /// page in the order they came. All loose draws of a class have the same
    /// `program`. [`settle`](Self::settle) after the last.
    #[inline]
    pub fn push_loose(&mut self, class: u32, program: P, r: &DrawRecord) {
        let place = Place::new(class, r.key.stream, r.page);
        let args = self.args_of(r);
        let Loose {
            draws,
            step,
            places,
            index,
        } = &mut self.loose;
        let at = *index.entry(place).or_insert_with(|| {
            places.push((place, program, 0));
            places.len() as u32 - 1
        });
        if draws.len() > *step
            && let Some(last) = draws.last_mut()
            && last.at == at
            && join(&mut last.args, &args, r.key.stream, self.culls)
        {
            last.records += 1;
            self.joined += 1;
            self.most_quads = self.most_quads.max(last.args.index_count / 6);
            return;
        }
        places[at as usize].2 += 1;
        draws.push(LooseDraw {
            at,
            records: 1,
            args,
        });
    }

    /// Puts the loose draws in their final places. Nothing added later goes
    /// before them.
    #[inline]
    pub fn settle(&mut self) {
        if !self.loose.draws.is_empty() {
            self.gather();
        }
    }

    fn gather(&mut self) {
        // Its memory serves the next ones.
        let mut loose = std::mem::take(&mut self.loose);
        if let [(place, program, count)] = loose.places[..]
            && self.spaces.is_none()
        {
            let drawn = loose.draws.iter().map(|draw| &draw.args);
            self.args.extend(drawn.clone());
            self.extend(
                program,
                place.stream(),
                place.page(),
                count,
                drawn.map(triangles).sum(),
            );
            loose.clear();
            self.loose = loose;
            return;
        }
        let mut sorted: Vec<usize> = (0..loose.places.len()).collect();
        sorted.sort_unstable_by_key(|at| loose.places[*at].0);
        // Where the next draw of each place goes.
        let mut next = vec![0; sorted.len()];
        let mut end = self.args.len();
        if let Some(spaces) = &mut self.spaces {
            let mut numbers = vec![0; sorted.len()];
            for at in sorted {
                let (place, program, count) = loose.places[at];
                next[at] = end;
                (numbers[at], end) = spaces.add(place, program, end, count);
            }
            self.args.resize(end, DrawIndexedIndirect::default());
            for draw in &loose.draws {
                let to = &mut next[draw.at as usize];
                self.args[*to] = draw.args;
                spaces.is_at(numbers[draw.at as usize], *to, draw.records);
                *to += 1;
            }
            loose.clear();
            self.loose = loose;
            return;
        }
        for at in &sorted {
            next[*at] = end;
            end += loose.places[*at].2;
        }
        let mut start = self.args.len();
        self.args.resize(end, DrawIndexedIndirect::default());
        for draw in &loose.draws {
            let to = &mut next[draw.at as usize];
            self.args[*to] = draw.args;
            *to += 1;
        }
        for at in sorted {
            let (place, program, count) = loose.places[at];
            let drawn = self.args[start..start + count].iter();
            let triangles = drawn.map(triangles).sum();
            self.extend(program, place.stream(), place.page(), count, triangles);
            start += count;
        }
        loose.clear();
        self.loose = loose;
    }

    /// Makes the next `count` arguments part of a run.
    #[inline]
    fn extend(&mut self, program: P, stream: u8, page: u32, count: usize, triangles: usize) {
        match self.runs.last_mut() {
            Some(run) if run.program == program && (run.stream, run.page) == (stream, page) => {
                run.draws.end += count;
                run.live += count;
                run.triangles += triangles;
            }
            last => {
                let start = last.map_or(0, |run| run.draws.end);
                self.runs.push(Run {
                    program,
                    stream,
                    page,
                    draws: start..start + count,
                    live: count,
                    triangles,
                });
            }
        }
    }

    /// Leaves room for [patches](Self::patch) between the draws that follow. All
    /// have to be [loose](Self::push_loose), and those of a layer have to come
    /// one after the other. Say where each step
    /// [ends](Self::end_step), and when they are [all there](Self::finish).
    pub fn leave_room(&mut self) {
        self.spaces = Some(Spaces::default());
    }

    /// Remembers what each step draws, so that the next list can take over what
    /// [stays](crate::in_order::InOrder). Without [loose](Self::push_loose)
    /// draws only. Say where each step [ends](Self::end_step).
    pub fn keep_order(&mut self) {
        self.steps = Some(Steps::default());
    }

    pub fn end_step(&mut self) {
        if let Some(steps) = &mut self.steps {
            steps.end_step(self.args.len());
        }
        if let Some(spaces) = &self.spaces {
            let waiting = self.loose.draws.len() as u32;
            self.ends.push(spaces.mark() + waiting);
            self.loose.step = waiting as usize;
        }
    }

    pub fn finish(&mut self) {
        let Some(mut spaces) = self.spaces.take() else {
            return;
        };
        spaces.finish(&self.ends);
        self.ends.clear();
        self.lay_out(&spaces);
        self.spaces = Some(spaces);
    }

    /// Makes the runs of draws that have room between them. What is not in
    /// use draws nothing, so a run can go over it.
    fn lay_out(&mut self, spaces: &Spaces<P>) {
        self.moved = true;
        self.runs.clear();
        for (place, program, draws, live) in spaces.in_use() {
            let (stream, page) = (place.stream(), place.page());
            let triangles = self.args[draws.clone()].iter().map(triangles).sum();
            match self.runs.last_mut() {
                Some(run) if run.program == program && (run.stream, run.page) == (stream, page) => {
                    run.draws.end = draws.end;
                    run.live += live;
                    run.triangles += triangles;
                }
                _ => self.runs.push(Run {
                    program,
                    stream,
                    page,
                    draws,
                    live,
                    triangles,
                }),
            }
        }
    }

    /// To change some of the steps, if there is room between the draws. When it
    /// isn't [finished](Patch::finish), the draws are of no use anymore.
    pub fn patch(&mut self) -> Option<InRoom<'_, P>> {
        let mut spaces = self.spaces.take().filter(|s| !s.is_worn())?;
        Some(InRoom {
            steps: spaces.begin(),
            spaces,
            runs: self,
            from: 0,
            last: None,
            added: 0,
        })
    }
}

/// Goes through the steps of [`Runs`], from the first to the last, and changes
/// some. After a `None`, all have to be listed again.
pub(crate) trait Patch<P> {
    /// These of the old steps are the next ones.
    fn keep(&mut self, steps: Range<usize>) -> Option<()>;

    /// Takes out what this old step drew.
    fn free(&mut self, step: usize) -> Option<()>;

    fn start_step(&mut self);

    /// Adds a draw to the step.
    fn put(&mut self, class: u32, program: P, r: &DrawRecord) -> Option<()>;

    fn end_step(&mut self);

    /// Returns how many draws were added.
    fn finish(self) -> usize;
}

/// Changes draws in place, see [`Runs::patch`].
pub(crate) struct InRoom<'a, P> {
    runs: &'a mut Runs<P>,
    spaces: Spaces<P>,
    /// The slots of each step before.
    steps: Vec<Range<u32>>,
    from: u32,
    /// The last draw of this step.
    last: Option<(Place, usize)>,
    added: usize,
}

impl<P: Copy + PartialEq> Patch<P> for InRoom<'_, P> {
    fn keep(&mut self, steps: Range<usize>) -> Option<()> {
        self.spaces.keep(&self.steps[steps]);
        Some(())
    }

    fn free(&mut self, step: usize) -> Option<()> {
        let args = &mut self.runs.args;
        let clear = |at: usize| args[at] = DrawIndexedIndirect::default();
        self.spaces.free(self.steps[step].clone(), clear);
        Some(())
    }

    fn start_step(&mut self) {
        self.from = self.spaces.mark();
        self.last = None;
    }

    fn put(&mut self, class: u32, _: P, r: &DrawRecord) -> Option<()> {
        let place = Place::new(class, r.key.stream, r.page);
        let args = self.runs.args_of(r);
        if let Some((_, at)) = self.last.filter(|(last, _)| *last == place) {
            let last = &mut self.runs.args[at];
            if join(last, &args, r.key.stream, self.runs.culls) {
                self.runs.most_quads = self.runs.most_quads.max(last.index_count / 6);
                self.spaces.joined();
                return Some(());
            }
        }
        // `None`: there is no room for it.
        let at = self.spaces.put(place)?;
        self.runs.args[at] = args;
        self.last = Some((place, at));
        self.added += 1;
        Some(())
    }

    fn end_step(&mut self) {
        self.spaces.end_step(self.from);
    }

    fn finish(self) -> usize {
        self.runs.lay_out(&self.spaces);
        self.runs.spaces = Some(self.spaces);
        self.added
    }
}

pub(crate) fn triangles(args: &DrawIndexedIndirect) -> usize {
    args.index_count as usize / 3
}

/// The indexed draw of one record. Quads use the shared index buffer.
pub(crate) fn draw_args(r: &DrawRecord) -> DrawIndexedIndirect {
    let (index_count, first_index, base_vertex) = if r.key.stream == STREAM_SMOOTH {
        (r.count, r.first, r.base_vertex)
    } else {
        (r.count * 6, 0, (r.first * 4) as i32)
    };
    DrawIndexedIndirect {
        index_count,
        instance_count: 1,
        first_index,
        base_vertex,
        first_instance: r.instance,
    }
}

/// Makes `last` draw what `next` does too, if that comes right after it in the
/// page and is of the same chunk. The two need the same state.
#[inline]
fn join(
    last: &mut DrawIndexedIndirect,
    next: &DrawIndexedIndirect,
    stream: u8,
    culls: Option<Culls>,
) -> bool {
    if culls.is_some()
        && (stream == STREAM_SMOOTH || next.first_index != last.first_index + last.instance_count)
    {
        return false;
    }
    let follows = if stream == STREAM_SMOOTH {
        next.base_vertex == last.base_vertex
            && next.first_index == last.first_index + last.index_count
    } else {
        next.base_vertex == last.base_vertex + (last.index_count / 6 * 4) as i32
    };
    let joins = follows && next.first_instance == last.first_instance;
    if joins {
        if culls.is_some() {
            last.instance_count += next.instance_count;
        }
        last.index_count += next.index_count;
    }
    joins
}

/// Sets a render pass's state only when it changes.
pub(crate) struct Recorder<'r, 'e> {
    pub pass: &'r mut RenderPass<'e>,
    pipeline: Option<RenderPipeline>,
    group: Option<BindGroup>,
    indices: Option<Buffer>,
}

impl<'r, 'e> Recorder<'r, 'e> {
    pub fn new(pass: &'r mut RenderPass<'e>) -> Self {
        Self {
            pass,
            pipeline: None,
            group: None,
            indices: None,
        }
    }

    pub fn state(&mut self, pipeline: &RenderPipeline, group: &BindGroup, indices: &Buffer) {
        if self.pipeline.as_ref() != Some(pipeline) {
            self.pass.set_pipeline(pipeline);
            self.pipeline = Some(pipeline.clone());
        }
        if self.group.as_ref() != Some(group) {
            self.pass.set_bind_group(0, group, &[]);
            self.group = Some(group.clone());
        }
        if self.indices.as_ref() != Some(indices) {
            self.pass
                .set_index_buffer(indices.slice(..), IndexFormat::Uint32);
            self.indices = Some(indices.clone());
        }
    }

    /// Draws one of `runs` with the state that was set. `args` is what
    /// [`VoxelRenderer::upload_runs`] returned.
    pub fn run<P>(&mut self, runs: &Runs<P>, run: &Run<P>, args: Option<&Args>) {
        if let (Some(args), Some(slots)) = (args.filter(|args| args.is_culled), &runs.slots) {
            let draws = slots.of(run);
            let offset = u64::from(draws.start) * ARGS_BYTES;
            self.pass
                .multi_draw_indexed_indirect(&args.buffer, offset, draws.len() as u32);
            return;
        }
        if let Some(Args { buffer, .. }) = args
            && run.is_batch()
        {
            let offset = run.draws.start as u64 * ARGS_BYTES;
            let count = run.draws.len() as u32;
            self.pass.multi_draw_indexed_indirect(buffer, offset, count);
            return;
        }
        let args = &runs.args[run.draws.clone()];
        for a in args.iter().filter(|a| a.index_count > 0) {
            self.pass.draw_indexed(
                a.first_index..a.first_index + a.index_count,
                a.base_vertex,
                a.first_instance..a.first_instance + 1,
            );
        }
    }
}

/// The buffer with the arguments of a pass's batched draws. No other pass
/// writes to it while draws that wait have it too.
#[derive(Clone)]
pub(crate) struct Args {
    pub buffer: Buffer,
    /// They were written by the GPU, for a list of clusters.
    pub is_culled: bool,
    in_use: Arc<()>,
}

impl VoxelRenderer {
    /// Whether a run goes out as one indirect call.
    fn batches<P>(&self, run: &Run<P>) -> bool {
        self.indirect && run.is_batch()
    }

    /// Copies the arguments of `runs`' indirect calls in `encoder`, before the
    /// pass that [records](Recorder::run) them. Returns the buffer with the arguments, or `None` if
    /// every draw is a call of its own.
    pub(crate) fn upload_runs<P>(
        &mut self,
        gpu: &Gpu,
        uploads: &mut StagingBatch,
        runs: &Runs<P>,
    ) -> GraphicsResult<Option<Args>> {
        if !runs.runs.iter().any(|run| self.batches(run)) {
            return Ok(None);
        }
        if let Some(buffer) = runs.kept.clone() {
            return Ok(Some(Args {
                buffer,
                is_culled: false,
                in_use: Arc::default(),
            }));
        }
        let bytes = runs.arg_bytes(0..runs.args.len());
        let args = self.take_args(gpu, bytes.len() as u64, false)?;
        uploads.write(&args.buffer, 0, &bytes);
        Ok(Some(args))
    }

    /// A buffer for arguments that no draws wait with. The GPU writes those of
    /// draws that it culls.
    pub(crate) fn take_args(
        &mut self,
        gpu: &Gpu,
        bytes: u64,
        is_culled: bool,
    ) -> GraphicsResult<Args> {
        let mut usage = BufferUsages::INDIRECT;
        if is_culled {
            usage |= BufferUsages::STORAGE;
        }
        if cfg!(test) {
            usage |= BufferUsages::COPY_SRC;
        }
        let mut all = self.args.iter_mut();
        let free = all.position(|args| {
            args.is_culled == is_culled && Arc::get_mut(&mut args.in_use).is_some()
        });
        let mut buffer = free.map(|at| self.args.swap_remove(at).buffer);
        Self::grow(gpu, &mut buffer, "voxel draw args", bytes, usage)?;
        let args = Args {
            buffer: buffer.expect("made if there was none"),
            is_culled,
            in_use: Arc::default(),
        };
        self.args.push(args.clone());
        Ok(args)
    }

    /// Gives `runs` that come back frame after frame a buffer of their own,
    /// so that later passes have nothing left to upload. It is filled when it
    /// is made. What [changed](Runs::patch) goes with `uploads`: an earlier
    /// pass that isn't submitted yet still draws what was there.
    pub(crate) fn keep_args<P>(&self, gpu: &Gpu, uploads: &mut StagingBatch, runs: &mut Runs<P>) {
        let changed = match (&mut runs.spaces, &mut runs.steps) {
            (Some(spaces), _) => {
                // Neighbours go together, also with a few others between them.
                const BETWEEN: u32 = 64;
                let mut changed = spaces.take_changed();
                changed.sort_unstable();
                let parts = changed.chunk_by(|a, b| b - a <= BETWEEN);
                let parts = parts.map(|p| p[0] as usize..p[p.len() - 1] as usize + 1);
                parts.collect()
            }
            (None, Some(steps)) => steps.take_changed(),
            (None, None) => Vec::new(),
        };
        let bytes = runs.args.len() as u64 * ARGS_BYTES;
        if let Some(buffer) = runs.kept.as_ref().filter(|kept| kept.size() >= bytes) {
            for args in changed {
                let offset = args.start as u64 * ARGS_BYTES;
                uploads.write(buffer, offset, &runs.arg_bytes(args));
            }
            return;
        }
        runs.kept = None;
        let (is_read, usage) = match runs.culls {
            None => {
                let is_read = runs.runs.iter().any(|run| self.batches(run));
                (is_read, BufferUsages::INDIRECT)
            }
            Some(culls) => {
                let is_read = culls.on_gpu && !runs.args.is_empty();
                (is_read, BufferUsages::STORAGE)
            }
        };
        if !is_read {
            return;
        }
        let bytes = runs.arg_bytes(0..runs.args.len());
        // Lists that keep their order get longer.
        let more = runs.steps.is_some() as u64 * (runs.args.len() as u64 / 8 + 8);
        let size = bytes.len() as u64 + more * ARGS_BYTES;
        // `upload_runs` reports what is too large.
        if size > gpu.device.limits().max_buffer_size {
            return;
        }
        let buffer = gpu.device.create_buffer(&BufferDescriptor {
            label: Some("kept voxel draw args"),
            size,
            usage: usage | BufferUsages::COPY_DST,
            mapped_at_creation: true,
        });
        // Without it `upload_runs` goes on uploading them.
        let Ok(mut mapped) = buffer.slice(..).get_mapped_range_mut() else {
            return;
        };
        mapped.slice(..bytes.len()).copy_from_slice(&bytes);
        drop(mapped);
        buffer.unmap();
        runs.kept = Some(buffer);
    }

    /// The renderer's bind group for each run, without shadows.
    pub(crate) fn run_groups<P>(&mut self, gpu: &Gpu, runs: &Runs<P>) -> Vec<BindGroup> {
        let runs = runs.runs.iter();
        runs.map(|run| self.group(gpu, run.stream, run.page, None))
            .collect()
    }

    /// The indices a stream's draws read: the page itself for smooth
    /// geometry, the shared quad indices for everything else.
    pub(crate) fn index_buffer(&self, stream: u8, page: u32, quads: QuadIndices) -> &Buffer {
        if stream == STREAM_SMOOTH {
            self.streams[STREAM_SMOOTH as usize].buffer(page)
        } else {
            &self.quad_indices[&quads].0
        }
    }

    /// Makes the shared quad indices cover the largest draw uploaded, and those
    /// of `runs`.
    pub(crate) fn grow_quad_indices<P>(
        &mut self,
        gpu: &Gpu,
        indices: QuadIndices,
        runs: &Runs<P>,
    ) -> GraphicsResult<()> {
        const QUAD_BYTES: u64 = 6 * 4;
        let needed = self.most_quads.max(runs.most_quads).max(1);
        if matches!(self.quad_indices.get(&indices), Some((_, quads)) if *quads >= needed) {
            return Ok(());
        }
        let limit = gpu.device.limits().max_buffer_size / QUAD_BYTES;
        if u64::from(needed) > limit {
            return Err(error(format!(
                "a voxel draw of {needed} quads needs more indices than a buffer holds"
            )));
        }
        // Room to grow, so that uploads rarely replace it.
        let quads = u64::from(needed).next_power_of_two().clamp(1024, limit) as u32;
        let bytes: Vec<u8> = (0..quads)
            .flat_map(|quad| indices.0.map(|corner| quad * 4 + corner))
            .flat_map(u32::to_ne_bytes)
            .collect();
        let buffer = gpu.device.create_buffer_init(&util::BufferInitDescriptor {
            label: Some("voxel quad indices"),
            contents: &bytes,
            usage: BufferUsages::INDEX,
        });
        self.quad_indices.insert(indices, (buffer, quads));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{STREAM_CUSTOM, STREAM_PACKED};
    use quasar_math::{IVec3, Vec3};
    use quasar_voxel::{GridId, Layer};
    use quasar_voxel_view::DrawKey;

    fn record(stream: u8, page: u32, first: u32, count: u32) -> DrawRecord {
        DrawRecord {
            key: DrawKey {
                grid: GridId(1),
                chunk: IVec3::ZERO,
                level: 0,
                layer: Layer::Opaque,
                variant: 0,
                stream,
                facing: None,
            },
            page,
            first,
            count,
            base_vertex: 9,
            min: Vec3::ZERO,
            max: Vec3::ONE,
            instance: 5,
            first_cluster: 0,
            clusters: 1,
        }
    }

    #[test]
    fn only_neighbours_with_the_same_state_share_a_run() {
        let a = record(STREAM_CUSTOM, 0, 0, 1);
        let other_page = record(STREAM_CUSTOM, 1, 0, 1);
        let other_stream = record(STREAM_PACKED, 1, 0, 1);
        let draws = [
            (0, &a),
            (0, &a),
            (1, &a),
            (0, &a),
            (0, &other_page),
            (0, &other_stream),
            (0, &other_stream),
        ];
        let runs = Runs::new(draws);
        let ranges: Vec<_> = runs.runs.iter().map(|r| r.draws.clone()).collect();
        assert_eq!(ranges, [0..2, 2..3, 3..4, 4..5, 5..7]);
        assert_eq!(runs.args.len(), draws.len());
    }

    #[test]
    fn loose_draws_gather_by_page_between_the_others() {
        let on = |page, first| record(STREAM_CUSTOM, page, first, 1);
        let mut runs = Runs::default();
        runs.push(0, &on(1, 0));
        for (class, page, first) in [(7, 1, 1), (7, 0, 2), (6, 1, 3), (7, 1, 4), (7, 0, 5)] {
            runs.push_loose(class, 0, &on(page, first));
        }
        runs.push(0, &on(0, 6));
        runs.push_loose(7, 0, &on(1, 7));
        runs.settle();
        runs.push_loose(7, 0, &on(0, 8));
        runs.settle();
        let firsts: Vec<_> = runs.args.iter().map(|a| a.base_vertex / 4).collect();
        assert_eq!(firsts, [0, 3, 2, 5, 1, 4, 6, 7, 8]);
        let pages: Vec<_> = runs.runs.iter().map(|r| (r.page, r.draws.len())).collect();
        assert_eq!(pages, [(1, 2), (0, 2), (1, 2), (0, 1), (1, 1), (0, 1)]);
    }

    #[test]
    fn records_that_follow_each_other_are_one_draw() {
        let on = |stream, first, count| record(stream, 0, first, count);
        let mut other_chunk = on(STREAM_PACKED, 9, 1);
        other_chunk.instance += 1;
        let records = [
            on(STREAM_PACKED, 0, 2),
            on(STREAM_PACKED, 2, 3),
            on(STREAM_PACKED, 5, 1),
            // One is missing in between, and the next ones are out of order.
            on(STREAM_PACKED, 7, 2),
            on(STREAM_PACKED, 7, 2),
            other_chunk,
            on(STREAM_SMOOTH, 0, 6),
            on(STREAM_SMOOTH, 6, 3),
        ];
        let mut ordered = Runs::new(records.iter().map(|r| (0, r)));
        let mut loose = Runs::default();
        records.iter().for_each(|r| loose.push_loose(0, 0, r));
        loose.settle();
        for runs in [&mut ordered, &mut loose] {
            let draws: Vec<_> = runs.args.iter().map(|a| a.index_count).collect();
            assert_eq!(draws, [36, 12, 12, 6, 9]);
            assert_eq!((runs.records(), runs.most_quads), (8, 6));
            let mut stats = VoxelStats::default();
            runs.count(None, &mut stats);
            assert_eq!((stats.direct_draws, stats.joined_draws), (5, 3));
            assert_eq!(stats.triangles, 25);
        }
    }

    #[test]
    fn quad_indices_need_two_triangles_over_four_corners() {
        for good in [
            [0, 1, 2, 0, 2, 3],
            [2, 0, 1, 0, 2, 3],
            [0, 1, 3, 1, 2, 3],
            [0, 1, 2, 2, 1, 3],
        ] {
            assert_eq!(QuadIndices::new(good).map(QuadIndices::corners), Some(good));
        }
        for bad in [
            [0, 1, 2, 0, 1, 2],
            [0, 1, 1, 0, 2, 3],
            [0, 1, 2, 0, 2, 4],
            [0, 1, 2, 3, 3, 3],
        ] {
            assert_eq!(QuadIndices::new(bad), None);
        }
    }

    #[test]
    fn quads_draw_from_shared_indices_and_smooth_geometry_from_its_own() {
        let quads = draw_args(&record(STREAM_PACKED, 0, 10, 3));
        assert_eq!((quads.first_index, quads.index_count), (0, 18));
        assert_eq!((quads.base_vertex, quads.first_instance), (40, 5));
        let smooth = draw_args(&record(STREAM_SMOOTH, 0, 10, 3));
        assert_eq!((smooth.first_index, smooth.index_count), (10, 3));
        assert_eq!(smooth.base_vertex, 9);
    }
}
