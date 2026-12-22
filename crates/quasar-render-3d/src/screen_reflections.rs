//! Reflections of what the camera sees: smooth things mirror the last frame.
use super::*;
use crate::indirect::FORMAT;
use quasar_math::Mat4 as GMat4;

/// The sharp picture and its smaller copies, for rougher surfaces.
const LEVELS: u32 = 6;

/// The last frame, for [`IndirectLight::screen`].
#[derive(Clone, Debug, PartialEq)]
pub struct ScreenReflectionsBinding {
    pub picture: TextureView,
    /// World to clip space of the frame it shows.
    pub view_projection: GMat4,
    /// How much it replaces rooms and the sky, from 0 to 1.
    pub strength: f32,
    /// How many places each pixel looks at on the way, up to 64.
    pub steps: u32,
    /// How far away things are mirrored, in units.
    pub reach: f32,
}

/// Remembers finished frames for the next one to mirror.
pub struct ScreenReflections {
    layout: BindGroupLayout,
    keep: ComputePipeline,
    shrink: ComputePipeline,
    sampler: Sampler,
    no_depth: TextureView,
    kept: Option<Kept>,
}

struct Kept {
    texture: Texture,
    all: TextureView,
    view_projection: Option<GMat4>,
}

/// How to turn a depth into a distance along the view: `y / (depth - x)`.
/// `None` for a view without perspective.
fn lens(view_projection: &GMat4) -> Option<[f32; 2]> {
    let (z, w) = (view_projection.row(2), view_projection.row(3));
    let long = w.truncate().length_squared();
    let x = z.truncate().dot(w.truncate()) / long;
    let y = z.w - x * w.w;
    (long > 1e-12 && x.is_finite() && y.is_finite() && y != 0.0).then_some([x, y])
}

impl ScreenReflections {
    pub fn new(gpu: &Gpu) -> GraphicsResult<Self> {
        let d = &gpu.device;
        let entry = |entry: BindGroupLayoutEntry| BindGroupLayoutEntry {
            visibility: ShaderStages::COMPUTE,
            ..entry
        };
        let layout = d.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("screen reflections"),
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
                label: Some("screen reflections"),
                source: ShaderSource::Wgsl(include_str!("screen_reflections.wgsl").into()),
            });
            let pipeline_layout = d.create_pipeline_layout(&PipelineLayoutDescriptor {
                label: Some("screen reflections"),
                bind_group_layouts: &[Some(&layout)],
                immediate_size: 0,
            });
            ["keep", "shrink"].map(|entry| {
                d.create_compute_pipeline(&ComputePipelineDescriptor {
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
                label: Some("screen reflections"),
                mag_filter: FilterMode::Linear,
                min_filter: FilterMode::Linear,
                ..Default::default()
            }),
            no_depth: depth.create_view(&Default::default()),
            kept: None,
        })
    }

    /// Whether it can remember `target`: its color has to be light in fine
    /// steps, and shaders have to be able to read it and its depth.
    pub fn fits(target: &RenderTarget) -> bool {
        let format = matches!(
            target.format,
            TextureFormat::Rgba16Float | TextureFormat::Rgba32Float
        );
        let readable = |t: &TextureView| {
            let usage = t.texture().usage();
            usage.contains(TextureUsages::TEXTURE_BINDING)
        };
        format && readable(&target.color) && target.depth.as_ref().is_some_and(readable)
    }

    /// Remembers `target`, drawn with `view_projection`. A view without
    /// perspective is forgotten.
    pub fn remember(
        &mut self,
        gpu: &Gpu,
        target: &RenderTarget,
        view_projection: GMat4,
    ) -> GraphicsResult<Option<CommandBuffer>> {
        let Some(depth) = target.depth.as_ref().filter(|_| Self::fits(target)) else {
            return Err(error("reflections need light and a depth to read"));
        };
        let Some([x, y]) = lens(&view_projection) else {
            self.forget();
            return Ok(None);
        };
        let size = (target.width, target.height);
        let same = |k: &Kept| (k.texture.width(), k.texture.height()) == size;
        if !self.kept.as_ref().is_some_and(same) {
            let most = 32 - size.0.min(size.1).max(1).leading_zeros();
            let texture = gpu.device.create_texture(&TextureDescriptor {
                label: Some("screen reflections"),
                size: Extent3d {
                    width: size.0,
                    height: size.1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: LEVELS.min(most),
                sample_count: 1,
                dimension: TextureDimension::D2,
                format: FORMAT,
                usage: TextureUsages::TEXTURE_BINDING | TextureUsages::STORAGE_BINDING,
                view_formats: &[],
            });
            self.kept = Some(Kept {
                all: texture.create_view(&Default::default()),
                texture,
                view_projection: None,
            });
        }
        let kept = self.kept.as_mut().expect("just made");
        kept.view_projection = Some(view_projection);
        let numbers = gpu.device.create_buffer_init(&util::BufferInitDescriptor {
            label: Some("screen reflections"),
            contents: &bytes([x, y, 0.0, 0.0]),
            usage: BufferUsages::UNIFORM,
        });
        let level = |base_mip_level| {
            kept.texture.create_view(&TextureViewDescriptor {
                base_mip_level,
                mip_level_count: Some(1),
                ..Default::default()
            })
        };
        let levels: Vec<_> = (0..kept.texture.mip_level_count()).map(level).collect();
        let mut encoder = gpu.encoder("screen reflections");
        for (i, out) in levels.iter().enumerate() {
            let (pipeline, source, depth) = match i {
                0 => (&self.keep, &target.color, depth),
                _ => (&self.shrink, &levels[i - 1], &self.no_depth),
            };
            let group = gpu.device.create_bind_group(&BindGroupDescriptor {
                label: Some("screen reflections"),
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
        Ok(Some(encoder.finish()))
    }

    /// The last frame that was remembered, if any.
    pub fn binding(&self, strength: f32, steps: u32) -> Option<ScreenReflectionsBinding> {
        let kept = self.kept.as_ref()?;
        Some(ScreenReflectionsBinding {
            picture: kept.all.clone(),
            view_projection: kept.view_projection?,
            strength,
            steps,
            reach: 100.0,
        })
    }

    /// Forgets the last frame, such as when the next one shows another place.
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
        assert_eq!(lens(&GMat4::IDENTITY), None);
    }
}
