//! Turns a pass's draws, in their final order, into as few GPU calls as
//! that order allows.
use crate::{STREAM_SMOOTH, VoxelRenderer, VoxelStats};
use quasar_frame::{Gpu, GraphicsResult, error};
use quasar_voxel_view::{DrawIndexedIndirect, DrawRecord};
use std::ops::Range;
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
    draws: Range<usize>,
    triangles: usize,
}

/// A draw that waits to be put next to others of its page: its class, stream
/// and page, and what to draw.
type Loose<P> = ((u32, u8, u32), P, DrawIndexedIndirect);

/// A pass's draws split into [`Run`]s. Only neighbours share a run, so the
/// order never changes, except for [loose](Self::push_loose) draws.
pub(crate) struct Runs<P> {
    pub runs: Vec<Run<P>>,
    /// How this pass splits its quads.
    pub quad_indices: QuadIndices,
    args: Vec<DrawIndexedIndirect>,
    loose: Vec<Loose<P>>,
    /// The arguments in a buffer of their own, see
    /// [`keep_args`](Self::keep_args).
    kept: Option<Buffer>,
}

impl<P> Default for Runs<P> {
    fn default() -> Self {
        Self {
            runs: Vec::new(),
            quad_indices: QuadIndices::default(),
            args: Vec::new(),
            loose: Vec::new(),
            kept: None,
        }
    }
}

impl<P> Runs<P> {
    pub fn clear(&mut self) {
        self.runs.clear();
        self.args.clear();
        self.loose.clear();
        self.kept = None;
    }

    pub fn draw_count(&self) -> usize {
        self.args.len()
    }

    fn arg_bytes(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(self.args.len() * ARGS_BYTES as usize);
        for a in &self.args {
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

impl<P: PartialEq> Runs<P> {
    pub fn new<'a>(draws: impl IntoIterator<Item = (P, &'a DrawRecord)>) -> Self {
        let mut runs = Self::default();
        for (program, record) in draws {
            runs.push(program, record);
        }
        runs
    }

    /// Adds the next draw of the pass.
    pub fn push(&mut self, program: P, r: &DrawRecord) {
        self.settle();
        self.add(program, r.key.stream, r.page, draw_args(r));
    }

    /// Adds a draw that may change places with the loose ones next to it.
    /// Classes stay in the order of their numbers, and draws of one class and
    /// page in the order they came. [`settle`](Self::settle) after the last.
    pub fn push_loose(&mut self, class: u32, program: P, r: &DrawRecord) {
        let place = (class, r.key.stream, r.page);
        self.loose.push((place, program, draw_args(r)));
    }

    /// Puts the loose draws in their final places. Nothing added later goes
    /// before them.
    pub fn settle(&mut self) {
        if self.loose.is_empty() {
            return;
        }
        let mut loose = std::mem::take(&mut self.loose);
        loose.sort_by_key(|(place, ..)| *place);
        for ((_, stream, page), program, args) in loose.drain(..) {
            self.add(program, stream, page, args);
        }
        // Its memory serves the next ones.
        self.loose = loose;
    }

    fn add(&mut self, program: P, stream: u8, page: u32, args: DrawIndexedIndirect) {
        let start = self.args.len();
        let triangles = args.index_count as usize / 3;
        self.args.push(args);
        match self.runs.last_mut() {
            Some(run) if run.program == program && (run.stream, run.page) == (stream, page) => {
                run.draws.end += 1;
                run.triangles += triangles;
            }
            _ => self.runs.push(Run {
                program,
                stream,
                page,
                draws: start..start + 1,
                triangles,
            }),
        }
    }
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
}

impl VoxelRenderer {
    /// Whether a run goes out as one indirect call (from two draws on).
    fn batches<P>(&self, run: &Run<P>) -> bool {
        self.indirect && run.draws.len() > 1
    }

    /// Copies the arguments of `runs`' indirect calls in `encoder`, before
    /// the pass that [records](Self::record_run) them, and makes sure the
    /// quad indices reach every draw.
    pub(crate) fn upload_runs<P>(
        &mut self,
        gpu: &Gpu,
        encoder: &mut CommandEncoder,
        runs: &Runs<P>,
    ) -> GraphicsResult<()> {
        self.grow_quad_indices(gpu, runs.quad_indices)?;
        if runs.kept.is_some() || !runs.runs.iter().any(|run| self.batches(run)) {
            return Ok(());
        }
        let bytes = runs.arg_bytes();
        Self::grow(
            gpu,
            &mut self.run_args,
            "voxel draw args",
            bytes.len() as u64,
            BufferUsages::INDIRECT,
        )?;
        if let Some(buffer) = &self.run_args {
            let mut uploads = quasar_frame::StagingBatch::new();
            uploads.write(buffer, 0, &bytes);
            uploads.encode(gpu, encoder, "voxel draw args");
        }
        Ok(())
    }

    /// Gives `runs` that come back frame after frame a buffer of their own,
    /// so that later passes have nothing left to upload. The buffer is filled
    /// when it is made: it holds its arguments even if the commands of the
    /// pass that made it are never submitted.
    pub(crate) fn keep_args<P>(&self, gpu: &Gpu, runs: &mut Runs<P>) {
        if runs.kept.is_some() || !runs.runs.iter().any(|run| self.batches(run)) {
            return;
        }
        let bytes = runs.arg_bytes();
        let size = bytes.len() as u64;
        // `upload_runs` reports what is too large.
        if size > gpu.device.limits().max_buffer_size {
            return;
        }
        let buffer = gpu.device.create_buffer(&BufferDescriptor {
            label: Some("kept voxel draw args"),
            size,
            usage: BufferUsages::INDIRECT,
            mapped_at_creation: true,
        });
        // Without it `upload_runs` goes on uploading them.
        let Ok(mut mapped) = buffer.slice(..).get_mapped_range_mut() else {
            return;
        };
        mapped.copy_from_slice(&bytes);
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

    /// Draws one of `runs`, whose arguments [`Self::upload_runs`] uploaded.
    pub(crate) fn record_run<P>(
        &self,
        recorder: &mut Recorder<'_, '_>,
        pipeline: &RenderPipeline,
        group: &BindGroup,
        runs: &Runs<P>,
        run: &Run<P>,
        stats: &mut VoxelStats,
    ) {
        let indices = self.index_buffer(run.stream, run.page, runs.quad_indices);
        recorder.state(pipeline, group, indices);
        let args = &runs.args[run.draws.clone()];
        match runs.kept.as_ref().or(self.run_args.as_ref()) {
            Some(buffer) if self.batches(run) => {
                let offset = run.draws.start as u64 * ARGS_BYTES;
                let count = args.len() as u32;
                recorder
                    .pass
                    .multi_draw_indexed_indirect(buffer, offset, count);
                stats.indirect_batches += 1;
                stats.batched_draws += args.len();
            }
            _ => {
                for a in args {
                    recorder.pass.draw_indexed(
                        a.first_index..a.first_index + a.index_count,
                        a.base_vertex,
                        a.first_instance..a.first_instance + 1,
                    );
                }
                stats.direct_draws += args.len();
            }
        }
        stats.triangles += run.triangles;
    }

    /// The indices a stream's draws read: the page itself for smooth
    /// geometry, the shared quad indices for everything else.
    pub(crate) fn index_buffer(&self, stream: u8, page: u32, quads: QuadIndices) -> &Buffer {
        if stream == STREAM_SMOOTH {
            &self.streams[STREAM_SMOOTH as usize].buffers[page as usize]
        } else {
            &self.quad_indices[&quads].0
        }
    }

    /// Makes the shared quad indices cover the largest draw uploaded.
    fn grow_quad_indices(&mut self, gpu: &Gpu, indices: QuadIndices) -> GraphicsResult<()> {
        const QUAD_BYTES: u64 = 6 * 4;
        let needed = self.most_quads.max(1);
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
        let buffer = gpu.device.create_buffer(&BufferDescriptor {
            label: Some("voxel quad indices"),
            size: bytes.len() as u64,
            usage: BufferUsages::INDEX | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        gpu.queue.write_buffer(&buffer, 0, &bytes);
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
