//! Fits a picture that was drawn smaller or larger to its output.
use super::*;

/// Enlarges a picture with sharp edges, or shrinks one that was drawn larger
/// for smoother ones. Both work on a single frame; [`Temporal`] gets more out
/// of several.
pub struct Rescaler {
    layout: BindGroupLayout,
    pipeline_layout: PipelineLayout,
    module: ShaderModule,
    pipelines: HashMap<(&'static str, TextureFormat), RenderPipeline>,
}

impl Rescaler {
    pub fn new(gpu: &Gpu) -> GraphicsResult<Self> {
        let d = &gpu.device;
        let image = image_entry(0, TextureViewDimension::D2, false);
        let layout = d.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("rescale"),
            entries: &[
                image,
                BindGroupLayoutEntry {
                    binding: 1,
                    visibility: ShaderStages::FRAGMENT,
                    ty: BindingType::Buffer {
                        ty: BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: BufferSize::new(32),
                    },
                    count: None,
                },
            ],
        });
        let pipeline_layout = d.create_pipeline_layout(&PipelineLayoutDescriptor {
            label: Some("rescale"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let module = checked(gpu, || {
            d.create_shader_module(ShaderModuleDescriptor {
                label: Some("rescale"),
                source: ShaderSource::Wgsl(
                    concat!(
                        include_str!("fullscreen.wgsl"),
                        include_str!("rescale.wgsl")
                    )
                    .into(),
                ),
            })
        })?;
        Ok(Self {
            layout,
            pipeline_layout,
            module,
            pipelines: HashMap::new(),
        })
    }

    /// Draws `picture` over all of `output`. `sharpen`, from 0 to 1, makes up
    /// for what an enlarged picture loses. `light` is
    /// [`TemporalFrame::light`].
    pub fn prepare(
        &mut self,
        gpu: &Gpu,
        picture: &RenderTarget,
        output: &RenderTarget,
        sharpen: f32,
        light: bool,
    ) -> GraphicsResult<CommandBuffer> {
        let (from, to) = (picture.size(), output.size());
        let entry = if from.0 > to.0 || from.1 > to.1 {
            "shrink"
        } else {
            "enlarge"
        };
        let sharpen = if sharpen.is_finite() {
            sharpen.clamp(0.0, 1.0)
        } else {
            0.0
        };
        checked(gpu, || {
            let sizes = [from.0, from.1, to.0, to.1].map(|v| v as f32);
            let numbers = sizes
                .into_iter()
                .chain([sharpen, f32::from(light), 0.0, 0.0]);
            let numbers = buffer(gpu, "rescale", &bytes(numbers), BufferUsages::UNIFORM);
            let group = gpu.device.create_bind_group(&BindGroupDescriptor {
                label: Some("rescale"),
                layout: &self.layout,
                entries: &bind_entries([
                    (0, BindingResource::TextureView(&picture.color)),
                    (1, numbers.as_entire_binding()),
                ]),
            });
            let pipeline = (self.pipelines.entry((entry, output.format))).or_insert_with(|| {
                temporal::pipeline(
                    gpu,
                    &self.pipeline_layout,
                    &self.module,
                    ["fullscreen", entry],
                    &[output.format],
                )
            });
            let mut encoder = gpu.encoder("rescale");
            let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                label: Some("rescale"),
                color_attachments: &[temporal::draws_into(&output.color)],
                ..Default::default()
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.draw(0..3, 0..1);
            drop(pass);
            encoder.finish()
        })
    }
}
