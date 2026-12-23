//! Draws meshes with lights, without shadows or normal maps.
use super::*;
use quasar_math::Mat4;

pub struct LitDraw3D<'a> {
    pub mesh: &'a Mesh,
    pub model: Mat4,
    pub material: LitMaterial,
}

pub struct LitRenderState3D {
    pub(crate) core: Core3D,
    pub(crate) max_lights: usize,
    pub(crate) options: LightingOptions,
}
impl LitRenderState3D {
    pub fn new(gpu: &Gpu, max_lights: usize) -> GraphicsResult<Self> {
        Self::with_submission(gpu, max_lights, SubmissionConfig::default())
    }
    pub fn with_submission(
        gpu: &Gpu,
        max_lights: usize,
        submission: SubmissionConfig,
    ) -> GraphicsResult<Self> {
        if max_lights > 4096 {
            return Err(error("light budget exceeds 4096"));
        }
        Ok(Self {
            core: Core3D::new(gpu, true, submission, None)?,
            max_lights,
            options: LightingOptions::default(),
        })
    }
    /// A WGSL fragment entry point that uses the binding layout documented in the guide.
    pub fn with_fragment_shader(
        gpu: &Gpu,
        max_lights: usize,
        fragment: &str,
    ) -> GraphicsResult<Self> {
        if max_lights > 4096 {
            return Err(error("light budget exceeds 4096"));
        }
        Ok(Self {
            core: Core3D::new(gpu, true, SubmissionConfig::default(), Some(fragment))?,
            max_lights,
            options: LightingOptions::default(),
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
    pub fn fog(&self) -> Option<Fog> {
        self.options.fog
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
    pub fn prepare(
        &mut self,
        gpu: &Gpu,
        target: &RenderTarget,
        camera: LitCamera3D,
        lighting: Lighting<'_>,
        draws: &[LitDraw3D<'_>],
        options: impl Into<LitPassOptions>,
    ) -> GraphicsResult<Prepared3D> {
        if draws.iter().any(|d| !d.material.valid()) {
            return Err(error("invalid lit material"));
        }
        if lighting.output_color_space == ColorSpace::Srgb
            && (target.format.is_srgb() || draws.iter().any(|d| d.material.base.transparent))
        {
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
                base: &d.material.base,
                lit: Some(&d.material),
                normal: None,
                emissive: None,
                finish: None,
                receives_shadows: false,
                blend: None,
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
            None,
        )
    }
    pub fn set_texture_sampler(
        &mut self,
        _gpu: &Gpu,
        view: &TextureView,
        sampler: &Sampler,
    ) -> GraphicsResult<()> {
        self.core.samplers.insert(view.clone(), sampler.clone());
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
