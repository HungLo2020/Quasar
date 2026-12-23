//! Small buffers, samplers and binding layout entries.
use super::*;

pub(crate) fn buffer(gpu: &Gpu, label: &str, data: &[u8], usage: BufferUsages) -> Buffer {
    gpu.device.create_buffer_init(&util::BufferInitDescriptor {
        label: Some(label),
        contents: data,
        usage,
    })
}
pub(crate) fn bytes(values: impl IntoIterator<Item = f32>) -> Vec<u8> {
    values.into_iter().flat_map(f32::to_ne_bytes).collect()
}

/// Compares with shadow maps, smoothly between their texels.
pub(crate) fn shadow_sampler(gpu: &Gpu) -> Sampler {
    gpu.device.create_sampler(&SamplerDescriptor {
        label: Some("shadows"),
        mag_filter: FilterMode::Linear,
        min_filter: FilterMode::Linear,
        compare: Some(CompareFunction::LessEqual),
        ..Default::default()
    })
}

pub(crate) fn storage_entry(binding: u32, visibility: ShaderStages) -> BindGroupLayoutEntry {
    BindGroupLayoutEntry {
        binding,
        visibility,
        ty: BindingType::Buffer {
            ty: BufferBindingType::Storage { read_only: true },
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        count: None,
    }
}
pub(crate) fn image_entry(
    binding: u32,
    dimension: TextureViewDimension,
    depth: bool,
) -> BindGroupLayoutEntry {
    BindGroupLayoutEntry {
        binding,
        visibility: ShaderStages::FRAGMENT,
        ty: BindingType::Texture {
            sample_type: if depth {
                TextureSampleType::Depth
            } else {
                TextureSampleType::Float { filterable: true }
            },
            view_dimension: dimension,
            multisampled: false,
        },
        count: None,
    }
}
pub(crate) fn sampler_entry(binding: u32, comparison: bool) -> BindGroupLayoutEntry {
    BindGroupLayoutEntry {
        binding,
        visibility: ShaderStages::FRAGMENT,
        ty: BindingType::Sampler(if comparison {
            SamplerBindingType::Comparison
        } else {
            SamplerBindingType::Filtering
        }),
        count: None,
    }
}
