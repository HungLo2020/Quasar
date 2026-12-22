//! The scene's lights, shadows and fog as one bind group, for renderers
//! with shaders of their own.
use super::*;

/// Binds what [`FULL_LIGHTING_WGSL`](crate::FULL_LIGHTING_WGSL) reads as group 0. A
/// shader that begins with that source calls `lit_color` and `apply_fog`,
/// keeps its own things in the groups after it, and is lit like everything
/// else.
pub struct LitGroup {
    layout: BindGroupLayout,
    sampler: Sampler,
    empty: TextureView,
    nothing_around: indirect::Views,
}

impl LitGroup {
    pub fn new(gpu: &Gpu) -> GraphicsResult<Self> {
        let d = &gpu.device;
        let buffer = |binding| BindGroupLayoutEntry {
            binding,
            visibility: ShaderStages::VERTEX_FRAGMENT,
            ty: BindingType::Buffer {
                ty: BufferBindingType::Storage { read_only: true },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let layout = d.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("scene lights"),
            entries: &[
                &[
                    buffer(LIGHTS_BINDING),
                    BindGroupLayoutEntry {
                        binding: SHADOW_TEXTURE_BINDING,
                        visibility: ShaderStages::FRAGMENT,
                        ty: BindingType::Texture {
                            sample_type: TextureSampleType::Depth,
                            view_dimension: TextureViewDimension::D2Array,
                            multisampled: false,
                        },
                        count: None,
                    },
                    buffer(SHADOW_RECORDS_BINDING),
                    BindGroupLayoutEntry {
                        binding: SHADOW_SAMPLER_BINDING,
                        visibility: ShaderStages::FRAGMENT,
                        ty: BindingType::Sampler(SamplerBindingType::Comparison),
                        count: None,
                    },
                ][..],
                &indirect::layout(),
            ]
            .concat(),
        });
        let empty = texture_2d(
            d,
            "no shadows",
            1,
            1,
            TextureFormat::Depth32Float,
            TextureUsages::TEXTURE_BINDING,
        )?;
        Ok(Self {
            layout,
            nothing_around: indirect::Views::nothing(gpu)?,
            sampler: d.create_sampler(&SamplerDescriptor {
                label: Some("shadows"),
                mag_filter: FilterMode::Linear,
                min_filter: FilterMode::Linear,
                compare: Some(CompareFunction::LessEqual),
                ..Default::default()
            }),
            empty: empty.create_view(&TextureViewDescriptor {
                dimension: Some(TextureViewDimension::D2Array),
                ..Default::default()
            }),
        })
    }

    pub fn layout(&self) -> &BindGroupLayout {
        &self.layout
    }

    /// The group for one pass.
    pub fn bind(
        &self,
        gpu: &Gpu,
        camera: LitCamera3D,
        lighting: Lighting<'_>,
        shadows: Option<&ShadowBinding>,
        fog: Option<Fog>,
    ) -> GraphicsResult<BindGroup> {
        let options = LightingOptions {
            fog,
            ..Default::default()
        };
        let around = lighting.indirect.map(indirect::views);
        let around = around.as_ref().unwrap_or(&self.nothing_around);
        let lights = lighting.lights.len();
        let lights = encode_lighting_with(camera, lighting, lights, &options)?;
        let none = ShadowBinding {
            view: self.empty.clone(),
            records: Vec::new(),
        };
        let shadows = shadows.unwrap_or(&none);
        let buffer = |label, contents: &[u8]| {
            gpu.device.create_buffer_init(&util::BufferInitDescriptor {
                label: Some(label),
                contents,
                usage: BufferUsages::STORAGE,
            })
        };
        let lights = buffer("scene lights", &lights);
        let records = buffer("shadow records", &shadows.records_bytes());
        Ok(gpu.device.create_bind_group(&BindGroupDescriptor {
            label: Some("scene lights"),
            layout: &self.layout,
            entries: &[
                &bind_entries([
                    (LIGHTS_BINDING, lights.as_entire_binding()),
                    (
                        SHADOW_TEXTURE_BINDING,
                        BindingResource::TextureView(&shadows.view),
                    ),
                    (SHADOW_RECORDS_BINDING, records.as_entire_binding()),
                    (
                        SHADOW_SAMPLER_BINDING,
                        BindingResource::Sampler(&self.sampler),
                    ),
                ])[..],
                &bind_entries(around.bindings()),
            ]
            .concat(),
        }))
    }
}
