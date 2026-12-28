//! Explicit, bounded shadow passes on the caller's device. No scene/object registry.
use super::*;
use crate::shadow_pass::{DrawMap, ShadowPass};
use quasar_math::Mat4;

/// Most maps for one pass.
pub const MAX_SHADOW_MAPS: usize = 512;
/// Numbers in the record of a map, as `Shadow` in lighting.wgsl.
pub(crate) const RECORD: usize = 28;
/// Where the light's number is in a record.
const LIGHT: usize = 16;
/// Where the record with a light's number says which map is its first (from 1).
const FIRST: usize = 27;
/// A light's number is below this.
const MOST_LIGHTS: usize = 4096;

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
    /// Maps per preparation, 1..=16 (a [`ShadowAtlas`] has more): one per view, so one for a spot light,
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
    /// The shader of its material: what it makes see-through or moves is so
    /// in the shadow too.
    pub shader: Option<ShaderMaterial>,
    /// Another number whenever the vertices of `mesh` were written again, as
    /// for something that bends. A [`ShadowAtlas`] keeps maps in which nothing
    /// changed.
    pub revision: u64,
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
    pub triangles: usize,
    pub uniform_upload_bytes: usize,
    pub allocated_depth_bytes: u64,
}
/// The maps of one [`ShadowRenderState3D::prepare`]. It keeps their texture alive.
#[derive(Clone, Debug)]
pub struct ShadowBinding {
    pub(crate) view: TextureView,
    pub(crate) records: Vec<[f32; RECORD]>,
}
impl ShadowBinding {
    pub fn texture_view(&self) -> &TextureView {
        &self.view
    }
    /// [`Self::records_bytes`] for shaders whose positions are relative to
    /// `origin` (camera-relative rendering): each map's matrix becomes
    /// `view_projection · translate(origin)`, computed in `f64`.
    pub fn records_bytes_rebased(&self, origin: [f64; 3]) -> Vec<u8> {
        self.encoded(|record| {
            let m: [f64; 16] = std::array::from_fn(|i| f64::from(record[i]));
            // Column 3 += M · (origin, 0).
            for row in 0..4 {
                let shift: f64 = (0..3).map(|c| m[c * 4 + row] * origin[c]).sum();
                record[12 + row] = (m[12 + row] + shift) as f32;
            }
        })
    }
    /// The shadow records storage buffer read by [`crate::LIGHTING_WGSL`]
    /// (header plus one record per map), for external pipelines.
    pub fn records_bytes(&self) -> Vec<u8> {
        self.encoded(|_| {})
    }
    /// For [`crate::LIGHTING_WGSL`] in a pass without shadows.
    pub fn no_records_bytes() -> Vec<u8> {
        bytes([0.; 4 + RECORD])
    }
    fn encoded(&self, change: impl Fn(&mut [f32; RECORD])) -> Vec<u8> {
        let mut records = self.records.clone();
        records.iter_mut().for_each(change);
        // The maps of a light follow each other, and the record with the
        // light's number says where they begin.
        records.sort_by(|a, b| a[LIGHT].total_cmp(&b[LIGHT]));
        let count = records.len();
        let lights = records.last().map_or(0, |r| r[LIGHT] as usize + 1);
        let firsts: Vec<_> = (0..count)
            .filter(|i| *i == 0 || records[i - 1][LIGHT] != records[*i][LIGHT])
            .map(|i| (records[i][LIGHT] as usize, i))
            .collect();
        records.resize(count.max(lights).max(1), [0.; RECORD]);
        for (light, first) in firsts {
            records[light][FIRST] = first as f32 + 1.;
        }
        let head = [count as f32, 0., 0., 0.];
        bytes(head.into_iter().chain(records.into_iter().flatten()))
    }
    pub fn map_count(&self) -> usize {
        self.records.len()
    }
}
pub struct PreparedShadows {
    pub commands: CommandBuffer,
    pub stats: ShadowStats,
    pub(crate) binding: ShadowBinding,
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
pub struct ShadowRenderState3D {
    config: ShadowConfig,
    pass: ShadowPass,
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
            || !shadow_pass::is_valid_bias(&self.raster_bias)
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
        config.validate(gpu)?;
        submission.validate(gpu)?;
        Ok(Self {
            pass: ShadowPass::new(gpu, config.raster_bias)?,
            config,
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
        next.pass.samplers = self.pass.samplers.clone();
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
        self.pass.forget(view);
    }
    pub fn work_stats(&self) -> RenderWork {
        self.work
    }
    #[cfg(feature = "diagnostics")]
    pub fn set_diagnostics(&mut self, d: quasar_diagnostics::Diagnostics) {
        self.diagnostics = d;
    }
    /// The time in seconds for every later map, for casters with a
    /// [`shader`](ShadowCaster::shader).
    pub fn set_time(&mut self, seconds: f32) {
        self.pass.time = seconds;
    }
    pub fn set_texture_sampler(
        &mut self,
        _gpu: &Gpu,
        view: &TextureView,
        sampler: &Sampler,
    ) -> GraphicsResult<()> {
        self.pass.samplers.insert(view.clone(), sampler.clone());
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
            if views.iter().any(|v| !v.is_valid()) {
                return Err(error("invalid shadow matrix/light/settings/caster"));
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
            let mut gathered = Vec::new();
            let mut records = Vec::new();
            for (layer, v) in views.iter().enumerate() {
                let sees = Visibility::new(self.submission.frustum_culling, v.view_projection);
                let seen = (v.casters.iter()).filter(|c| sees.intersects(c.mesh, c.model));
                let merge = self.submission.instancing;
                let one = self.pass.gather(v.view_projection, seen, merge);
                work.visible += one.count();
                if work.visible > self.config.max_casters
                    || work.visible > self.submission.max_instances
                {
                    return Err(error("shadow caster budget exceeded"));
                }
                work.draws += one.draws();
                stats.triangles += one.triangles();
                gathered.push(one);
                let whole = (layer, [0., 0., 1.], self.config.resolution);
                records.push(record(
                    v.light_index,
                    &v.view_projection,
                    &v.settings,
                    whole,
                ));
            }
            work.culled = total - work.visible;
            stats.draws = work.draws;
            let to: Vec<_> = (gathered.iter().zip(&target.layers))
                .map(|(gathered, layer)| DrawMap {
                    gathered,
                    depth: layer.into(),
                    clear: true,
                })
                .collect();
            let mut encoder = gpu.encoder("shadow maps");
            stats.uniform_upload_bytes = self.pass.draw(gpu, &mut encoder, &to)?;
            work.instance_upload_bytes = stats.uniform_upload_bytes;
            self.work = work;
            #[cfg(feature = "diagnostics")]
            self.work.report(&self.diagnostics);
            Ok(PreparedShadows {
                commands: encoder.finish(),
                stats,
                binding: ShadowBinding {
                    view: target.view.clone(),
                    records,
                },
            })
        })?
    }
    pub fn clear_bindings(&mut self, _gpu: &Gpu) -> GraphicsResult<()> {
        self.pass.clear();
        Ok(())
    }
    pub fn release(&mut self, _gpu: &Gpu) -> GraphicsResult<()> {
        self.released = true;
        self.pass.clear();
        Ok(())
    }
}

/// What the shader reads of a map in `place`: the layer, and the left, top and
/// size of the part of it, from 0 to 1, that is `resolution` pixels wide.
pub(crate) fn record(
    light: usize,
    view_projection: &Mat4,
    settings: &ShadowSettings,
    (layer, area, resolution): (usize, [f32; 3], u32),
) -> [f32; RECORD] {
    let mut record = [0.; RECORD];
    record[..16].copy_from_slice(&view_projection.to_cols_array());
    record[16..24].copy_from_slice(&[
        light as f32,
        layer as f32,
        settings.bias,
        settings.normal_bias,
        1. / resolution as f32,
        settings.filter.radius(),
        settings.strength,
        f32::from(settings.filter == ShadowFilter::Smooth),
    ]);
    record[24..27].copy_from_slice(&area);
    record
}

impl ShadowSettings {
    pub(crate) fn is_valid(&self) -> bool {
        (0. ..=0.1).contains(&self.bias)
            && self.normal_bias.is_finite()
            && self.normal_bias >= 0.
            && (0. ..=1.).contains(&self.strength)
    }
}

impl ShadowCaster<'_> {
    pub(crate) fn is_valid(&self) -> bool {
        self.mesh.vertices.is_some()
            && self.mesh.indices.is_some()
            && mesh::invertible_affine(self.model)
            && (0. ..=1.).contains(&self.alpha_cutoff)
            && (0. ..=1.).contains(&self.opacity)
    }
}

pub(crate) fn is_valid_view(light: usize, view_projection: &Mat4) -> bool {
    light < MOST_LIGHTS && view_projection.is_finite() && *view_projection != Mat4::ZERO
}

impl ShadowView<'_> {
    fn is_valid(&self) -> bool {
        is_valid_view(self.light_index, &self.view_projection)
            && self.settings.is_valid()
            && self.casters.iter().all(ShadowCaster::is_valid)
    }
}
