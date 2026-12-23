//! Checking a description and compiling its passes.
use super::program::{self, Resource, Stage, TextureKind};
use super::*;
use quasar_frame::GraphicsError;
use std::collections::BTreeSet;
use vulkanic_gal::naga as ir;

/// Whether textures of a format can be sampled with a linear filter.
fn filterable(gpu: &Gpu, format: TextureFormat) -> bool {
    !format.has_depth_aspect()
        && matches!(
            format.sample_type(None, Some(gpu.device.features())),
            Some(TextureSampleType::Float { filterable: true })
        )
}

/// The compiled programs of a pass.
enum Stages {
    /// Vertex and fragment.
    Draw(Stage, Stage),
    Compute(Stage),
}

impl Stages {
    fn each(&self) -> Vec<(&Stage, ShaderStages)> {
        match self {
            Self::Draw(vertex, fragment) => vec![
                (vertex, ShaderStages::VERTEX),
                (fragment, ShaderStages::FRAGMENT),
            ],
            Self::Compute(stage) => vec![(stage, ShaderStages::COMPUTE)],
        }
    }
}

impl GamePasses {
    /// Checks the description and compiles every pass.
    pub fn new(gpu: &Gpu, desc: GamePassesDesc) -> GraphicsResult<Self> {
        Self::with_cache(gpu, desc, None)
    }

    /// Like [`new`](Self::new), with compiled pipelines kept in `cache`
    /// (`Gpu::load_pipeline_cache`).
    pub fn with_cache(
        gpu: &Gpu,
        desc: GamePassesDesc,
        cache: Option<&PipelineCache>,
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
        let mut buffers = BTreeMap::new();
        for b in &desc.buffers {
            let size = b.size.max(1).next_multiple_of(16);
            let buffer = validation_scope(gpu, || {
                gpu.device.create_buffer(&BufferDescriptor {
                    label: Some(&b.name),
                    size: u64::from(size),
                    usage: BufferUsages::UNIFORM | BufferUsages::STORAGE | BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                })
            })
            .map_err(|e| error(format!("buffer {}: {e}", b.name)))?;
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
            mips: MipBuilder::default(),
        };
        let mut samplers = HashMap::new();
        for pass in desc.passes {
            let name = pass.name.clone();
            if made.passes.iter().any(|p| p.name == name) {
                return Err(error(format!("two passes are named `{name}`")));
            }
            let pass = made
                .compile(gpu, pass, cache, &mut samplers)
                .map_err(|e| error(format!("pass {name}: {e}")))?;
            for image in &pass.images {
                if let TextureRef::Target(i) = image.texture {
                    made.targets[i].storage = true;
                }
            }
            made.passes.push(pass);
        }
        Ok(made)
    }

    fn format(&self, texture: TextureRef) -> TextureFormat {
        match texture {
            TextureRef::Target(i) => self.targets[i].desc.format,
            TextureRef::External(i) => self.externals[i].format,
        }
    }

    fn compile(
        &self,
        gpu: &Gpu,
        desc: GamePass,
        cache: Option<&PipelineCache>,
        samplers: &mut HashMap<PassSampler, Sampler>,
    ) -> GraphicsResult<Pass> {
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
            .map(|o| self.names.get(&o.name))
            .collect::<GraphicsResult<Vec<_>>>()?;
        match &stages {
            Stages::Draw(..) if outputs.is_empty() => {
                return Err(error("a pass needs an output"));
            }
            Stages::Compute(_) if !outputs.is_empty() => {
                return Err(error("a compute pass writes images, not outputs"));
            }
            _ => {}
        }
        for (texture, output) in outputs.iter().zip(&desc.outputs) {
            if let TextureRef::Target(i) = texture
                && matches!(self.targets[*i].desc.size, TargetSize::Volume(..))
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

        let mut reads: Vec<(TextureRef, Side)> = Vec::new();
        let mut images: Vec<Image> = Vec::new();
        let mut blocks: Vec<Block> = Vec::new();
        let mut entries: BTreeMap<(u32, u32), (BindGroupLayoutEntry, Bound)> = BTreeMap::new();
        for (stage, visibility) in stages.each() {
            for used in &stage.used {
                let at = (used.group, used.binding);
                let what = |e: GraphicsError| {
                    error(format!("`{}` at ({}, {}): {e}", used.name, at.0, at.1))
                };
                let (ty, bound) = match (listed.get(&at), used.resource) {
                    (None, Resource::Sampler) if placed_at(at.0, at.1).is_some() => {
                        let sampler = placed_at(at.0, at.1).expect("just checked");
                        self.sampler_entry(gpu, sampler, samplers)
                    }
                    (None, _) => return Err(what(error("the pass has nothing at this binding"))),
                    (Some(BindingSource::Sampler(sampler)), Resource::Sampler) => {
                        self.sampler_entry(gpu, *sampler, samplers)
                    }
                    (
                        Some(BindingSource::Texture { name, side, .. }),
                        Resource::Texture {
                            dimension,
                            multisampled,
                            kind,
                        },
                    ) => {
                        let texture = self.names.get(name).map_err(what)?;
                        self.check_read(texture, *side, &outputs).map_err(what)?;
                        let read = (texture, *side);
                        let index = reads.iter().position(|r| *r == read).unwrap_or_else(|| {
                            reads.push(read);
                            reads.len() - 1
                        });
                        let ty = BindingType::Texture {
                            sample_type: match kind {
                                TextureKind::Depth => TextureSampleType::Depth,
                                TextureKind::Sint => TextureSampleType::Sint,
                                TextureKind::Uint => TextureSampleType::Uint,
                                TextureKind::Float => TextureSampleType::Float {
                                    filterable: filterable(gpu, self.format(texture)),
                                },
                            },
                            view_dimension: dimension,
                            multisampled,
                        };
                        (ty, Bound::Texture(index))
                    }
                    (
                        Some(BindingSource::Image { name, side }),
                        Resource::Image { dimension, access },
                    ) => {
                        let texture = self.names.get(name).map_err(what)?;
                        self.check_read(texture, *side, &outputs).map_err(what)?;
                        images.push(Image {
                            texture,
                            side: *side,
                            written: access != StorageTextureAccess::ReadOnly,
                        });
                        let ty = BindingType::StorageTexture {
                            access,
                            format: self.format(texture),
                            view_dimension: dimension,
                        };
                        (ty, Bound::Image(images.len() - 1))
                    }
                    (
                        Some(BindingSource::Buffer(name)),
                        resource @ (Resource::Uniform { .. } | Resource::Storage { .. }),
                    ) => {
                        let block = self
                            .buffers
                            .get(name)
                            .ok_or_else(|| what(error(format!("no buffer is named `{name}`"))))?;
                        let (ty, needs) = match resource {
                            Resource::Uniform { size } => (BufferBindingType::Uniform, size),
                            Resource::Storage { read_only, size } => {
                                (BufferBindingType::Storage { read_only }, size)
                            }
                            _ => unreachable!("matched above"),
                        };
                        let bound = match block {
                            PassBlock::Own(_, size) if needs > *size => {
                                return Err(what(error(format!(
                                    "the block has {needs} bytes, buffer `{name}` {size}"
                                ))));
                            }
                            PassBlock::Own(buffer, _) => Bound::Buffer(buffer.clone()),
                            PassBlock::External(external) => {
                                blocks.push(Block {
                                    external: *external,
                                    at: format!("`{}` at ({}, {})", used.name, at.0, at.1),
                                    needs,
                                    uniform: ty == BufferBindingType::Uniform,
                                });
                                Bound::Block(blocks.len() - 1)
                            }
                        };
                        let ty = BindingType::Buffer {
                            ty,
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        };
                        (ty, bound)
                    }
                    (Some(source), resource) => {
                        return Err(what(error(format!(
                            "the shader has a {resource:?} here, the pass a {source:?}"
                        ))));
                    }
                };
                match entries.get_mut(&at) {
                    Some((entry, _)) if entry.ty == ty => entry.visibility |= visibility,
                    Some(_) => {
                        return Err(what(error("the two stages have different things here")));
                    }
                    None => {
                        let entry = BindGroupLayoutEntry {
                            binding: at.1,
                            visibility,
                            ty,
                            count: None,
                        };
                        entries.insert(at, (entry, bound));
                    }
                }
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
            .map(|(output, texture)| {
                Some(ColorTargetState {
                    format: self.format(*texture),
                    blend: output.blend,
                    write_mask: ColorWrites::ALL,
                })
            })
            .collect();
        let (groups, pipeline) = validation_scope(gpu, || {
            let mut entries = entries.into_iter().peekable();
            let mut groups: Vec<Group> = Vec::new();
            while let Some(index) = entries.peek().map(|((group, _), _)| *group) {
                let (mut layout, mut bound) = (Vec::new(), Vec::new());
                while let Some(((_, binding), (entry, resource))) =
                    entries.next_if(|((group, _), _)| *group == index)
                {
                    layout.push(entry);
                    bound.push((binding, resource));
                }
                groups.push(Group {
                    index,
                    layout: gpu
                        .device
                        .create_bind_group_layout(&BindGroupLayoutDescriptor {
                            label: Some(&desc.name),
                            entries: &layout,
                        }),
                    bound,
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
            let pipeline = pipeline(
                gpu,
                &desc.name,
                &layout,
                &stages,
                desc.vertices,
                &color_targets,
                cache,
            );
            (groups, pipeline)
        })?;
        let pass = Pass {
            name: desc.name,
            pipeline,
            groups,
            reads,
            images,
            blocks,
            outputs,
            step: desc.step,
            cached: Vec::new(),
        };
        self.check_step(&pass)?;
        Ok(pass)
    }

    fn sampler_entry(
        &self,
        gpu: &Gpu,
        sampler: PassSampler,
        samplers: &mut HashMap<PassSampler, Sampler>,
    ) -> (BindingType, Bound) {
        let made = samplers
            .entry(sampler)
            .or_insert_with(|| sampler.create(gpu));
        (
            BindingType::Sampler(sampler.binding_type()),
            Bound::Sampler(made.clone()),
        )
    }

    fn check_read(
        &self,
        texture: TextureRef,
        side: Side,
        outputs: &[TextureRef],
    ) -> GraphicsResult<()> {
        let two = matches!(texture, TextureRef::Target(i) if self.targets[i].desc.ping_pong);
        if side == Side::Back && !two {
            return Err(error("only ping-pong targets have a back side"));
        }
        if outputs.contains(&texture) && (side == Side::Back || !two) {
            return Err(error("the pass reads the texture it writes"));
        }
        Ok(())
    }

    /// Checks the names in a step.
    pub(super) fn check_step(&self, pass: &Pass) -> GraphicsResult<()> {
        for clear in &pass.step.clears {
            if !pass.outputs.contains(&self.names.get(&clear.name)?) {
                return Err(error(format!(
                    "clears `{}`, which it does not write",
                    clear.name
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
    label: &str,
    layout: &PipelineLayout,
    stages: &Stages,
    vertices: u32,
    targets: &[Option<ColorTargetState>],
    cache: Option<&PipelineCache>,
) -> Pipeline {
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
            return Pipeline::Compute(gpu.device.create_compute_pipeline(&desc));
        }
    };
    let pipeline = gpu
        .device
        .create_render_pipeline(&RenderPipelineDescriptor {
            label: Some(label),
            layout: Some(layout),
            vertex: VertexState {
                module: &vertex.module,
                entry_point: Some(&vertex.entry),
                compilation_options: Default::default(),
                buffers: &[],
            },
            primitive: PrimitiveState::default(),
            depth_stencil: None,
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
    Pipeline::Draw(pipeline, vertices)
}
