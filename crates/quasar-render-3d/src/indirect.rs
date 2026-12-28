//! Light that doesn't come straight from a lamp or the sun: from the sky,
//! from rooms, and bounced off the scene.
use super::*;
use crate::screen_reflections::ScreenReflectionsBinding;
use crate::sky::{SKY_WGSL, SkyScene};
use quasar_math::{Affine3A, Vec3};

/// Pixels across the sharpest picture of the surroundings.
const SIZE: u32 = 256;
/// How many times it is made rougher, and once as matte surfaces get it.
const LEVELS: u32 = 6;
/// Most levels of points in a [`BouncedLightBinding`].
pub const MAX_BOUNCE_LEVELS: usize = 4;
/// Most [`Room`]s in a pass.
const MAX_ROOMS: usize = 8;
/// What it knows of all points together, and of each level of them.
const BOUNCE_FLOATS: usize = 4 + MAX_BOUNCE_LEVELS * 8;
/// What [`header`] writes.
pub(crate) const HEADER_FLOATS: usize = 4 + BOUNCE_FLOATS + 4 + MAX_ROOMS * 20 + 16;
/// Most places a reflection looks at on the screen.
const MAX_STEPS: u32 = 64;
pub(crate) const FORMAT: TextureFormat = TextureFormat::Rgba16Float;

/// A box with a picture of its surroundings, mirrored in what is inside.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Room {
    /// From the box, 1 along each side with its middle at the origin, to the
    /// world.
    pub place: Affine3A,
    /// Where the picture was taken, in the world.
    pub seen_from: Vec3,
    /// How far outside of its sides it is still there, fading, in world units.
    /// Its walls and floor lie on the sides, and they are part of it.
    pub blend: f32,
    pub strength: f32,
    /// Which picture ([`SurroundingsRenderer::room`]).
    pub picture: u32,
}

/// Where the light a [`crate::IndirectLight`] has bounced is.
#[derive(Clone, Debug, PartialEq)]
pub struct BouncedLightBinding {
    pub light: TextureView,
    pub distance: TextureView,
    /// How many points each level has along each axis.
    pub dims: [u32; 3],
    /// The points close by, then those further apart, below them in the
    /// pictures. At most [`MAX_BOUNCE_LEVELS`].
    pub levels: Vec<BounceLevel>,
    /// How much of it is used, from 0 to 1.
    pub strength: f32,
}

/// Where the points of one level of a [`BouncedLightBinding`] are.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BounceLevel {
    /// Where the first point is, and how far apart they are.
    pub origin: Vec3,
    pub spacing: f32,
    /// Which slot of the pictures the first point has.
    pub turn: [u32; 3],
}

/// The pictures a [`SurroundingsRenderer`] makes. Clones share them.
#[derive(Clone, Debug, PartialEq)]
pub struct Surroundings {
    view: TextureView,
    sampler: Sampler,
    /// Stands in for bounced light where there is none.
    empty: TextureView,
}

/// Light from the surroundings, for [`Lighting::indirect`].
#[derive(Clone, Debug, PartialEq)]
pub struct IndirectLight {
    /// From [`SurroundingsRenderer::surroundings`].
    pub surroundings: Surroundings,
    /// How strong soft light from the sky is.
    pub sky: f32,
    /// How strong reflections are.
    pub reflections: f32,
    pub bounced: Option<BouncedLightBinding>,
    /// The ones that cover others first.
    pub rooms: Vec<Room>,
    /// The last frame, from [`crate::ScreenReflections`], for smooth things to
    /// mirror.
    pub screen: Option<ScreenReflectionsBinding>,
    /// Solid things write how much of their light is ambient as alpha, for
    /// ambient occlusion.
    pub ambient_alpha: bool,
}

/// What [`FULL_LIGHTING_WGSL`] reads in the header of the lights.
pub(crate) fn header(indirect: Option<&IndirectLight>) -> [f32; HEADER_FLOATS] {
    let mut out = [0f32; HEADER_FLOATS];
    let Some(light) = indirect else {
        return out;
    };
    let mut values = vec![
        1.0,
        light.sky.max(0.0),
        light.reflections.max(0.0),
        f32::from(u8::from(light.ambient_alpha)),
    ];
    match &light.bounced {
        Some(b) => {
            let levels = &b.levels[..b.levels.len().min(MAX_BOUNCE_LEVELS)];
            values.extend(b.dims.map(|d| d as f32));
            values.push(if levels.is_empty() {
                0.0
            } else {
                b.strength.clamp(0.0, 1.0)
            });
            for level in levels {
                values.extend(level.origin.to_array());
                values.push(level.spacing);
                values.extend(level.turn.map(|d| d as f32));
                values.push(levels.len() as f32);
            }
        }
        None => values.push(0.0),
    }
    values.resize(4 + BOUNCE_FLOATS, 0.0);
    let rooms: Vec<_> = light
        .rooms
        .iter()
        .filter(|r| r.place.matrix3.determinant().abs() > 1e-9 && r.place.is_finite())
        .take(MAX_ROOMS)
        .collect();
    let screen = light.screen.as_ref();
    values.push(rooms.len() as f32);
    values.extend(screen.map_or([0.0; 3], |s| {
        let steps = s.steps.clamp(1, MAX_STEPS) as f32;
        [s.strength.clamp(0.0, 1.0), steps, s.reach.max(0.1)]
    }));
    for room in rooms {
        // From -1 to 1 inside.
        let inside = Affine3A::from_scale(Vec3::splat(2.0)) * room.place.inverse();
        let m = inside.matrix3.transpose();
        let rows = [m.x_axis, m.y_axis, m.z_axis];
        for (row, shift) in rows.iter().zip(inside.translation.to_array()) {
            values.extend(row.to_array());
            values.push(shift);
        }
        values.extend(room.seen_from.to_array());
        values.push(room.picture as f32 + 1.0);
        let half = room.place.to_scale_rotation_translation().0.abs() * 0.5;
        values.extend((half / room.blend.max(1e-2)).to_array());
        values.push(room.strength.clamp(0.0, 1.0));
    }
    out[..values.len()].copy_from_slice(&values);
    if let Some(screen) = screen {
        let seen = screen.view_projection.to_cols_array();
        out[HEADER_FLOATS - 16..].copy_from_slice(&seen);
    }
    out
}

/// What a pass binds.
#[derive(Clone, PartialEq)]
pub(crate) struct Views {
    surroundings: Surroundings,
    light: TextureView,
    distance: TextureView,
    screen: TextureView,
}

impl Views {
    /// For passes without such light.
    pub fn nothing(gpu: &Gpu) -> GraphicsResult<Self> {
        let texture = texture_2d(
            &gpu.device,
            "no surroundings",
            1,
            1,
            FORMAT,
            TextureUsages::TEXTURE_BINDING,
        )?;
        let empty = texture.create_view(&Default::default());
        Ok(Self {
            surroundings: Surroundings {
                view: texture.create_view(&TextureViewDescriptor {
                    dimension: Some(TextureViewDimension::D2Array),
                    ..Default::default()
                }),
                sampler: smooth(gpu),
                empty: empty.clone(),
            },
            light: empty.clone(),
            distance: empty.clone(),
            screen: empty,
        })
    }

    pub fn bindings(&self) -> [(u32, BindingResource<'_>); 5] {
        [
            (24, BindingResource::TextureView(&self.surroundings.view)),
            (25, BindingResource::Sampler(&self.surroundings.sampler)),
            (26, BindingResource::TextureView(&self.light)),
            (27, BindingResource::TextureView(&self.distance)),
            (28, BindingResource::TextureView(&self.screen)),
        ]
    }
}

pub(crate) fn views(light: &IndirectLight) -> Views {
    let empty = &light.surroundings.empty;
    let bounced = light.bounced.as_ref();
    Views {
        surroundings: light.surroundings.clone(),
        light: bounced.map_or(empty, |b| &b.light).clone(),
        distance: bounced.map_or(empty, |b| &b.distance).clone(),
        screen: light.screen.as_ref().map_or(empty, |s| &s.picture).clone(),
    }
}

/// The entries of [`Views::bindings`].
pub(crate) fn layout() -> [BindGroupLayoutEntry; 5] {
    [
        image_entry(24, TextureViewDimension::D2Array, false),
        sampler_entry(25, false),
        image_entry(26, TextureViewDimension::D2, false),
        image_entry(27, TextureViewDimension::D2, false),
        image_entry(28, TextureViewDimension::D2, false),
    ]
}

fn smooth(gpu: &Gpu) -> Sampler {
    gpu.device.create_sampler(&SamplerDescriptor {
        label: Some("surroundings"),
        mag_filter: FilterMode::Linear,
        min_filter: FilterMode::Linear,
        ..Default::default()
    })
}

/// What lights a scene from all around.
#[derive(Clone, Copy, Debug)]
pub enum SkyLight<'a> {
    /// A sky, with the picture it is drawn with, if any. Its soft light is
    /// scaled so that all of it together is `ambient`; zero leaves it as it
    /// is.
    Sky {
        scene: &'a SkyScene,
        picture: Option<&'a TextureView>,
        ambient: [f32; 3],
        /// How bright the ground is, next to the horizon.
        ground: f32,
    },
    /// The same soft light as `ambient`, a little brighter from above.
    Plain { ambient: [f32; 3] },
}

const STEPS: [&str; 5] = ["sky_picture", "room_picture", "smaller", "rougher", "soft"];

/// The way each picture of a cube for [`SurroundingsRenderer::room`] looks,
/// and what is up in it. Each sees 90 degrees.
pub const ROOM_FACES: [(Vec3, Vec3); 6] = [
    (Vec3::X, Vec3::Y),
    (Vec3::NEG_X, Vec3::Y),
    (Vec3::Y, Vec3::Z),
    (Vec3::NEG_Y, Vec3::NEG_Z),
    (Vec3::NEG_Z, Vec3::Y),
    (Vec3::Z, Vec3::Y),
];

/// Turns skies and pictures of rooms into what surfaces mirror and are lit
/// by: the same picture, rougher and rougher.
pub struct SurroundingsRenderer {
    layout: BindGroupLayout,
    pipelines: Vec<ComputePipeline>,
    around: Sampler,
    made: Texture,
    scratch: Texture,
    black: TextureView,
    black_cube: TextureView,
    surroundings: Surroundings,
}

impl SurroundingsRenderer {
    /// With space for pictures of `rooms` rooms.
    pub fn new(gpu: &Gpu, rooms: u32) -> GraphicsResult<Self> {
        checked(gpu, || Self::create(gpu, rooms))?
    }

    fn create(gpu: &Gpu, rooms: u32) -> GraphicsResult<Self> {
        let d = &gpu.device;
        let uniform = |binding| BindGroupLayoutEntry {
            binding,
            visibility: ShaderStages::COMPUTE,
            ty: BindingType::Buffer {
                ty: BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let compute = |entry: BindGroupLayoutEntry| BindGroupLayoutEntry {
            visibility: ShaderStages::COMPUTE,
            ..entry
        };
        let layout = d.create_bind_group_layout(&BindGroupLayoutDescriptor {
            label: Some("surroundings"),
            entries: &[
                uniform(0),
                uniform(1),
                compute(image_entry(2, TextureViewDimension::D2, false)),
                compute(sampler_entry(3, false)),
                compute(image_entry(4, TextureViewDimension::D2, false)),
                compute(image_entry(5, TextureViewDimension::Cube, false)),
                BindGroupLayoutEntry {
                    binding: 6,
                    visibility: ShaderStages::COMPUTE,
                    ty: BindingType::StorageTexture {
                        access: StorageTextureAccess::WriteOnly,
                        format: FORMAT,
                        view_dimension: TextureViewDimension::D2,
                    },
                    count: None,
                },
                compute(sampler_entry(7, false)),
            ],
        });
        let source = format!(
            "{}\n{SKY_WGSL}\n{}",
            include_str!("octahedron.wgsl"),
            include_str!("environment.wgsl")
        );
        let pipelines = checked(gpu, || {
            let module = d.create_shader_module(ShaderModuleDescriptor {
                label: Some("surroundings"),
                source: ShaderSource::Wgsl(source.into()),
            });
            let pipeline_layout = d.create_pipeline_layout(&PipelineLayoutDescriptor {
                label: Some("surroundings"),
                bind_group_layouts: &[Some(&layout)],
                immediate_size: 0,
            });
            let pipeline = |entry| {
                gpu.create_compute_pipeline(&ComputePipelineDescriptor {
                    label: Some(entry),
                    layout: Some(&pipeline_layout),
                    module: &module,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    cache: None,
                })
            };
            STEPS.map(pipeline).to_vec()
        })?;
        let texture = |label, size, layers, levels, usage| {
            d.create_texture(&TextureDescriptor {
                label: Some(label),
                size: Extent3d {
                    width: size,
                    height: size,
                    depth_or_array_layers: layers,
                },
                mip_level_count: levels,
                sample_count: 1,
                dimension: TextureDimension::D2,
                format: FORMAT,
                usage,
                view_formats: &[],
            })
        };
        let used = TextureUsages::TEXTURE_BINDING | TextureUsages::STORAGE_BINDING;
        let made = texture(
            "surroundings",
            SIZE,
            1 + rooms,
            LEVELS,
            used | TextureUsages::COPY_DST,
        );
        let black = texture("nothing around", 1, 6, 1, TextureUsages::TEXTURE_BINDING);
        let one = TextureViewDescriptor {
            dimension: Some(TextureViewDimension::D2),
            array_layer_count: Some(1),
            ..Default::default()
        };
        Ok(Self {
            layout,
            pipelines,
            around: d.create_sampler(&SamplerDescriptor {
                label: Some("sky picture"),
                address_mode_u: AddressMode::Repeat,
                mag_filter: FilterMode::Linear,
                min_filter: FilterMode::Linear,
                ..Default::default()
            }),
            scratch: texture(
                "surroundings by size",
                SIZE,
                1,
                LEVELS,
                used | TextureUsages::COPY_SRC,
            ),
            surroundings: Surroundings {
                view: made.create_view(&TextureViewDescriptor {
                    dimension: Some(TextureViewDimension::D2Array),
                    ..Default::default()
                }),
                sampler: smooth(gpu),
                empty: black.create_view(&one),
            },
            made,
            black: black.create_view(&one),
            black_cube: black.create_view(&TextureViewDescriptor {
                dimension: Some(TextureViewDimension::Cube),
                ..Default::default()
            }),
        })
    }

    /// What it made, for [`IndirectLight::surroundings`]. The same all the
    /// time.
    pub fn surroundings(&self) -> &Surroundings {
        &self.surroundings
    }

    /// How many rooms there is space for.
    pub fn rooms(&self) -> u32 {
        self.made.depth_or_array_layers() - 1
    }

    /// Makes the pictures of the sky.
    pub fn sky(&self, gpu: &Gpu, light: SkyLight<'_>) -> CommandBuffer {
        let (scene, picture, make) = match light {
            SkyLight::Sky {
                scene,
                picture,
                ambient,
                ground,
            } => {
                let [r, g, b] = ambient;
                let scaled = f32::from(u8::from(ambient != [0.0; 3]));
                let make = [
                    [0.0, 0.0, 1.0, scaled],
                    [0.0, 0.0, 0.0, ground.clamp(0.0, 1.0)],
                    [r, g, b, 0.0],
                ];
                (scene.bytes(picture.is_some()), picture, make)
            }
            SkyLight::Plain { ambient: [r, g, b] } => {
                let times = |f: f32| [r * f, g * f, b * f, 0.0];
                let make = [[0.0; 4], times(1.5), times(0.5)];
                (vec![0; SkyScene::SIZE as usize], None, make)
            }
        };
        self.make(gpu, 0, 0, &scene, picture, None, make)
    }

    /// Makes the pictures of room `index` from a cube of what is seen from
    /// it, one layer for each of [`ROOM_FACES`].
    pub fn room(&self, gpu: &Gpu, index: u32, cube: &TextureView) -> GraphicsResult<CommandBuffer> {
        if index >= self.rooms() {
            return Err(error("no space for this room"));
        }
        let scene = vec![0; SkyScene::SIZE as usize];
        Ok(self.make(gpu, index + 1, 1, &scene, None, Some(cube), [[0.0; 4]; 3]))
    }

    #[allow(clippy::too_many_arguments)]
    fn make(
        &self,
        gpu: &Gpu,
        layer: u32,
        first: usize,
        sky: &[u8],
        picture: Option<&TextureView>,
        cube: Option<&TextureView>,
        make: [[f32; 4]; 3],
    ) -> CommandBuffer {
        let uniform = |contents: &[u8]| {
            gpu.device.create_buffer_init(&util::BufferInitDescriptor {
                label: Some("surroundings"),
                contents,
                usage: BufferUsages::UNIFORM,
            })
        };
        let sky = uniform(sky);
        let level = |texture: &Texture, level, layer, count| {
            texture.create_view(&TextureViewDescriptor {
                dimension: Some(TextureViewDimension::D2),
                base_mip_level: level,
                mip_level_count: Some(count),
                base_array_layer: layer,
                array_layer_count: Some(1),
                ..Default::default()
            })
        };
        let mut encoder = gpu.encoder("surroundings");
        let step = |encoder: &mut CommandEncoder,
                    step: usize,
                    source: &TextureView,
                    out: &TextureView,
                    size: u32,
                    roughness: f32| {
            let mut make = make;
            make[0][0] = size as f32;
            make[0][1] = roughness;
            let make = uniform(&bytes(make.as_flattened().iter().copied()));
            let group = gpu.device.create_bind_group(&BindGroupDescriptor {
                label: Some("surroundings"),
                layout: &self.layout,
                entries: &bind_entries([
                    (0, sky.as_entire_binding()),
                    (1, make.as_entire_binding()),
                    (
                        2,
                        BindingResource::TextureView(picture.unwrap_or(&self.black)),
                    ),
                    (3, BindingResource::Sampler(&self.around)),
                    (4, BindingResource::TextureView(source)),
                    (
                        5,
                        BindingResource::TextureView(cube.unwrap_or(&self.black_cube)),
                    ),
                    (6, BindingResource::TextureView(out)),
                    (7, BindingResource::Sampler(&self.surroundings.sampler)),
                ]),
            });
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&self.pipelines[step]);
            pass.set_bind_group(0, &group, &[]);
            pass.dispatch_workgroups(size.div_ceil(8), size.div_ceil(8), 1);
        };
        let scratch = &self.scratch;
        step(
            &mut encoder,
            first,
            &self.black,
            &level(scratch, 0, 0, 1),
            SIZE,
            0.0,
        );
        for l in 1..LEVELS {
            let source = level(scratch, l - 1, 0, 1);
            step(
                &mut encoder,
                2,
                &source,
                &level(scratch, l, 0, 1),
                SIZE >> l,
                0.0,
            );
        }
        encoder.copy_texture_to_texture(
            scratch.as_image_copy(),
            TexelCopyTextureInfo {
                origin: Origin3d {
                    z: layer,
                    ..Origin3d::ZERO
                },
                ..self.made.as_image_copy()
            },
            Extent3d {
                width: SIZE,
                height: SIZE,
                depth_or_array_layers: 1,
            },
        );
        let all = level(scratch, 0, 0, LEVELS);
        for l in 1..LEVELS {
            let out = level(&self.made, l, layer, 1);
            let soft = l == LEVELS - 1;
            let roughness = l as f32 / (LEVELS - 2) as f32;
            step(
                &mut encoder,
                if soft { 4 } else { 3 },
                &all,
                &out,
                SIZE >> l,
                roughness,
            );
        }
        encoder.finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_room_is_from_minus_one_to_one_inside() {
        let place = Affine3A::from_scale_rotation_translation(
            Vec3::new(4.0, 2.0, 6.0),
            quasar_math::Quat::from_rotation_y(0.7),
            Vec3::new(10.0, 1.0, -3.0),
        );
        let inside = Affine3A::from_scale(Vec3::splat(2.0)) * place.inverse();
        let corner = place.transform_point3(Vec3::new(0.5, -0.5, 0.5));
        let at = inside.transform_point3(corner);
        assert!(at.abs_diff_eq(Vec3::new(1.0, -1.0, 1.0), 1e-5), "{at}");
        // The rows of the header do the same.
        let m = inside.matrix3.transpose();
        let row = |r: Vec3, t: f32| r.dot(corner) + t;
        let x = row(m.x_axis.into(), inside.translation.x);
        assert!((x - 1.0).abs() < 1e-5, "{x}");
    }
}
