//! The picture so far, for shaders that draw more into it.
use super::*;
use crate::indirect::FORMAT;
use quasar_math::Mat4;

/// The sharp picture and its smaller copies, for things that blur it.
const LEVELS: u32 = 8;

/// A copy of what is drawn so far, to draw things with that show it, such as
/// glass ([`SurfaceRenderState3D::set_behind`]).
///
/// Its alpha is how far away everything is along the view, and it has
/// smaller and smoother levels.
pub struct SceneCopy {
    layout: BindGroupLayout,
    keep: ComputePipeline,
    shrink: ComputePipeline,
    sampler: Sampler,
    no_depth: TextureView,
    kept: Option<(Texture, TextureView)>,
    levels: u32,
}

/// How to turn a depth into a distance along the view: `y / (depth - x)`.
/// `None` for a view without perspective.
pub(crate) fn lens(view_projection: &Mat4) -> Option<[f32; 2]> {
    let (z, w) = (view_projection.row(2), view_projection.row(3));
    let long = w.truncate().length_squared();
    let x = z.truncate().dot(w.truncate()) / long;
    let y = z.w - x * w.w;
    (long > 1e-12 && x.is_finite() && y.is_finite() && y != 0.0).then_some([x, y])
}

impl SceneCopy {
    pub fn new(gpu: &Gpu) -> GraphicsResult<Self> {
        Self::with_levels(gpu, LEVELS)
    }

    /// With at most that many levels.
    pub(crate) fn with_levels(gpu: &Gpu, levels: u32) -> GraphicsResult<Self> {
        let d = &gpu.device;
        let entry = |entry: BindGroupLayoutEntry| BindGroupLayoutEntry {
            visibility: ShaderStages::COMPUTE,
            ..entry
        };
        let layout = d.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("scene copy"),
            entries: &[
                entry(image_entry(0, TextureViewDimension::D2, false)),
                entry(image_entry(1, TextureViewDimension::D2, true)),
                entry(sampler_entry(2, false)),
                BindGroupLayoutEntry {
                    binding: 3,
                    visibility: ShaderStages::COMPUTE,
                    ty: BindingType::StorageTexture {
                        access: StorageTextureAccess::WriteOnly,
                        format: FORMAT,
                        view_dimension: TextureViewDimension::D2,
                    },
                    count: None,
                },
                BindGroupLayoutEntry {
                    binding: 4,
                    visibility: ShaderStages::COMPUTE,
                    ty: BindingType::Buffer {
                        ty: BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });
        let [keep, shrink] = checked(gpu, || {
            let module = d.create_shader_module(ShaderModuleDescriptor {
                label: Some("scene copy"),
                source: ShaderSource::Wgsl(include_str!("scene_copy.wgsl").into()),
            });
            let pipeline_layout = d.create_pipeline_layout(&PipelineLayoutDescriptor {
                label: Some("scene copy"),
                bind_group_layouts: &[Some(&layout)],
                immediate_size: 0,
            });
            ["keep", "shrink"].map(|entry| {
                gpu.create_compute_pipeline(&ComputePipelineDescriptor {
                    label: Some(entry),
                    layout: Some(&pipeline_layout),
                    module: &module,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    cache: None,
                })
            })
        })?;
        let depth = texture_2d(
            d,
            "no depth",
            1,
            1,
            TextureFormat::Depth32Float,
            TextureUsages::TEXTURE_BINDING | TextureUsages::RENDER_ATTACHMENT,
        )?;
        Ok(Self {
            layout,
            keep,
            shrink,
            sampler: d.create_sampler(&SamplerDescriptor {
                label: Some("scene copy"),
                mag_filter: FilterMode::Linear,
                min_filter: FilterMode::Linear,
                ..Default::default()
            }),
            no_depth: depth.create_view(&Default::default()),
            kept: None,
            levels,
        })
    }

    /// Whether shaders can read the color and the depth of `target`.
    pub fn fits(target: &RenderTarget) -> bool {
        let readable = |t: &TextureView| {
            let usage = t.texture().usage();
            usage.contains(TextureUsages::TEXTURE_BINDING)
        };
        readable(&target.color) && target.depth.as_ref().is_some_and(readable)
    }

    /// Copies `target`, which was drawn with `view_projection`. In a view
    /// without perspective, everything counts as far away.
    pub fn take(
        &mut self,
        gpu: &Gpu,
        target: &RenderTarget,
        view_projection: &Mat4,
    ) -> GraphicsResult<CommandBuffer> {
        let Some(depth) = target.depth.as_ref().filter(|_| Self::fits(target)) else {
            return Err(error("a copy of the scene needs color and depth to read"));
        };
        let numbers = match lens(view_projection) {
            Some([x, y]) => [x, y, 0.0, 0.0],
            None => [0.0, 0.0, 1.0, 0.0],
        };
        let size = (target.width, target.height);
        let same = |(t, _): &(Texture, TextureView)| (t.width(), t.height()) == size;
        if !self.kept.as_ref().is_some_and(same) {
            let most = 32 - size.0.min(size.1).max(1).leading_zeros();
            let texture = gpu.device.create_texture(&TextureDescriptor {
                label: Some("scene copy"),
                size: Extent3d {
                    width: size.0,
                    height: size.1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: self.levels.min(most),
                sample_count: 1,
                dimension: TextureDimension::D2,
                format: FORMAT,
                usage: TextureUsages::TEXTURE_BINDING | TextureUsages::STORAGE_BINDING,
                view_formats: &[],
            });
            let all = texture.create_view(&Default::default());
            self.kept = Some((texture, all));
        }
        let (texture, _) = self.kept.as_ref().expect("just made");
        let numbers = gpu.device.create_buffer_init(&util::BufferInitDescriptor {
            label: Some("scene copy"),
            contents: &bytes(numbers),
            usage: BufferUsages::UNIFORM,
        });
        let level = |base_mip_level| {
            texture.create_view(&TextureViewDescriptor {
                base_mip_level,
                mip_level_count: Some(1),
                ..Default::default()
            })
        };
        let levels: Vec<_> = (0..texture.mip_level_count()).map(level).collect();
        let mut encoder = gpu.encoder("scene copy");
        for (i, out) in levels.iter().enumerate() {
            let (pipeline, source, depth) = match i {
                0 => (&self.keep, &target.color, depth),
                _ => (&self.shrink, &levels[i - 1], &self.no_depth),
            };
            let group = gpu.device.create_bind_group(&BindGroupDescriptor {
                label: Some("scene copy"),
                layout: &self.layout,
                entries: &bind_entries([
                    (0, BindingResource::TextureView(source)),
                    (1, BindingResource::TextureView(depth)),
                    (2, BindingResource::Sampler(&self.sampler)),
                    (3, BindingResource::TextureView(out)),
                    (4, numbers.as_entire_binding()),
                ]),
            });
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &group, &[]);
            let groups = |size: u32| (size >> i).max(1).div_ceil(8);
            pass.dispatch_workgroups(groups(size.0), groups(size.1), 1);
        }
        Ok(encoder.finish())
    }

    /// What it copied last, with all levels.
    pub fn picture(&self) -> Option<&TextureView> {
        self.kept.as_ref().map(|(_, all)| all)
    }

    /// Frees its memory.
    pub fn forget(&mut self) {
        self.kept = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use quasar_math::{Vec3, Vec4};

    #[test]
    fn depth_becomes_distance() {
        let look = quasar_math::look_at(Vec3::new(3.0, 2.0, 1.0), Vec3::ZERO, Vec3::Y).unwrap();
        let view = quasar_math::perspective(1.0, 1.5, 0.1, 500.0).unwrap() * look;
        let [x, y] = lens(&view).unwrap();
        for at in [Vec3::ZERO, Vec3::new(-9.0, 1.0, -4.0)] {
            let clip: Vec4 = view * at.extend(1.0);
            let away = y / (clip.z / clip.w - x);
            assert!((away - clip.w).abs() < clip.w * 1e-3, "{away} {}", clip.w);
        }
        assert_eq!(lens(&Mat4::IDENTITY), None);
    }
}
