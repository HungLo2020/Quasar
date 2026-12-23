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
        }
    }
}
pub struct SurfaceRenderState3D {
    pub(crate) lit: LitRenderState3D,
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
        if max_shadows > 16 {
            return Err(error("shadow budget exceeds 16"));
        }
        Ok(Self {
            lit: LitRenderState3D::with_submission(gpu, max_lights, submission)?,
            max_shadows,
        })
    }
    pub fn with_fragment_shader(
        gpu: &Gpu,
        max_lights: usize,
        max_shadows: usize,
        fragment: &str,
    ) -> GraphicsResult<Self> {
        if max_shadows > 16 {
            return Err(error("shadow budget exceeds 16"));
        }
        Ok(Self {
            lit: LitRenderState3D::with_fragment_shader(gpu, max_lights, fragment)?,
            max_shadows,
        })
    }
    /// Attachments after the colour written by the fragment program (see
    /// [`LitRenderState3D::set_program_outputs`]).
    pub fn set_program_outputs(
        &mut self,
        outputs: Vec<(TextureView, TextureFormat)>,
    ) -> GraphicsResult<()> {
        self.lit.set_program_outputs(outputs)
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
        self.validate_refs(&lighting, &materials, shadows)?;
        if lighting.output_color_space == ColorSpace::Srgb && target.format.is_srgb() {
            return Err(error(
                "use a linear target for blending; encode sRGB only once",
            ));
        }
        let data = self.lit.light_bytes(camera, lighting)?;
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
                blend: d.material.blend,
            })
            .collect();
        self.lit.core.prepare(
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
        materials: &[SurfaceMaterial],
        shadows: Option<&ShadowBinding>,
    ) -> GraphicsResult<()> {
        let refs: Vec<&SurfaceMaterial> = materials.iter().collect();
        self.validate_refs(lighting, &refs, shadows)
    }
    fn validate_refs(
        &self,
        lighting: &Lighting<'_>,
        materials: &[&SurfaceMaterial],
        shadows: Option<&ShadowBinding>,
    ) -> GraphicsResult<()> {
        if shadows.is_some_and(|s| s.records.len() > self.max_shadows)
            || materials.iter().any(|m| {
                !m.lit.valid()
                    || (m.finish_map.as_ref()).is_some_and(|f| !(0. ..=1.).contains(&f.occlusion))
                    || m.normal_map.as_ref().is_some_and(|n| {
                        !n.strength.is_finite()
                            || !(0. ..=8.).contains(&n.strength)
                            || n.uv_scale
                                .iter()
                                .any(|x| !x.is_finite() || x.abs() < 1e-6 || x.abs() > 10000.)
                    })
            })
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
            &mut self.lit.core.normal_samplers
        } else {
            &mut self.lit.core.samplers
        }
        .insert(view.clone(), sampler.clone());
        Ok(())
    }
    /// Forgets the samplers of a texture and what was bound with it, so that
    /// its memory is free once nothing else holds it.
    pub fn remove_texture_sampler(&mut self, view: &TextureView) {
        self.lit.core.remove_texture(view);
    }
    pub fn work_stats(&self) -> RenderWork {
        self.lit.work_stats()
    }
    /// See [`LitRenderState3D::set_fog`].
    pub fn set_fog(&mut self, fog: Option<Fog>) -> GraphicsResult<()> {
        self.lit.set_fog(fog)
    }
    pub fn fog(&self) -> Option<Fog> {
        self.lit.fog()
    }
    /// See [`LitRenderState3D::set_toon`].
    pub fn set_toon(&mut self, toon: ToonSettings) -> GraphicsResult<()> {
        self.lit.set_toon(toon)
    }
    /// See [`LitRenderState3D::set_light_clusters`].
    pub fn set_light_clusters(&mut self, clusters: LightClusters) -> GraphicsResult<()> {
        self.lit.set_light_clusters(clusters)
    }
    #[cfg(feature = "diagnostics")]
    pub fn set_diagnostics(&mut self, d: quasar_diagnostics::Diagnostics) {
        self.lit.set_diagnostics(d)
    }
    pub fn clear_bindings(&mut self, gpu: &Gpu) -> GraphicsResult<()> {
        self.lit.clear_bindings(gpu)
    }
    pub fn release_targets(&mut self, gpu: &Gpu) -> GraphicsResult<()> {
        self.lit.release_targets(gpu)
    }
    pub fn release(&mut self, gpu: &Gpu) -> GraphicsResult<()> {
        self.lit.release(gpu)
    }
}
