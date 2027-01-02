//! The colour pass and the culling of its draws.
use crate::batch::{Recorder, Runs};
use crate::cull::{Culls, Sight};
use crate::facing::faces;
use crate::pipelines::{Extras, PassKind};
use crate::{
    ChunkKey, GBUFFER_FORMAT, PreparedVoxels, QuadIndices, STREAM_SMOOTH, VoxelCamera,
    VoxelPassOptions, VoxelPrograms, VoxelRenderer, VoxelShading, VoxelStats,
};
use quasar_frame::{Gpu, GraphicsResult, RenderTarget, StagingBatch, error};
use quasar_math::Mat4;
use quasar_render_3d::{Lighting, ShadowBinding};
use quasar_voxel::Layer;
use quasar_voxel_view::DrawRecord;
use std::sync::Arc;
use vulkanic_gal::*;

/// Draw inputs of all layers, reused while geometry and filters are unchanged.
#[derive(Default)]
pub(crate) struct CullCache {
    version: u64,
    /// Per layer.
    records: [usize; 3],
    occlusion_culled: [usize; 3],
    /// What the GPU culls, by layer.
    listed: Arc<Runs<u8>>,
    /// Records culled on the CPU each frame: (layer, record).
    cpu: Vec<(u8, DrawRecord)>,
}

/// The layer that is double-sided. The others cull back faces.
const CUTOUT: u8 = 1;

impl VoxelRenderer {
    /// Records the colour pass (opaque, cutout, translucent, overlays) into
    /// one command buffer. Submit it after passes it must draw over, and call
    /// [`Self::retire`] with `submission` once that work is complete.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare(
        &mut self,
        gpu: &Gpu,
        target: &RenderTarget,
        camera: &VoxelCamera,
        lighting: Lighting<'_>,
        shadow: Option<&ShadowBinding>,
        shading: &VoxelShading,
        options: &VoxelPassOptions,
    ) -> GraphicsResult<PreparedVoxels> {
        self.prepare_with(gpu, |this| {
            this.prepare_inner(gpu, target, camera, lighting, shadow, shading, options)
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn prepare_inner(
        &mut self,
        gpu: &Gpu,
        target: &RenderTarget,
        camera: &VoxelCamera,
        lighting: Lighting<'_>,
        shadow: Option<&ShadowBinding>,
        shading: &VoxelShading,
        options: &VoxelPassOptions,
    ) -> GraphicsResult<PreparedVoxels> {
        if options.gbuffer.is_some() && options.programs.is_some() {
            return Err(error(
                "VoxelPassOptions: give the normal gbuffer or pack programs, not both",
            ));
        }
        let in_use = self.start_pass();
        let origin = camera.position;
        let vp = camera.relative_view_projection();
        if !vp.is_finite() {
            return Err(error("invalid voxel camera"));
        }
        let sight = Sight::new(camera, options.face_groups);
        let mut stats = VoxelStats {
            resorted_chunks: if options.translucent && options.sort_translucent {
                self.resort(camera.position, options.translucent_order.as_deref())
            } else {
                0
            },
            ..VoxelStats::default()
        };
        let depth = self.depth_view(gpu, target)?;
        let shadow_view = shadow.map(|s| s.texture_view().clone());
        let mut encoder = gpu.encoder("voxels");
        // Everything that the pass uploads, in one staging buffer.
        let mut uploads = StagingBatch::new(gpu);
        self.upload_orders(&mut uploads);
        self.write_frame(
            gpu,
            &mut uploads,
            origin,
            vp,
            Some((lighting, shadow)),
            shading,
        )?;
        let layers: Vec<(u8, Layer)> = [
            (0u8, Layer::Opaque, options.opaque),
            (1, Layer::Cutout, options.cutout),
            (2, Layer::Translucent, options.translucent),
        ]
        .into_iter()
        .filter(|(_, _, on)| *on)
        .map(|(i, l, _)| (i, l))
        .collect();
        let listed = options
            .translucent_order
            .as_ref()
            .filter(|_| options.translucent);
        // The lists only change when geometry or the visibility filter does.
        // They are kept for all layers, so a static scene costs a small upload
        // and a dispatch per pass, whichever layers each pass draws.
        let unlisted: Vec<usize> = layers
            .iter()
            .filter(|(_, l)| listed.is_none() || *l != Layer::Translucent)
            .map(|(i, _)| usize::from(*i))
            .collect();
        let fresh = matches!(&self.cull_cache, Some(c) if c.version == self.draw_version);
        // A pass of listed chunks alone needs no lists.
        if !fresh && !unlisted.is_empty() {
            self.list_draws();
        }
        let mut cache = self.cull_cache.take().unwrap_or_default();
        for &layer in &unlisted {
            stats.records += cache.records[layer];
            stats.occlusion_culled += cache.occlusion_culled[layer];
        }
        let models = self.grid_matrices(origin);
        let direct = self.direct_draws(
            &sight,
            &models,
            &layers,
            listed.map(|keys| &keys[..]),
            &cache.cpu,
            &mut stats,
        );
        let runs = Runs::new(direct.iter().map(|(layer, r)| (*layer, r)));
        let quads = QuadIndices::default();
        self.grow_quad_indices(gpu, quads, &runs)?;
        let args = self.upload_runs(gpu, &mut uploads, &runs)?;
        let is_drawn = |layer: u8| unlisted.contains(&usize::from(layer));
        let culls = cache.listed.runs.iter().any(|run| is_drawn(run.program));
        // What is left of them, with the arguments and what culls it.
        let culled = if culls {
            let culls_back = |layer| layer != CUTOUT;
            let listed = &mut cache.listed;
            let (runs, on_gpu) =
                self.cull(gpu, &mut uploads, listed, &sight, culls_back, &mut stats)?;
            self.grow_quad_indices(gpu, quads, &runs)?;
            Some(match on_gpu {
                Some((culling, args)) => (runs, Some(args), Some(culling)),
                None => {
                    self.grow_quad_indices(gpu, quads, &runs)?;
                    let args = self.upload_runs(gpu, &mut uploads, &runs)?;
                    (runs, args, None)
                }
            })
        } else {
            None
        };
        stats.upload_bytes += self.encode_pass_uploads(&mut uploads, &mut encoder);
        if let Some((_, _, Some(culling))) = &culled {
            self.culler.record(&mut encoder, culling);
        }
        // They come first, then what the CPU put in order.
        let culled = culled
            .as_ref()
            .map(|(runs, args, _)| (&**runs, args.as_ref()));
        let lists: Vec<_> = culled.into_iter().chain([(&runs, args.as_ref())]).collect();
        let (extras, layer_programs) = match &options.programs {
            Some(programs) => self.layer_programs(gpu, programs)?,
            None => Default::default(),
        };
        let kind_for = |layer: u8| PassKind::Color {
            format: target.format,
            layer,
            gbuffer: options.gbuffer.is_some(),
            program: layer_programs.get(usize::from(layer)).copied().flatten(),
            extras,
        };
        for &(layer_index, _) in &layers {
            for &stream in self.streams_in_use() {
                stats.pipelines_created += self.pipeline(gpu, stream, kind_for(layer_index))?;
            }
        }
        runs.count(args.as_ref(), &mut stats);
        if let Some((runs, ..)) = &culled {
            for run in runs.runs.iter().filter(|run| is_drawn(run.program)) {
                stats.indirect_batches += 1;
                stats.triangles += run.triangles;
            }
        }
        let mut groups: Vec<(u8, u32, BindGroup)> = Vec::new();
        let drawn = lists.iter().flat_map(|(runs, _)| &runs.runs);
        for (stream, page) in drawn.map(|run| (run.stream, run.page)) {
            if !groups.iter().any(|(s, p, _)| *s == stream && *p == page) {
                let group = self.group(gpu, stream, page, shadow_view.as_ref());
                groups.push((stream, page, group));
            }
        }
        let gbuffer = options.gbuffer.is_some();
        let overlay_extras = if gbuffer {
            let mut normals: Extras = [None; 7];
            normals[0] = Some(GBUFFER_FORMAT);
            normals
        } else {
            extras
        };
        if !options.overlays.is_empty() {
            stats.pipelines_created += self.overlay_pipeline(gpu, target.format, overlay_extras)?;
        }
        let overlay =
            self.overlay_resources(gpu, &mut encoder, &options.overlays, shadow_view.as_ref())?;
        {
            let extra_attachment = |view| {
                Some(RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: Operations {
                        load: if options.clear_color.is_some() {
                            LoadOp::Clear(Color::TRANSPARENT)
                        } else {
                            LoadOp::Load
                        },
                        store: StoreOp::Store,
                    },
                })
            };
            let mut colors = vec![Some(RenderPassColorAttachment {
                view: &target.color,
                depth_slice: None,
                resolve_target: None,
                ops: Operations {
                    load: match options.clear_color {
                        Some(c) => LoadOp::Clear(Color {
                            r: c[0] as f64,
                            g: c[1] as f64,
                            b: c[2] as f64,
                            a: c[3] as f64,
                        }),
                        None => LoadOp::Load,
                    },
                    store: StoreOp::Store,
                },
            })];
            colors.extend(options.gbuffer.iter().map(extra_attachment));
            if let Some(programs) = &options.programs {
                colors.extend(
                    programs
                        .outputs
                        .iter()
                        .map(|(view, _)| extra_attachment(view)),
                );
            }
            let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                label: Some("voxels"),
                color_attachments: &colors,
                depth_stencil_attachment: Some(RenderPassDepthStencilAttachment {
                    view: &depth,
                    depth_ops: Some(Operations {
                        load: if options.clear_depth {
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
            let group_of = |stream: u8, page: u32| {
                &groups
                    .iter()
                    .find(|(s, p, _)| *s == stream && *p == page)
                    .unwrap()
                    .2
            };
            let mut recorder = Recorder::new(&mut pass);
            for &(layer_index, _) in &layers {
                let kind = kind_for(layer_index);
                for (runs, args) in &lists {
                    for run in runs.runs.iter().filter(|run| run.program == layer_index) {
                        let pipeline = &self.pipelines[&(run.stream, kind)];
                        let group = group_of(run.stream, run.page);
                        let indices = self.index_buffer(run.stream, run.page, quads);
                        recorder.state(pipeline, group, indices);
                        recorder.run(runs, run, *args);
                    }
                }
            }
            if let Some((group0, overlay_group, boxes)) = &overlay {
                pass.set_pipeline(&self.overlay_pipelines[&(target.format, overlay_extras)]);
                pass.set_bind_group(0, group0, &[]);
                pass.set_bind_group(1, overlay_group, &[]);
                pass.draw(0..boxes * 24, 0..1);
            }
        }
        self.cull_cache = Some(cache);
        encoder.on_submitted_work_done(move || drop(in_use));
        Ok(PreparedVoxels {
            commands: encoder.finish(),
            stats,
            submission: self.frame,
        })
    }

    /// Sorts the records of all layers into those the GPU culls and those the
    /// CPU does, and keeps them in the cache.
    fn list_draws(&mut self) {
        let mut cache = CullCache {
            version: self.draw_version,
            ..CullCache::default()
        };
        let mut listed = Runs::culled(Some(Culls {
            on_gpu: true,
            // Chunks are small here, and there can be thousands.
            parts: 1,
        }));
        let filters = &self.visible_filters;
        for r in self.draws.records() {
            let layer_index = match r.key.layer {
                Layer::Opaque => 0u8,
                Layer::Cutout => 1,
                Layer::Translucent => 2,
                Layer::Custom(_) => continue,
            };
            if !filters
                .get(&r.key.grid)
                .is_none_or(|set| set.contains(&r.key.chunk))
            {
                cache.occlusion_culled[usize::from(layer_index)] += 1;
                continue;
            }
            cache.records[usize::from(layer_index)] += 1;
            if self.gpu_cull && layer_index < 2 && r.key.stream != STREAM_SMOOTH {
                listed.push_loose(u32::from(layer_index), layer_index, r);
            } else {
                cache.cpu.push((layer_index, *r));
            }
        }
        listed.settle();
        cache.listed = Arc::new(listed);
        self.cull_cache = Some(cache);
    }

    /// The draws that the CPU culls and issues, each with its layer, in the
    /// order they are drawn.
    #[allow(clippy::too_many_arguments)]
    fn direct_draws(
        &self,
        sight: &Sight,
        models: &[Mat4],
        layers: &[(u8, Layer)],
        listed: Option<&[ChunkKey]>,
        cpu: &[(u8, DrawRecord)],
        stats: &mut VoxelStats,
    ) -> Vec<(u8, DrawRecord)> {
        let mut direct: Vec<(u8, DrawRecord)> = Vec::new();
        for &(layer_index, layer) in layers {
            if let Some(keys) = listed.filter(|_| layer == Layer::Translucent) {
                let records = keys.iter().filter_map(|key| self.chunks.get(key));
                for r in records
                    .flat_map(|c| &c.records)
                    .filter(|r| r.key.layer == layer)
                {
                    let model = &models[self.instance_grid(r.instance) as usize];
                    stats.records += 1;
                    if sight.frustum.sees_box_in(model, r.min, r.max) {
                        direct.push((layer_index, *r));
                    } else {
                        stats.cpu_culled += 1;
                    }
                }
                continue;
            }
            let mut visible: Vec<DrawRecord> = Vec::new();
            for (l, r) in cpu {
                if *l != layer_index {
                    continue;
                }
                let model = &models[self.instance_grid(r.instance) as usize];
                if !sight.frustum.sees_box_in(model, r.min, r.max) {
                    stats.cpu_culled += 1;
                } else if sight.skips_facing
                    && layer != Layer::Cutout
                    && !faces(model, sight.eye, r)
                {
                    stats.facing_culled += 1;
                } else {
                    visible.push(*r);
                }
            }
            if layer == Layer::Translucent {
                let mut keyed: Vec<(f32, DrawRecord)> = visible
                    .into_iter()
                    .map(|r| {
                        let model = &models[self.instance_grid(r.instance) as usize];
                        (
                            model
                                .transform_point3((r.min + r.max) * 0.5)
                                .length_squared(),
                            r,
                        )
                    })
                    .collect();
                keyed.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.key.cmp(&b.1.key)));
                visible = keyed.into_iter().map(|(_, r)| r).collect();
            }
            direct.extend(visible.into_iter().map(|r| (layer_index, r)));
        }
        direct
    }

    pub(crate) fn forget_layer_programs(&mut self) {
        self.program_modules.clear();
        self.pipelines.retain(|(_, kind), _| {
            !matches!(
                kind,
                PassKind::Color {
                    program: Some(_),
                    ..
                }
            )
        });
    }

    /// The formats of a pack's extra outputs, and the shader of each layer
    /// that it replaces.
    fn layer_programs(
        &mut self,
        gpu: &Gpu,
        programs: &VoxelPrograms,
    ) -> GraphicsResult<(Extras, [Option<u64>; 3])> {
        let mut extras: Extras = [None; 7];
        let mut layer_programs = [None; 3];
        if programs.outputs.len() > extras.len() {
            return Err(error("VoxelPrograms: at most 7 outputs"));
        }
        for (slot, (_, format)) in extras.iter_mut().zip(&programs.outputs) {
            *slot = Some(*format);
        }
        // Shaders reloaded while a game runs must not pile up. This makes
        // room before the first one: all of this pass's stay.
        if self.program_modules.len() + programs.layers.len() > 64 {
            self.forget_layer_programs();
        }
        for (layer, source) in programs.layers.iter().enumerate() {
            if let Some(source) = source {
                layer_programs[layer] = Some(self.program_module(gpu, source)?);
            }
        }
        Ok((extras, layer_programs))
    }
}
