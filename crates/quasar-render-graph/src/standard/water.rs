//! The built-in part `water`: seas, lakes and rivers.
use super::sky::{scene_of, sky_of};
use super::{SceneView, SeeThrough, StandardPart, StandardParts, Step, StepContext, WATER_ORDER};
use crate::runtime::Extracted;
use crate::{FeatureContext, RenderSnapshot};
use quasar_components::{
    GlobalTransform, InLevel, Origins, ViewedLevel, Water, WaterQuality, Wind,
};
use quasar_ecs::prelude::*;
use quasar_frame::{Gpu, GraphicsResult, RenderTarget, texture_2d};
use quasar_math::{DVec3, Vec3};
use quasar_render_3d::{Fog, SkyScene, WaterArea, WaterPoint, WaterRenderer, WaterScene};
use quasar_runtime::{App, Clock, Extract};
use quasar_systems::sky::SkySystems;
use quasar_systems::water::{WaterNow, WaterPlugin, WaterSurface};
use std::sync::Arc;
use vulkanic_gal::*;

/// One [`Water`] to draw.
#[derive(Clone, Debug, PartialEq)]
pub struct WaterItem {
    pub entity: Entity,
    pub water: Water,
    pub surface: WaterSurface,
    /// The points of a river, for the renderer.
    points: Arc<[WaterPoint]>,
}

/// The water of a frame (in the extracted snapshot).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WaterFrame {
    pub waters: Vec<WaterItem>,
    pub quality: WaterQuality,
    /// Seconds, as the waves count them.
    pub time: f64,
}

/// A river, what it was made from, and its points as they are drawn.
type River = (
    Entity,
    Arc<[quasar_systems::water::RiverPoint]>,
    Arc<[WaterPoint]>,
);

/// Draws the [`Water`] of a game.
pub(super) fn install(app: &mut App, parts: &StandardParts) {
    app.add_plugins(WaterPlugin);
    app.add_systems(Extract, extract_water.after(SkySystems));
    parts.add(WATER_ORDER, "water", |gpu| {
        Ok(Box::new(WaterPart::new(gpu)?))
    });
}

/// `Extract`: copies the [`Water`]s into a [`WaterFrame`], with their waves
/// as they are between the last two ticks.
#[allow(clippy::too_many_arguments)]
pub fn extract_water(
    mut out: ResMut<Extracted>,
    clock: Res<Clock>,
    wind: Res<Wind>,
    quality: Option<Res<WaterQuality>>,
    waters: Query<(
        Entity,
        &Water,
        &GlobalTransform,
        &InLevel,
        Option<&WaterNow>,
    )>,
    viewed: Option<Res<ViewedLevel>>,
    origins: Option<Res<Origins>>,
    mut rivers: Local<Vec<River>>,
) {
    if waters.is_empty() {
        return;
    }
    let step = clock.step_duration().as_secs_f64();
    let time = clock.elapsed().as_secs_f64() - step * (1.0 - clock.interpolation());
    let level = viewed.map_or(InLevel::MAIN, |v| v.level());
    let origin = origins.map_or(DVec3::ZERO, |o| o.of(level));
    let wind = wind.level(level);
    let mut all: Vec<WaterItem> = waters
        .iter()
        .filter(|(.., l, _)| **l == level)
        .map(|(entity, water, place, _, now)| {
            let place = place.translation();
            let new = || WaterSurface::new(water, place, wind, time);
            let mut surface = now.map_or_else(new, |now| now.surface.clone());
            surface.go_on(water, place, wind, time, origin);
            let old = rivers
                .iter()
                .find(|(e, from, _)| *e == entity && *from == surface.river);
            let points = match old {
                Some((.., points)) => points.clone(),
                None => {
                    let points: Arc<[WaterPoint]> = surface
                        .river
                        .iter()
                        .map(|p| WaterPoint {
                            at: p.at,
                            width: p.width,
                            along: p.along,
                        })
                        .collect();
                    rivers.retain(|(e, ..)| *e != entity);
                    rivers.push((entity, surface.river.clone(), points.clone()));
                    points
                }
            };
            WaterItem {
                entity,
                water: water.clone(),
                surface,
                points,
            }
        })
        .collect();
    rivers.retain(|(e, ..)| waters.contains(*e));
    // Far below others first, as a sea is below a lake.
    all.sort_by(|a, b| {
        let y = |w: &WaterItem| w.surface.place.y;
        y(a).total_cmp(&y(b)).then(a.entity.cmp(&b.entity))
    });
    out.insert(WaterFrame {
        waters: all,
        quality: quality.map_or_else(WaterQuality::default, |q| *q),
        time,
    });
}

/// The fog under water, if `eye` is.
pub(super) fn fog_at(snapshot: &RenderSnapshot<'_>, eye: Vec3, light: [f32; 3]) -> Option<Fog> {
    let frame = snapshot.get::<WaterFrame>()?;
    let deepest = frame
        .waters
        .iter()
        .map(|w| (w.surface.depth(eye), w))
        .filter(|(depth, _)| *depth > 0.0)
        .max_by(|a, b| a.0.total_cmp(&b.0))?;
    let (depth, item) = deepest;
    let water = &item.water;
    // Darker further down.
    let dim = 0.35 + 0.65 * (-depth / (water.clear.max(0.1) * 3.0)).exp();
    let color = std::array::from_fn(|i| {
        let own = water.deep[i] * 1.6 + water.color[i] * 0.03;
        own * light[i] * dim
    });
    Some(Fog {
        color,
        start: 0.0,
        end: water.clear.max(0.1) * 3.0,
        height: None,
        scattering: 0.0,
        shafts: 0,
    })
}

/// A target like the frame's own, whose picture can be copied.
struct Own {
    texture: Texture,
    target: RenderTarget,
}

/// Draws a [`WaterFrame`].
pub(super) struct WaterPart {
    renderer: WaterRenderer,
    own: Option<Own>,
    blit: Blit,
    copied: bool,
}

impl WaterPart {
    pub fn new(gpu: &Gpu) -> GraphicsResult<Self> {
        Ok(Self {
            renderer: WaterRenderer::new(gpu)?,
            own: None,
            blit: Blit::new(gpu),
            copied: false,
        })
    }
}

impl StandardPart for WaterPart {
    fn name(&self) -> &str {
        "water"
    }

    fn scene_target(&mut self, ctx: &FeatureContext<'_>) -> GraphicsResult<Option<RenderTarget>> {
        let frame = ctx.snapshot.get::<WaterFrame>();
        let high = frame.is_some_and(|f| f.quality == WaterQuality::High && !f.waters.is_empty());
        let color = ctx.target.color.texture();
        if !high || color.usage().contains(TextureUsages::COPY_SRC) {
            self.own = None;
            return Ok(None);
        }
        let (width, height) = ctx.target.size();
        let format = ctx.target.format;
        let fits = |o: &Own| o.target.size() == (width, height) && o.texture.format() == format;
        let own = match self.own.take().filter(fits) {
            Some(own) => own,
            None => {
                let texture = texture_2d(
                    &ctx.gpu.device,
                    "scene with water",
                    width,
                    height,
                    format,
                    TextureUsages::RENDER_ATTACHMENT
                        | TextureUsages::TEXTURE_BINDING
                        | TextureUsages::COPY_SRC,
                )?;
                let target = RenderTarget::from_texture(&texture);
                Own { texture, target }
            }
        };
        Ok(Some(self.own.insert(own).target.clone()))
    }

    fn see_through(&self, _view: &SceneView) -> Vec<SeeThrough> {
        // Before anything else: what floats over it is nearer than the sea.
        vec![SeeThrough {
            layer: 0,
            distance: f32::MAX,
        }]
    }

    fn draw(&mut self, step: Step, ctx: &mut StepContext<'_>) -> GraphicsResult<()> {
        match step {
            Step::Prepare => self.copied = false,
            Step::Post => {
                if let Some(own) = &self.own {
                    let commands = self.blit.draw(ctx.gpu, &own.target.color, ctx.output);
                    ctx.submit(commands);
                    ctx.count(1, 0);
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn draw_see_through(
        &mut self,
        _items: &[usize],
        ctx: &mut StepContext<'_>,
    ) -> GraphicsResult<()> {
        let Some(frame) = ctx.snapshot.get::<WaterFrame>() else {
            return Ok(());
        };
        let high = frame.quality == WaterQuality::High;
        let fog = ctx.fog();
        let sky = match sky_of(ctx.snapshot) {
            Some(sky) => scene_of(sky, fog.as_ref(), ctx.realistic().is_some()),
            None => {
                let [r, g, b, _] = ctx.view.clear;
                SkyScene {
                    top: [r, g, b],
                    horizon: [r, g, b],
                    haze: [r, g, b],
                    light: Vec3::Y,
                    decode_colors: ctx.realistic().is_some(),
                    ..SkyScene::default()
                }
            }
        };
        for item in &frame.waters {
            // With what is seen of the waters before it.
            let target = (high && !frame.waters.is_empty()).then_some(ctx.target);
            if !self.copied || target.is_some() {
                if let Some(copy) = self.renderer.set_behind(ctx.gpu, target)? {
                    ctx.submit(copy);
                }
                self.copied = true;
            }
            let (water, surface) = (&item.water, &item.surface);
            let area = if surface.river.is_empty() {
                WaterArea::Flat {
                    middle: surface.place,
                    half: surface.half,
                }
            } else {
                WaterArea::River {
                    place: surface.place,
                    points: &item.points,
                }
            };
            let scene = WaterScene {
                area,
                color: water.color,
                deep: water.deep,
                clear: water.clear,
                foam: water.foam,
                direction: surface.direction,
                flow: surface.flow,
                waves: surface.waves,
                time: frame.time,
                under: surface.depth(ctx.view.eye) > 0.0,
            };
            let commands = self.renderer.draw(
                ctx.gpu,
                ctx.target,
                ctx.view.lit_camera(),
                ctx.lighting(),
                ctx.shadows,
                fog,
                &sky,
                &scene,
            )?;
            ctx.submit(commands);
            ctx.count(1, 0);
        }
        Ok(())
    }
}

/// Draws one picture over another of the same size.
struct Blit {
    layout: BindGroupLayout,
    module: ShaderModule,
    pipeline: Option<(TextureFormat, RenderPipeline)>,
}

const BLIT: &str = "
@group(0) @binding(0) var image: texture_2d<f32>;
@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    return vec4<f32>(f32(i32(i & 1u) * 4 - 1), f32(i32(i >> 1u) * 4 - 1), 0.0, 1.0);
}
@fragment fn fs(@builtin(position) at: vec4<f32>) -> @location(0) vec4<f32> {
    return textureLoad(image, vec2<i32>(at.xy), 0);
}";

impl Blit {
    fn new(gpu: &Gpu) -> Self {
        let d = &gpu.device;
        Self {
            layout: d.create_bind_group_layout(&BindGroupLayoutDescriptor {
                label: Some("finished water"),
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
            }),
            module: d.create_shader_module(ShaderModuleDescriptor {
                label: Some("finished water"),
                source: ShaderSource::Wgsl(BLIT.into()),
            }),
            pipeline: None,
        }
    }

    fn draw(&mut self, gpu: &Gpu, from: &TextureView, to: &RenderTarget) -> CommandBuffer {
        let d = &gpu.device;
        if self.pipeline.as_ref().is_none_or(|(f, _)| *f != to.format) {
            let layout = d.create_pipeline_layout(&PipelineLayoutDescriptor {
                label: Some("finished water"),
                bind_group_layouts: &[Some(&self.layout)],
                immediate_size: 0,
            });
            let pipeline = d.create_render_pipeline(&RenderPipelineDescriptor {
                label: Some("finished water"),
                layout: Some(&layout),
                vertex: VertexState {
                    module: &self.module,
                    entry_point: Some("vs"),
                    compilation_options: Default::default(),
                    buffers: &[],
                },
                primitive: PrimitiveState::default(),
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(FragmentState {
                    module: &self.module,
                    entry_point: Some("fs"),
                    compilation_options: Default::default(),
                    targets: &[Some(to.format.into())],
                }),
                multiview_mask: None,
                cache: None,
            });
            self.pipeline = Some((to.format, pipeline));
        }
        let group = d.create_bind_group(&BindGroupDescriptor {
            label: Some("finished water"),
            layout: &self.layout,
            entries: &[BindGroupEntry {
                binding: 0,
                resource: BindingResource::TextureView(from),
            }],
        });
        let mut encoder = gpu.encoder("finished water");
        {
            let mut pass = encoder.begin_render_pass(&RenderPassDescriptor {
                label: Some("finished water"),
                color_attachments: &[Some(RenderPassColorAttachment {
                    view: &to.color,
                    resolve_target: None,
                    depth_slice: None,
                    ops: Operations {
                        load: LoadOp::Load,
                        store: StoreOp::Store,
                    },
                })],
                ..Default::default()
            });
            pass.set_pipeline(&self.pipeline.as_ref().expect("made above").1);
            pass.set_bind_group(0, &group, &[]);
            pass.draw(0..3, 0..1);
        }
        encoder.finish()
    }
}
