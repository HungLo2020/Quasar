//! Using a loaded pipeline: options, the scene to draw into, and each frame.
use super::compile::{FIRST_BINDING, INPUTS_BYTES, vec4_bytes};
use super::desc::{format, option_constants};
use super::*;
use crate::{FeatureContext, FeatureOutput, FeatureStats};
use quasar_frame::{Gpu, GpuSteps, GraphicsResult, RenderTarget, error, texture_2d};
use quasar_math::{DMat4, DVec3, Mat4};

impl DataPipeline {
    pub fn desc(&self) -> &PipelineDesc {
        &self.desc
    }

    /// Pass names in order.
    pub fn pass_names(&self) -> Vec<&str> {
        self.passes.iter().map(|p| p.desc.name.as_str()).collect()
    }

    /// Names of the passes that run with the current options.
    pub fn enabled_passes(&self) -> Vec<&str> {
        self.passes
            .iter()
            .filter(|p| self.pass_enabled(p))
            .map(|p| p.desc.name.as_str())
            .collect()
    }

    fn pass_enabled(&self, pass: &Pass) -> bool {
        pass.condition
            .as_ref()
            .is_none_or(|c| self.option(&c.option).is_some_and(|value| c.holds(value)))
    }

    /// An option's current value.
    pub fn option(&self, name: &str) -> Option<OptionValue> {
        self.desc
            .options
            .iter()
            .find(|o| o.name == name)
            .map(|o| o.value)
    }

    /// Sets an option (same kind as its default: switch or number). Passes
    /// are recompiled with the new constant on the next run; geometry
    /// programs see it from the next [`geometry_program`](Self::geometry_program).
    pub fn set_option(&mut self, name: &str, value: OptionValue) -> GraphicsResult<()> {
        let option = self
            .desc
            .options
            .iter_mut()
            .find(|o| o.name == name)
            .ok_or_else(|| error(format!("no pipeline option {name}")))?;
        let same_kind = matches!(
            (option.value, value),
            (OptionValue::Bool(_), OptionValue::Bool(_))
                | (OptionValue::Number(_), OptionValue::Number(_))
        );
        if !same_kind || !value.number().is_finite() {
            return Err(error(format!("option {name}: wrong kind of value")));
        }
        if option.value != value {
            option.value = value;
            self.options_dirty = true;
        }
        Ok(())
    }

    /// Replaces a parameter buffer's values (same length).
    pub fn set_buffer(&mut self, gpu: &Gpu, name: &str, values: &[f32]) -> GraphicsResult<()> {
        let desc = self
            .desc
            .buffers
            .iter_mut()
            .find(|b| b.name == name)
            .ok_or_else(|| error(format!("no pipeline buffer {name}")))?;
        if desc.values.len() != values.len() {
            return Err(error(format!(
                "buffer {name} holds {} values, not {}",
                desc.values.len(),
                values.len()
            )));
        }
        desc.values = values.to_vec();
        gpu.queue
            .write_buffer(&self.buffers[name], 0, &vec4_bytes(values));
        Ok(())
    }

    /// The target to draw the scene into, sized like the frame (`format` is
    /// the frame's; the scene uses it unless the pipeline names one). Its
    /// depth is sampleable by passes.
    pub fn scene_target(
        &mut self,
        gpu: &Gpu,
        width: u32,
        height: u32,
        frame_format: TextureFormat,
    ) -> GraphicsResult<RenderTarget> {
        let color_format = match &self.desc.scene_format {
            Some(f) => format(f)?,
            None => frame_format,
        };
        if let Some(s) = &self.scene
            && (s.width, s.height, s.format) == (width, height, color_format)
        {
            return Ok(s.target.clone());
        }
        let color = texture_2d(
            &gpu.device,
            "pipeline scene",
            width,
            height,
            color_format,
            // Water copies what is behind it.
            TextureUsages::RENDER_ATTACHMENT
                | TextureUsages::TEXTURE_BINDING
                | TextureUsages::COPY_SRC,
        )?;
        let depth = texture_2d(
            &gpu.device,
            "pipeline scene depth",
            width,
            height,
            TextureFormat::Depth32Float,
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
        )?;
        let target = RenderTarget {
            color: color.create_view(&Default::default()),
            depth: Some(depth.create_view(&Default::default())),
            format: color_format,
            width,
            height,
        };
        let mut gbuffers = Vec::new();
        for g in &self.desc.gbuffers {
            gbuffers.push(
                texture_2d(
                    &gpu.device,
                    &g.name,
                    width,
                    height,
                    format(&g.format)?,
                    TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
                )?
                .create_view(&Default::default()),
            );
        }
        self.scene = Some(Scene {
            width,
            height,
            format: color_format,
            target: target.clone(),
            gbuffers,
        });
        Ok(target)
    }

    /// A G-buffer of the scene target (after
    /// [`scene_target`](Self::scene_target)) and its format, for the
    /// renderer to write beside colour and clear with it.
    pub fn gbuffer(&self, name: &str) -> Option<(TextureView, TextureFormat)> {
        let index = self.desc.gbuffers.iter().position(|g| g.name == name)?;
        let view = self.scene.as_ref()?.gbuffers.get(index)?.clone();
        Some((view, format(&self.desc.gbuffers[index].format).ok()?))
    }

    /// The pack's program for a draw kind (after
    /// [`scene_target`](Self::scene_target), which makes the G-buffers it
    /// writes), or `None` when the pack has none and the renderer uses its
    /// own shading.
    pub fn geometry_program(&self, kind: &str) -> Option<GeometryProgram> {
        let desc = self.desc.programs.iter().find(|p| p.kind == kind)?;
        let source = self.programs.get(kind)?;
        let outputs = desc
            .outputs
            .iter()
            .map(|name| {
                let (view, format) = self.gbuffer(name)?;
                Some((name.clone(), view, format))
            })
            .collect::<Option<Vec<_>>>()?;
        Some(GeometryProgram {
            kind: kind.to_owned(),
            source: format!("{}{source}", option_constants(&self.desc.options)),
            outputs,
        })
    }

    /// The draw kinds the pack has programs for.
    pub fn program_kinds(&self) -> Vec<&str> {
        self.programs.keys().map(String::as_str).collect()
    }

    /// Makes sure a target's copies exist at the right size.
    fn ensure_target(
        &mut self,
        gpu: &Gpu,
        index: usize,
        width: u32,
        height: u32,
    ) -> GraphicsResult<()> {
        let t = &mut self.targets[index];
        let (w, h) = match t.desc.size {
            Some([w, h]) => (w, h),
            None => (
                ((width as f32 * t.desc.scale).round() as u32).max(1),
                ((height as f32 * t.desc.scale).round() as u32).max(1),
            ),
        };
        if t.copies
            .as_ref()
            .is_some_and(|(cw, ch, _)| (*cw, *ch) == (w, h))
        {
            return Ok(());
        }
        let limit = gpu.device.limits().max_texture_dimension_2d;
        if w > limit || h > limit {
            return Err(error(format!(
                "target {}: larger than the device allows",
                t.desc.name
            )));
        }
        let levels = if t.desc.mipmaps {
            32 - w.max(h).leading_zeros()
        } else {
            1
        };
        let mut usage = TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING;
        if t.storage {
            usage |= TextureUsages::STORAGE_BINDING;
        }
        let count = if t.desc.ping_pong { 2 } else { 1 };
        let copy = |_| {
            let texture = gpu.device.create_texture(&TextureDescriptor {
                label: Some(&t.desc.name),
                size: Extent3d {
                    width: w,
                    height: h,
                    depth_or_array_layers: 1,
                },
                mip_level_count: levels,
                sample_count: 1,
                dimension: TextureDimension::D2,
                format: t.format,
                usage,
                view_formats: &[],
            });
            let level = |level| {
                texture.create_view(&TextureViewDescriptor {
                    base_mip_level: level,
                    mip_level_count: Some(1),
                    ..Default::default()
                })
            };
            Copy {
                view: texture.create_view(&Default::default()),
                levels: (0..levels).map(level).collect(),
            }
        };
        let copies = quasar_frame::validation_scope(gpu, || (0..count).map(copy).collect())
            .map_err(|e| error(format!("target {}: {e}", t.desc.name)))?;
        t.copies = Some((w, h, copies));
        t.current = 0;
        Ok(())
    }

    fn target_index(&self, name: &str) -> usize {
        self.targets
            .iter()
            .position(|t| t.desc.name == name)
            .expect("validated target")
    }

    /// The copy a pass reads.
    fn read_view(&self, index: usize) -> TextureView {
        let t = &self.targets[index];
        t.copies.as_ref().expect("allocated").2[t.current]
            .view
            .clone()
    }

    /// The copy a pass writes (the other one for ping-pong).
    fn write_copy(&self, index: usize) -> usize {
        let t = &self.targets[index];
        if t.desc.ping_pong { 1 - t.current } else { 0 }
    }

    fn build_mips(&mut self, gpu: &Gpu, encoder: &mut CommandEncoder, index: usize) {
        let t = &self.targets[index];
        let copy = &t.copies.as_ref().expect("allocated").2[t.current];
        self.mips.build(gpu, encoder, t.format, &copy.levels);
    }

    fn write_inputs(&mut self, gpu: &Gpu, width: u32, height: u32) -> GraphicsResult<()> {
        let shadow = match self.desc.shadow.clone() {
            Some(desc) => {
                let world = self.world_shadow_view_projection(&desc);
                let camera = DVec3::from(self.post_inputs.camera_position.map(f64::from));
                let relative = (world * DMat4::from_translation(camera)).as_mat4();
                self.shadow_view(gpu, desc.size)?;
                Some((desc, relative))
            }
            None => None,
        };
        let i = &self.post_inputs;
        let mut bytes = Vec::with_capacity(INPUTS_BYTES as usize);
        let f = |v: &mut Vec<u8>, xs: &[f32]| {
            xs.iter()
                .for_each(|x| v.extend_from_slice(&x.to_le_bytes()))
        };
        f(
            &mut bytes,
            &[
                width as f32,
                height as f32,
                1.0 / width as f32,
                1.0 / height as f32,
            ],
        );
        f(&mut bytes, &[i.time, i.frame as f32, 0.0, 0.0]);
        for col in i.inverse_view_projection {
            f(&mut bytes, &col);
        }
        let c = i.camera_position;
        f(&mut bytes, &[c[0], c[1], c[2], 0.0]);
        let s = i.sun_direction;
        f(&mut bytes, &[s[0], s[1], s[2], 0.0]);
        let (matrix, shadow_info) = match &shadow {
            Some((desc, relative)) => (
                *relative,
                [desc.size as f32, 1.0 / desc.size as f32, desc.extent, 1.0],
            ),
            None => (Mat4::IDENTITY, [0.0; 4]),
        };
        for col in matrix.to_cols_array_2d() {
            f(&mut bytes, &col);
        }
        f(&mut bytes, &shadow_info);
        gpu.queue.write_buffer(&self.inputs, 0, &bytes);
        Ok(())
    }

    /// Makes what the enabled passes need to draw into `output`: their
    /// targets and pipelines. [`run`](Self::run) does it too; call it first to
    /// learn of mistakes in a pack before the scene is drawn.
    pub fn prepare(&mut self, gpu: &Gpu, output: &RenderTarget) -> GraphicsResult<()> {
        if self.options_dirty {
            self.compile(gpu)?;
        }
        for index in 0..self.targets.len() {
            self.ensure_target(gpu, index, output.width, output.height)?;
        }
        for p in 0..self.passes.len() {
            if !self.pass_enabled(&self.passes[p]) {
                continue;
            }
            let formats = self.formats(p, output);
            self.passes[p].build(gpu, formats)?;
        }
        Ok(())
    }

    /// The formats of what pass `p` writes.
    fn formats(&self, p: usize, output: &RenderTarget) -> Vec<TextureFormat> {
        let written = self.passes[p].desc.written().into_iter();
        written
            .map(|name| match name {
                "output" => output.format,
                name => self.targets[self.target_index(name)].format,
            })
            .collect()
    }

    /// Runs every enabled pass, reading the scene drawn into
    /// [`scene_target`](Self::scene_target) and writing `output`.
    pub fn run(&mut self, gpu: &Gpu, output: &RenderTarget) -> GraphicsResult<CommandBuffer> {
        self.run_steps(gpu, output, &GpuSteps::default())
    }

    /// [`Self::run`], with each pass as a step of its own in `steps`.
    pub fn run_steps(
        &mut self,
        gpu: &Gpu,
        output: &RenderTarget,
        steps: &GpuSteps,
    ) -> GraphicsResult<CommandBuffer> {
        let (width, height) = (output.width, output.height);
        let (scene, gbuffers) = self
            .scene
            .as_ref()
            .filter(|s| (s.width, s.height) == (width, height))
            .map(|s| (s.target.clone(), s.gbuffers.clone()))
            .ok_or_else(|| error("draw into scene_target at the output size before run"))?;
        self.prepare(gpu, output)?;
        self.write_inputs(gpu, width, height)?;
        let mut encoder = gpu.encoder("data pipeline");
        for p in 0..self.passes.len() {
            if !self.pass_enabled(&self.passes[p]) {
                continue;
            }
            // What the pass reads.
            let mut views = Vec::new();
            for input in &self.passes[p].desc.inputs {
                views.push(match input.as_str() {
                    "scene" => scene.color.clone(),
                    "depth" => scene.depth.clone().expect("scene depth"),
                    "shadow" => self.shadow.clone().expect("validated shadow"),
                    name if self.images.contains_key(name) => self.images[name].clone(),
                    name if self.desc.gbuffers.iter().any(|g| g.name == name) => {
                        let index = self
                            .desc
                            .gbuffers
                            .iter()
                            .position(|g| g.name == name)
                            .expect("gbuffer");
                        gbuffers[index].clone()
                    }
                    name => self.read_view(self.target_index(name)),
                });
            }
            // What it writes: (target index or None for the frame, view).
            let mut writes = Vec::new();
            for name in self.passes[p].desc.written() {
                if name == "output" {
                    writes.push((None, output.color.clone()));
                } else {
                    let index = self.target_index(name);
                    let t = &self.targets[index];
                    let copy = self.write_copy(index);
                    writes.push((
                        Some(index),
                        t.copies.as_ref().expect("allocated").2[copy].levels[0].clone(),
                    ));
                }
            }
            let mut entries = vec![
                BindGroupEntry {
                    binding: 0,
                    resource: self.inputs.as_entire_binding(),
                },
                BindGroupEntry {
                    binding: 1,
                    resource: BindingResource::Sampler(&self.samplers[0]),
                },
                BindGroupEntry {
                    binding: 2,
                    resource: BindingResource::Sampler(&self.samplers[1]),
                },
                BindGroupEntry {
                    binding: 3,
                    resource: BindingResource::Sampler(&self.samplers[2]),
                },
            ];
            let pass = &self.passes[p];
            let mut binding = FIRST_BINDING;
            for view in &views {
                entries.push(BindGroupEntry {
                    binding,
                    resource: BindingResource::TextureView(view),
                });
                binding += 1;
            }
            for b in &pass.desc.buffers {
                entries.push(BindGroupEntry {
                    binding,
                    resource: self.buffers[b].as_entire_binding(),
                });
                binding += 1;
            }
            if pass.desc.compute.is_some() {
                for (_, view) in &writes {
                    entries.push(BindGroupEntry {
                        binding,
                        resource: BindingResource::TextureView(view),
                    });
                    binding += 1;
                }
            }
            if pass.desc.inputs.iter().any(|i| i == "shadow") {
                entries.push(BindGroupEntry {
                    binding,
                    resource: BindingResource::Sampler(&self.shadow_sampler),
                });
            }
            let group = gpu.device.create_bind_group(&BindGroupDescriptor {
                label: Some(&pass.desc.name),
                layout: &pass.layout,
                entries: &entries,
            });
            if let Some(compute) = pass.desc.compute.clone() {
                let groups = compute.groups.unwrap_or_else(|| {
                    let index = writes[0].0.expect("compute writes targets");
                    let (w, h, _) = self.targets[index].copies.as_ref().expect("allocated");
                    [
                        w.div_ceil(compute.workgroup[0]),
                        h.div_ceil(compute.workgroup[1]),
                        1,
                    ]
                });
                let pass = &self.passes[p];
                let mut cp = encoder.begin_compute_pass(&ComputePassDescriptor {
                    label: Some(&pass.desc.name),
                    timestamp_writes: None,
                });
                cp.set_pipeline(pass.compute.as_ref().expect("prepared"));
                cp.set_bind_group(0, &group, &[]);
                cp.dispatch_workgroups(groups[0], groups[1], groups[2]);
            } else {
                let formats = self.formats(p, output);
                let pass = &self.passes[p];
                let made = pass.render.iter().find(|(f, _)| *f == formats);
                let (_, pipeline) = made.expect("prepared");
                let attachments: Vec<Option<RenderPassColorAttachment>> = writes
                    .iter()
                    .map(|(index, view)| {
                        let load = match index.map(|i| &self.targets[i].desc) {
                            Some(t) if t.keep => LoadOp::Load,
                            Some(t) => {
                                LoadOp::Clear(t.clear_color.map_or(Color::BLACK, |[r, g, b, a]| {
                                    Color {
                                        r: f64::from(r),
                                        g: f64::from(g),
                                        b: f64::from(b),
                                        a: f64::from(a),
                                    }
                                }))
                            }
                            None => LoadOp::Clear(Color::BLACK),
                        };
                        Some(RenderPassColorAttachment {
                            view,
                            depth_slice: None,
                            resolve_target: None,
                            ops: Operations {
                                load,
                                store: StoreOp::Store,
                            },
                        })
                    })
                    .collect();
                let mut rp = encoder.begin_render_pass(&RenderPassDescriptor {
                    label: Some(&pass.desc.name),
                    color_attachments: &attachments,
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                rp.set_pipeline(pipeline);
                rp.set_bind_group(0, &group, &[]);
                rp.draw(0..3, 0..1);
            }
            // Flip ping-pong targets and rebuild mip chains.
            for (index, _) in &writes {
                let Some(index) = *index else { continue };
                if self.targets[index].desc.ping_pong {
                    self.targets[index].current = 1 - self.targets[index].current;
                }
                if self.targets[index].desc.mipmaps {
                    self.build_mips(gpu, &mut encoder, index);
                }
            }
            let name = &self.passes[p].desc.name;
            steps.end_in(&mut encoder, format_args!("post: {name}"));
        }
        self.post_inputs.frame = self.post_inputs.frame.wrapping_add(1);
        Ok(encoder.finish())
    }
}

/// Post-processing the composer runs after its features (see
/// [`crate::Composer::set_post`]).
pub trait PostProcess {
    /// Where features draw this frame.
    fn scene_target(&mut self, gpu: &Gpu, output: &RenderTarget) -> GraphicsResult<RenderTarget>;
    /// Draws the final image into `ctx.target` (the frame).
    fn run(&mut self, ctx: &FeatureContext<'_>) -> GraphicsResult<FeatureOutput>;
}

impl PostProcess for DataPipeline {
    fn scene_target(&mut self, gpu: &Gpu, output: &RenderTarget) -> GraphicsResult<RenderTarget> {
        DataPipeline::scene_target(self, gpu, output.width, output.height, output.format)
    }
    fn run(&mut self, ctx: &FeatureContext<'_>) -> GraphicsResult<FeatureOutput> {
        if let Some(inputs) = ctx.snapshot.get::<PostInputs>() {
            let frame = self.post_inputs.frame;
            self.post_inputs = *inputs;
            self.post_inputs.frame = frame;
        }
        let commands = self.run_steps(ctx.gpu, ctx.target, ctx.steps)?;
        Ok(FeatureOutput::new(vec![commands]).with_stats(FeatureStats {
            draws: self.enabled_passes().len() as u64,
            upload_bytes: INPUTS_BYTES,
        }))
    }
}
