//! Making the mip levels of a texture on the graphics card.
use crate::{
    BindGroups, BoundValue, Gpu, GraphicsResult, PassSampler, error, filterable, validation_scope,
};
use vulkanic_gal::*;

/// `made(p)` is the texel at `p` of the smaller level.
const SHARED: &str = r#"
@group(0) @binding(0) var src: texture_2d<f32>;
fn texel(at: vec2<i32>) -> vec4<f32> {
    return textureLoad(src, min(at, vec2<i32>(textureDimensions(src)) - 1), 0);
}
"#;

const DRAWN: &str = r#"
@vertex
fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(p * 2.0 - 1.0, 0.0, 1.0);
}
@fragment
fn fs(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    return made(vec2<i32>(position.xy));
}
"#;

/// Goes with `var dst: texture_storage_2d<.., write>`.
const COMPUTED: &str = r#"
@compute @workgroup_size(8, 8)
fn cs(@builtin(global_invocation_id) id: vec3<u32>) {
    if all(id.xy < textureDimensions(dst)) {
        textureStore(dst, id.xy, made(vec2<i32>(id.xy)));
    }
}
"#;

/// Four texels when both sizes are even. Of an odd size, each texel covers
/// parts of three rows or columns.
const AVERAGE: &str = "
fn weights(at: i32, size: i32) -> vec3<f32> {
    if size == 1 { return vec3(1.0, 0.0, 0.0); }
    if (size & 1) == 0 { return vec3(0.5, 0.5, 0.0); }
    let half = size >> 1;
    return vec3<f32>(vec3(half - at, half, at + 1)) / f32(size);
}
fn made(at: vec2<i32>) -> vec4<f32> {
    let p = at * 2;
    let size = vec2<i32>(textureDimensions(src));
    if all((size & vec2(1)) == vec2(0)) {
        return (texel(p) + texel(p + vec2(1, 0)) + texel(p + vec2(0, 1)) + texel(p + vec2(1, 1)))
            * 0.25;
    }
    let x = weights(at.x, size.x);
    let y = weights(at.y, size.y);
    var sum = vec4(0.0);
    for (var j = 0; j < 3; j++) {
        for (var i = 0; i < 3; i++) {
            let weight = x[i] * y[j];
            if weight > 0.0 { sum += weight * texel(p + vec2(i, j)); }
        }
    }
    return sum;
}
";

const OF_FOUR: &str = "
fn made(at: vec2<i32>) -> vec4<f32> {
    let p = at * 2;
    return mip(texel(p), texel(p + vec2(1, 0)), texel(p + vec2(0, 1)), texel(p + vec2(1, 1)));
}
";

/// One sample in the middle of the texel. An even size makes that the average
/// of four, an odd one of two rows or columns out of three.
const SAMPLED: &str = "
@group(0) @binding(2) var smooth_sampler: sampler;
fn made(at: vec2<i32>) -> vec4<f32> {
    let size = max(textureDimensions(src) / 2u, vec2(1u));
    return textureSampleLevel(src, smooth_sampler, (vec2<f32>(at) + 0.5) / vec2<f32>(size), 0.0);
}
";

/// How a texel of a mip level is made from the level above.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum MipFilter {
    /// The average of what it covers: four texels, or parts of up to nine
    /// where the level above has an odd width or height.
    #[default]
    Average,
    /// One sample with a linear filter in the middle of the texel, as when each
    /// level is blitted from the one above. The same as [`Average`](Self::Average)
    /// for even sizes. In an odd one it weighs two rows or columns out of
    /// three, so small levels drift a little. For effects that were made with
    /// such levels, in formats that can be [filtered](crate::filterable).
    Linear,
    /// A WGSL function of the game that makes it from four texels,
    /// `fn mip(a: vec4<f32>, b: vec4<f32>, c: vec4<f32>, d: vec4<f32>) -> vec4<f32>`,
    /// with constants and functions of its own beside it if need be.
    /// Texels of an sRGB texture are decoded. The last row or column of an
    /// odd size isn't among them.
    Wgsl(String),
}

/// The name in WGSL of a format whose levels can be made by a compute
/// program: the float formats. They round what is stored as they round what is
/// drawn, which others don't on every device.
fn stored(gpu: &Gpu, format: TextureFormat) -> Option<&'static str> {
    let name = match format {
        TextureFormat::R16Float => "r16float",
        TextureFormat::Rg16Float => "rg16float",
        TextureFormat::Rgba16Float => "rgba16float",
        TextureFormat::R32Float => "r32float",
        TextureFormat::Rg32Float => "rg32float",
        TextureFormat::Rgba32Float => "rgba32float",
        TextureFormat::Rg11b10Ufloat => "rg11b10ufloat",
        _ => return None,
    };
    let can = gpu.format_features(format);
    (can.allowed_usages.contains(TextureUsages::STORAGE_BINDING)
        && can
            .flags
            .contains(TextureFormatFeatureFlags::STORAGE_WRITE_ONLY))
    .then_some(name)
}

#[derive(Clone)]
enum Pipeline {
    Draw(RenderPipeline),
    Compute(ComputePipeline),
}

/// The pipeline of one format, filter and way to write.
struct Made {
    format: TextureFormat,
    filter: MipFilter,
    computes: bool,
    pipeline: Pipeline,
    group: BindGroupLayout,
    sampler: Option<Sampler>,
}

/// Fills the mip levels of textures from their first one, and keeps the
/// pipelines for it. Keep one for all textures.
///
/// It draws each level, or makes all of them in one compute pass, which is
/// less work, where the format and the texture allow it: see
/// [`usage`](Self::usage). The texels are the same.
#[derive(Default)]
pub struct MipMaker {
    pipelines: Vec<Made>,
    groups: BindGroups,
}

impl MipMaker {
    pub fn new() -> Self {
        Self::default()
    }

    /// The usages that a texture of this format needs for its levels to be
    /// made in the cheapest way on this device.
    pub fn usage(gpu: &Gpu, format: TextureFormat) -> TextureUsages {
        let drawn = TextureUsages::TEXTURE_BINDING | TextureUsages::RENDER_ATTACHMENT;
        match stored(gpu, format) {
            Some(_) => drawn | TextureUsages::STORAGE_BINDING,
            None => drawn,
        }
    }

    /// The index of the pipeline.
    fn pipeline(
        &mut self,
        gpu: &Gpu,
        format: TextureFormat,
        filter: &MipFilter,
        computes: bool,
    ) -> GraphicsResult<usize> {
        let same = |m: &Made| m.format == format && m.computes == computes && m.filter == *filter;
        if let Some(index) = self.pipelines.iter().position(same) {
            return Ok(index);
        }
        let samples = *filter == MipFilter::Linear;
        if samples && !filterable(gpu, format) {
            return Err(error(format!(
                "{format:?} has no linear filter for mip levels"
            )));
        }
        let stored = stored(gpu, format).filter(|_| computes);
        let made = match filter {
            MipFilter::Average => AVERAGE.to_owned(),
            MipFilter::Linear => SAMPLED.to_owned(),
            MipFilter::Wgsl(source) => format!("{OF_FOUR}{source}"),
        };
        let how = match stored {
            Some(name) => format!(
                "@group(0) @binding(1) var dst: texture_storage_2d<{name}, write>;{COMPUTED}"
            ),
            None => DRAWN.to_owned(),
        };
        let (pipeline, group) = validation_scope(gpu, || {
            let d = &gpu.device;
            let entry = |binding, ty| BindGroupLayoutEntry {
                binding,
                visibility: match stored {
                    Some(_) => ShaderStages::COMPUTE,
                    None => ShaderStages::FRAGMENT,
                },
                ty,
                count: None,
            };
            let mut entries = vec![entry(
                0,
                BindingType::Texture {
                    sample_type: TextureSampleType::Float {
                        filterable: samples,
                    },
                    view_dimension: TextureViewDimension::D2,
                    multisampled: false,
                },
            )];
            if stored.is_some() {
                entries.push(entry(
                    1,
                    BindingType::StorageTexture {
                        access: StorageTextureAccess::WriteOnly,
                        format,
                        view_dimension: TextureViewDimension::D2,
                    },
                ));
            }
            if samples {
                let filters = SamplerBindingType::Filtering;
                entries.push(entry(2, BindingType::Sampler(filters)));
            }
            let label = Some("mip levels");
            let group = d.create_bind_group_layout(&BindGroupLayoutDescriptor {
                label,
                entries: &entries,
            });
            let layout = d.create_pipeline_layout(&PipelineLayoutDescriptor {
                label,
                bind_group_layouts: &[Some(&group)],
                immediate_size: 0,
            });
            let module = d.create_shader_module(ShaderModuleDescriptor {
                label,
                source: ShaderSource::Wgsl(format!("{SHARED}{how}{made}").into()),
            });
            if stored.is_some() {
                let pipeline = gpu.create_compute_pipeline(&ComputePipelineDescriptor {
                    label,
                    layout: Some(&layout),
                    module: &module,
                    entry_point: Some("cs"),
                    compilation_options: Default::default(),
                    cache: None,
                });
                return (Pipeline::Compute(pipeline), group);
            }
            let pipeline = gpu.create_render_pipeline(&RenderPipelineDescriptor {
                label,
                layout: Some(&layout),
                vertex: VertexState {
                    module: &module,
                    entry_point: Some("vs"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: PrimitiveState::default(),
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(FragmentState {
                    module: &module,
                    entry_point: Some("fs"),
                    compilation_options: Default::default(),
                    targets: &[Some(format.into())],
                }),
                multiview_mask: None,
                cache: None,
            });
            (Pipeline::Draw(pipeline), group)
        })
        .map_err(|e| error(format!("mip levels: {e}")))?;
        self.pipelines.push(Made {
            format,
            filter: filter.clone(),
            computes,
            pipeline,
            group,
            sampler: samples.then(|| PassSampler::LINEAR.create(gpu)),
        });
        Ok(self.pipelines.len() - 1)
    }

    /// Records the passes that fill all levels of all layers of `texture`.
    /// It has to allow `TEXTURE_BINDING` and `RENDER_ATTACHMENT`, in a format
    /// that can be drawn to. To make levels some other way, write them with
    /// [`write_texels`](crate::write_texels).
    pub fn make(
        &mut self,
        gpu: &Gpu,
        encoder: &mut CommandEncoder,
        texture: &Texture,
        filter: &MipFilter,
    ) -> GraphicsResult<()> {
        let needed = TextureUsages::TEXTURE_BINDING | TextureUsages::RENDER_ATTACHMENT;
        if texture.dimension() != TextureDimension::D2 || !texture.usage().contains(needed) {
            return Err(error(format!(
                "mip levels need a flat texture with {needed:?}"
            )));
        }
        for layer in 0..texture.depth_or_array_layers() {
            let view = |level| {
                texture.create_view(&TextureViewDescriptor {
                    dimension: Some(TextureViewDimension::D2),
                    base_mip_level: level,
                    mip_level_count: Some(1),
                    base_array_layer: layer,
                    array_layer_count: Some(1),
                    ..Default::default()
                })
            };
            let levels: Vec<_> = (0..texture.mip_level_count()).map(view).collect();
            self.record(gpu, encoder, texture.format(), &levels, filter, false)?;
        }
        Ok(())
    }

    /// [`make`](Self::make) with one view for each level, which a texture
    /// that changes every frame keeps. What the device needs for a view is made
    /// once and kept for as long as the view is used.
    pub fn make_views(
        &mut self,
        gpu: &Gpu,
        encoder: &mut CommandEncoder,
        format: TextureFormat,
        levels: &[TextureView],
        filter: &MipFilter,
    ) -> GraphicsResult<()> {
        self.groups.sweep();
        self.record(gpu, encoder, format, levels, filter, true)
    }

    fn record(
        &mut self,
        gpu: &Gpu,
        encoder: &mut CommandEncoder,
        format: TextureFormat,
        levels: &[TextureView],
        filter: &MipFilter,
        keep: bool,
    ) -> GraphicsResult<()> {
        if levels.len() < 2 {
            return Ok(());
        }
        let can_store = |view: &TextureView| {
            let texture = view.texture();
            texture.format() == format && texture.usage().contains(TextureUsages::STORAGE_BINDING)
        };
        let computes = levels.iter().all(can_store) && stored(gpu, format).is_some();
        let made = self.pipeline(gpu, format, filter, computes)?;
        let made = &self.pipelines[made];
        let mut once = BindGroups::default();
        let groups = if keep { &mut self.groups } else { &mut once };
        let mut group = |pair: &[TextureView]| {
            let count = if computes { 2 } else { 1 };
            let views = pair[..count].iter().cloned().map(BoundValue::Texture);
            let sampler = made.sampler.iter().cloned();
            let sampler = sampler.map(|sampler| (2, BoundValue::Sampler(sampler)));
            groups.get(gpu, &made.group, (0..).zip(views).chain(sampler))
        };
        match &made.pipeline {
            Pipeline::Compute(pipeline) => {
                let mut pass = encoder.begin_compute_pass(&ComputePassDescriptor {
                    label: Some("mip levels"),
                    timestamp_writes: None,
                });
                pass.set_pipeline(pipeline);
                for (level, pair) in (1..).zip(levels.windows(2)) {
                    pass.set_bind_group(0, &group(pair)?, &[]);
                    // A view doesn't tell its size. This is at least it, and the
                    // program leaves out what is outside.
                    let texture = pair[1].texture();
                    let level = if texture == levels[0].texture() {
                        level
                    } else {
                        0
                    };
                    let count = |size: u32| (size >> level).max(1).div_ceil(8);
                    pass.dispatch_workgroups(count(texture.width()), count(texture.height()), 1);
                }
            }
            Pipeline::Draw(pipeline) => {
                for pair in levels.windows(2) {
                    let group = group(pair)?;
                    let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                        label: Some("mip levels"),
                        color_attachments: &[Some(RenderPassColorAttachment {
                            view: &pair[1],
                            depth_slice: None,
                            resolve_target: None,
                            ops: Operations {
                                load: LoadOp::Clear(Color::BLACK),
                                store: StoreOp::Store,
                            },
                        })],
                        ..Default::default()
                    });
                    pass.set_pipeline(pipeline);
                    pass.set_bind_group(0, &group, &[]);
                    pass.draw(0..3, 0..1);
                }
            }
        }
        Ok(())
    }

    /// Lets go of all views seen by [`make_views`](Self::make_views), and so of
    /// their textures. Otherwise the next call does, once they weren't used for
    /// two seconds.
    pub fn clear(&mut self) {
        self.groups.clear();
    }
}
