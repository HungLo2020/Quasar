//! The colour pass and the culling of its draws.
use crate::batch::{ARGS_BYTES, Recorder, Runs, draw_args};
use crate::frame::f32_bytes;
use crate::pipelines::{Extras, PassKind};
use crate::{
    ChunkKey, GBUFFER_FORMAT, PreparedVoxels, QuadIndices, STREAM_SMOOTH, VoxelCamera,
    VoxelPassOptions, VoxelPrograms, VoxelRenderer, VoxelShading, VoxelStats,
};
use quasar_frame::{Gpu, GraphicsResult, RenderTarget, StagingBatch, bind_entries, error};
use quasar_math::{Frustum, Mat4, Vec4};
use quasar_render_3d::{Lighting, ShadowBinding};
use quasar_voxel::{Face as VoxelFace, Layer};
use quasar_voxel_view::DrawRecord;
use std::collections::BTreeMap;
use vulkanic_gal::*;

/// Draw inputs of all layers, reused while geometry and filters are unchanged.
#[derive(Default)]
pub(crate) struct CullCache {
    version: u64,
    /// Per layer.
    records: [usize; 3],
    occlusion_culled: [usize; 3],
    /// (layer, stream, page, byte offset, count, triangles)
    indirect: Vec<(u8, u8, u32, u64, u32, usize)>,
    /// Records culled on the CPU each frame: (layer, record).
    cpu: Vec<(u8, DrawRecord)>,
    cull_count: u32,
}

/// Whether any face of a face-direction group can face a camera at the
/// origin of camera-relative space (`model`: the record's grid to camera
/// relative). Records facing any way always can.
pub(crate) fn faces_origin(model: &Mat4, r: &DrawRecord) -> bool {
    let Some(face) = r.key.facing else {
        return true;
    };
    let axis = model.col(face.axis()).truncate();
    let (normal, corner) = if face.is_positive() {
        (axis, r.min)
    } else {
        (-axis, r.max)
    };
    normal.dot(-model.transform_point3(corner)) > 0.0
}

/// Face-group code in a GPU cull record: 0 for any direction, else the
/// face index plus one.
fn facing_code(facing: Option<VoxelFace>) -> u32 {
    facing.map_or(0, |f| f.index() as u32 + 1)
}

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
        let frustum = Frustum::new(vp);
        let mut stats = VoxelStats {
            resorted_chunks: if options.translucent {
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
        // Record lists and GPU cull input only change when geometry or the
        // visibility filter does. They are kept for all layers, so a static
        // scene costs a plane upload and a dispatch per pass, whichever
        // layers each pass draws.
        let unlisted: Vec<usize> = layers
            .iter()
            .filter(|(_, l)| listed.is_none() || *l != Layer::Translucent)
            .map(|(i, _)| usize::from(*i))
            .collect();
        let fresh = matches!(&self.cull_cache, Some(c) if c.version == self.draw_version);
        // A pass of listed chunks alone needs no lists.
        let upload_records = (!fresh && !unlisted.is_empty()).then(|| self.list_draws());
        let cache = self.cull_cache.take().unwrap_or_default();
        for &layer in &unlisted {
            stats.records += cache.records[layer];
            stats.occlusion_culled += cache.occlusion_culled[layer];
        }
        let is_drawn = |layer: u8| unlisted.contains(&usize::from(layer));
        let indirect: Vec<_> = cache.indirect.iter().filter(|i| is_drawn(i.0)).collect();
        let cull_count = cache.cull_count;
        let models = self.grid_matrices(origin);
        // Layers whose face groups are skipped when they cannot face the
        // camera: those that cull back faces (the cutout layer is
        // double-sided).
        let facing_mask: u32 = if options.face_groups { 0b101 } else { 0 };
        let direct = self.direct_draws(
            &frustum,
            &models,
            &layers,
            listed.map(|keys| &keys[..]),
            &cache.cpu,
            facing_mask,
            &mut stats,
        );
        let runs = Runs::new(direct.iter().map(|(layer, r)| (*layer, r)));
        let quads = QuadIndices::default();
        let args = self.upload_runs(gpu, &mut uploads, &runs, quads)?;
        // The lists are uploaded when they are made, also for later passes.
        if cull_count > 0 && (upload_records.is_some() || !indirect.is_empty()) {
            let records = upload_records.as_deref();
            self.upload_cull(
                gpu,
                &mut uploads,
                &frustum,
                cull_count,
                facing_mask,
                records,
            )?;
            stats.upload_bytes += self.encode_pass_uploads(&mut uploads, &mut encoder);
            self.record_cull(gpu, &mut encoder, cull_count);
        }
        stats.upload_bytes += self.encode_pass_uploads(&mut uploads, &mut encoder);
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
        let mut groups: Vec<(u8, u32, BindGroup)> = Vec::new();
        let needed: Vec<(u8, u32)> = indirect
            .iter()
            .map(|(_, s, p, _, _, _)| (*s, *p))
            .chain(runs.runs.iter().map(|run| (run.stream, run.page)))
            .collect();
        for (stream, page) in needed {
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
                for (l, stream, page, offset, count, triangles) in &indirect {
                    if *l != layer_index {
                        continue;
                    }
                    recorder.state(
                        &self.pipelines[&(*stream, kind)],
                        group_of(*stream, *page),
                        self.index_buffer(*stream, *page, quads),
                    );
                    recorder.pass.multi_draw_indexed_indirect(
                        self.cull_args.as_ref().unwrap(),
                        *offset,
                        *count,
                    );
                    stats.indirect_batches += 1;
                    stats.triangles += triangles;
                }
                for run in runs.runs.iter().filter(|run| run.program == layer_index) {
                    let pipeline = &self.pipelines[&(run.stream, kind)];
                    let group = group_of(run.stream, run.page);
                    let indices = self.index_buffer(run.stream, run.page, quads);
                    recorder.state(pipeline, group, indices);
                    recorder.run(&runs, run, args.as_ref());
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
    /// CPU does, keeps them in the cache, and returns the GPU's input.
    fn list_draws(&mut self) -> Vec<u8> {
        let mut cache = CullCache {
            version: self.draw_version,
            ..CullCache::default()
        };
        let mut cull_bytes: Vec<u8> = Vec::new();
        let filters = &self.visible_filters;
        let mut grouped: BTreeMap<(u8, u8, u32), Vec<DrawRecord>> = BTreeMap::new();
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
                grouped
                    .entry((layer_index, r.key.stream, r.page))
                    .or_default()
                    .push(*r);
            } else {
                cache.cpu.push((layer_index, *r));
            }
        }
        for ((layer_index, stream, page), group) in grouped {
            let start = cache.cull_count;
            let mut triangles = 0;
            for r in &group {
                let grid = self.instance_grid(r.instance);
                let args = draw_args(r);
                let values: [u32; 12] = [
                    r.min.x.to_bits(),
                    r.min.y.to_bits(),
                    r.min.z.to_bits(),
                    facing_code(r.key.facing),
                    r.max.x.to_bits(),
                    r.max.y.to_bits(),
                    r.max.z.to_bits(),
                    u32::from(layer_index),
                    args.base_vertex as u32,
                    args.index_count,
                    r.instance,
                    grid,
                ];
                cull_bytes.extend(values.iter().flat_map(|v| v.to_ne_bytes()));
                triangles += r.count as usize * 2;
                cache.cull_count += 1;
            }
            cache.indirect.push((
                layer_index,
                stream,
                page,
                u64::from(start) * ARGS_BYTES,
                cache.cull_count - start,
                triangles,
            ));
        }
        self.cull_cache = Some(cache);
        cull_bytes
    }

    /// The draws that the CPU culls and issues, each with its layer, in the
    /// order they are drawn.
    #[allow(clippy::too_many_arguments)]
    fn direct_draws(
        &self,
        frustum: &Frustum,
        models: &[Mat4],
        layers: &[(u8, Layer)],
        listed: Option<&[ChunkKey]>,
        cpu: &[(u8, DrawRecord)],
        facing_mask: u32,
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
                    if frustum.sees_box_in(model, r.min, r.max) {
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
                if !frustum.sees_box_in(model, r.min, r.max) {
                    stats.cpu_culled += 1;
                } else if facing_mask & (1 << layer_index) != 0 && !faces_origin(model, r) {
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

    /// Uploads what the compute pass that culls reads.
    fn upload_cull(
        &mut self,
        gpu: &Gpu,
        uploads: &mut StagingBatch,
        frustum: &Frustum,
        cull_count: u32,
        facing_mask: u32,
        records: Option<&[u8]>,
    ) -> GraphicsResult<()> {
        if let Some(cull_bytes) = records {
            let grew_records = Self::grow(
                gpu,
                &mut self.cull_records,
                "voxel cull records",
                cull_bytes.len() as u64,
                BufferUsages::STORAGE,
            )?;
            let grew_args = Self::grow(
                gpu,
                &mut self.cull_args,
                "voxel indirect args",
                u64::from(cull_count) * ARGS_BYTES,
                BufferUsages::STORAGE | BufferUsages::INDIRECT,
            )?;
            if grew_records || grew_args {
                self.resources_generation += 1;
            }
            if let Some(buffer) = &self.cull_records {
                uploads.write(buffer, 0, cull_bytes);
            }
        }
        let mut plane_bytes = f32_bytes(frustum.planes().iter().flat_map(Vec4::to_array));
        plane_bytes.extend(
            [cull_count, 6, facing_mask, 0]
                .iter()
                .flat_map(|v| v.to_ne_bytes()),
        );
        debug_assert_eq!(plane_bytes.len(), 112);
        uploads.write(&self.cull_planes, 0, &plane_bytes);
        Ok(())
    }

    /// Culls on the GPU.
    fn record_cull(&mut self, gpu: &Gpu, encoder: &mut CommandEncoder, cull_count: u32) {
        if self
            .views
            .now()
            .cull_group
            .as_ref()
            .is_none_or(|(generation, _)| *generation != self.resources_generation)
        {
            let group = gpu.device.create_bind_group(&BindGroupDescriptor {
                label: Some("voxel cull"),
                layout: &self.cull_layout,
                entries: &bind_entries([
                    (0, self.cull_records.as_ref().unwrap().as_entire_binding()),
                    (1, self.views.now().grids.binding()),
                    (2, self.cull_planes.as_entire_binding()),
                    (3, self.cull_args.as_ref().unwrap().as_entire_binding()),
                ]),
            });
            self.views.now_mut().cull_group = Some((self.resources_generation, group));
        }
        let group = self
            .views
            .now()
            .cull_group
            .as_ref()
            .map(|(_, g)| g.clone())
            .expect("cull group");
        let mut pass = encoder.begin_compute_pass(&ComputePassDescriptor {
            label: Some("voxel cull"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&self.cull_pipeline);
        pass.set_bind_group(0, &group, &[]);
        pass.dispatch_workgroups(cull_count.div_ceil(64), 1, 1);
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
