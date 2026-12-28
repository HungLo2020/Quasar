//! The drawing core that the unlit and the lit renderers share, and the unlit one.
use super::*;
use quasar_frame::rgba8_texture;
use quasar_math::Mat4;
use std::collections::VecDeque;

pub(crate) mod scene;

#[derive(Clone, Debug)]
pub struct Material {
    pub texture_view: TextureView,
    pub tint: [f32; 4],
    pub transparent: bool,
    pub depth_write: bool,
}
impl Material {
    pub fn textured(texture_view: &TextureView) -> Self {
        Self {
            texture_view: texture_view.clone(),
            tint: [1.; 4],
            transparent: false,
            depth_write: true,
        }
    }
}

pub struct Draw3D<'a> {
    pub mesh: &'a Mesh,
    pub model: Mat4,
    pub material: Material,
}

#[derive(Clone, Copy, Debug)]
pub struct PassOptions {
    pub clear_color: Option<[f32; 4]>,
    pub clear_depth: bool,
}
impl Default for PassOptions {
    fn default() -> Self {
        Self {
            clear_color: Some([0.025, 0.04, 0.07, 1.]),
            clear_depth: true,
        }
    }
}

impl PassOptions {
    /// Keeps existing colour and depth: the usual options for a transparent
    /// pass after the opaque pass.
    pub const fn load() -> Self {
        Self {
            clear_color: None,
            clear_depth: false,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct RenderStats {
    pub draws: usize,
    pub triangles: usize,
    pub uniform_upload_bytes: usize,
}
pub struct Prepared3D {
    pub commands: CommandBuffer,
    pub stats: RenderStats,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct PipelineKey {
    format: TextureFormat,
    blend: Option<BlendMode>,
    depth_write: bool,
    cull: bool,
    mirrored: bool,
    /// The shader of the material and its variant, or 0.
    shader: u64,
    /// Formats of the program's attachments after the colour.
    extras: [Option<TextureFormat>; 7],
}
pub(crate) struct Input<'a> {
    pub(crate) mesh: &'a Mesh,
    pub(crate) model: Mat4,
    pub(crate) base: &'a Material,
    pub(crate) lit: Option<&'a LitMaterial>,
    pub(crate) normal: Option<&'a NormalMap>,
    pub(crate) emissive: Option<&'a EmissiveMap>,
    pub(crate) finish: Option<&'a FinishMap>,
    pub(crate) receives_shadows: bool,
    pub(crate) shader: Option<&'a ShaderMaterial>,
    /// Blend override from the transparent pass; `None` derives alpha
    /// blending from `base.transparent`.
    pub(crate) blend: Option<BlendMode>,
}
struct Batch<'a> {
    mesh: &'a Mesh,
    image: TextureView,
    normal: TextureView,
    emissive: TextureView,
    finish: TextureView,
    sampler: Sampler,
    normal_sampler: Sampler,
    shader: Option<&'a ShaderMaterial>,
    key: PipelineKey,
    first: u32,
    count: u32,
}
#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) struct BindingKey {
    vertices: Buffer,
    instances: Buffer,
    image: TextureView,
    normal: TextureView,
    emissive: TextureView,
    finish: TextureView,
    sampler: Sampler,
    normal_sampler: Sampler,
}
pub(crate) struct Core3D {
    lit: bool,
    instances: Option<Buffer>,
    light_buffer: Option<Buffer>,
    shadow_buffer: Option<Buffer>,
    batch_buffer: Buffer,
    pub(crate) groups: HashMap<BindingKey, BindGroup>,
    last_shadow: Option<TextureView>,
    layout: PipelineLayout,
    bindings: BindGroupLayout,
    vertex: ShaderModule,
    fragment: ShaderModule,
    /// Whether `fragment` is a caller's program (which may write extra
    /// attachments).
    pub(crate) custom_fragment: bool,
    /// A program's attachments after the colour (shader-pack G-buffers).
    pub(crate) outputs: Vec<(TextureView, TextureFormat)>,
    pipelines: HashMap<PipelineKey, RenderPipeline>,
    /// For what stays on the graphics card, if there is any.
    scene: Option<scene::ScenePipelines>,
    sampler: Sampler,
    normal_sampler: Sampler,
    comparison: Sampler,
    normal: TextureView,
    /// White: the emissive colour applies unscaled without a map.
    emissive: TextureView,
    empty_shadow: TextureView,
    /// What the passes bind for light from the surroundings, and what they
    /// bind without any.
    pub(crate) around: Option<indirect::Views>,
    last_around: Option<indirect::Views>,
    nothing_around: indirect::Views,
    /// What was drawn so far, for materials that let light through.
    behind: Option<TextureView>,
    pub(crate) samplers: BTreeMap<TextureView, Sampler>,
    pub(crate) normal_samplers: BTreeMap<TextureView, Sampler>,
    /// For targets without a depth of their own, by size.
    pub(crate) depths: HashMap<(u32, u32), TextureView>,
    submission: SubmissionConfig,
    pub(crate) work: RenderWork,
    /// In seconds, for shaders of materials, and what `batch_buffer` has.
    pub(crate) time: f32,
    known_time: f32,
    released: bool,
    #[cfg(feature = "diagnostics")]
    pub(crate) diagnostics: quasar_diagnostics::Diagnostics,
}

impl Core3D {
    pub(crate) fn new(
        gpu: &Gpu,
        lit: bool,
        submission: SubmissionConfig,
        fragment: Option<&str>,
    ) -> GraphicsResult<Self> {
        submission.validate(gpu)?;
        let fragment_source_given = fragment.is_some();
        if gpu.device.limits().max_storage_buffers_per_shader_stage < if lit { 3 } else { 2 } {
            return Err(error("renderer requires vertex/fragment storage buffers"));
        }
        let mut entries = vec![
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
        if lit {
            entries.extend([
                storage_entry(3, ShaderStages::FRAGMENT),
                image_entry(4, TextureViewDimension::D2, false),
                image_entry(5, TextureViewDimension::D2Array, true),
                storage_entry(6, ShaderStages::FRAGMENT),
                sampler_entry(20, false),
                sampler_entry(21, true),
                image_entry(22, TextureViewDimension::D2, false),
                image_entry(23, TextureViewDimension::D2, false),
                image_entry(29, TextureViewDimension::D2, false),
            ]);
            entries.extend(indirect::layout());
        }
        let bindings = gpu
            .device
            .create_bind_group_layout(&BindGroupLayoutDescriptor {
                label: Some("3D resources"),
                entries: &entries,
            });
        let layout = gpu
            .device
            .create_pipeline_layout(&PipelineLayoutDescriptor {
                label: Some("3D layout"),
                bind_group_layouts: &[Some(&bindings)],
                immediate_size: 0,
            });
        let vertex = checked(gpu, || {
            gpu.device.create_shader_module(ShaderModuleDescriptor {
                label: Some("3D vertex WGSL"),
                source: ShaderSource::Wgsl(
                    if lit {
                        concat!(
                            include_str!("vertices.wgsl"),
                            include_str!("surface.vert.wgsl")
                        )
                    } else {
                        concat!(
                            include_str!("vertices.wgsl"),
                            include_str!("mesh.vert.wgsl")
                        )
                    }
                    .into(),
                ),
            })
        })?;
        let fragment = checked(gpu, || {
            gpu.device.create_shader_module(ShaderModuleDescriptor {
                label: Some("3D fragment WGSL"),
                source: ShaderSource::Wgsl(
                    fragment
                        .unwrap_or(if lit {
                            DEFAULT_SURFACE_FRAGMENT_SHADER
                        } else {
                            include_str!("mesh.frag.wgsl")
                        })
                        .into(),
                ),
            })
        })?;
        let sampler = gpu.device.create_sampler(&SamplerDescriptor {
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            ..Default::default()
        });
        let normal_sampler = gpu.device.create_sampler(&SamplerDescriptor {
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            address_mode_u: AddressMode::Repeat,
            address_mode_v: AddressMode::Repeat,
            ..Default::default()
        });
        let comparison = shadow_sampler(gpu);
        let (_, normal) = rgba8_texture(gpu, "flat normal", 1, 1, &[128, 128, 255, 255])?;
        let (_, emissive) = rgba8_texture(gpu, "white emissive", 1, 1, &[255; 4])?;
        let empty_shadow = texture_2d(
            &gpu.device,
            "unused shadow",
            1,
            1,
            TextureFormat::Depth32Float,
            TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
        )?;
        Ok(Self {
            instances: None,
            light_buffer: None,
            shadow_buffer: None,
            batch_buffer: buffer(
                gpu,
                "3D batch base",
                &[0; 16],
                BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            ),
            groups: HashMap::new(),
            last_shadow: None,
            lit,
            layout,
            bindings,
            vertex,
            fragment,
            custom_fragment: fragment_source_given,
            outputs: Vec::new(),
            pipelines: HashMap::new(),
            scene: None,
            sampler,
            normal_sampler,
            comparison,
            normal,
            emissive,
            empty_shadow: empty_shadow.create_view(&TextureViewDescriptor {
                dimension: Some(TextureViewDimension::D2Array),
                ..Default::default()
            }),
            around: None,
            last_around: None,
            nothing_around: indirect::Views::nothing(gpu)?,
            behind: None,
            samplers: BTreeMap::new(),
            normal_samplers: BTreeMap::new(),
            depths: HashMap::new(),
            submission,
            work: RenderWork::default(),
            time: 0.,
            known_time: 0.,
            released: false,
            #[cfg(feature = "diagnostics")]
            diagnostics: quasar_diagnostics::Diagnostics::default(),
        })
    }
    fn pipeline(
        &mut self,
        gpu: &Gpu,
        key: PipelineKey,
        shader: Option<&ShaderMaterial>,
    ) -> GraphicsResult<()> {
        if self.pipelines.contains_key(&key) {
            return Ok(());
        }
        let pipeline = match shader {
            None => pipeline(gpu, &self.layout, [&self.vertex, &self.fragment], None, key)?,
            Some(shader) => {
                // Those of files that were written again pile up.
                let of_shaders = self.pipelines.keys().filter(|k| k.shader != 0);
                if of_shaders.count() >= MOST_SHADER_PIPELINES {
                    self.pipelines.retain(|k, _| k.shader == 0);
                }
                let layout = shader_layout(gpu, &self.bindings, shader);
                let module = shader.module(false);
                pipeline(gpu, &layout, [module; 2], Some(shader), key)?
            }
        };
        self.pipelines.insert(key, pipeline);
        Ok(())
    }
    #[allow(
        clippy::too_many_arguments,
        reason = "Explicit caller-owned pass inputs preserve independent composition."
    )]
    pub(crate) fn prepare(
        &mut self,
        gpu: &Gpu,
        target: &RenderTarget,
        camera: Camera3D,
        draws: &[Input<'_>],
        options: PassOptions,
        lights: Option<&[u8]>,
        shadow: Option<&ShadowBinding>,
    ) -> GraphicsResult<Prepared3D> {
        checked(gpu, || {
            self.validate(camera, draws, options)?;
            let (mut data, batches) = self.batches(gpu, target.format, camera, draws)?;
            let visible: u32 = batches.iter().map(|b| b.count).sum();
            self.work = RenderWork {
                candidates: draws.len(),
                visible: visible as usize,
                culled: draws.len() - visible as usize,
                draws: batches.len(),
                instance_upload_bytes: data.len(),
            };
            #[cfg(feature = "diagnostics")]
            self.work.report(&self.diagnostics);
            let stats = RenderStats {
                draws: batches.len(),
                triangles: (batches.iter())
                    .map(|b| b.mesh.triangles() * b.count as usize)
                    .sum(),
                uniform_upload_bytes: data.len(),
            };
            if self.time != self.known_time && batches.iter().any(|b| b.shader.is_some()) {
                let words = [0, self.time.to_bits(), 0, 0];
                let words: Vec<u8> = words.iter().flat_map(|w| w.to_ne_bytes()).collect();
                gpu.queue.write_buffer(&self.batch_buffer, 0, &words);
                self.known_time = self.time;
            }
            let mut encoder = self.upload(gpu, &mut data, lights, shadow)?;
            let groups: Vec<_> = (batches.iter())
                .map(|b| self.draw_group(gpu, b, shadow))
                .collect();
            let depth = self.depth_view(gpu, target)?;
            {
                let mut pass = self.begin(&mut encoder, target, &depth, options);
                for (b, group) in batches.iter().zip(&groups) {
                    pass.set_pipeline(&self.pipelines[&b.key]);
                    pass.set_bind_group(0, group, &[]);
                    if let Some(shader) = b.shader {
                        pass.set_bind_group(1, shader.group(), &[]);
                    }
                    pass.set_index_buffer(
                        b.mesh.indices.as_ref().unwrap().slice(..),
                        IndexFormat::Uint32,
                    );
                    pass.draw_indexed(0..b.mesh.count, 0, b.first..b.first + b.count);
                }
            }
            Ok(Prepared3D {
                commands: encoder.finish(),
                stats,
            })
        })?
    }
    /// Begins a pass that draws into `target` with that depth.
    fn begin<'e>(
        &self,
        encoder: &'e mut CommandEncoder,
        target: &RenderTarget,
        depth: &TextureView,
        options: PassOptions,
    ) -> RenderPass<'e> {
        let mut colors = vec![Some(RenderPassColorAttachment {
            view: &target.color,
            depth_slice: None,
            resolve_target: None,
            ops: Operations {
                load: options.clear_color.map_or(LoadOp::Load, |c| {
                    LoadOp::Clear(Color {
                        r: c[0] as f64,
                        g: c[1] as f64,
                        b: c[2] as f64,
                        a: c[3] as f64,
                    })
                }),
                store: StoreOp::Store,
            },
        })];
        colors.extend(self.outputs.iter().map(|(view, _)| {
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
        }));
        encoder.begin_render_pass(&RenderPassDescriptor {
            label: Some("3D"),
            color_attachments: &colors,
            depth_stencil_attachment: Some(RenderPassDepthStencilAttachment {
                view: depth,
                depth_ops: Some(Operations {
                    load: if options.clear_depth {
                        LoadOp::Clear(1.)
                    } else {
                        LoadOp::Load
                    },
                    store: StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        })
    }
    fn validate(
        &self,
        camera: Camera3D,
        draws: &[Input<'_>],
        options: PassOptions,
    ) -> GraphicsResult<()> {
        if self.released
            || !camera.view_projection.is_finite()
            || camera
                .view_projection
                .to_cols_array()
                .iter()
                .all(|v| *v == 0.)
            || draws.len() > self.submission.max_instances
            || options
                .clear_color
                .is_some_and(|c| c.iter().any(|v| !v.is_finite()))
        {
            return Err(error(
                "invalid/released 3D pass or instance budget exceeded",
            ));
        }
        if !self.lit
            && (camera.light_direction.iter().any(|v| !v.is_finite())
                || camera.light_direction.iter().map(|v| v * v).sum::<f32>() < 1e-20)
        {
            return Err(error("invalid light direction"));
        }
        for d in draws {
            if d.mesh.vertices.is_none()
                || d.mesh.indices.is_none()
                || !mesh::invertible_affine(d.model)
                || d.base.tint.iter().any(|v| !v.is_finite())
                || !(0. ..=1.).contains(&d.base.tint[3])
            {
                return Err(error("invalid mesh/material/model"));
            }
        }
        Ok(())
    }

    /// The instance data of the draws in view, and which of them go out in
    /// one call.
    fn batches<'a>(
        &mut self,
        gpu: &Gpu,
        format: TextureFormat,
        camera: Camera3D,
        draws: &[Input<'a>],
    ) -> GraphicsResult<(Vec<u8>, Vec<Batch<'a>>)> {
        let mut extras = [None; 7];
        for (slot, (_, format)) in extras.iter_mut().zip(&self.outputs) {
            *slot = Some(*format);
        }
        let visibility = Visibility::new(self.submission.frustum_culling, camera.view_projection);
        let mut data = Vec::new();
        let mut batches: Vec<Batch<'_>> = Vec::new();
        let mut visible = 0;
        for d in draws {
            if !visibility.intersects(d.mesh, d.model) {
                continue;
            }
            let depth_write = d.base.depth_write && blended(d, self.behind.is_some()).is_none();
            let cull = d.mesh.face_policy == MeshFacePolicy::SingleSided;
            let key = PipelineKey {
                format,
                blend: d.blend.or(d.base.transparent.then_some(BlendMode::Alpha)),
                depth_write,
                cull,
                mirrored: cull && mirrored(d.model),
                shader: d.shader.map_or(0, ShaderMaterial::variant),
                extras,
            };
            self.pipeline(gpu, key, d.shader)?;
            let values = self.draw_values(camera, d, key)?;
            data.extend(bytes(values));
            let normal = d.normal.map_or(&self.normal, |n| &n.texture_view).clone();
            let emissive = d
                .emissive
                .map_or(&self.emissive, |e| &e.texture_view)
                .clone();
            let finish = d.finish.map_or(&self.emissive, |f| &f.texture_view).clone();
            let sampler = self.sampler_of([&d.base.texture_view, &finish, &emissive]);
            let normal_sampler = self.normal_sampler_of(&normal);
            if self.submission.instancing
                && !d.base.transparent
                && d.blend.is_none()
                && let Some(b) = batches.last_mut()
                && b.mesh.shares_buffers(d.mesh)
                && b.image == d.base.texture_view
                && b.normal == normal
                && b.emissive == emissive
                && b.finish == finish
                && b.sampler == sampler
                && b.normal_sampler == normal_sampler
                && b.key == key
                && b.shader == d.shader
            {
                b.count += 1;
            } else {
                batches.push(Batch {
                    mesh: d.mesh,
                    image: d.base.texture_view.clone(),
                    normal,
                    emissive,
                    finish,
                    sampler,
                    normal_sampler,
                    shader: d.shader,
                    key,
                    first: visible,
                    count: 1,
                });
            }
            visible += 1;
        }
        Ok((data, batches))
    }

    /// What the shaders read of one draw, in the order of their structs.
    fn draw_values(
        &self,
        camera: Camera3D,
        d: &Input<'_>,
        key: PipelineKey,
    ) -> GraphicsResult<Vec<f32>> {
        if self.lit {
            if d.lit.is_none() {
                return Err(error("missing lit material"));
            }
            let behind = self.behind.is_some();
            return Ok(surface_values(camera.view_projection, d, key.blend, behind));
        }
        let [x, y, z] = camera.light_direction;
        Ok((camera.view_projection.to_cols_array().into_iter())
            .chain(d.model.to_cols_array())
            .chain(d.base.tint)
            .chain([x, y, z, d.mesh.vertex_base as f32])
            .collect())
    }

    /// The sampler for a material's textures. One without a color texture of
    /// its own gets it as its other maps want it.
    fn sampler_of(&self, views: [&TextureView; 3]) -> Sampler {
        let own = views.into_iter().find_map(|view| self.samplers.get(view));
        own.unwrap_or(&self.sampler).clone()
    }

    fn normal_sampler_of(&self, view: &TextureView) -> Sampler {
        let own = self.normal_samplers.get(view);
        own.unwrap_or(&self.normal_sampler).clone()
    }

    /// Copies the instances, and for lit draws the lights and shadow records,
    /// into their buffers.
    fn upload(
        &mut self,
        gpu: &Gpu,
        data: &mut Vec<u8>,
        lights: Option<&[u8]>,
        shadow: Option<&ShadowBinding>,
    ) -> GraphicsResult<CommandEncoder> {
        if data.is_empty() {
            data.resize(if self.lit { 224 } else { 160 }, 0);
        }
        let instance_size = data.len() as u64;
        let mut changed = quasar_frame::grow_buffer(
            gpu,
            &mut self.instances,
            "3D instances",
            instance_size,
            BufferUsages::STORAGE,
        )?;
        let lights_offset = data.len() as u64;
        let empty_lights;
        let light_data = match lights {
            Some(lights) => lights,
            None => {
                empty_lights = empty_lighting_bytes();
                &empty_lights
            }
        };
        if self.lit {
            data.extend_from_slice(light_data);
            changed |= quasar_frame::grow_buffer(
                gpu,
                &mut self.light_buffer,
                "3D lights",
                light_data.len() as u64,
                BufferUsages::STORAGE,
            )?;
        }
        let shadow_data = shadow.map_or_else(
            ShadowBinding::no_records_bytes,
            ShadowBinding::records_bytes,
        );
        let shadow_offset = data.len() as u64;
        if self.lit {
            data.extend_from_slice(&shadow_data);
            changed |= quasar_frame::grow_buffer(
                gpu,
                &mut self.shadow_buffer,
                "3D shadow records",
                shadow_data.len() as u64,
                BufferUsages::STORAGE,
            )?;
        }
        let view = shadow.map_or(&self.empty_shadow, |s| &s.view);
        changed |= self.last_around != self.around;
        self.last_around.clone_from(&self.around);
        if changed || self.last_shadow.as_ref() != Some(view) || self.groups.len() > 4096 {
            self.groups.clear();
            self.last_shadow = Some(view.clone());
        }
        let mut encoder = gpu.encoder("3D drawing");
        let upload = quasar_frame::staging_buffer(gpu, &encoder, data);
        encoder.copy_buffer_to_buffer(
            &upload,
            0,
            self.instances.as_ref().unwrap(),
            0,
            instance_size,
        );
        if self.lit {
            encoder.copy_buffer_to_buffer(
                &upload,
                lights_offset,
                self.light_buffer.as_ref().unwrap(),
                0,
                light_data.len() as u64,
            );
            encoder.copy_buffer_to_buffer(
                &upload,
                shadow_offset,
                self.shadow_buffer.as_ref().unwrap(),
                0,
                shadow_data.len() as u64,
            );
        }
        Ok(encoder)
    }

    fn draw_group(
        &mut self,
        gpu: &Gpu,
        b: &Batch<'_>,
        shadow: Option<&ShadowBinding>,
    ) -> BindGroup {
        let key = BindingKey {
            vertices: b.mesh.vertices.as_ref().unwrap().clone(),
            instances: self.instances.as_ref().unwrap().clone(),
            image: b.image.clone(),
            normal: b.normal.clone(),
            emissive: b.emissive.clone(),
            finish: b.finish.clone(),
            sampler: b.sampler.clone(),
            normal_sampler: b.normal_sampler.clone(),
        };
        self.group(gpu, key, shadow)
    }

    fn group(&mut self, gpu: &Gpu, key: BindingKey, shadow: Option<&ShadowBinding>) -> BindGroup {
        if let Some(group) = self.groups.get(&key) {
            return group.clone();
        }
        let mut entries = vec![
            BindGroupEntry {
                binding: 0,
                resource: BindingResource::TextureView(&key.image),
            },
            BindGroupEntry {
                binding: 1,
                resource: key.vertices.as_entire_binding(),
            },
            BindGroupEntry {
                binding: 2,
                resource: self.batch_buffer.as_entire_binding(),
            },
            BindGroupEntry {
                binding: 7,
                resource: key.instances.as_entire_binding(),
            },
            BindGroupEntry {
                binding: 16,
                resource: BindingResource::Sampler(&key.sampler),
            },
        ];
        if self.lit {
            entries.extend([
                BindGroupEntry {
                    binding: 3,
                    resource: self.light_buffer.as_ref().unwrap().as_entire_binding(),
                },
                BindGroupEntry {
                    binding: 4,
                    resource: BindingResource::TextureView(&key.normal),
                },
                BindGroupEntry {
                    binding: 5,
                    resource: BindingResource::TextureView(
                        shadow.map_or(&self.empty_shadow, |s| &s.view),
                    ),
                },
                BindGroupEntry {
                    binding: 6,
                    resource: self.shadow_buffer.as_ref().unwrap().as_entire_binding(),
                },
                BindGroupEntry {
                    binding: 20,
                    resource: BindingResource::Sampler(&key.normal_sampler),
                },
                BindGroupEntry {
                    binding: 21,
                    resource: BindingResource::Sampler(&self.comparison),
                },
                BindGroupEntry {
                    binding: 22,
                    resource: BindingResource::TextureView(&key.emissive),
                },
                BindGroupEntry {
                    binding: 23,
                    resource: BindingResource::TextureView(&key.finish),
                },
                BindGroupEntry {
                    binding: 29,
                    resource: BindingResource::TextureView(
                        self.behind.as_ref().unwrap_or(&self.emissive),
                    ),
                },
            ]);
            entries.extend(bind_entries(
                self.around
                    .as_ref()
                    .unwrap_or(&self.nothing_around)
                    .bindings(),
            ));
        }
        let group = gpu.device.create_bind_group(&BindGroupDescriptor {
            label: Some("3D draw"),
            layout: &self.bindings,
            entries: &entries,
        });
        self.groups.insert(key, group.clone());
        group
    }

    /// The target's depth, or one of this renderer's own of the same size.
    fn depth_view(&mut self, gpu: &Gpu, target: &RenderTarget) -> GraphicsResult<TextureView> {
        if let Some(d) = &target.depth {
            return Ok(d.clone());
        }
        let size = (target.width, target.height);
        if !self.depths.contains_key(&size) {
            if self.depths.len() >= 4 {
                self.depths.clear();
            }
            self.depths.insert(
                size,
                texture_2d(
                    &gpu.device,
                    "3D depth",
                    target.width,
                    target.height,
                    TextureFormat::Depth32Float,
                    TextureUsages::RENDER_ATTACHMENT,
                )?
                .create_view(&Default::default()),
            );
        }
        Ok(self.depths[&size].clone())
    }

    pub(crate) fn set_behind(&mut self, behind: Option<&TextureView>) {
        if self.behind.as_ref() != behind {
            self.behind = behind.cloned();
            self.groups.clear();
        }
    }

    /// Forgets a texture that is not drawn any more.
    pub(crate) fn remove_texture(&mut self, view: &TextureView) {
        self.samplers.remove(view);
        self.normal_samplers.remove(view);
        self.groups.retain(|key, _| {
            [&key.image, &key.normal, &key.emissive, &key.finish]
                .iter()
                .all(|v| *v != view)
        });
    }
    pub(crate) fn release(&mut self) {
        self.groups.clear();
        self.instances = None;
        self.light_buffer = None;
        self.shadow_buffer = None;
        self.last_shadow = None;
        self.around = None;
        self.last_around = None;
        self.behind = None;
        self.pipelines.clear();
        self.scene = None;
        self.depths.clear();
        self.samplers.clear();
        self.normal_samplers.clear();
        self.released = true;
    }
}

/// Most pipelines of materials' shaders that are kept.
const MOST_SHADER_PIPELINES: usize = 512;

/// What a pipeline binds that draws with the shader of a material: `first`,
/// and what the shader has.
pub(crate) fn shader_layout(
    gpu: &Gpu,
    first: &BindGroupLayout,
    shader: &ShaderMaterial,
) -> PipelineLayout {
    gpu.device
        .create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("3D layout with a shader"),
            bind_group_layouts: &[Some(first), Some(shader.layout())],
            immediate_size: 0,
        })
}

/// Its modules and `shader`'s variant; without one, they have a `main`.
fn pipeline(
    gpu: &Gpu,
    layout: &PipelineLayout,
    [vertex, fragment]: [&ShaderModule; 2],
    shader: Option<&ShaderMaterial>,
    key: PipelineKey,
) -> GraphicsResult<RenderPipeline> {
    let entry = |own| Some(if shader.is_some() { own } else { "main" });
    let constants = shader.map_or(Vec::new(), ShaderMaterial::constants);
    let options = || PipelineCompilationOptions {
        constants: &constants,
        ..Default::default()
    };
    let mut targets = vec![Some(ColorTargetState {
        format: key.format,
        blend: key.blend.map(BlendMode::state),
        write_mask: ColorWrites::ALL,
    })];
    targets.extend(key.extras.iter().flatten().map(|format| {
        Some(ColorTargetState {
            format: *format,
            blend: None,
            write_mask: ColorWrites::ALL,
        })
    }));
    checked(gpu, || {
        gpu.create_render_pipeline(&RenderPipelineDescriptor {
            label: Some("3D pipeline"),
            layout: Some(layout),
            vertex: VertexState {
                module: vertex,
                entry_point: entry("shaped_vertex"),
                compilation_options: options(),
                buffers: &[],
            },
            primitive: PrimitiveState {
                cull_mode: key.cull.then_some(Face::Back),
                front_face: if key.mirrored {
                    FrontFace::Cw
                } else {
                    FrontFace::Ccw
                },
                ..Default::default()
            },
            depth_stencil: Some(DepthStencilState {
                format: TextureFormat::Depth32Float,
                depth_write_enabled: Some(key.depth_write),
                depth_compare: Some(CompareFunction::LessEqual),
                stencil: Default::default(),
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(FragmentState {
                module: fragment,
                entry_point: entry("shaded_surface"),
                compilation_options: options(),
                targets: &targets,
            }),
            multiview_mask: None,
            cache: None,
        })
    })
}

/// What the shaders read of a lit draw. `behind` says whether glass has a
/// picture to show.
fn surface_values(
    view_projection: Mat4,
    d: &Input<'_>,
    blend: Option<BlendMode>,
    behind: bool,
) -> Vec<f32> {
    let mut values: Vec<_> = (view_projection.to_cols_array().into_iter())
        .chain(d.model.to_cols_array())
        .chain(d.base.tint)
        .collect();
    let Some(lit) = d.lit else {
        return values;
    };
    values.extend(lit.parameters());
    let blended = blended(d, behind);
    values[35] *= blended.unwrap_or(1.);
    values[46] = f32::from(d.receives_shadows)
        + if d.mesh.face_policy == MeshFacePolicy::DoubleSided {
            2.
        } else {
            0.
        }
        + if d.mesh.opaque_alpha && blended.is_none() {
            4.
        } else {
            0.
        }
        + if blend.is_none() { 8. } else { 0. };
    if lit.shading == ShadingModel::Realistic {
        values[39] = d.finish.map_or(0., |f| f.occlusion);
    }
    values[47] = f32::from(d.normal.is_some());
    values.extend(d.normal.map_or([1., 1., 0., 1.], |n| {
        [
            n.uv_scale[0],
            n.uv_scale[1],
            n.strength,
            if n.flip_y { -1. } else { 1. },
        ]
    }));
    values.extend([
        d.mesh.vertex_base as f32,
        f32::from(d.emissive.is_some_and(|e| e.srgb)),
        // How fog adds to it.
        match blend {
            None | Some(BlendMode::Alpha) => 0.,
            Some(BlendMode::Additive) => 1.,
            Some(BlendMode::Premultiplied) => 2.,
        },
        if behind { lit.through() } else { 0. },
    ]);
    values
}

/// How opaque glass is drawn that has no picture of what is behind it.
fn blended(d: &Input<'_>, behind: bool) -> Option<f32> {
    let lit = d.lit.filter(|_| !behind)?;
    (lit.through() > 0.).then(|| {
        let [r, g, b, _] = lit.base.tint;
        glass_opacity(lit.transmission, [r, g, b])
    })
}

pub struct RenderState3D {
    core: Core3D,
}
impl RenderState3D {
    pub fn new(gpu: &Gpu) -> GraphicsResult<Self> {
        Self::with_submission(gpu, SubmissionConfig::default())
    }
    pub fn with_submission(gpu: &Gpu, submission: SubmissionConfig) -> GraphicsResult<Self> {
        Ok(Self {
            core: Core3D::new(gpu, false, submission, None)?,
        })
    }
    pub fn prepare(
        &mut self,
        gpu: &Gpu,
        target: &RenderTarget,
        camera: Camera3D,
        draws: &[Draw3D<'_>],
        options: PassOptions,
    ) -> GraphicsResult<Prepared3D> {
        let input: Vec<_> = draws
            .iter()
            .map(|d| Input {
                mesh: d.mesh,
                model: d.model,
                base: &d.material,
                lit: None,
                normal: None,
                emissive: None,
                finish: None,
                shader: None,
                receives_shadows: false,
                blend: None,
            })
            .collect();
        self.core
            .prepare(gpu, target, camera, &input, options, None, None)
    }
    pub fn work_stats(&self) -> RenderWork {
        self.core.work
    }
    #[cfg(feature = "diagnostics")]
    pub fn set_diagnostics(&mut self, d: quasar_diagnostics::Diagnostics) {
        self.core.diagnostics = d;
    }
    pub fn clear_bindings(&mut self, _gpu: &Gpu) -> GraphicsResult<()> {
        self.core.samplers.clear();
        self.core.groups.clear();
        Ok(())
    }
    pub fn release_targets(&mut self, _gpu: &Gpu) -> GraphicsResult<()> {
        self.core.depths.clear();
        Ok(())
    }
    pub fn release(&mut self, _gpu: &Gpu) -> GraphicsResult<()> {
        self.core.release();
        Ok(())
    }
}
