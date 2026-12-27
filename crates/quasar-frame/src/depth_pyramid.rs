//! How far a depth texture is at most, in larger and larger squares.
use crate::{BindGroups, BoundValue, Gpu, GraphicsResult, bind_entries, error, validation_scope};
use vulkanic_gal::*;

const SHADER: &str = "
override REVERSED: bool;
@group(0) @binding(0) var depth: texture_depth_2d;
@group(0) @binding(0) var finer: texture_2d<f32>;
@group(0) @binding(1) var made: texture_storage_2d<r32float, write>;

// Where larger is nearer, the pyramid has the numbers with the sign turned.
fn seen(at: vec2<u32>) -> f32 {
    if any(at >= textureDimensions(depth)) { return -1.0; }
    let far = textureLoad(depth, at, 0);
    return select(far, -far, REVERSED);
}
@compute @workgroup_size(8, 8)
fn first(@builtin(global_invocation_id) id: vec3<u32>) {
    let at = id.xy * 2u;
    let top = max(seen(at), seen(at + vec2(1u, 0u)));
    let low = max(seen(at + vec2(0u, 1u)), seen(at + vec2(1u, 1u)));
    textureStore(made, id.xy, vec4(max(top, low), 0.0, 0.0, 0.0));
}
@compute @workgroup_size(8, 8)
fn next(@builtin(global_invocation_id) id: vec3<u32>) {
    let at = id.xy * 2u;
    let top = max(textureLoad(finer, at, 0).r, textureLoad(finer, at + vec2(1u, 0u), 0).r);
    let low = max(textureLoad(finer, at + vec2(0u, 1u), 0).r,
        textureLoad(finer, at + vec2(1u, 1u), 0).r);
    textureStore(made, id.xy, vec4(max(top, low), 0.0, 0.0, 0.0));
}
";
/// The sizes are multiples of what a texel of the last level has of the first,
/// so that every texel has exactly four of the level before.
const LEVELS: u32 = 7;

/// Finds out how far away a depth texture is at most, for each square of 2x2
/// pixels, of 4x4 and so on up to 128x128. A few texels then tell whether
/// something behind it is hidden, however large that is on the screen. This is
/// what [`VoxelGeometryPass::occluders`] works with, and a compute shader of a
/// game can use it too.
///
/// Keep one for each depth texture that is used in a frame.
///
/// [`VoxelGeometryPass::occluders`]: https://hunglo2020.github.io/Quasar/voxel-rendering/#leave-out-what-is-hidden
pub struct DepthPyramid {
    first: Step,
    next: Step,
    groups: BindGroups,
    made: Option<Made>,
    reversed: bool,
}

/// One pipeline and what is bound for it.
struct Step {
    pipeline: ComputePipeline,
    layout: BindGroupLayout,
}

struct Made {
    levels: Vec<TextureView>,
    /// For every level but the first.
    groups: Vec<BindGroup>,
    result: FurthestDepth,
}

/// What a [`DepthPyramid`] made. It is overwritten the next time.
#[derive(Clone, Debug, PartialEq)]
pub struct FurthestDepth {
    /// `R32Float`, with 7 levels. A texel of the first covers 2x2 pixels and
    /// has the depth that is furthest away in them, always the largest number:
    /// where the depth is [reversed](Self::reversed), it is negative. Past the
    /// right and lower edge of the picture there is nothing far away. A 1, or
    /// a 0 where it is reversed, says that nothing was drawn in some of its
    /// pixels, if the depth was cleared to that.
    pub view: TextureView,
    /// Size of the depth texture in pixels.
    pub size: [u32; 2],
    /// Whether larger depths are nearer.
    pub reversed: bool,
}

impl DepthPyramid {
    /// `reversed` says that larger depths are nearer. The device has to run
    /// compute shaders.
    pub fn new(gpu: &Gpu, reversed: bool) -> GraphicsResult<Self> {
        validation_scope(gpu, || {
            let module = gpu.device.create_shader_module(ShaderModuleDescriptor {
                label: Some("depth pyramid"),
                source: ShaderSource::Wgsl(SHADER.into()),
            });
            let step = |entry, sample_type| step(gpu, &module, entry, sample_type, reversed);
            Self {
                first: step("first", TextureSampleType::Depth),
                next: step("next", TextureSampleType::Float { filterable: false }),
                groups: BindGroups::default(),
                made: None,
                reversed,
            }
        })
        .map_err(|e| error(format!("depth pyramid: {e}")))
    }

    /// Records what works it out for the depth that `source` has by then: a
    /// view of a depth texture with one sample and the usage
    /// `TEXTURE_BINDING`. Passes that are submitted later can use the result.
    pub fn make(
        &mut self,
        gpu: &Gpu,
        encoder: &mut CommandEncoder,
        source: &TextureView,
    ) -> GraphicsResult<FurthestDepth> {
        let texture = source.texture();
        if !texture.format().has_depth_aspect()
            || texture.sample_count() != 1
            || !texture.usage().contains(TextureUsages::TEXTURE_BINDING)
        {
            return Err(error(format!(
                "a depth pyramid needs a depth texture with one sample that can be bound, not {:?} with {} and {:?}",
                texture.format(),
                texture.sample_count(),
                texture.usage()
            )));
        }
        self.groups.sweep();
        let size = [texture.width(), texture.height()];
        if self.made.as_ref().is_none_or(|m| m.result.size != size) {
            let made = validation_scope(gpu, || self.create(gpu, size));
            self.made = Some(made.map_err(|e| error(format!("depth pyramid: {e}")))?);
        }
        let made = self.made.as_ref().expect("made before");
        let values = [
            (0, BoundValue::Texture(source.clone())),
            (1, BoundValue::Texture(made.levels[0].clone())),
        ];
        let first = self.groups.get(gpu, &self.first.layout, values)?;
        let mut pass = encoder.begin_compute_pass(&ComputePassDescriptor {
            label: Some("depth pyramid"),
            timestamp_writes: None,
        });
        let texture = made.result.view.texture();
        pass.set_pipeline(&self.first.pipeline);
        for (level, group) in (0..).zip([&first].into_iter().chain(&made.groups)) {
            if level == 1 {
                pass.set_pipeline(&self.next.pipeline);
            }
            pass.set_bind_group(0, group, &[]);
            let groups = |size: u32| (size >> level).div_ceil(8);
            pass.dispatch_workgroups(groups(texture.width()), groups(texture.height()), 1);
        }
        drop(pass);
        Ok(made.result.clone())
    }

    fn create(&self, gpu: &Gpu, size: [u32; 2]) -> Made {
        let [width, height] = size.map(|s| s.div_ceil(2).next_multiple_of(1 << (LEVELS - 1)));
        let texture = gpu.device.create_texture(&TextureDescriptor {
            label: Some("depth pyramid"),
            size: Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: LEVELS,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: TextureFormat::R32Float,
            usage: TextureUsages::TEXTURE_BINDING
                | TextureUsages::STORAGE_BINDING
                | TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let level = |level| {
            texture.create_view(&TextureViewDescriptor {
                base_mip_level: level,
                mip_level_count: Some(1),
                ..Default::default()
            })
        };
        let levels: Vec<_> = (0..LEVELS).map(level).collect();
        let group = |pair: &[TextureView]| {
            gpu.device.create_bind_group(&BindGroupDescriptor {
                label: Some("depth pyramid"),
                layout: &self.next.layout,
                entries: &bind_entries([
                    (0, BindingResource::TextureView(&pair[0])),
                    (1, BindingResource::TextureView(&pair[1])),
                ]),
            })
        };
        Made {
            groups: levels.windows(2).map(group).collect(),
            levels,
            result: FurthestDepth {
                view: texture.create_view(&Default::default()),
                size,
                reversed: self.reversed,
            },
        }
    }
}

fn step(
    gpu: &Gpu,
    module: &ShaderModule,
    entry: &str,
    sample_type: TextureSampleType,
    reversed: bool,
) -> Step {
    let label = Some("depth pyramid");
    let view_dimension = TextureViewDimension::D2;
    let binding = |binding, ty| BindGroupLayoutEntry {
        binding,
        visibility: ShaderStages::COMPUTE,
        ty,
        count: None,
    };
    let layout = gpu
        .device
        .create_bind_group_layout(&BindGroupLayoutDescriptor {
            label,
            entries: &[
                binding(
                    0,
                    BindingType::Texture {
                        sample_type,
                        view_dimension,
                        multisampled: false,
                    },
                ),
                binding(
                    1,
                    BindingType::StorageTexture {
                        access: StorageTextureAccess::WriteOnly,
                        format: TextureFormat::R32Float,
                        view_dimension,
                    },
                ),
            ],
        });
    let pipeline_layout = gpu
        .device
        .create_pipeline_layout(&PipelineLayoutDescriptor {
            label,
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
    let constants: &[(&str, f64)] = match entry {
        "first" => &[("REVERSED", if reversed { 1.0 } else { 0.0 })],
        _ => &[],
    };
    let pipeline = gpu.create_compute_pipeline(&ComputePipelineDescriptor {
        label,
        layout: Some(&pipeline_layout),
        module,
        entry_point: Some(entry),
        compilation_options: PipelineCompilationOptions {
            constants,
            ..Default::default()
        },
        cache: None,
    });
    Step { pipeline, layout }
}
