//! Normal-mapped materials on the same forward-lighting pipeline.
use super::*;
use quasar_math::Mat4;
pub const DEFAULT_SURFACE_FRAGMENT_SHADER: &str = crate::DEFAULT_LIT_FRAGMENT_SHADER;
#[derive(Clone, Debug)]
pub struct NormalMap {
    pub texture_view: TextureView,
    pub strength: f32,
    pub flip_y: bool,
    pub uv_scale: [f32; 2],
}
impl NormalMap {
    pub fn new(texture_view: &TextureView) -> Self {
        Self {
            texture_view: texture_view.clone(),
            strength: 1.,
            flip_y: false,
            uv_scale: [1.; 2],
        }
    }
}
/// A texture that scales the material's emissive colour per texel (glowing
/// veins, lit windows, eyes). Sampled with the base texture's UVs and
/// sampler; `srgb` decodes colour-encoded maps (glTF emissive maps are).
#[derive(Clone, Debug)]
pub struct EmissiveMap {
    pub texture_view: TextureView,
    pub srgb: bool,
}
impl EmissiveMap {
    pub fn new(texture_view: &TextureView) -> Self {
        Self {
            texture_view: texture_view.clone(),
            srgb: true,
        }
    }
}
/// How metallic, rough and open a [`ShadingModel::Realistic`] surface is,
/// per texel, in the layout of glTF: openness (ambient occlusion) in red,
/// roughness in green, metal in blue. It scales the material's own values.
/// Not color data: never decoded. Sampled with the base texture's UVs.
#[derive(Clone, Debug)]
pub struct FinishMap {
    pub texture_view: TextureView,
    /// How much of the openness counts, from 0 to 1.
    pub occlusion: f32,
}
#[derive(Clone, Debug)]
pub struct SurfaceMaterial {
    pub lit: LitMaterial,
    pub normal_map: Option<NormalMap>,
    /// Per-texel glow: `lit.emissive` times this map.
    pub emissive_map: Option<EmissiveMap>,
    pub finish_map: Option<FinishMap>,
    pub receives_shadows: bool,
    /// A shader of your own that changes all of the above in each place, or
    /// moves its vertices. It is told the time with
    /// [`SurfaceRenderState3D::set_time`].
    pub shader: Option<ShaderMaterial>,
    /// How it combines with what is behind it; `None` is
    /// [`BlendMode::Alpha`] for a transparent material and no blending for
    /// an opaque one. Draws of [`SurfaceRenderState3D::prepare_transparent`]
    /// have their own instead.
    pub blend: Option<BlendMode>,
}
impl From<LitMaterial> for SurfaceMaterial {
    fn from(lit: LitMaterial) -> Self {
        Self {
            lit,
            normal_map: None,
            emissive_map: None,
            finish_map: None,
            receives_shadows: true,
            shader: None,
            blend: None,
        }
    }
}
pub struct SurfaceDraw3D<'a> {
    pub mesh: &'a Mesh,
    pub model: Mat4,
    pub material: SurfaceMaterial,
}
impl<'a> SurfaceDraw3D<'a> {
    pub fn shadow_caster(&self) -> ShadowCaster<'a> {
        ShadowCaster {
            mesh: self.mesh,
            model: self.model,
            texture_view: self.material.lit.base.texture_view.clone(),
            alpha_cutoff: self.material.lit.alpha_cutoff,
            opacity: self.material.lit.base.tint[3],
            shader: self.material.shader.clone(),
            revision: 0,
        }
    }
}
pub struct SurfaceRenderState3D {
    pub(crate) core: Core3D,
    max_lights: usize,
    options: LightingOptions,
    max_shadows: usize,
}
impl SurfaceRenderState3D {
    pub fn new(gpu: &Gpu, max_lights: usize, max_shadows: usize) -> GraphicsResult<Self> {
        Self::with_submission(gpu, max_lights, max_shadows, SubmissionConfig::default())
    }
    pub fn with_submission(
        gpu: &Gpu,
        max_lights: usize,
        max_shadows: usize,
        submission: SubmissionConfig,
    ) -> GraphicsResult<Self> {
        Self::build(gpu, max_lights, max_shadows, submission, None)
    }
    /// A WGSL fragment entry point that uses the binding layout documented in the guide.
    pub fn with_fragment_shader(
        gpu: &Gpu,
        max_lights: usize,
        max_shadows: usize,
        fragment: &str,
    ) -> GraphicsResult<Self> {
        let submission = SubmissionConfig::default();
        Self::build(gpu, max_lights, max_shadows, submission, Some(fragment))
    }
    fn build(
        gpu: &Gpu,
        max_lights: usize,
        max_shadows: usize,
        submission: SubmissionConfig,
        fragment: Option<&str>,
    ) -> GraphicsResult<Self> {
        if max_lights > 4096 {
            return Err(error("light budget exceeds 4096"));
        }
        if max_shadows > MAX_SHADOW_MAPS {
            return Err(error("shadow budget exceeds 512"));
        }
        Ok(Self {
            core: Core3D::new(gpu, true, submission, fragment)?,
            max_lights,
            options: LightingOptions::default(),
            max_shadows,
        })
    }
    /// Attachments after the colour that a [`with_fragment_shader`]
    /// program writes at `@location(1)`, `@location(2)` and so on, in
    /// order (at most 7): the G-buffers of a shader pack's geometry
    /// program (`quasar-render-graph`'s `DataPipeline::geometry_program`
    /// for `entities`, `hand` and the like). Cleared to zero when the pass
    /// clears colour, kept otherwise. An empty list goes back to colour
    /// only. Needs a program: the built-in shading writes colour only.
    ///
    /// [`with_fragment_shader`]: Self::with_fragment_shader
    pub fn set_program_outputs(
        &mut self,
        outputs: Vec<(TextureView, TextureFormat)>,
    ) -> GraphicsResult<()> {
        if outputs.len() > 7 {
            return Err(error("at most 7 program outputs after the colour"));
        }
        if !outputs.is_empty() && !self.core.custom_fragment {
            return Err(error(
                "program outputs need a fragment program (with_fragment_shader)",
            ));
        }
        self.core.outputs = outputs;
        Ok(())
    }
    /// The lights of the next pass; what is around goes with them.
    pub(crate) fn light_bytes(
        &mut self,
        camera: LitCamera3D,
        lighting: Lighting<'_>,
    ) -> GraphicsResult<Vec<u8>> {
        self.core.around = lighting.indirect.map(crate::indirect::views);
        encode_lighting_with(camera, lighting, self.max_lights, &self.options)
    }
    #[allow(
        clippy::too_many_arguments,
        reason = "Explicit caller-owned pass inputs preserve independent composition."
    )]
    pub fn prepare(
        &mut self,
        gpu: &Gpu,
        target: &RenderTarget,
        camera: LitCamera3D,
        lighting: Lighting<'_>,
        draws: &[SurfaceDraw3D<'_>],
        shadows: Option<&ShadowBinding>,
        options: impl Into<LitPassOptions>,
    ) -> GraphicsResult<Prepared3D> {
        let materials: Vec<&SurfaceMaterial> = draws.iter().map(|d| &d.material).collect();
        self.validate(&lighting, &materials, shadows)?;
        if lighting.output_color_space == ColorSpace::Srgb && target.format.is_srgb() {
            return Err(error(
                "use a linear target for blending; encode sRGB only once",
            ));
        }
        let data = self.light_bytes(camera, lighting)?;
        let input: Vec<_> = draws
            .iter()
            .map(|d| Input {
                mesh: d.mesh,
                model: d.model,
                base: &d.material.lit.base,
                lit: Some(&d.material.lit),
                normal: d.material.normal_map.as_ref(),
                emissive: d.material.emissive_map.as_ref(),
                finish: d.material.finish_map.as_ref(),
                receives_shadows: d.material.receives_shadows,
                shader: d.material.shader.as_ref(),
                blend: d.material.blend,
            })
            .collect();
        self.core.prepare(
            gpu,
            target,
            Camera3D {
                view_projection: camera.view_projection,
                light_direction: [0., 1., 0.],
            },
            &input,
            options.into().pass,
            Some(&data),
            shadows,
        )
    }
    pub(crate) fn validate(
        &self,
        lighting: &Lighting<'_>,
        materials: &[&SurfaceMaterial],
        shadows: Option<&ShadowBinding>,
    ) -> GraphicsResult<()> {
        if shadows.is_some_and(|s| s.records.len() > self.max_shadows)
            || !materials.iter().all(|m| is_valid(m))
        {
            return Err(error(
                "invalid normal map/material or shadow budget exceeded",
            ));
        }
        if lighting.output_color_space == ColorSpace::Srgb
            && materials
                .iter()
                .any(|m| m.lit.base.transparent || m.blend.is_some())
        {
            return Err(error(
                "use a linear target for blending; encode sRGB only once",
            ));
        }
        if let Some(binding) = shadows {
            for record in &binding.records {
                if lighting.lights.get(record[16] as usize).is_none() {
                    return Err(error("shadow map must reference a supplied light"));
                }
            }
        }
        Ok(())
    }
    pub fn set_texture_sampler(
        &mut self,
        _gpu: &Gpu,
        view: &TextureView,
        sampler: &Sampler,
        normal: bool,
    ) -> GraphicsResult<()> {
        if normal {
            &mut self.core.normal_samplers
        } else {
            &mut self.core.samplers
        }
        .insert(view.clone(), sampler.clone());
        Ok(())
    }
    /// Forgets the samplers of a texture and what was bound with it, so that
    /// its memory is free once nothing else holds it.
    pub fn remove_texture_sampler(&mut self, view: &TextureView) {
        self.core.remove_texture(view);
    }
    pub fn work_stats(&self) -> RenderWork {
        self.core.work
    }
    /// Fog for every later pass of this state (opaque and transparent):
    /// distance, height and scattering (see [`Fog`]). Matches the voxel
    /// renderer's fog so meshes fade into the same haze as blocks.
    pub fn set_fog(&mut self, fog: Option<Fog>) -> GraphicsResult<()> {
        if fog.is_some_and(|f| !f.valid()) {
            return Err(error(
                "fog needs a non-negative colour, 0 <= start < end, valid height fog and scattering",
            ));
        }
        self.options.fog = fog;
        Ok(())
    }
    /// The time in seconds for every later pass, for materials with a
    /// [`shader`](SurfaceMaterial::shader).
    pub fn set_time(&mut self, seconds: f32) {
        self.core.time = seconds;
    }
    /// What materials with [`LitMaterial::transmission`] show, for every later
    /// pass: a [`SceneCopy`] of what is drawn so far. Without one they are
    /// blended with what is behind them, and don't bend or blur it.
    pub fn set_behind(&mut self, behind: Option<&TextureView>) {
        self.core.set_behind(behind);
    }
    pub fn fog(&self) -> Option<Fog> {
        self.options.fog
    }
    /// Band settings for [`ShadingModel::Toon`] materials.
    pub fn set_toon(&mut self, toon: ToonSettings) -> GraphicsResult<()> {
        if !toon.valid() {
            return Err(error(
                "toon shading needs 1..=16 bands, softness 0..=1 and rim >= 0",
            ));
        }
        self.options.toon = toon;
        Ok(())
    }
    pub fn toon(&self) -> ToonSettings {
        self.options.toon
    }
    /// Light clustering used once a pass has enough positional lights.
    pub fn set_light_clusters(&mut self, clusters: LightClusters) -> GraphicsResult<()> {
        if !clusters.valid() {
            return Err(error("invalid light cluster settings"));
        }
        self.options.clusters = clusters;
        Ok(())
    }
    pub fn light_clusters(&self) -> LightClusters {
        self.options.clusters
    }
    #[cfg(feature = "diagnostics")]
    pub fn set_diagnostics(&mut self, d: quasar_diagnostics::Diagnostics) {
        self.core.diagnostics = d;
    }
    pub fn clear_bindings(&mut self, _gpu: &Gpu) -> GraphicsResult<()> {
        self.core.groups.clear();
        self.core.samplers.clear();
        self.core.normal_samplers.clear();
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

pub(crate) fn is_valid(m: &SurfaceMaterial) -> bool {
    let scales = |n: &NormalMap| {
        let mut scales = n.uv_scale.iter();
        scales.all(|x| (1e-6..=10000.).contains(&x.abs()))
    };
    m.lit.valid()
        && (m.finish_map.as_ref()).is_none_or(|f| (0. ..=1.).contains(&f.occlusion))
        && (m.normal_map.as_ref()).is_none_or(|n| (0. ..=8.).contains(&n.strength) && scales(n))
}
