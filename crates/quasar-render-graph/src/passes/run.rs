//! Using compiled passes: buffers, targets, and recording each frame.
use super::*;
use std::collections::HashSet;

const CACHED_BIND_GROUPS: usize = 4;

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
                self.passes.iter_mut().for_each(|p| p.cached.clear());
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
        self.resize(gpu, size)?;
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
        for pass in self.passes.iter().filter(|p| p.step.enabled) {
            self.check_step(pass)
                .and_then(|()| {
                    let used = pass.reads.iter().map(|r| r.0);
                    let used = used.chain(pass.images.iter().map(|i| i.texture));
                    let used = used.chain(pass.outputs.clone());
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
                        .try_for_each(|block| self.check_block(gpu, block, &given))
                })
                .map_err(|e| error(format!("pass {}: {e}", pass.name)))?;
        }
        let mut written = HashSet::new();
        validation_scope(gpu, || {
            for index in 0..self.passes.len() {
                if self.passes[index].step.enabled {
                    self.record_pass(gpu, encoder, index, &given, &mut written)?;
                }
            }
            Ok(())
        })?
    }

    /// Checks that a block's buffer was given and fits.
    fn check_block(&self, gpu: &Gpu, block: &Block, given: &Externals) -> GraphicsResult<()> {
        let name = &self.buffer_externals[block.external];
        let Some(slice) = given.buffers[block.external] else {
            return Err(error(format!("buffer external `{name}` was not given")));
        };
        let (at, needs) = (&block.at, block.needs);
        if slice.size() < u64::from(needs.max(1)) {
            return Err(error(format!(
                "{at}: the block has {needs} bytes, the part of `{name}` {}",
                slice.size()
            )));
        }
        let limits = gpu.device.limits();
        let align = if block.uniform {
            limits.min_uniform_buffer_offset_alignment
        } else {
            limits.min_storage_buffer_offset_alignment
        };
        if !slice.offset().is_multiple_of(u64::from(align)) {
            return Err(error(format!(
                "{at}: the part of `{name}` starts at byte {}, which is no multiple of {align}",
                slice.offset()
            )));
        }
        Ok(())
    }

    /// Records one pass. Names and externals are checked.
    fn record_pass(
        &mut self,
        gpu: &Gpu,
        encoder: &mut CommandEncoder,
        index: usize,
        given: &Externals,
        written: &mut HashSet<TextureRef>,
    ) -> GraphicsResult<()> {
        let external = |i: usize| given.textures[i].expect("checked");
        let pass = &mut self.passes[index];
        for name in &pass.step.mips {
            let target = &self.targets[self.names.target(name).expect("checked")];
            let levels = &target.copies[target.front].levels;
            let filter = MipFilter::Average;
            self.mips
                .make_views(gpu, encoder, target.desc.format, levels, &filter)?;
        }

        let images = pass.images.iter().map(|image| match image.texture {
            TextureRef::Target(i) => {
                let target = &self.targets[i];
                target.copies[target.index(image.side)].levels[0].clone()
            }
            TextureRef::External(i) => external(i).clone(),
        });
        let views: Vec<TextureView> = pass
            .reads
            .iter()
            .map(|(texture, side)| match texture {
                TextureRef::Target(i) => {
                    let target = &self.targets[*i];
                    target.copies[target.index(*side)].view.clone()
                }
                TextureRef::External(i) => external(*i).clone(),
            })
            .collect();
        let blocks = pass.blocks.iter().map(|block| {
            let slice = given.buffers[block.external].expect("checked");
            (slice.buffer().clone(), slice.offset(), slice.size())
        });
        let given = Given {
            views,
            images: images.collect(),
            blocks: blocks.collect(),
        };
        let groups = match pass.cached.iter().position(|(g, _)| *g == given) {
            Some(i) => pass.cached.remove(i).1,
            None => pass
                .groups
                .iter()
                .map(|group| {
                    let entries: Vec<_> = group
                        .bound
                        .iter()
                        .map(|(binding, bound)| BindGroupEntry {
                            binding: *binding,
                            resource: match bound {
                                Bound::Texture(i) => BindingResource::TextureView(&given.views[*i]),
                                Bound::Image(i) => BindingResource::TextureView(&given.images[*i]),
                                Bound::Sampler(sampler) => BindingResource::Sampler(sampler),
                                Bound::Buffer(buffer) => buffer.as_entire_binding(),
                                Bound::Block(i) => {
                                    let (buffer, offset, size) = &given.blocks[*i];
                                    BindingResource::Buffer(BufferBinding {
                                        buffer,
                                        offset: *offset,
                                        size: BufferSize::new(*size),
                                    })
                                }
                            },
                        })
                        .collect();
                    gpu.device.create_bind_group(&BindGroupDescriptor {
                        label: Some(&pass.name),
                        layout: &group.layout,
                        entries: &entries,
                    })
                })
                .collect(),
        };

        let attachments: Vec<_> = pass
            .outputs
            .iter()
            .map(|texture| {
                let view = match texture {
                    TextureRef::Target(i) => {
                        let target = &self.targets[*i];
                        &target.copies[target.index(Side::Back)].levels[0]
                    }
                    TextureRef::External(i) => external(*i),
                };
                let clear = pass.step.clears.iter().find(|c| {
                    self.names.get(&c.name).is_ok_and(|t| t == *texture)
                        && !(c.first_write && written.contains(texture))
                });
                Some(RenderPassColorAttachment {
                    view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: Operations {
                        load: clear.map_or(LoadOp::Load, |c| LoadOp::Clear(c.color)),
                        store: StoreOp::Store,
                    },
                })
            })
            .collect();
        if let Pipeline::Draw(pipeline, vertices) = &pass.pipeline {
            let mut rp = encoder.begin_render_pass(&RenderPassDescriptor {
                label: Some(&pass.name),
                color_attachments: &attachments,
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            rp.set_pipeline(pipeline);
            for (group, made) in pass.groups.iter().zip(&groups) {
                rp.set_bind_group(group.index, made, &[]);
            }
            rp.draw(0..*vertices, 0..1);
        }
        if let Pipeline::Compute(pipeline) = &pass.pipeline {
            let mut cp = encoder.begin_compute_pass(&ComputePassDescriptor {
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
        pass.cached.truncate(CACHED_BIND_GROUPS - 1);
        pass.cached.insert(0, (given, groups));

        written.extend(&pass.outputs);
        written.extend(pass.images.iter().filter(|i| i.written).map(|i| i.texture));
        for name in &pass.step.flips {
            let target = &mut self.targets[self.names.target(name).expect("checked")];
            target.front = 1 - target.front;
        }
        Ok(())
    }
}
