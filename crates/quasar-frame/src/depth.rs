//! Copying a depth texture by drawing it.
use crate::{BindGroups, BoundValue, Gpu, GraphicsResult, error, validation_scope};
use vulkanic_gal::*;

const SHADER: &str = "
@group(0) @binding(0) var source: texture_depth_2d;
@vertex
fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(p * 2.0 - 1.0, 0.0, 1.0);
}
@fragment
fn fs(@builtin(position) position: vec4<f32>) -> @builtin(frag_depth) f32 {
    return textureLoad(source, vec2<i32>(position.xy), 0);
}
";

/// Copies the depth of what is drawn so far, for a game that goes on drawing
/// with that depth and also reads it: water that shows the ground through it,
/// or soft particles. A pass that only tests against the depth can read it
/// without a copy.
///
/// It draws the copy. The transfer of [`copy_texels`](crate::copy_texels) makes
/// some graphics cards (AMD's, for one) unpack the depth, which slows down
/// every later pass that tests against it. The values are the same.
///
/// Keep one for all copies: it keeps its pipelines, and what it made for a pair
/// of views as long as they are used.
#[derive(Default)]
pub struct DepthCopier {
    pipelines: Vec<(TextureFormat, RenderPipeline)>,
    layout: Option<BindGroupLayout>,
    groups: BindGroups,
}

impl DepthCopier {
    pub fn new() -> Self {
        Self::default()
    }

    /// Records a pass that fills `target` with the depth in `source`. Both are
    /// views of textures of the same size and format, with one sample and no
    /// stencil. `source` needs the usage `TEXTURE_BINDING` and `target`
    /// `RENDER_ATTACHMENT`. For others there is
    /// [`copy_texels`](crate::copy_texels). Keep the views too.
    pub fn copy(
        &mut self,
        gpu: &Gpu,
        encoder: &mut CommandEncoder,
        source: &TextureView,
        target: &TextureView,
    ) -> GraphicsResult<()> {
        let (from, to) = (source.texture(), target.texture());
        let format = from.format();
        let fits = |t: &Texture, usage| {
            t.format() == format
                && t.size() == from.size()
                && t.sample_count() == 1
                && t.usage().contains(usage)
        };
        if !format.has_depth_aspect()
            || format.has_stencil_aspect()
            || !fits(from, TextureUsages::TEXTURE_BINDING)
            || !fits(to, TextureUsages::RENDER_ATTACHMENT)
        {
            return Err(error(format!(
                "depth can't be copied by drawing from {} to {}",
                describe(from),
                describe(to)
            )));
        }
        self.groups.sweep();
        let layout = match &self.layout {
            Some(layout) => layout,
            None => self.layout.insert(layout(gpu)),
        };
        let known = self.pipelines.iter().position(|(of, _)| *of == format);
        let index = match known {
            Some(index) => index,
            None => {
                let made = validation_scope(gpu, || pipeline(gpu, layout, format))
                    .map_err(|e| error(format!("depth copy: {e}")))?;
                self.pipelines.push((format, made));
                self.pipelines.len() - 1
            }
        };
        let values = [(0, BoundValue::Texture(source.clone()))];
        let group = self.groups.get(gpu, layout, values)?;
        let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
            label: Some("depth copy"),
            depth_stencil_attachment: Some(RenderPassDepthStencilAttachment {
                view: target,
                depth_ops: Some(Operations {
                    load: LoadOp::Clear(0.0),
                    store: StoreOp::Store,
                }),
                stencil_ops: None,
            }),
            ..Default::default()
        });
        pass.set_pipeline(&self.pipelines[index].1);
        pass.set_bind_group(0, &group, &[]);
        pass.draw(0..3, 0..1);
        Ok(())
    }

    /// Lets go of all views, and so of their textures. Otherwise the next copy
    /// does, once they weren't used for two seconds.
    pub fn clear(&mut self) {
        self.groups.clear();
    }
}

fn describe(texture: &Texture) -> String {
    format!(
        "{}x{} {:?} with {} samples and {:?}",
        texture.width(),
        texture.height(),
        texture.format(),
        texture.sample_count(),
        texture.usage()
    )
}

fn layout(gpu: &Gpu) -> BindGroupLayout {
    gpu.device
        .create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("depth copy"),
            entries: &[BindGroupLayoutEntry {
                binding: 0,
                visibility: ShaderStages::FRAGMENT,
                ty: BindingType::Texture {
                    sample_type: TextureSampleType::Depth,
                    view_dimension: TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            }],
        })
}

fn pipeline(gpu: &Gpu, group: &BindGroupLayout, format: TextureFormat) -> RenderPipeline {
    let label = Some("depth copy");
    let module = gpu.device.create_shader_module(ShaderModuleDescriptor {
        label,
        source: ShaderSource::Wgsl(SHADER.into()),
    });
    let layout = gpu
        .device
        .create_pipeline_layout(&PipelineLayoutDescriptor {
            label,
            bind_group_layouts: &[Some(group)],
            immediate_size: 0,
        });
    gpu.create_render_pipeline(&RenderPipelineDescriptor {
        label,
        layout: Some(&layout),
        vertex: VertexState {
            module: &module,
            entry_point: Some("vs"),
            compilation_options: Default::default(),
            buffers: &[],
        },
        primitive: PrimitiveState::default(),
        depth_stencil: Some(DepthStencilState {
            format,
            depth_write_enabled: Some(true),
            depth_compare: Some(CompareFunction::Always),
            stencil: Default::default(),
            bias: Default::default(),
        }),
        multisample: Default::default(),
        fragment: Some(FragmentState {
            module: &module,
            entry_point: Some("fs"),
            compilation_options: Default::default(),
            targets: &[],
        }),
        multiview_mask: None,
        cache: None,
    })
}
