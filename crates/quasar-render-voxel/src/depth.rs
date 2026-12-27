//! The depth-only pass, for shadow maps.
use crate::batch::{Recorder, Runs};
use crate::pipelines::PassKind;
use crate::{PreparedVoxels, QuadIndices, VoxelRenderer, VoxelShading, VoxelStats};
use quasar_frame::{Gpu, GraphicsResult, StagingBatch};
use quasar_math::{DMat4, DVec3, Frustum};
use quasar_voxel::Layer;
use vulkanic_gal::*;

impl VoxelRenderer {
    /// Depth-only pass of opaque and cutout geometry into `depth` (e.g. a
    /// render-3d [`quasar_render_3d::ShadowTarget::layer_view`]), with a world-space
    /// light `view_projection` and the frame's camera `origin`. It doesn't
    /// look at textures: cutout faces cast the shadow of the whole face.
    pub fn prepare_depth(
        &mut self,
        gpu: &Gpu,
        depth: &TextureView,
        view_projection: DMat4,
        origin: DVec3,
        clear: bool,
    ) -> GraphicsResult<PreparedVoxels> {
        self.prepare_with(gpu, |this| {
            this.prepare_depth_inner(gpu, depth, view_projection, origin, clear)
        })
    }

    fn prepare_depth_inner(
        &mut self,
        gpu: &Gpu,
        depth: &TextureView,
        view_projection: DMat4,
        origin: DVec3,
        clear: bool,
    ) -> GraphicsResult<PreparedVoxels> {
        let in_use = self.start_pass();
        let vp = (view_projection * DMat4::from_translation(origin)).as_mat4();
        let frustum = Frustum::new(vp);
        let mut encoder = gpu.encoder("voxel depth");
        let mut uploads = StagingBatch::new(gpu);
        self.write_frame(
            gpu,
            &mut uploads,
            origin,
            vp,
            None,
            &VoxelShading::default(),
        )?;
        let mut stats = VoxelStats::default();
        let mut visible = Vec::new();
        let models = self.grid_matrices(origin);
        for r in self.draws.records() {
            if r.key.layer == Layer::Translucent {
                continue;
            }
            let grid = self.instance_grid(r.instance);
            let look = self.grid_slots[grid as usize].and_then(|s| s.look);
            if look.is_some_and(|l| !l.casts_shadows) {
                continue;
            }
            stats.records += 1;
            if frustum.sees_box_in(&models[grid as usize], r.min, r.max) {
                visible.push(*r);
            } else {
                stats.cpu_culled += 1;
            }
        }
        for &stream in self.streams_in_use() {
            stats.pipelines_created += self.pipeline(gpu, stream, PassKind::Depth)?;
        }
        let runs = Runs::new(visible.iter().map(|r| ((), r)));
        let quads = QuadIndices::default();
        self.grow_quad_indices(gpu, quads, &runs)?;
        let args = self.upload_runs(gpu, &mut uploads, &runs)?;
        stats.upload_bytes = self.encode_pass_uploads(&mut uploads, &mut encoder);
        runs.count(args.as_ref(), &mut stats);
        let groups = self.run_groups(gpu, &runs);
        {
            let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                label: Some("voxel depth"),
                color_attachments: &[],
                depth_stencil_attachment: Some(RenderPassDepthStencilAttachment {
                    view: depth,
                    depth_ops: Some(Operations {
                        load: if clear {
                            LoadOp::Clear(1.0)
                        } else {
                            LoadOp::Load
                        },
                        store: StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            let mut recorder = Recorder::new(&mut pass);
            for (run, group) in runs.runs.iter().zip(&groups) {
                let pipeline = &self.pipelines[&(run.stream, PassKind::Depth)];
                let indices = self.index_buffer(run.stream, run.page, quads);
                recorder.state(pipeline, group, indices);
                recorder.run(&runs, run, args.as_ref());
            }
        }
        encoder.on_submitted_work_done(move || drop(in_use));
        Ok(PreparedVoxels {
            commands: encoder.finish(),
            stats,
            submission: self.frame,
        })
    }
}
