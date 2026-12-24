//! Making the mip levels of a texture on the graphics card.
use crate::{Gpu, GraphicsResult, bind_entries, error, validation_scope};
use vulkanic_gal::*;

/// Each texel is made from the four of the level above that it covers.
const SHADER: &str = r#"
@group(0) @binding(0) var src: texture_2d<f32>;
@vertex
fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let p = vec2<f32>(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4<f32>(p * 2.0 - 1.0, 0.0, 1.0);
}
fn texel(at: vec2<i32>) -> vec4<f32> {
    return textureLoad(src, min(at, vec2<i32>(textureDimensions(src)) - 1), 0);
}
@fragment
fn fs(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let p = vec2<i32>(position.xy) * 2;
    return mip(
        texel(p), texel(p + vec2<i32>(1, 0)),
        texel(p + vec2<i32>(0, 1)), texel(p + vec2<i32>(1, 1)),
    );
}
"#;

const AVERAGE: &str = "
fn mip(a: vec4<f32>, b: vec4<f32>, c: vec4<f32>, d: vec4<f32>) -> vec4<f32> {
    return (a + b + c + d) * 0.25;
}
";

/// How a texel of a mip level is made from the four it covers.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum MipFilter {
    /// Their average.
    #[default]
    Average,
    /// A WGSL function of the game,
    /// `fn mip(a: vec4<f32>, b: vec4<f32>, c: vec4<f32>, d: vec4<f32>) -> vec4<f32>`,
    /// with constants and functions of its own beside it if need be.
    /// Texels of an sRGB texture are decoded.
    Wgsl(String),
}

struct Base {
    group: BindGroupLayout,
    layout: PipelineLayout,
}

/// Fills the mip levels of textures from their first one, and keeps the
/// pipelines for it. Keep one for all textures.
#[derive(Default)]
pub struct MipMaker {
    base: Option<Base>,
    pipelines: Vec<(TextureFormat, MipFilter, RenderPipeline)>,
}

impl MipMaker {
    pub fn new() -> Self {
        Self::default()
    }

    fn base(&mut self, gpu: &Gpu) -> &Base {
        self.base.get_or_insert_with(|| {
            let d = &gpu.device;
            let group = d.create_bind_group_layout(&BindGroupLayoutDescriptor {
                label: Some("mip levels"),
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
                label: Some("mip levels"),
                bind_group_layouts: &[Some(&group)],
                immediate_size: 0,
            });
            Base { group, layout }
        })
    }

    fn pipeline(
        &mut self,
        gpu: &Gpu,
        format: TextureFormat,
        filter: &MipFilter,
    ) -> GraphicsResult<RenderPipeline> {
        let mut made = self.pipelines.iter();
        if let Some((.., p)) = made.find(|(f, own, _)| *f == format && own == filter) {
            return Ok(p.clone());
        }
        let own = match filter {
            MipFilter::Average => AVERAGE,
            MipFilter::Wgsl(source) => source,
        };
        let layout = &self.base(gpu).layout;
        let pipeline = validation_scope(gpu, || {
            let module = gpu.device.create_shader_module(ShaderModuleDescriptor {
                label: Some("mip levels"),
                source: ShaderSource::Wgsl(format!("{SHADER}{own}").into()),
            });
            gpu.device
                .create_render_pipeline(&RenderPipelineDescriptor {
                    label: Some("mip levels"),
                    layout: Some(layout),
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
                })
        })
        .map_err(|e| error(format!("mip levels: {e}")))?;
        self.pipelines
            .push((format, filter.clone(), pipeline.clone()));
        Ok(pipeline)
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
            self.make_views(gpu, encoder, texture.format(), &levels, filter)?;
        }
        Ok(())
    }

    /// [`make`](Self::make) with one view for each level, which a texture
    /// that changes every frame keeps.
    pub fn make_views(
        &mut self,
        gpu: &Gpu,
        encoder: &mut CommandEncoder,
        format: TextureFormat,
        levels: &[TextureView],
        filter: &MipFilter,
    ) -> GraphicsResult<()> {
        let pipeline = self.pipeline(gpu, format, filter)?;
        let layout = &self.base(gpu).group;
        for pair in levels.windows(2) {
            let group = gpu.device.create_bind_group(&BindGroupDescriptor {
                label: Some("mip levels"),
                layout,
                entries: &bind_entries([(0, BindingResource::TextureView(&pair[0]))]),
            });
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
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.draw(0..3, 0..1);
        }
        Ok(())
    }
}
