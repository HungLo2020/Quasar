//! Rain, snow and dust around the camera.
use super::sky::{begin, floats, over, uniform, uniform_entry};
use super::*;
use quasar_math::{Mat4, Vec3};
use quasar_outdoors::SkyNow;

/// Seconds after which the sway of what falls starts over (the same as in
/// `falling.wgsl`).
const TIME_WRAP: f64 = 600.0;

/// What falls or is blown about.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FallingKind {
    Rain,
    Snow,
    Dust,
}

/// Rain, snow or dust around the camera.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Falling {
    pub kind: FallingKind,
    /// From 0 to 1.
    pub amount: f32,
    /// As it is lit.
    pub color: [f32; 4],
    /// Along X and Z, in units a second.
    pub wind: [f32; 2],
    /// Seconds that go by for it.
    pub time: f64,
}

impl Falling {
    /// What falls in the weather of `now`, with how much light there is for
    /// it. `ambient` is the scene's.
    pub fn of(now: &SkyNow, ambient: [f32; 3]) -> Vec<Self> {
        let Some(weather) = &now.weather else {
            return Vec::new();
        };
        let light = now
            .light
            .map_or([0.0; 3], |l| l.color.map(|c| c * l.intensity * 0.5));
        let lit = |c: [f32; 4]| {
            let rgb = |i: usize| c[i] * (ambient[i] * 1.4 + light[i]).min(1.6);
            [rgb(0), rgb(1), rgb(2), c[3]]
        };
        [
            (FallingKind::Rain, weather.rain, weather.rain_color),
            (FallingKind::Snow, weather.snow, weather.snow_color),
            (FallingKind::Dust, weather.dust, weather.dust_color),
        ]
        .into_iter()
        .filter(|(_, amount, _)| *amount > 0.0)
        .map(|(kind, amount, color)| Self {
            kind,
            amount,
            color: lit(color),
            wind: now.wind,
            time: now.time,
        })
        .collect()
    }
}

/// The highest things around the camera, seen from above: a map of their
/// depth, and what turns a place of the world into one of the map.
#[derive(Clone, Debug)]
pub struct RoofMap {
    pub depth: TextureView,
    pub view_projection: Mat4,
}

/// Draws [`Falling`] things.
pub struct FallingRenderer {
    layout: BindGroupLayout,
    module: ShaderModule,
    pipeline: Option<(TextureFormat, RenderPipeline)>,
    none: TextureView,
}

impl FallingRenderer {
    pub fn new(gpu: &Gpu) -> GraphicsResult<Self> {
        checked(gpu, || Self::create(gpu))?
    }

    fn create(gpu: &Gpu) -> GraphicsResult<Self> {
        let d = &gpu.device;
        let none = texture_2d(
            d,
            "no roof",
            1,
            1,
            TextureFormat::Depth32Float,
            TextureUsages::TEXTURE_BINDING,
        )?;
        Ok(Self {
            layout: d.create_bind_group_layout(&BindGroupLayoutDescriptor {
                label: Some("falling"),
                entries: &[
                    uniform_entry(0),
                    BindGroupLayoutEntry {
                        binding: 1,
                        visibility: ShaderStages::VERTEX,
                        ty: BindingType::Texture {
                            sample_type: TextureSampleType::Depth,
                            view_dimension: TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                ],
            }),
            module: d.create_shader_module(ShaderModuleDescriptor {
                label: Some("falling"),
                source: ShaderSource::Wgsl(include_str!("falling.wgsl").into()),
            }),
            pipeline: None,
            none: none.create_view(&Default::default()),
        })
    }

    /// Draws one kind. With a `roof` map it stays outside, and rain splashes
    /// on what it hits. `right` and `up` are the camera's.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &mut self,
        gpu: &Gpu,
        target: &RenderTarget,
        view_projection: Mat4,
        eye: Vec3,
        [right, up]: [Vec3; 2],
        falling: &Falling,
        roof: Option<&RoofMap>,
    ) -> GraphicsResult<CommandBuffer> {
        if target.depth.is_none() {
            return Err(error("weather needs a target with a depth"));
        }
        if self
            .pipeline
            .as_ref()
            .is_none_or(|(f, _)| *f != target.format)
        {
            let strip = PrimitiveTopology::TriangleStrip;
            let blend = Some(BlendState::ALPHA_BLENDING);
            let pipeline = checked(gpu, || {
                over(gpu, &self.layout, &self.module, target.format, blend, strip)
            })?;
            self.pipeline = Some((target.format, pipeline));
        }
        let amount = falling.amount.clamp(0.0, 1.0);
        let wind = Vec3::new(falling.wind[0], 0.0, falling.wind[1]);
        let (velocity, size, shape, most, splashes) = match falling.kind {
            FallingKind::Rain => (
                Vec3::NEG_Y * 17.0 + wind * 0.6,
                26.0,
                [0.007, 0.035, 0.0],
                9000.0,
                3000.0,
            ),
            FallingKind::Snow => (
                Vec3::NEG_Y * 1.6 + wind * 0.5,
                24.0,
                [0.026, 0.0, 0.35],
                11000.0,
                0.0,
            ),
            FallingKind::Dust => (
                Vec3::NEG_Y * 0.2 + wind,
                36.0,
                [0.022, 0.012, 0.5],
                9000.0,
                0.0,
            ),
        };
        let drops = (most * amount).ceil();
        let splashes = if roof.is_some() {
            (splashes * amount).ceil()
        } else {
            0.0
        };
        let along = |v: f32| (f64::from(v) * falling.time).rem_euclid(size) as f32;
        let kind = match falling.kind {
            FallingKind::Rain => 0.0,
            FallingKind::Snow => 1.0,
            FallingKind::Dust => 2.0,
        };
        let time = falling.time.rem_euclid(TIME_WRAP) as f32;
        let place = roof.map_or(Mat4::IDENTITY, |r| r.view_projection);
        let c = falling.color;
        let data = view_projection
            .to_cols_array()
            .into_iter()
            .chain(place.to_cols_array())
            .chain([eye.x, eye.y, eye.z, size as f32])
            .chain([
                along(velocity.x),
                along(velocity.y),
                along(velocity.z),
                kind,
            ])
            .chain([velocity.x, velocity.y, velocity.z, time])
            .chain(c)
            .chain([right.x, right.y, right.z])
            .chain([f32::from(u8::from(roof.is_some()))])
            .chain([up.x, up.y, up.z, drops])
            .chain([shape[0], shape[1], shape[2], 0.0]);
        let data = uniform(gpu, "falling", &floats(data));
        let map = roof.map_or(&self.none, |r| &r.depth);
        let group = gpu.device.create_bind_group(&BindGroupDescriptor {
            label: Some("falling"),
            layout: &self.layout,
            entries: &bind_entries([
                (0, data.as_entire_binding()),
                (1, BindingResource::TextureView(map)),
            ]),
        });
        let mut encoder = gpu.encoder("falling");
        {
            let mut pass = begin(&mut encoder, target);
            pass.set_pipeline(&self.pipeline.as_ref().expect("made above").1);
            pass.set_bind_group(0, &group, &[]);
            pass.draw(0..4, 0..(drops + splashes) as u32);
        }
        Ok(encoder.finish())
    }
}
