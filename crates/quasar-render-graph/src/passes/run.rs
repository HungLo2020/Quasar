//! Using compiled passes: buffers, targets, and recording each frame.
use super::clear::{Clear, take_pass};
use super::*;
use crate::record::{FrameRecorder, OpenPass as FramePass};
use std::collections::HashSet;

/// Where a run is recorded.
enum Onto<'a, 'f> {
    Encoder(&'a mut CommandEncoder),
    Frame(&'a mut FrameRecorder<'f>),
}

impl Onto<'_, '_> {
    /// Ends the pass that the frame has open.
    fn encoder(&mut self) -> &mut CommandEncoder {
        match self {
            Self::Encoder(encoder) => encoder,
            Self::Frame(frame) => frame.encoder(),
        }
    }

    fn open_pass(&self) -> Option<&FramePass> {
        match self {
            Self::Encoder(_) => None,
            Self::Frame(frame) => frame.open_pass(),
        }
    }
}

impl GamePasses {
    pub fn pass_names(&self) -> impl Iterator<Item = &str> {
        self.passes.iter().map(|p| p.name.as_str())
    }

    /// What a pass does from the next run on. Wrong names in it are errors of
    /// [`run`](Self::run).
    pub fn step_mut(&mut self, pass: &str) -> Option<&mut PassStep> {
        self.passes
            .iter_mut()
            .find(|p| p.name == pass)
            .map(|p| &mut p.step)
    }

    /// Writes the first bytes of a buffer, in the layout of the shaders that
    /// read it. Every pass of the next submitted frame sees them, so passes
    /// that need different values need a buffer each.
    pub fn set_buffer(&self, gpu: &Gpu, name: &str, bytes: &[u8]) -> GraphicsResult<()> {
        let (buffer, size) = match self.buffers.get(name) {
            Some(PassBlock::Own(buffer, size)) => (buffer, size),
            Some(PassBlock::External(_)) => {
                return Err(error(format!("buffer `{name}` is the game's to write")));
            }
            None => return Err(error(format!("no buffer is named `{name}`"))),
        };
        if bytes.len() > *size as usize || !bytes.len().is_multiple_of(4) {
            return Err(error(format!(
                "buffer `{name}`: {} bytes given, it takes up to {size} in fours",
                bytes.len()
            )));
        }
        gpu.queue.write_buffer(buffer, 0, bytes);
        Ok(())
    }

    /// Makes the targets for a frame of this size. [`run`](Self::run) does it
    /// too; call it first to draw into a target before the passes. Targets
    /// that change size start empty.
    pub fn resize(&mut self, gpu: &Gpu, size: (u32, u32)) -> GraphicsResult<()> {
        for i in 0..self.targets.len() {
            if self.targets[i].resize(gpu, size)? {
                // They would keep the old textures alive.
                self.bind_groups.clear();
                self.mips.clear();
            }
        }
        Ok(())
    }

    /// One side of a target, for the game to draw into or copy. `None` before
    /// the first [`resize`](Self::resize) or [`run`](Self::run).
    pub fn target(&self, name: &str, side: Side) -> Option<&Texture> {
        let target = &self.targets[self.names.target(name).ok()?];
        Some(&target.copies.get(target.index(side))?.texture)
    }

    /// Records the enabled passes for a frame of `size`. `externals` are the
    /// views of this frame, by name; those that no enabled pass uses can be
    /// left out.
    pub fn run(
        &mut self,
        gpu: &Gpu,
        size: (u32, u32),
        externals: &[(&str, &TextureView)],
    ) -> GraphicsResult<CommandBuffer> {
        self.run_with(gpu, size, externals, &[])
    }

    /// Like [`run`](Self::run), with the game's own buffers: `buffers` are
    /// the parts of them that this run reads (`buffer.slice(256..448)`), by
    /// the names in [`GamePassesDesc::buffer_externals`].
    ///
    /// The bytes are those in the buffer when the commands run, so earlier
    /// commands of the same submission can write them, and two runs can read
    /// different parts. A part starts at a multiple of the device's
    /// `min_uniform_buffer_offset_alignment` (at most 256; storage blocks
    /// have a limit of their own).
    pub fn run_with(
        &mut self,
        gpu: &Gpu,
        size: (u32, u32),
        externals: &[(&str, &TextureView)],
        buffers: &[(&str, BufferSlice<'_>)],
    ) -> GraphicsResult<CommandBuffer> {
        validation_scope(gpu, || {
            let mut encoder = gpu.encoder(&self.label);
            self.record(gpu, &mut encoder, size, externals, buffers)?;
            Ok(encoder.finish())
        })?
    }

    /// Like [`run_with`](Self::run_with), into an encoder that the game has
    /// open, between its own passes.
    ///
    /// A wrong name, or a texture or buffer that is missing or too small, is
    /// an error before anything is recorded: the encoder can still be used.
    /// What the device finds wrong with the commands only shows when the game
    /// finishes the encoder.
    pub fn record(
        &mut self,
        gpu: &Gpu,
        encoder: &mut CommandEncoder,
        size: (u32, u32),
        externals: &[(&str, &TextureView)],
        buffers: &[(&str, BufferSlice<'_>)],
    ) -> GraphicsResult<()> {
        let steps = GpuSteps::default();
        self.record_steps(gpu, encoder, size, externals, buffers, &steps)
    }

    /// [`record`](Self::record), with each pass as a step of its own in
    /// `steps`, named `list: pass`. While they are timed, passes don't share a
    /// render pass.
    pub fn record_steps(
        &mut self,
        gpu: &Gpu,
        encoder: &mut CommandEncoder,
        size: (u32, u32),
        externals: &[(&str, &TextureView)],
        buffers: &[(&str, BufferSlice<'_>)],
        steps: &GpuSteps,
    ) -> GraphicsResult<()> {
        let onto = Onto::Encoder(encoder);
        self.record_onto(gpu, onto, size, externals, buffers, steps)
    }

    /// Like [`record`](Self::record), into a frame, with its
    /// [steps](FrameRecorder::steps) as in [`record_steps`](Self::record_steps).
    ///
    /// If the frame has a render pass open, passes draw into that one instead
    /// of ending it, and the game goes on in it afterwards. That needs:
    ///
    /// * its formats in [`GamePass::within`], and the outputs of the pass as
    ///   its first textures: give the same views as to
    ///   [`pass_into`](FrameRecorder::pass_into), without mip levels,
    /// * a pass that reads none of its textures, clears nothing, makes no mip
    ///   levels, and writes no storage textures or buffers,
    /// * a GPU that isn't timed.
    ///
    /// All others take a render pass of their own, with the same result.
    pub fn record_frame(
        &mut self,
        frame: &mut FrameRecorder<'_>,
        size: (u32, u32),
        externals: &[(&str, &TextureView)],
        buffers: &[(&str, BufferSlice<'_>)],
    ) -> GraphicsResult<()> {
        let (gpu, steps) = (frame.gpu, frame.steps);
        self.record_onto(gpu, Onto::Frame(frame), size, externals, buffers, steps)
    }

    fn record_onto(
        &mut self,
        gpu: &Gpu,
        mut onto: Onto<'_, '_>,
        size: (u32, u32),
        externals: &[(&str, &TextureView)],
        buffers: &[(&str, BufferSlice<'_>)],
        steps: &GpuSteps,
    ) -> GraphicsResult<()> {
        self.resize(gpu, size)?;
        self.bind_groups.sweep();
        let mut given = Externals {
            textures: vec![None; self.externals.len()],
            buffers: vec![None; self.buffer_externals.len()],
        };
        for (name, view) in externals {
            match self.names.get(name)? {
                TextureRef::External(i) => given.textures[i] = Some(view),
                TextureRef::Target(_) => {
                    return Err(error(format!("`{name}` is a target, not an external")));
                }
            }
        }
        for (name, slice) in buffers {
            match self.buffers.get(*name) {
                Some(PassBlock::External(i)) => given.buffers[*i] = Some(*slice),
                _ => return Err(error(format!("no buffer external is named `{name}`"))),
            }
        }
        let limits = gpu.device.limits();
        for pass in self.passes.iter().filter(|p| p.step.enabled) {
            self.check_step(pass)
                .and_then(|()| {
                    let used = pass.reads.iter().map(|r| r.0);
                    let used = used.chain(pass.images.iter().map(|i| i.texture));
                    let used = used.chain(pass.outputs.iter().map(|o| o.0));
                    let used = used.chain(pass.depth);
                    // Checked just now.
                    let clears = pass.step.clears.iter();
                    let used = used.chain(clears.filter_map(|c| self.names.get(&c.name).ok()));
                    for texture in used {
                        if let TextureRef::External(i) = texture
                            && given.textures[i].is_none()
                        {
                            return Err(error(format!(
                                "external `{}` was not given",
                                self.externals[i].name
                            )));
                        }
                    }
                    pass.blocks
                        .iter()
                        .try_for_each(|block| self.check_block(&limits, block, &given))
                })
                .map_err(|e| error(format!("pass {}: {e}", pass.name)))?;
        }
        let mut written = HashSet::new();
        self.render_passes = 0;
        validation_scope(gpu, || {
            let mut open = None;
            for index in 0..self.passes.len() {
                if self.passes[index].step.enabled {
                    let timed = steps.is_timing();
                    if timed {
                        // Ends the pass that the frame has open.
                        onto.encoder();
                        self.tell(index, &given, steps);
                    }
                    self.record_pass(gpu, &mut onto, index, &given, &mut written, &mut open)?;
                    if timed {
                        open = None;
                        let name = &self.passes[index].name;
                        steps.end_in(onto.encoder(), format_args!("{}: {name}", self.label));
                    }
                }
            }
            Ok(())
        })?
    }

    /// How many render passes the last run took, without those that the frame
    /// had open. Steps in a row that draw over
    /// the same targets share one, unless one of them clears a target, makes
    /// mip levels or has storage textures or buffers to write.
    pub fn render_passes(&self) -> u32 {
        self.render_passes
    }

    /// Checks that a block's buffer was given and fits.
    fn check_block(&self, limits: &Limits, block: &Block, given: &Externals) -> GraphicsResult<()> {
        let name = &self.buffer_externals[block.external];
        let Some(slice) = given.buffers[block.external] else {
            return Err(error(format!("buffer external `{name}` was not given")));
        };
        let what = format!("the part of `{name}`");
        block
            .used
            .check_part(limits, &what, slice.offset(), slice.size())
    }

    /// Tells what a pass will draw to.
    fn tell(&self, index: usize, given: &Externals, steps: &GpuSteps) {
        let pass = &self.passes[index];
        let cleared = pass.step.clears.iter().filter_map(|clear| {
            let texture = self.names.get(&clear.name).ok()?;
            let is_all = matches!(pass.pipeline, Pipeline::Nothing);
            is_all.then(|| (texture, side_of(&self.targets, texture, clear.side)))
        });
        let images = pass.images.iter().filter(|image| image.written);
        let images = images.map(|image| (image.texture, image.side));
        for (texture, side) in pass.outputs.iter().copied().chain(images).chain(cleared) {
            let view = match texture {
                TextureRef::Target(i) => {
                    let target = &self.targets[i];
                    &target.copies[target.index(side)].levels[0]
                }
                TextureRef::External(i) => given.textures[i].expect("checked"),
            };
            steps.draws_to(&[view], None);
        }
        if let Some(TextureRef::External(i)) = pass.depth {
            steps.draws_to(&[], given.textures[i]);
        }
    }

    /// Records one pass. Names and externals are checked.
    fn record_pass(
        &mut self,
        gpu: &Gpu,
        onto: &mut Onto<'_, '_>,
        index: usize,
        given: &Externals,
        written: &mut HashSet<TextureRef>,
        open: &mut Option<OpenPass>,
    ) -> GraphicsResult<()> {
        let external = |i: usize| given.textures[i].expect("checked");
        let pass = &mut self.passes[index];
        if !pass.step.mips.is_empty() {
            *open = None;
        }
        for name in &pass.step.mips {
            let target = &self.targets[self.names.target(name).expect("checked")];
            let levels = &target.copies[target.front].levels;
            self.mips.make_views(
                gpu,
                onto.encoder(),
                target.desc.format,
                levels,
                &target.desc.mip_filter,
            )?;
        }

        let mut groups = Vec::with_capacity(pass.groups.len());
        for group in &pass.groups {
            let values = group.bound.iter().map(|(binding, bound)| {
                let value = match bound {
                    Bound::Texture(i) => {
                        let (texture, side) = pass.reads[*i];
                        BoundValue::Texture(match texture {
                            TextureRef::Target(i) => {
                                let target = &self.targets[i];
                                target.copies[target.index(side)].view.clone()
                            }
                            TextureRef::External(i) => external(i).clone(),
                        })
                    }
                    Bound::Image(i) => {
                        let image = pass.images[*i];
                        BoundValue::Texture(match image.texture {
                            TextureRef::Target(i) => {
                                let target = &self.targets[i];
                                target.copies[target.index(image.side)].levels[0].clone()
                            }
                            TextureRef::External(i) => external(i).clone(),
                        })
                    }
                    Bound::Sampler(sampler) => BoundValue::Sampler(sampler.clone()),
                    Bound::Buffer(buffer) => BoundValue::Buffer(buffer.clone(), 0, buffer.size()),
                    Bound::Block(i) => {
                        let slice = given.buffers[pass.blocks[*i].external].expect("checked");
                        BoundValue::Buffer(slice.buffer().clone(), slice.offset(), slice.size())
                    }
                };
                (*binding, value)
            });
            groups.push(self.bind_groups.get(gpu, &group.layout, values)?);
        }

        // By the texture and the side that it has.
        let clears = pass.step.clears.iter().map(|clear| {
            let texture = self.names.get(&clear.name).expect("checked");
            (
                (texture, side_of(&self.targets, texture, clear.side)),
                clear,
            )
        });
        let clears: Vec<_> = clears
            .filter(|((texture, _), clear)| !(clear.first_write && written.contains(texture)))
            .collect();
        let view_of = |(texture, side): (TextureRef, Side)| match texture {
            TextureRef::Target(i) => {
                let target = &self.targets[i];
                &target.copies[target.index(side)].levels[0]
            }
            TextureRef::External(i) => external(i),
        };
        let attachment = |view, clear: Option<Color>| {
            Some(RenderPassColorAttachment {
                view,
                depth_slice: None,
                resolve_target: None,
                ops: Operations {
                    load: clear.map_or(LoadOp::Load, LoadOp::Clear),
                    store: StoreOp::Store,
                },
            })
        };
        let attachments: Vec<_> = pass
            .outputs
            .iter()
            .map(|output| {
                let clear = clears.iter().find(|(cleared, _)| cleared == output);
                attachment(view_of(*output), clear.map(|(_, clear)| clear.color))
            })
            .collect();
        let depth = pass.depth.map(|texture| view_of((texture, Side::Front)));
        if let Pipeline::Draw(pipeline, vertices) = &pass.pipeline {
            let copy = |(texture, side): &(TextureRef, Side)| match texture {
                TextureRef::Target(i) => (*texture, self.targets[*i].index(*side)),
                TextureRef::External(_) => (*texture, 0),
            };
            let outputs: Vec<_> = pass.outputs.iter().map(copy).collect();
            let clears = |o: &(TextureRef, Side)| clears.iter().any(|(cleared, _)| cleared == o);
            let clears = pass.outputs.iter().any(clears);
            let shared = (onto.open_pass())
                .filter(|_| !clears && !pass.stores)
                .and_then(|frame| {
                    let is_read = pass.reads.iter().any(|&(texture, side)| match texture {
                        TextureRef::Target(i) => {
                            let target = &self.targets[i];
                            frame.has(&target.copies[target.index(side)].texture)
                        }
                        TextureRef::External(i) => frame.has(external(i).texture()),
                    });
                    let ours = attachments.iter().flatten().map(|a| a.view);
                    let is_first = ours.eq(frame.colors.iter().take(outputs.len()));
                    let mut within = pass.within.iter();
                    let made = within.find(|(formats, _)| frame.has_formats(formats));
                    let is_same = depth.is_none() || depth == frame.depth.as_ref();
                    let (_, pipeline) = made.filter(|_| is_first && is_same && !is_read)?;
                    Some((pipeline, frame.size()?))
                });
            let draw = |rp: &mut RenderPass<'_>, pipeline: &RenderPipeline, joins: bool| {
                if joins {
                    rp.insert_debug_marker(&pass.name);
                }
                rp.set_pipeline(pipeline);
                for (group, made) in pass.groups.iter().zip(&groups) {
                    rp.set_bind_group(group.index, made, &[]);
                }
                rp.draw(0..*vertices, 0..1);
            };
            if let (Some((within, size)), Onto::Frame(frame)) = (shared, &mut *onto) {
                if let Some(rp) = frame.share_pass(size) {
                    draw(rp, within, true);
                }
            } else {
                let joins = !clears
                    && open.as_ref().is_some_and(|open| {
                        open.outputs == outputs
                            && open.depth == pass.depth
                            && !open.stores
                            && !pass.stores
                    });
                if !joins {
                    // The one before ends here.
                    *open = None;
                    self.render_passes += 1;
                }
                let rp = &mut open
                    .get_or_insert_with(|| OpenPass {
                        pass: onto
                            .encoder()
                            .begin_render_pass(&RenderPassDescriptor {
                                label: Some(&pass.name),
                                color_attachments: &attachments,
                                depth_stencil_attachment: depth.map(|view| {
                                    RenderPassDepthStencilAttachment {
                                        view,
                                        depth_ops: Some(Operations {
                                            load: LoadOp::Load,
                                            store: StoreOp::Store,
                                        }),
                                        // As it is.
                                        stencil_ops: None,
                                    }
                                }),
                                timestamp_writes: None,
                                occlusion_query_set: None,
                                multiview_mask: None,
                            })
                            .forget_lifetime(),
                        outputs,
                        depth: pass.depth,
                        stores: pass.stores,
                    })
                    .pass;
                draw(rp, pipeline, joins);
            }
        } else {
            *open = None;
        }
        if let Pipeline::Compute(pipeline) = &pass.pipeline {
            let mut cp = onto.encoder().begin_compute_pass(&ComputePassDescriptor {
                label: Some(&pass.name),
                timestamp_writes: None,
            });
            cp.set_pipeline(pipeline);
            for (group, made) in pass.groups.iter().zip(&groups) {
                cp.set_bind_group(group.index, made, &[]);
            }
            let [x, y, z] = pass.step.groups;
            cp.dispatch_workgroups(x, y, z);
        }

        if let Pipeline::Nothing = &pass.pipeline {
            let mut left: Vec<_> = clears
                .iter()
                .map(|(cleared, clear)| {
                    let view = view_of(*cleared);
                    let is_target = matches!(cleared.0, TextureRef::Target(_));
                    Clear {
                        view,
                        is_full: is_target || view.texture().mip_level_count() == 1,
                        color: clear.color,
                    }
                })
                .collect();
            let limits = gpu.device.limits();
            while !left.is_empty() {
                self.render_passes += 1;
                let attachments: Vec<_> = take_pass(&mut left, &limits)
                    .iter()
                    .map(|clear| attachment(clear.view, Some(clear.color)))
                    .collect();
                drop(onto.encoder().begin_render_pass(&RenderPassDescriptor {
                    label: Some(&pass.name),
                    color_attachments: &attachments,
                    ..Default::default()
                }));
            }
            written.extend(clears.iter().map(|((texture, _), _)| texture));
        }

        written.extend(pass.outputs.iter().map(|o| o.0));
        written.extend(pass.depth);
        written.extend(pass.images.iter().filter(|i| i.written).map(|i| i.texture));
        for name in &pass.step.flips {
            let target = &mut self.targets[self.names.target(name).expect("checked")];
            target.front = 1 - target.front;
        }
        Ok(())
    }
}
