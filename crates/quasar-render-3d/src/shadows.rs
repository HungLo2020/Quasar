//! Explicit, bounded shadow passes on the caller's device. No scene/object registry.
use super::*;
use quasar_math::Mat4;
/// How the edges of shadows are softened.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ShadowFilter {
    /// One comparison.
    #[default]
    Hard,
    /// The average of 3 by 3 comparisons.
    Pcf3,
    /// The average of 5 by 5 comparisons.
    Pcf5,
    /// Without steps, for four lookups: weights that change evenly across
    /// 4 by 4 texels.
    Smooth,
}
impl ShadowFilter {
    fn radius(self) -> f32 {
        match self {
            Self::Hard => 0.,
            Self::Pcf3 => 1.,
            Self::Pcf5 | Self::Smooth => 2.,
        }
    }
}
#[derive(Clone, Copy, Debug)]
pub struct ShadowSettings {
    /// Receiver depth bias in normalized `[0,1]` light depth.
    pub bias: f32,
    /// Receiver offset along the geometric normal in world units.
    pub normal_bias: f32,
    /// Shadow contribution in 0..=1; ambient and emission remain unaffected.
    pub strength: f32,
    pub filter: ShadowFilter,
}
impl Default for ShadowSettings {
    fn default() -> Self {
        Self {
            bias: 0.001,
            normal_bias: 0.015,
            strength: 1.,
            filter: ShadowFilter::Pcf3,
        }
    }
}
/// Explicit budgets for one immutable prepared shadow generation.
#[derive(Clone, Copy, Debug)]
pub struct ShadowConfig {
    /// Square map extent, 32..=4096 subject to device/memory limits.
    pub resolution: u32,
    /// Maps per preparation, 1..=16: one per view, so one for a spot light,
    /// several for cascades or the faces around a point light.
    pub max_maps: usize,
    /// Total visible caster draws across all maps in one preparation.
    pub max_casters: usize,
    /// Budget per prepared depth array, including the minimum two layers.
    /// Applications bound outstanding frames to control total GPU memory.
    pub max_depth_bytes: u64,
    pub raster_bias: DepthBiasState,
}
impl Default for ShadowConfig {
    fn default() -> Self {
        Self {
            resolution: 1024,
            max_maps: 2,
            max_casters: 4096,
            max_depth_bytes: 64 * 1024 * 1024,
            raster_bias: DepthBiasState {
                constant: 1,
                slope_scale: 1.5,
                clamp: 0.,
            },
        }
    }
}
/// Game-owned geometry and transform, with alpha-test coverage for a depth pass.
pub struct ShadowCaster<'a> {
    pub mesh: &'a Mesh,
    pub model: Mat4,
    pub texture_view: TextureView,
    pub alpha_cutoff: f32,
    pub opacity: f32,
}
/// One explicit light-space view; no scene fitting or discovery. A light may
/// have several views (cascades, the six faces around a point light), listed
/// best first: a receiver uses the first one that covers it.
pub struct ShadowView<'a> {
    /// Index into each receiving pass's Lighting::lights slice.
    pub light_index: usize,
    /// Right-handed light matrix with `[0,1]` clip depth.
    pub view_projection: Mat4,
    pub settings: ShadowSettings,
    pub casters: &'a [ShadowCaster<'a>],
}
#[derive(Clone, Copy, Debug, Default)]
pub struct ShadowStats {
    pub maps: usize,
    pub draws: usize,
    pub uniform_upload_bytes: usize,
    pub allocated_depth_bytes: u64,
}
/// The maps of one [`ShadowRenderState3D::prepare`]. It keeps their texture alive.
#[derive(Clone, Debug)]
pub struct ShadowBinding {
    pub(crate) view: TextureView,
    pub(crate) records: Vec<[f32; 24]>,
}
impl ShadowBinding {
    pub fn texture_view(&self) -> &TextureView {
        &self.view
    }
    /// [`Self::records_bytes`] for shaders whose positions are relative to
    /// `origin` (camera-relative rendering): each map's matrix becomes
    /// `view_projection · translate(origin)`, computed in `f64`.
    pub fn records_bytes_rebased(&self, origin: [f64; 3]) -> Vec<u8> {
        let mut values = vec![self.records.len() as f32, 0., 0., 0.];
        for record in &self.records {
            let m: [f64; 16] = std::array::from_fn(|i| f64::from(record[i]));
            let mut rebased = *record;
            // Column 3 += M · (origin, 0).
            for row in 0..4 {
                let shift: f64 = (0..3).map(|c| m[c * 4 + row] * origin[c]).sum();
                rebased[12 + row] = (m[12 + row] + shift) as f32;
            }
            values.extend(rebased);
        }
        if values.len() == 4 {
            values.resize(28, 0.);
        }
        values.into_iter().flat_map(f32::to_ne_bytes).collect()
    }
    /// The shadow records storage buffer read by [`crate::LIGHTING_WGSL`]
    /// (header plus one record per map), for external pipelines.
    pub fn records_bytes(&self) -> Vec<u8> {
        let mut values = vec![self.records.len() as f32, 0., 0., 0.];
        for record in &self.records {
            values.extend(record);
        }
        if values.len() == 4 {
            values.resize(28, 0.);
        }
        values.into_iter().flat_map(f32::to_ne_bytes).collect()
    }
    pub fn map_count(&self) -> usize {
        self.records.len()
    }
}
pub struct PreparedShadows {
    pub commands: CommandBuffer,
    pub stats: ShadowStats,
    binding: ShadowBinding,
}
impl PreparedShadows {
    pub fn binding(&self) -> &ShadowBinding {
        &self.binding
    }
}
/// Caller-owned depth array. Reusing it requires producer/receiver frame batches
/// to remain ordered; `prepare` instead provides independent immutable generations.
#[derive(Clone, Debug)]
pub struct ShadowTarget {
    view: TextureView,
    layers: Vec<TextureView>,
}
impl ShadowTarget {
    /// Depth view of map `index` (one array layer), for external casters
    /// (e.g. voxel renderers) that draw into the same shadow maps after
    /// [`ShadowRenderState3D::prepare_into`] with a load operation.
    pub fn layer_view(&self, index: usize) -> Option<&TextureView> {
        self.layers.get(index)
    }
    /// Draws map `index` into `depth` instead of this target's own layer: a
    /// `Depth32Float` attachment of the same size. The
    /// [`PreparedShadows::binding`] does not see that map.
    pub fn with_layer(mut self, index: usize, depth: TextureView) -> Self {
        if let Some(layer) = self.layers.get_mut(index) {
            *layer = depth;
        }
        self
    }
    pub fn layer_count(&self) -> usize {
        self.layers.len()
    }
    pub fn new(gpu: &Gpu, config: ShadowConfig) -> GraphicsResult<Self> {
        config.validate(gpu)?;
        checked(gpu, || {
            let texture = gpu.device.create_texture(&TextureDescriptor {
                label: Some("shadow target"),
                size: Extent3d {
                    width: config.resolution,
                    height: config.resolution,
                    depth_or_array_layers: config.max_maps.max(2) as u32,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: TextureDimension::D2,
                format: TextureFormat::Depth32Float,
                usage: TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            });
            Self::from_texture(&texture)
        })?
    }
    pub fn from_texture(texture: &Texture) -> GraphicsResult<Self> {
        if texture.dimension() != TextureDimension::D2
            || texture.width() != texture.height()
            || texture.depth_or_array_layers() < 2
            || texture.format() != TextureFormat::Depth32Float
            || texture.sample_count() != 1
            || texture.mip_level_count() != 1
            || !texture
                .usage()
                .contains(TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING)
        {
            return Err(error(
                "shadow target requires a sampled/renderable square Depth32Float array",
            ));
        }
        let view = texture.create_view(&TextureViewDescriptor {
            dimension: Some(TextureViewDimension::D2Array),
            ..Default::default()
        });
        let layers = (0..texture.depth_or_array_layers())
            .map(|layer| {
                texture.create_view(&TextureViewDescriptor {
                    dimension: Some(TextureViewDimension::D2),
                    base_array_layer: layer,
                    array_layer_count: Some(1),
                    ..Default::default()
                })
            })
            .collect();
        Ok(Self { view, layers })
    }
    pub fn texture_view(&self) -> &TextureView {
        &self.view
    }
    pub fn texture(&self) -> &Texture {
        self.view.texture()
    }
}
#[derive(Clone, PartialEq, Eq, Hash)]
struct ShadowGroupKey {
    vertices: Buffer,
    image: TextureView,
    sampler: Sampler,
}
#[derive(Default)]
struct ShadowLayerCache {
    instances: Option<Buffer>,
    groups: HashMap<ShadowGroupKey, BindGroup>,
}
pub struct ShadowRenderState3D {
    config: ShadowConfig,
    layers: Vec<ShadowLayerCache>,
    batch_buffer: Buffer,
    bindings: BindGroupLayout,
    pipeline: RenderPipeline,
    sampler: Sampler,
    samplers: BTreeMap<TextureView, Sampler>,
    submission: SubmissionConfig,
    work: RenderWork,
    released: bool,
    #[cfg(feature = "diagnostics")]
    diagnostics: quasar_diagnostics::Diagnostics,
}
impl ShadowConfig {
    pub fn depth_bytes(self) -> Option<u64> {
        u64::from(self.resolution)
            .checked_mul(u64::from(self.resolution))?
            .checked_mul(self.max_maps.max(2) as u64)?
            .checked_mul(4)
    }
    fn validate(self, gpu: &Gpu) -> GraphicsResult<()> {
        if !(32..=4096).contains(&self.resolution)
            || self.resolution > gpu.device.limits().max_texture_dimension_2d
            || !(1..=16).contains(&self.max_maps)
            || self.max_maps.max(2) as u32 > gpu.device.limits().max_texture_array_layers
            || !(1..=MAX_INSTANCES).contains(&self.max_casters)
            || !self.raster_bias.slope_scale.is_finite()
            || self.raster_bias.slope_scale < 0.
            || self.raster_bias.constant < 0
            || !self.raster_bias.clamp.is_finite()
            || self.depth_bytes().is_none_or(|b| b > self.max_depth_bytes)
        {
            return Err(error(
                "invalid shadow resolution/map/caster/depth-memory budget or raster bias",
            ));
        }
        Ok(())
    }
}
impl ShadowRenderState3D {
    pub fn new(gpu: &Gpu, config: ShadowConfig) -> GraphicsResult<Self> {
        Self::with_submission(gpu, config, SubmissionConfig::default())
    }
    pub fn with_submission(
        gpu: &Gpu,
        config: ShadowConfig,
        submission: SubmissionConfig,
    ) -> GraphicsResult<Self> {
        if gpu.device.limits().max_storage_buffers_per_shader_stage < 2 {
            return Err(error("shadow rendering requires vertex storage buffers"));
        }
        config.validate(gpu)?;
        submission.validate(gpu)?;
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
        let bindings = gpu
            .device
            .create_bind_group_layout(&BindGroupLayoutDescriptor {
                label: Some("shadow resources"),
                entries: &entries,
            });
        let layout = gpu
            .device
            .create_pipeline_layout(&PipelineLayoutDescriptor {
                label: Some("shadow layout"),
                bind_group_layouts: &[Some(&bindings)],
                immediate_size: 0,
            });
        let vertex = checked(gpu, || {
            gpu.device.create_shader_module(ShaderModuleDescriptor {
                label: Some("shadow vertex WGSL"),
                source: ShaderSource::Wgsl(
                    concat!(
                        include_str!("vertices.wgsl"),
                        include_str!("shadow.vert.wgsl")
                    )
                    .into(),
                ),
            })
        })?;
        let fragment = checked(gpu, || {
            gpu.device.create_shader_module(ShaderModuleDescriptor {
                label: Some("shadow alpha WGSL"),
                source: ShaderSource::Wgsl(include_str!("shadow.frag.wgsl").into()),
            })
        })?;
        let pipeline = checked(gpu, || {
            gpu.device
                .create_render_pipeline(&RenderPipelineDescriptor {
                    label: Some("shadow pipeline"),
                    layout: Some(&layout),
                    vertex: VertexState {
                        module: &vertex,
                        entry_point: Some("main"),
                        compilation_options: Default::default(),
                        buffers: &[],
                    },
                    primitive: PrimitiveState {
                        cull_mode: None,
                        ..Default::default()
                    },
                    depth_stencil: Some(DepthStencilState {
                        format: TextureFormat::Depth32Float,
                        depth_write_enabled: Some(true),
                        depth_compare: Some(CompareFunction::LessEqual),
                        stencil: Default::default(),
                        bias: config.raster_bias,
                    }),
                    multisample: Default::default(),
                    fragment: Some(FragmentState {
                        module: &fragment,
                        entry_point: Some("main"),
                        compilation_options: Default::default(),
                        targets: &[],
                    }),
                    multiview_mask: None,
                    cache: None,
                })
        })?;
        let sampler = gpu.device.create_sampler(&SamplerDescriptor {
            mag_filter: FilterMode::Linear,
            min_filter: FilterMode::Linear,
            address_mode_u: AddressMode::Repeat,
            address_mode_v: AddressMode::Repeat,
            ..Default::default()
        });
        Ok(Self {
            layers: (0..config.max_maps)
                .map(|_| ShadowLayerCache::default())
                .collect(),
            batch_buffer: buffer(gpu, "shadow base", &[0; 16], BufferUsages::UNIFORM),
            config,
            bindings,
            pipeline,
            sampler,
            samplers: BTreeMap::new(),
            submission,
            work: RenderWork::default(),
            released: false,
            #[cfg(feature = "diagnostics")]
            diagnostics: quasar_diagnostics::Diagnostics::default(),
        })
    }
    pub fn resize(&mut self, gpu: &Gpu, resolution: u32) -> GraphicsResult<()> {
        let mut next = Self::with_submission(
            gpu,
            ShadowConfig {
                resolution,
                ..self.config
            },
            self.submission,
        )?;
        next.samplers = self.samplers.clone();
        #[cfg(feature = "diagnostics")]
        {
            next.diagnostics = self.diagnostics.clone();
        }
        *self = next;
        Ok(())
    }
    pub fn config(&self) -> ShadowConfig {
        self.config
    }
    /// Forgets the samplers of a texture and what was bound with it, so that
    /// its memory is free once nothing else holds it.
    pub fn remove_texture_sampler(&mut self, view: &TextureView) {
        self.samplers.remove(view);
        for layer in &mut self.layers {
            layer.groups.retain(|key, _| key.image != *view);
        }
    }
    pub fn work_stats(&self) -> RenderWork {
        self.work
    }
    #[cfg(feature = "diagnostics")]
    pub fn set_diagnostics(&mut self, d: quasar_diagnostics::Diagnostics) {
        self.diagnostics = d;
    }
    pub fn set_texture_sampler(
        &mut self,
        _gpu: &Gpu,
        view: &TextureView,
        sampler: &Sampler,
    ) -> GraphicsResult<()> {
        self.samplers.insert(view.clone(), sampler.clone());
        Ok(())
    }
    pub fn create_target(&self, gpu: &Gpu) -> GraphicsResult<ShadowTarget> {
        if self.released {
            return Err(error("shadow renderer released"));
        }
        ShadowTarget::new(gpu, self.config)
    }
    pub fn prepare(
        &mut self,
        gpu: &Gpu,
        views: &[ShadowView<'_>],
    ) -> GraphicsResult<PreparedShadows> {
        let target = self.create_target(gpu)?;
        self.prepare_into(gpu, views, &target)
    }
    /// Encode into a reusable target. Keep each producer and its
    /// receivers together on the queue before another frame writes that target.
    pub fn prepare_into(
        &mut self,
        gpu: &Gpu,
        views: &[ShadowView<'_>],
        target: &ShadowTarget,
    ) -> GraphicsResult<PreparedShadows> {
        checked(gpu, || {
            let total: usize = views.iter().map(|v| v.casters.len()).sum();
            if self.released || views.len() > self.config.max_maps {
                return Err(error("released shadow renderer or map budget exceeded"));
            }
            for v in views {
                if v.light_index >= 4096
                    || !v.view_projection.is_finite()
                    || v.view_projection.to_cols_array().iter().all(|x| *x == 0.)
                    || !v.settings.bias.is_finite()
                    || !(0. ..=0.1).contains(&v.settings.bias)
                    || !v.settings.normal_bias.is_finite()
                    || v.settings.normal_bias < 0.
                    || !v.settings.strength.is_finite()
                    || !(0. ..=1.).contains(&v.settings.strength)
                    || v.casters.iter().any(|c| {
                        c.mesh.vertices.is_none()
                            || c.mesh.indices.is_none()
                            || !mesh::invertible_affine(c.model)
                            || !(0. ..=1.).contains(&c.alpha_cutoff)
                            || !(0. ..=1.).contains(&c.opacity)
                    })
                {
                    return Err(error("invalid shadow matrix/light/settings/caster"));
                }
            }
            let size = target.texture().size();
            if size.width != self.config.resolution
                || size.height != self.config.resolution
                || size.depth_or_array_layers < self.config.max_maps.max(2) as u32
            {
                return Err(error(
                    "shadow target does not match configured resolution/map capacity",
                ));
            }
            let view = target.view.clone();
            let mut encoder = gpu.encoder("shadow maps");
            let mut records = Vec::new();
            let mut stats = ShadowStats {
                maps: views.len(),
                allocated_depth_bytes: u64::from(size.width)
                    * u64::from(size.height)
                    * u64::from(size.depth_or_array_layers)
                    * 4,
                ..Default::default()
            };
            let mut work = RenderWork {
                candidates: total,
                ..Default::default()
            };
            for (layer, v) in views.iter().enumerate() {
                let visibility =
                    Visibility::new(self.submission.frustum_culling, v.view_projection);
                let mut data = Vec::new();
                let mut batches: Vec<(&Mesh, TextureView, Sampler, u32, u32)> = Vec::new();
                let mut count = 0;
                for c in v.casters {
                    if !visibility.intersects(c.mesh, c.model) {
                        work.culled += 1;
                        continue;
                    }
                    data.extend(bytes(
                        v.view_projection
                            .to_cols_array()
                            .iter()
                            .chain(&c.model.to_cols_array())
                            .copied()
                            .chain([c.alpha_cutoff, c.opacity, c.mesh.vertex_base as f32, 0.]),
                    ));
                    let sampler = self
                        .samplers
                        .get(&c.texture_view)
                        .unwrap_or(&self.sampler)
                        .clone();
                    if self.submission.instancing
                        && let Some(b) = batches.last_mut()
                        && b.0.shares_buffers(c.mesh)
                        && b.1 == c.texture_view
                        && b.2 == sampler
                    {
                        b.4 += 1;
                    } else {
                        batches.push((c.mesh, c.texture_view.clone(), sampler, count, 1));
                    }
                    count += 1;
                }
                stats.uniform_upload_bytes += data.len();
                work.visible += count as usize;
                if work.visible > self.config.max_casters
                    || work.visible > self.submission.max_instances
                {
                    return Err(error("shadow caster budget exceeded"));
                }
                work.draws += batches.len();
                stats.draws += batches.len();
                if data.is_empty() {
                    data.resize(144, 0);
                }
                let cache = &mut self.layers[layer];
                if quasar_frame::grow_buffer(
                    gpu,
                    &mut cache.instances,
                    "shadow instances",
                    data.len() as u64,
                    BufferUsages::STORAGE,
                )? || cache.groups.len() > 4096
                {
                    cache.groups.clear();
                }
                let upload = quasar_frame::staging_buffer(gpu, "shadow instance upload", &data);
                encoder.copy_buffer_to_buffer(
                    &upload,
                    0,
                    cache.instances.as_ref().unwrap(),
                    0,
                    data.len() as u64,
                );
                let groups: Vec<_> = batches
                    .iter()
                    .map(|b| {
                        let key = ShadowGroupKey {
                            vertices: b.0.vertices.as_ref().unwrap().clone(),
                            image: b.1.clone(),
                            sampler: b.2.clone(),
                        };
                        if let Some(group) = cache.groups.get(&key) {
                            return group.clone();
                        }
                        let group = gpu.device.create_bind_group(&BindGroupDescriptor {
                            label: Some("shadow draw"),
                            layout: &self.bindings,
                            entries: &bind_entries([
                                (0, BindingResource::TextureView(&b.1)),
                                (1, b.0.vertices.as_ref().unwrap().as_entire_binding()),
                                (2, self.batch_buffer.as_entire_binding()),
                                (7, cache.instances.as_ref().unwrap().as_entire_binding()),
                                (16, BindingResource::Sampler(&b.2)),
                            ]),
                        });
                        cache.groups.insert(key, group.clone());
                        group
                    })
                    .collect();
                let layer_view = &target.layers[layer];
                {
                    let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                        label: Some("shadow depth"),
                        color_attachments: &[],
                        depth_stencil_attachment: Some(RenderPassDepthStencilAttachment {
                            view: layer_view,
                            depth_ops: Some(Operations {
                                load: LoadOp::Clear(1.),
                                store: StoreOp::Store,
                            }),
                            stencil_ops: None,
                        }),
                        ..Default::default()
                    });
                    pass.set_pipeline(&self.pipeline);
                    for (b, group) in batches.iter().zip(&groups) {
                        pass.set_bind_group(0, group, &[]);
                        pass.set_index_buffer(
                            b.0.indices.as_ref().unwrap().slice(..),
                            IndexFormat::Uint32,
                        );
                        pass.draw_indexed(0..b.0.count, 0, b.3..b.3 + b.4);
                    }
                }
                let mut record = [0.; 24];
                record[..16].copy_from_slice(&v.view_projection.to_cols_array());
                record[16..].copy_from_slice(&[
                    v.light_index as f32,
                    layer as f32,
                    v.settings.bias,
                    v.settings.normal_bias,
                    1. / self.config.resolution as f32,
                    v.settings.filter.radius(),
                    v.settings.strength,
                    f32::from(v.settings.filter == ShadowFilter::Smooth),
                ]);
                records.push(record);
            }
            work.instance_upload_bytes = stats.uniform_upload_bytes;
            self.work = work;
            #[cfg(feature = "diagnostics")]
            self.work.report(&self.diagnostics);
            Ok(PreparedShadows {
                commands: encoder.finish(),
                stats,
                binding: ShadowBinding { view, records },
            })
        })?
    }
    pub fn clear_bindings(&mut self, _gpu: &Gpu) -> GraphicsResult<()> {
        self.samplers.clear();
        for layer in &mut self.layers {
            layer.groups.clear();
        }
        Ok(())
    }
    pub fn release(&mut self, _gpu: &Gpu) -> GraphicsResult<()> {
        self.released = true;
        self.samplers.clear();
        self.layers.clear();
        Ok(())
    }
}
