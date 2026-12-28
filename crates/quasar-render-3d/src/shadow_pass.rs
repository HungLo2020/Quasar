//! Draws meshes into shadow maps.
use super::*;
use quasar_frame::DepthArea;
use quasar_math::Mat4;

/// Bytes of a mesh in a map, as `Instance` in shadow.vert.wgsl.
const INSTANCE: usize = 144;

/// Meshes that are drawn at once.
#[derive(Clone, PartialEq)]
struct Batch {
    vertices: Buffer,
    indices: Buffer,
    index_count: u32,
    image: TextureView,
    sampler: Sampler,
    shader: Option<ShaderMaterial>,
    instances: std::ops::Range<u32>,
}

impl Batch {
    fn key(&self) -> GroupKey {
        GroupKey {
            vertices: self.vertices.clone(),
            image: self.image.clone(),
            sampler: self.sampler.clone(),
        }
    }
}

/// Everything that a map shows. Two that are equal look the same.
#[derive(Default, PartialEq)]
pub(crate) struct Gathered {
    data: Vec<u8>,
    batches: Vec<Batch>,
    revisions: Vec<u64>,
}

impl Gathered {
    /// How many meshes there are.
    pub fn count(&self) -> usize {
        self.revisions.len()
    }

    /// Whether a mesh in it has that texture.
    pub fn shows(&self, image: &TextureView) -> bool {
        self.batches.iter().any(|b| b.image == *image)
    }

    pub fn draws(&self) -> usize {
        self.batches.len()
    }

    pub fn triangles(&self) -> usize {
        let of = |b: &Batch| b.index_count as usize / 3 * b.instances.len();
        self.batches.iter().map(of).sum()
    }
}

#[derive(PartialEq, Eq, Hash)]
struct GroupKey {
    vertices: Buffer,
    image: TextureView,
    sampler: Sampler,
}

/// A map to draw.
pub(crate) struct DrawMap<'a> {
    pub gathered: &'a Gathered,
    pub depth: DepthArea,
    /// Whether nothing else in its texture is still needed.
    pub clear: bool,
}

pub(crate) struct ShadowPass {
    instances: Option<Buffer>,
    groups: HashMap<GroupKey, BindGroup>,
    batch_buffer: Buffer,
    bindings: BindGroupLayout,
    pipeline: RenderPipeline,
    /// By the variant of a material's shader.
    shaded: HashMap<u64, RenderPipeline>,
    bias: DepthBiasState,
    /// In seconds, for those.
    pub time: f32,
    /// Clears an area.
    wipe: RenderPipeline,
    sampler: Sampler,
    pub samplers: BTreeMap<TextureView, Sampler>,
}

pub(crate) fn is_valid_bias(bias: &DepthBiasState) -> bool {
    bias.slope_scale.is_finite()
        && bias.slope_scale >= 0.
        && bias.constant >= 0
        && bias.clamp.is_finite()
}

/// The programs of a pipeline.
struct Stages<'a> {
    vertex: &'a ShaderModule,
    fragment: Option<&'a ShaderModule>,
    /// The names of their functions.
    entries: [&'a str; 2],
    constants: &'a [(&'a str, f64)],
}

/// A pipeline for depth alone.
fn depth_pipeline(
    gpu: &Gpu,
    label: &str,
    layout: &PipelineLayout,
    stages: Stages<'_>,
    compare: CompareFunction,
    bias: DepthBiasState,
) -> GraphicsResult<RenderPipeline> {
    let options = || PipelineCompilationOptions {
        constants: stages.constants,
        ..Default::default()
    };
    checked(gpu, || {
        gpu.create_render_pipeline(&RenderPipelineDescriptor {
            label: Some(label),
            layout: Some(layout),
            vertex: VertexState {
                module: stages.vertex,
                entry_point: Some(stages.entries[0]),
                compilation_options: options(),
                buffers: &[],
            },
            primitive: PrimitiveState {
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(DepthStencilState {
                format: TextureFormat::Depth32Float,
                depth_write_enabled: Some(true),
                depth_compare: Some(compare),
                stencil: Default::default(),
                bias,
            }),
            multisample: Default::default(),
            fragment: stages.fragment.map(|module| FragmentState {
                module,
                entry_point: Some(stages.entries[1]),
                compilation_options: options(),
                targets: &[],
            }),
            multiview_mask: None,
            cache: None,
        })
    })
}

impl ShadowPass {
    pub fn new(gpu: &Gpu, bias: DepthBiasState) -> GraphicsResult<Self> {
        if gpu.device.limits().max_storage_buffers_per_shader_stage < 2 {
            return Err(error("shadow rendering requires vertex storage buffers"));
        }
        let entries = [
            image_entry(0, TextureViewDimension::D2, false),
            storage_entry(1, ShaderStages::VERTEX),
            BindGroupLayoutEntry {
                binding: 2,
                visibility: ShaderStages::VERTEX_FRAGMENT,
                ty: BindingType::Buffer {
                    ty: BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
            storage_entry(7, ShaderStages::VERTEX_FRAGMENT),
            sampler_entry(16, false),
        ];
        let d = &gpu.device;
        let bindings = d.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("shadow resources"),
            entries: &entries,
        });
        let module = |label, source: &'static str| {
            checked(gpu, || {
                d.create_shader_module(ShaderModuleDescriptor {
                    label: Some(label),
                    source: ShaderSource::Wgsl(source.into()),
                })
            })
        };
        let vertex = module(
            "shadow vertex WGSL",
            concat!(
                include_str!("vertices.wgsl"),
                include_str!("shadow.vert.wgsl")
            ),
        )?;
        let fragment = module("shadow alpha WGSL", include_str!("shadow.frag.wgsl"))?;
        let empty = module("shadow clear WGSL", include_str!("shadow_clear.wgsl"))?;
        let pipeline = |label, vertex: &_, fragment: Option<&_>, groups: &[_], compare, bias| {
            let layout = d.create_pipeline_layout(&PipelineLayoutDescriptor {
                label: Some(label),
                bind_group_layouts: groups,
                immediate_size: 0,
            });
            let stages = Stages {
                vertex,
                fragment,
                entries: ["main"; 2],
                constants: &[],
            };
            depth_pipeline(gpu, label, &layout, stages, compare, bias)
        };
        Ok(Self {
            instances: None,
            groups: HashMap::new(),
            batch_buffer: buffer(gpu, "shadow base", &[0; 16], BufferUsages::UNIFORM),
            pipeline: pipeline(
                "shadow pipeline",
                &vertex,
                Some(&fragment),
                &[Some(&bindings)],
                CompareFunction::LessEqual,
                bias,
            )?,
            wipe: pipeline(
                "shadow clear",
                &empty,
                None,
                &[],
                CompareFunction::Always,
                DepthBiasState::default(),
            )?,
            shaded: HashMap::new(),
            bias,
            time: 0.,
            bindings,
            sampler: d.create_sampler(&SamplerDescriptor {
                mag_filter: FilterMode::Linear,
                min_filter: FilterMode::Linear,
                address_mode_u: AddressMode::Repeat,
                address_mode_v: AddressMode::Repeat,
                ..Default::default()
            }),
            samplers: BTreeMap::new(),
        })
    }

    /// What a map has to show of `casters`. With `merge`, equal meshes in a
    /// row are drawn at once.
    pub fn gather<'c>(
        &self,
        view_projection: Mat4,
        casters: impl Iterator<Item = &'c ShadowCaster<'c>>,
        merge: bool,
    ) -> Gathered {
        let mut all = Gathered::default();
        let mut last: Option<&ShadowCaster<'_>> = None;
        for c in casters {
            let (Some(vertices), Some(indices)) = (&c.mesh.vertices, &c.mesh.indices) else {
                continue;
            };
            all.data.extend(bytes(
                view_projection
                    .to_cols_array()
                    .into_iter()
                    .chain(c.model.to_cols_array())
                    .chain([
                        c.alpha_cutoff,
                        c.opacity,
                        c.mesh.vertex_base as f32,
                        // A map with one that needs it is drawn again
                        // whenever time goes on.
                        (c.shader.as_ref())
                            .filter(|s| s.shader().uses_time())
                            .map_or(0., |_| self.time),
                    ]),
            ));
            let number = all.revisions.len() as u32;
            all.revisions.push(c.revision);
            let same = |l: &ShadowCaster<'_>| {
                l.mesh.shares_buffers(c.mesh)
                    && l.texture_view == c.texture_view
                    && l.shader == c.shader
            };
            if merge && last.is_some_and(same) {
                all.batches
                    .last_mut()
                    .expect("the last one's")
                    .instances
                    .end += 1;
            } else {
                let sampler = self.samplers.get(&c.texture_view);
                all.batches.push(Batch {
                    vertices: vertices.clone(),
                    indices: indices.clone(),
                    index_count: c.mesh.count,
                    image: c.texture_view.clone(),
                    sampler: sampler.unwrap_or(&self.sampler).clone(),
                    shader: c.shader.clone(),
                    instances: number..number + 1,
                });
            }
            last = Some(c);
        }
        all
    }

    /// Clears each area and draws what belongs there. Those that follow each
    /// other in one texture share a pass. Returns how many bytes it uploaded.
    pub fn draw(
        &mut self,
        gpu: &Gpu,
        encoder: &mut CommandEncoder,
        maps: &[DrawMap<'_>],
    ) -> GraphicsResult<usize> {
        let mut data = Vec::with_capacity(maps.iter().map(|m| m.gathered.data.len()).sum());
        for map in maps {
            data.extend(&map.gathered.data);
        }
        let uploaded = data.len();
        if data.is_empty() {
            data.resize(INSTANCE, 0);
        }
        if data.len() as u64 > gpu.device.limits().max_storage_buffer_binding_size {
            return Err(error("too many shadow casters for one frame"));
        }
        if quasar_frame::grow_buffer(
            gpu,
            &mut self.instances,
            "shadow instances",
            data.len() as u64,
            BufferUsages::STORAGE,
        )? || self.groups.len() > 4096
        {
            self.groups.clear();
        }
        let instances = self.instances.as_ref().expect("just made");
        let upload = quasar_frame::staging_buffer(gpu, encoder, &data);
        encoder.copy_buffer_to_buffer(&upload, 0, instances, 0, data.len() as u64);
        for map in maps {
            for b in &map.gathered.batches {
                if let Some(shader) = &b.shader
                    && !self.shaded.contains_key(&shader.variant())
                {
                    if self.shaded.len() >= 512 {
                        self.shaded.clear();
                    }
                    let layout = forward::shader_layout(gpu, &self.bindings, shader);
                    let module = shader.module(true);
                    let constants = shader.constants();
                    let stages = Stages {
                        vertex: module,
                        fragment: Some(module),
                        entries: ["shaped_vertex", "shaded_surface"],
                        constants: &constants,
                    };
                    let pipeline = depth_pipeline(
                        gpu,
                        "shadow pipeline with a shader",
                        &layout,
                        stages,
                        CompareFunction::LessEqual,
                        self.bias,
                    )?;
                    self.shaded.insert(shader.variant(), pipeline);
                }
                self.groups.entry(b.key()).or_insert_with(|| {
                    gpu.device.create_bind_group(&BindGroupDescriptor {
                        label: Some("shadow draw"),
                        layout: &self.bindings,
                        entries: &bind_entries([
                            (0, BindingResource::TextureView(&b.image)),
                            (1, b.vertices.as_entire_binding()),
                            (2, self.batch_buffer.as_entire_binding()),
                            (7, instances.as_entire_binding()),
                            (16, BindingResource::Sampler(&b.sampler)),
                        ]),
                    })
                });
            }
        }
        let mut first = 0;
        for together in maps.chunk_by(|a, b| a.depth.view == b.depth.view) {
            let clear = together[0].clear;
            let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                label: Some("shadow depth"),
                depth_stencil_attachment: Some(RenderPassDepthStencilAttachment {
                    view: &together[0].depth.view,
                    depth_ops: Some(Operations {
                        load: if clear {
                            LoadOp::Clear(1.)
                        } else {
                            LoadOp::Load
                        },
                        store: StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            for DrawMap {
                gathered, depth, ..
            } in together
            {
                depth.limit(&mut pass);
                if !clear {
                    pass.set_pipeline(&self.wipe);
                    pass.draw(0..3, 0..1);
                }
                let mut set = None;
                for b in &gathered.batches {
                    let variant = b.shader.as_ref().map(ShaderMaterial::variant);
                    if set != Some(variant) {
                        // One of so many shaders that it was dropped again
                        // casts the shadow of its mesh.
                        let own = variant.and_then(|v| self.shaded.get(&v));
                        pass.set_pipeline(own.unwrap_or(&self.pipeline));
                        set = Some(variant);
                    }
                    if let Some(shader) = &b.shader {
                        pass.set_bind_group(1, shader.group(), &[]);
                    }
                    pass.set_bind_group(0, &self.groups[&b.key()], &[]);
                    pass.set_index_buffer(b.indices.slice(..), IndexFormat::Uint32);
                    let which = first + b.instances.start..first + b.instances.end;
                    pass.draw_indexed(0..b.index_count, 0, which);
                }
                first += gathered.count() as u32;
            }
        }
        Ok(uploaded)
    }

    /// Forgets what was bound with a texture.
    pub fn forget(&mut self, view: &TextureView) {
        self.samplers.remove(view);
        self.groups.retain(|key, _| key.image != *view);
    }

    pub fn clear(&mut self) {
        self.samplers.clear();
        self.groups.clear();
    }
}
