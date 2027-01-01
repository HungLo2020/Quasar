//! Checking a description and compiling its passes.
use super::program::{self, Stage};
use super::*;
use quasar_frame::{
    BindingKind, GraphicsError, LayoutEntries, ShaderResource, filterable, parallel,
};
use std::collections::BTreeSet;
use std::sync::Mutex;
use vulkanic_gal::naga as ir;

/// The compiled programs of a pass.
enum Stages {
    /// Vertex and fragment.
    Draw(Stage, Stage),
    Compute(Stage),
}

impl Stages {
    fn each(&self) -> Vec<&Stage> {
        match self {
            Self::Draw(vertex, fragment) => vec![vertex, fragment],
            Self::Compute(stage) => vec![stage],
        }
    }
}

impl GamePasses {
    /// Checks the description and compiles every pass, on all processors.
    pub fn new(gpu: &Gpu, desc: GamePassesDesc) -> GraphicsResult<Self> {
        Self::with_cache(gpu, desc, None)
    }

    /// Like [`new`](Self::new), with compiled pipelines in a `cache` of your
    /// own instead of the one that `Gpu::keep_pipelines` keeps by itself.
    pub fn with_cache(
        gpu: &Gpu,
        desc: GamePassesDesc,
        cache: Option<&PipelineCache>,
    ) -> GraphicsResult<Self> {
        Self::build(gpu, desc, cache, None)
    }

    /// Takes the passes and buffers that are described as in `old` from it.
    pub(super) fn build(
        gpu: &Gpu,
        desc: GamePassesDesc,
        cache: Option<&PipelineCache>,
        old: Option<&Self>,
    ) -> GraphicsResult<Self> {
        let mut names = Names(HashMap::new());
        let textures = desc
            .targets
            .iter()
            .enumerate()
            .map(|(i, t)| (&t.name, TextureRef::Target(i)))
            .chain(
                desc.externals
                    .iter()
                    .enumerate()
                    .map(|(i, e)| (&e.name, TextureRef::External(i))),
            );
        for (name, texture) in textures {
            if names.0.insert(name.clone(), texture).is_some() {
                return Err(error(format!("two textures are named `{name}`")));
            }
        }
        for t in &desc.targets {
            let fits = match t.size {
                TargetSize::Scale(s) => s.is_finite() && s > 0.0,
                TargetSize::Fixed(w, h) => w > 0 && h > 0,
                TargetSize::Volume(w, h, d) => w > 0 && h > 0 && d > 0,
            };
            if !fits {
                return Err(error(format!("target {}: bad size", t.name)));
            }
            if t.format.has_depth_aspect() || t.format.has_stencil_aspect() {
                return Err(error(format!("target {}: needs a color format", t.name)));
            }
            if t.mipmaps && matches!(t.size, TargetSize::Volume(..)) {
                return Err(error(format!("target {}: no mips for volumes", t.name)));
            }
            if t.mipmaps
                && !matches!(
                    t.format.sample_type(None, None),
                    Some(TextureSampleType::Float { .. })
                )
            {
                return Err(error(format!("target {}: no mips for integers", t.name)));
            }
        }
        for t in &desc.targets {
            if t.mipmaps && t.mip_filter == MipFilter::Linear && !filterable(gpu, t.format) {
                let format = t.format;
                return Err(error(format!(
                    "target {}: {format:?} has no linear filter",
                    t.name
                )));
            }
        }
        let mut buffers = BTreeMap::new();
        for b in &desc.buffers {
            let size = b.size.max(1).next_multiple_of(16);
            let buffer = match old.and_then(|old| old.buffers.get(&b.name)) {
                Some(PassBlock::Own(buffer, had)) if *had == size => buffer.clone(),
                _ => validation_scope(gpu, || {
                    gpu.device.create_buffer(&BufferDescriptor {
                        label: Some(&b.name),
                        size: u64::from(size),
                        usage: BufferUsages::UNIFORM
                            | BufferUsages::STORAGE
                            | BufferUsages::COPY_DST,
                        mapped_at_creation: false,
                    })
                })
                .map_err(|e| error(format!("buffer {}: {e}", b.name)))?,
            };
            let own = PassBlock::Own(buffer, size);
            if buffers.insert(b.name.clone(), own).is_some() {
                return Err(error(format!("two buffers are named `{}`", b.name)));
            }
        }
        for (i, name) in desc.buffer_externals.iter().enumerate() {
            let external = PassBlock::External(i);
            if buffers.insert(name.clone(), external).is_some() {
                return Err(error(format!("two buffers are named `{name}`")));
            }
        }
        let mut made = Self {
            label: desc.name,
            names,
            targets: desc
                .targets
                .into_iter()
                .map(|desc| Target {
                    desc,
                    storage: false,
                    size: (0, 0),
                    copies: Vec::new(),
                    front: 0,
                })
                .collect(),
            externals: desc.externals,
            buffers,
            buffer_externals: desc.buffer_externals,
            passes: Vec::new(),
            mips: MipMaker::default(),
            bind_groups: BindGroups::default(),
            render_passes: 0,
        };
        let mut seen = BTreeSet::new();
        for pass in &desc.passes {
            if !seen.insert(&pass.name) {
                return Err(error(format!("two passes are named `{}`", pass.name)));
            }
        }
        let named = |name: &str, e| error(format!("pass {name}: {e}"));
        let (mut passes, mut new) = (Vec::new(), Vec::new());
        for (i, pass) in desc.passes.into_iter().enumerate() {
            let origin = made.origin(&pass);
            match old.and_then(|old| made.reuse(old, &pass, &origin)) {
                Some(reused) => {
                    let checked = made.check_step(&reused);
                    passes.push((
                        i,
                        checked.map_err(|e| named(&pass.name, e)).map(|()| reused),
                    ));
                }
                None => new.push((i, pass, origin)),
            }
        }
        // Most of the time goes into the programs, which don't need each other.
        let samplers = Mutex::default();
        passes.extend(parallel(None, new, |(i, pass, origin)| {
            let name = pass.name.clone();
            let made = made.compile(gpu, pass, origin, cache, &samplers);
            (i, made.map_err(|e| named(&name, e)))
        }));
        passes.sort_unstable_by_key(|(i, _)| *i);
        let passes = passes.into_iter().map(|(_, pass)| pass);
        made.passes = passes.collect::<GraphicsResult<_>>()?;
        for image in made.passes.iter().flat_map(|pass| &pass.images) {
            if let TextureRef::Target(i) = image.texture {
                made.targets[i].storage = true;
            }
        }
        Ok(made)
    }

    pub(super) fn format(&self, texture: TextureRef) -> TextureFormat {
        match texture {
            TextureRef::Target(i) => self.targets[i].desc.format,
            TextureRef::External(i) => self.externals[i].format,
        }
    }

    fn compile(
        &self,
        gpu: &Gpu,
        desc: GamePass,
        origin: Origin,
        cache: Option<&PipelineCache>,
        samplers: &Mutex<HashMap<PassSampler, Sampler>>,
    ) -> GraphicsResult<Pass> {
        if matches!(desc.program, PassProgram::Nothing) {
            if desc.vertex.is_some()
                || !desc.bindings.is_empty()
                || !desc.outputs.is_empty()
                || desc.depth.is_some()
                || !desc.within.is_empty()
            {
                return Err(error(
                    "a pass without a program has no vertex program, bindings or outputs",
                ));
            }
            let pass = Pass {
                name: desc.name,
                origin: Arc::new(origin),
                pipeline: Pipeline::Nothing,
                groups: Vec::new(),
                reads: Vec::new(),
                images: Vec::new(),
                blocks: Vec::new(),
                outputs: Vec::new(),
                depth: None,
                within: Vec::new(),
                stores: false,
                step: desc.step,
            };
            self.check_step(&pass)?;
            return Ok(pass);
        }
        // What the game listed, by number.
        let mut listed = BTreeMap::new();
        for b in &desc.bindings {
            if listed.insert((b.group, b.binding), &b.source).is_some() {
                return Err(error(format!(
                    "two bindings at ({}, {})",
                    b.group, b.binding
                )));
            }
        }
        // The samplers of combined textures get numbers after the listed
        // ones. Equal samplers share a number: devices allow few of them.
        let mut placed: Vec<(u32, PassSampler)> = Vec::new();
        let first_free = |group: u32| {
            listed
                .range((group, 0)..=(group, u32::MAX))
                .next_back()
                .map_or(0, |((_, binding), _)| binding + 1)
        };
        let mut place = |group: u32, binding: u32| {
            let sampler = match listed.get(&(group, binding)) {
                Some(BindingSource::Texture { name, sampler, .. }) => sampler.on(self
                    .names
                    .get(name)
                    .is_ok_and(|t| filterable(gpu, self.format(t)))),
                // Reported below, if the shader uses it.
                _ => PassSampler::NEAREST,
            };
            let same = |p: &&(u32, PassSampler)| p.0 == group;
            let at = placed
                .iter()
                .filter(same)
                .position(|(_, s)| *s == sampler)
                .unwrap_or_else(|| {
                    placed.push((group, sampler));
                    placed.iter().filter(same).count() - 1
                });
            (group, first_free(group) + at as u32)
        };
        let mut stage = |shader: &PassShader, kind, clip_y| {
            program::stage(gpu, &desc.name, shader, kind, clip_y, &mut place)
                .map_err(|e| error(format!("{}: {e}", format!("{kind:?}").to_lowercase())))
        };
        let stages = match &desc.program {
            PassProgram::Fragment(fragment) => {
                let vertex = match &desc.vertex {
                    Some(shader) => stage(shader, ir::ShaderStage::Vertex, desc.clip_y)?,
                    None => stage(
                        &PassShader::wgsl(FULLSCREEN, "vs"),
                        ir::ShaderStage::Vertex,
                        ClipY::Up,
                    )?,
                };
                Stages::Draw(
                    vertex,
                    stage(fragment, ir::ShaderStage::Fragment, ClipY::Up)?,
                )
            }
            PassProgram::Compute(_) if desc.vertex.is_some() => {
                return Err(error("a compute pass has no vertex program"));
            }
            PassProgram::Nothing => unreachable!("handled above"),
            PassProgram::Compute(shader) => {
                Stages::Compute(stage(shader, ir::ShaderStage::Compute, ClipY::Up)?)
            }
        };
        let placed_at = |group: u32, binding: u32| {
            let at = binding.checked_sub(first_free(group))?;
            placed
                .iter()
                .filter(|p| p.0 == group)
                .nth(at as usize)
                .map(|p| p.1)
        };

        let outputs = desc
            .outputs
            .iter()
            .map(|o| {
                let texture = self.names.get(&o.name)?;
                Ok((texture, side_of(&self.targets, texture, o.side)))
            })
            .collect::<GraphicsResult<Vec<_>>>()?;
        let depth = match &desc.depth {
            Some(depth) => {
                let texture = self.names.get(&depth.name)?;
                if !self.format(texture).has_depth_aspect() {
                    return Err(error(format!("`{}` has no depth format", depth.name)));
                }
                Some(texture)
            }
            None => None,
        };
        match &stages {
            Stages::Draw(..) if outputs.is_empty() && depth.is_none() => {
                return Err(error("a pass needs an output"));
            }
            Stages::Compute(_) if !outputs.is_empty() || depth.is_some() => {
                return Err(error("a compute pass writes images, not outputs"));
            }
            _ => {}
        }
        for ((texture, _), output) in outputs.iter().zip(&desc.outputs) {
            if let TextureRef::Target(i) = texture
                && self.targets[*i].is_volume()
            {
                return Err(error(format!(
                    "can't draw into the volume `{}`",
                    output.name
                )));
            }
        }
        if (1..outputs.len()).any(|i| outputs[..i].contains(&outputs[i])) {
            return Err(error("a pass writes each output once"));
        }
        for formats in &desc.within {
            let own = outputs.iter().map(|(texture, _)| self.format(*texture));
            let depth = depth.map(|texture| self.format(texture));
            if (outputs.is_empty() && depth.is_none())
                || (depth.is_some() && depth != formats.depth)
                || formats.samples != 1
                || outputs.len() > formats.colors.len()
                || !own.zip(&formats.colors).all(|(own, open)| own == *open)
            {
                return Err(error(
                    "a render pass that it draws within has to begin with its outputs, \
                     have the depth that it writes and one sample per pixel",
                ));
            }
        }

        let limits = gpu.device.limits();
        let mut reads: Vec<(TextureRef, Side)> = Vec::new();
        let mut images: Vec<Image> = Vec::new();
        let mut stores = false;
        let mut blocks: Vec<Block> = Vec::new();
        let mut entries = LayoutEntries::default();
        let mut bounds: BTreeMap<(u32, u32), Bound> = BTreeMap::new();
        for used in stages.each().into_iter().flat_map(|stage| &stage.used) {
            let at = (used.group, used.binding);
            let what = |e: GraphicsError| error(format!("{used}: {e}"));
            let source = listed.get(&at).copied();
            let sampler = match source {
                Some(BindingSource::Sampler(sampler)) => Some(*sampler),
                None if used.resource == ShaderResource::Sampler => placed_at(at.0, at.1),
                _ => None,
            };
            let (kind, bound) = match (source, sampler) {
                (_, Some(sampler)) => {
                    let mut samplers = samplers.lock().expect("no panic");
                    let made = samplers
                        .entry(sampler)
                        .or_insert_with(|| sampler.create(gpu));
                    let kind = BindingKind::Sampler(sampler.binding_type());
                    (kind, Bound::Sampler(made.clone()))
                }
                (
                    Some(
                        BindingSource::Texture { name, side, .. }
                        | BindingSource::Image { name, side },
                    ),
                    _,
                ) => {
                    let texture = self.names.get(name).map_err(what)?;
                    self.check_read(texture, *side, &outputs).map_err(what)?;
                    if depth == Some(texture) {
                        return Err(what(error("the pass reads the depth it writes")));
                    }
                    let sampled = matches!(source, Some(BindingSource::Texture { .. }));
                    let bound = match used.resource {
                        ShaderResource::Texture { .. } if sampled => {
                            let read = (texture, *side);
                            Bound::Texture(reads.iter().position(|r| *r == read).unwrap_or_else(
                                || {
                                    reads.push(read);
                                    reads.len() - 1
                                },
                            ))
                        }
                        ShaderResource::Image { access, .. } if !sampled => {
                            images.push(Image {
                                texture,
                                side: *side,
                                written: access != StorageTextureAccess::ReadOnly,
                            });
                            Bound::Image(images.len() - 1)
                        }
                        resource => {
                            return Err(what(error(format!(
                                "the shader has a {resource:?} here, the pass a {source:?}"
                            ))));
                        }
                    };
                    (BindingKind::Texture(self.format(texture)), bound)
                }
                (Some(BindingSource::Buffer(name)), _) => {
                    let block = self
                        .buffers
                        .get(name)
                        .ok_or_else(|| what(error(format!("no buffer is named `{name}`"))))?;
                    let bound = match block {
                        PassBlock::Own(buffer, size) => {
                            let size = u64::from(*size);
                            used.check_part(&limits, &format!("buffer `{name}`"), 0, size)?;
                            Bound::Buffer(buffer.clone())
                        }
                        PassBlock::External(external) => {
                            blocks.push(Block {
                                external: *external,
                                used: used.clone(),
                            });
                            Bound::Block(blocks.len() - 1)
                        }
                    };
                    (BindingKind::Buffer, bound)
                }
                _ => return Err(what(error("the pass has nothing at this binding"))),
            };
            stores |= matches!(
                used.resource,
                ShaderResource::Storage {
                    read_only: false,
                    ..
                }
            );
            if entries.add(gpu, used, kind)? {
                bounds.insert(at, bound);
            }
        }

        for image in images.iter().filter(|i| i.written) {
            if reads.contains(&(image.texture, image.side)) {
                return Err(error("the pass samples an image that it writes"));
            }
        }

        let color_targets: Vec<Option<ColorTargetState>> = desc
            .outputs
            .iter()
            .zip(&outputs)
            .map(|(output, (texture, _))| {
                Some(ColorTargetState {
                    format: self.format(*texture),
                    blend: output.blend,
                    write_mask: ColorWrites::ALL,
                })
            })
            .collect();
        let (groups, pipeline, within) = validation_scope(gpu, || {
            let mut groups: Vec<Group> = Vec::new();
            for (index, layout) in (0..).zip(entries.groups()) {
                if layout.is_empty() {
                    continue;
                }
                let bound = layout.iter().map(|entry| {
                    let bound = bounds.remove(&(index, entry.binding));
                    (entry.binding, bound.expect("added with its entry"))
                });
                groups.push(Group {
                    index,
                    bound: bound.collect(),
                    layout: gpu
                        .device
                        .create_bind_group_layout(&BindGroupLayoutDescriptor {
                            label: Some(&desc.name),
                            entries: &layout,
                        }),
                });
            }
            let count = groups.last().map_or(0, |g| g.index + 1);
            let layouts: Vec<_> = (0..count)
                .map(|i| groups.iter().find(|g| g.index == i).map(|g| &g.layout))
                .collect();
            let layout = gpu
                .device
                .create_pipeline_layout(&PipelineLayoutDescriptor {
                    label: Some(&desc.name),
                    bind_group_layouts: &layouts,
                    immediate_size: 0,
                });
            let within = desc.within.iter().filter_map(|formats| {
                let left_alone = formats.colors[outputs.len()..].iter().map(|format| {
                    Some(ColorTargetState {
                        format: *format,
                        blend: None,
                        write_mask: ColorWrites::empty(),
                    })
                });
                let targets: Vec<_> = color_targets.iter().cloned().chain(left_alone).collect();
                match pipeline(gpu, &desc, &layout, &stages, &targets, formats.depth, cache) {
                    Pipeline::Draw(pipeline, _) => Some((formats.clone(), pipeline)),
                    _ => None,
                }
            });
            let within: Vec<_> = within.collect();
            let own = depth.map(|texture| self.format(texture));
            let own = pipeline(gpu, &desc, &layout, &stages, &color_targets, own, cache);
            (groups, own, within)
        })?;
        let pass = Pass {
            name: desc.name,
            origin: Arc::new(origin),
            pipeline,
            groups,
            reads,
            stores: stores || !images.is_empty(),
            images,
            blocks,
            outputs,
            depth,
            within,
            step: desc.step,
        };
        self.check_step(&pass)?;
        Ok(pass)
    }

    fn check_read(
        &self,
        texture: TextureRef,
        side: Side,
        outputs: &[(TextureRef, Side)],
    ) -> GraphicsResult<()> {
        if side != side_of(&self.targets, texture, side) {
            return Err(error("only ping-pong targets have a back side"));
        }
        if outputs.contains(&(texture, side)) {
            return Err(error("the pass reads the texture it writes"));
        }
        Ok(())
    }

    /// Checks the names in a step.
    pub(super) fn check_step(&self, pass: &Pass) -> GraphicsResult<()> {
        for clear in &pass.step.clears {
            let name = &clear.name;
            let texture = self.names.get(name)?;
            if matches!(pass.pipeline, Pipeline::Nothing) {
                let volume =
                    matches!(texture, TextureRef::Target(i) if self.targets[i].is_volume());
                if volume || self.format(texture).is_depth_stencil_format() {
                    return Err(error(format!("can only clear flat colors, not `{name}`")));
                }
                continue;
            }
            let side = side_of(&self.targets, texture, clear.side);
            if !pass.outputs.contains(&(texture, side)) {
                let other = pass.outputs.iter().any(|o| o.0 == texture);
                let side = match (other, side) {
                    (false, _) => "",
                    (true, Side::Front) => "the front of ",
                    (true, Side::Back) => "the back of ",
                };
                return Err(error(format!(
                    "clears {side}`{name}`, which it does not write"
                )));
            }
        }
        for name in &pass.step.mips {
            if !self.targets[self.names.target(name)?].desc.mipmaps {
                return Err(error(format!("target `{name}` has no mips")));
            }
        }
        let mut flipped = BTreeSet::new();
        for name in &pass.step.flips {
            if !self.targets[self.names.target(name)?].desc.ping_pong {
                return Err(error(format!("target `{name}` is not ping-pong")));
            }
            if !flipped.insert(name) {
                return Err(error(format!("flips `{name}` twice")));
            }
        }
        Ok(())
    }
}

const FULLSCREEN: &str = r#"
struct Out {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}
@vertex
fn vs(@builtin(vertex_index) i: u32) -> Out {
    let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return Out(vec4<f32>(p * 2.0 - 1.0, 0.0, 1.0), vec2<f32>(p.x, 1.0 - p.y));
}
"#;

fn pipeline(
    gpu: &Gpu,
    pass: &GamePass,
    layout: &PipelineLayout,
    stages: &Stages,
    targets: &[Option<ColorTargetState>],
    depth: Option<TextureFormat>,
    cache: Option<&PipelineCache>,
) -> Pipeline {
    let label = pass.name.as_str();
    let (vertex, fragment) = match stages {
        Stages::Draw(vertex, fragment) => (vertex, fragment),
        Stages::Compute(stage) => {
            let desc = ComputePipelineDescriptor {
                label: Some(label),
                layout: Some(layout),
                module: &stage.module,
                entry_point: Some(&stage.entry),
                compilation_options: Default::default(),
                cache,
            };
            return Pipeline::Compute(gpu.create_compute_pipeline(&desc));
        }
    };
    let pipeline = gpu.create_render_pipeline(&RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(layout),
        vertex: VertexState {
            module: &vertex.module,
            entry_point: Some(&vertex.entry),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: PrimitiveState::default(),
        depth_stencil: depth.map(|format| DepthStencilState {
            format,
            depth_write_enabled: Some(pass.depth.is_some()),
            depth_compare: Some(match &pass.depth {
                Some(depth) => depth.compare,
                None => CompareFunction::Always,
            }),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: Default::default(),
        fragment: Some(FragmentState {
            module: &fragment.module,
            entry_point: Some(&fragment.entry),
            compilation_options: Default::default(),
            targets,
        }),
        multiview_mask: None,
        cache,
    });
    Pipeline::Draw(pipeline, pass.vertices)
}
