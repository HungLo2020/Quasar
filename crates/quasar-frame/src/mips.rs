//! Mip chains for the targets of [`crate::pipeline`] and [`crate::passes`].
use quasar_frame::{Gpu, bind_entries};
use vulkanic_gal::*;

/// Builds each level of a mip chain from the one above (2x2 average).
const DOWNSAMPLE: &str = r#"
@group(0) @binding(0) var src: texture_2d<f32>;
@vertex
fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(p * 2.0 - 1.0, 0.0, 1.0);
}
@fragment
fn fs(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let size = vec2<i32>(textureDimensions(src));
    let base = vec2<i32>(position.xy) * 2;
    var sum = vec4<f32>(0.0);
    for (var y = 0; y < 2; y++) {
        for (var x = 0; x < 2; x++) {
            sum += textureLoad(src, min(base + vec2<i32>(x, y), size - 1), 0);
        }
    }
    return sum * 0.25;
}
"#;

struct Base {
    module: ShaderModule,
    group: BindGroupLayout,
    layout: PipelineLayout,
}

/// Fills the levels of a texture from its first one.
#[derive(Default)]
pub(crate) struct MipBuilder {
    base: Option<Base>,
    pipelines: Vec<(TextureFormat, RenderPipeline)>,
}

impl MipBuilder {
    fn base(&mut self, gpu: &Gpu) -> &Base {
        self.base.get_or_insert_with(|| {
            let d = &gpu.device;
            let module = d.create_shader_module(ShaderModuleDescriptor {
                label: Some("pipeline mipmaps"),
                source: ShaderSource::Wgsl(DOWNSAMPLE.into()),
            });
            let group = d.create_bind_group_layout(&BindGroupLayoutDescriptor {
                label: Some("pipeline mipmaps"),
                entries: &[BindGroupLayoutEntry {
                    binding: 0,
                    visibility: ShaderStages::FRAGMENT,
                    ty: BindingType::Texture {
                        sample_type: TextureSampleType::Float { filterable: false },
                        view_dimension: TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                }],
            });
            let layout = d.create_pipeline_layout(&PipelineLayoutDescriptor {
                label: Some("pipeline mipmaps"),
                bind_group_layouts: &[Some(&group)],
                immediate_size: 0,
            });
            Base {
                module,
                group,
                layout,
            }
        })
    }

    fn pipeline(&mut self, gpu: &Gpu, format: TextureFormat) -> RenderPipeline {
        if let Some((_, p)) = self.pipelines.iter().find(|(f, _)| *f == format) {
            return p.clone();
        }
        let base = self.base(gpu);
        let pipeline = gpu
            .device
            .create_render_pipeline(&RenderPipelineDescriptor {
                label: Some("pipeline mipmaps"),
                layout: Some(&base.layout),
                vertex: VertexState {
                    module: &base.module,
                    entry_point: Some("vs"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: PrimitiveState::default(),
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(FragmentState {
                    module: &base.module,
                    entry_point: Some("fs"),
                    compilation_options: Default::default(),
                    targets: &[Some(format.into())],
                }),
                multiview_mask: None,
                cache: None,
            });
        self.pipelines.push((format, pipeline.clone()));
        pipeline
    }

    /// Records the passes that fill `levels[1..]` from `levels[0]`, one view
    /// for each level.
    pub(crate) fn build(
        &mut self,
        gpu: &Gpu,
        encoder: &mut CommandEncoder,
        format: TextureFormat,
        levels: &[TextureView],
    ) {
        let pipeline = self.pipeline(gpu, format);
        let layout = self.base(gpu).group.clone();
        for pair in levels.windows(2) {
            let group = gpu.device.create_bind_group(&BindGroupDescriptor {
                label: Some("pipeline mipmaps"),
                layout: &layout,
                entries: &bind_entries([(0, BindingResource::TextureView(&pair[0]))]),
            });
            let mut rp = encoder.begin_render_pass(&RenderPassDescriptor {
                label: Some("pipeline mipmaps"),
                color_attachments: &[Some(RenderPassColorAttachment {
                    view: &pair[1],
                    depth_slice: None,
                    resolve_target: None,
                    ops: Operations {
                        load: LoadOp::Clear(Color::BLACK),
                        store: StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            rp.set_pipeline(&pipeline);
            rp.set_bind_group(0, &group, &[]);
            rp.draw(0..3, 0..1);
        }
    }
}
