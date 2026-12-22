//! The built-in parts `sky` and `weather`: what is behind everything, and
//! what falls out of it.
use super::facing::Facing;
use super::{
    Backdrop, SKY_ORDER, SceneSky, SceneView, ShadowMap, StandardPart, StandardParts, Step,
    StepContext, WEATHER_ORDER,
};
use crate::RenderSnapshot;
use crate::pipeline::read_picture;
use crate::runtime::Extracted;
use quasar_components::render::{Light, LightKind};
use quasar_ecs::prelude::*;
use quasar_frame::{Gpu, GraphicsResult};
use quasar_math::Vec3;
use quasar_math::glam::camera::rh::proj::directx::orthographic;
use quasar_math::glam::camera::rh::view::look_to_mat4 as look_to;
use quasar_render_3d::{
    Falling, FallingKind, FallingRenderer, Fog, Pixels, RoofMap, SkyRenderer, SkyScene, SkySphere,
};
use quasar_runtime::{App, Extract};
use quasar_systems::sky::{SkyNow, SkyPlugin, SkySystems};
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime};
use vulkanic_gal::{TextureFormat, TextureUsages, TextureView};

/// The sky and weather of a frame (in the extracted snapshot).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SkyFrame(pub SkyNow);

/// Draws the sky and the weather of a game.
pub(super) fn install(app: &mut App, parts: &StandardParts, root: &Path) {
    app.add_plugins(SkyPlugin);
    app.add_systems(Extract, extract_sky.after(SkySystems));
    let root = root.to_owned();
    parts.add(SKY_ORDER, "sky", move |gpu| {
        Ok(Box::new(SkyPart::new(gpu, root.clone())?))
    });
    parts.add(WEATHER_ORDER, "weather", |gpu| {
        Ok(Box::new(WeatherPart::new(gpu)?))
    });
}

/// `Extract`: copies the sky into a [`SkyFrame`].
pub fn extract_sky(mut out: ResMut<Extracted>, sky: Res<SkyNow>) {
    if sky.is_there || sky.weather.is_some() {
        out.insert(SkyFrame(sky.clone()));
    }
}

/// The sky of a frame, if it has one.
pub(super) fn sky_of<'a>(snapshot: &'a RenderSnapshot<'_>) -> Option<&'a SkyNow> {
    snapshot
        .get::<SkyFrame>()
        .map(|f| &f.0)
        .filter(|s| s.is_there)
}

/// What it does to the rest of the scene.
pub(super) fn backdrop(snapshot: &RenderSnapshot<'_>) -> Option<Backdrop> {
    let sky = sky_of(snapshot)?;
    Some(Backdrop {
        horizon: sky.horizon,
        ambient: sky.ambient,
        light: sky.light.map_or(0.0, |l| l.intensity),
        haze: haze(sky),
    })
}

/// The light it gives the scene, first of all lights.
pub(super) fn light_of_sky(sky: &SkyNow) -> Option<super::LightItem> {
    let light = sky.light.filter(|_| sky.is_there)?;
    Some(super::LightItem {
        light: Light {
            kind: LightKind::Directional,
            color: light.color,
            intensity: light.intensity,
            shadows: sky.shadows,
            shadow_distance: sky.shadow_distance,
            ..Light::default()
        },
        position: [0.0; 3],
        direction: light.direction.to_array(),
    })
}

/// The haze that hides what is far away.
fn haze(sky: &SkyNow) -> Option<Fog> {
    (sky.sight > 0.0).then_some(Fog {
        color: sky.haze,
        start: sky.sight * 0.02,
        end: sky.sight,
        height: None,
        scattering: 0.0,
        shafts: 0,
    })
}

/// The colors behind everything, in the renderer's terms. `fog` is what the
/// scene is drawn in, which may come from an area the camera is in.
pub(super) fn scene_of(sky: &SkyNow, fog: Option<&Fog>, realistic: bool) -> SkyScene {
    let fog = fog.filter(|f| f.end.is_finite());
    SkyScene {
        top: sky.top,
        horizon: sky.horizon,
        haze: fog.map_or(sky.horizon, |f| f.color),
        // Thick fog hides also what is above.
        covered: fog.map_or(0.0, |f| (250.0 / f.end.max(1.0)).powf(1.3).clamp(0.0, 1.0)),
        bodies: sky
            .bodies
            .iter()
            .map(|b| SkySphere {
                direction: b.direction,
                color: b.color,
                radius: b.radius,
                glow: b.glow,
                phase: b.phase,
                clear: b.clear,
            })
            .collect(),
        stars: sky.stars,
        stars_turned: sky.stars_turned,
        clouds: sky.clouds,
        cloud_colors: sky.cloud_colors,
        drifted: sky.drifted,
        light: sky.light.map_or(Vec3::Y, |l| -l.direction),
        turn: sky.turn,
        picture_light: sky.picture_light,
        decode_colors: realistic,
    }
}

/// Draws the [`SkyFrame`] behind everything.
pub(super) struct SkyPart {
    root: PathBuf,
    renderer: SkyRenderer,
    picture: (String, Option<SystemTime>),
    looked: Instant,
    problems: Vec<String>,
}

impl SkyPart {
    pub fn new(gpu: &Gpu, root: PathBuf) -> GraphicsResult<Self> {
        Ok(Self {
            root,
            renderer: SkyRenderer::new(gpu)?,
            picture: Default::default(),
            looked: Instant::now(),
            problems: Vec::new(),
        })
    }

    /// Reads the picture, again when it changes.
    fn read(&mut self, gpu: &Gpu, name: &str) -> GraphicsResult<()> {
        if name == self.picture.0 && self.looked.elapsed() < super::models::RETRY {
            return Ok(());
        }
        self.looked = Instant::now();
        let path = self.root.join(name);
        let modified = || std::fs::metadata(&path).and_then(|m| m.modified()).ok();
        let file = (name.to_owned(), (!name.is_empty()).then(modified).flatten());
        if file == self.picture {
            return Ok(());
        }
        self.picture = file;
        self.problems.clear();
        if name.is_empty() {
            return self.renderer.set_picture(gpu, None);
        }
        match read_picture(&path) {
            Ok((w, h, rgba)) => self.renderer.set_picture(
                gpu,
                Some(Pixels {
                    size: (w, h),
                    rgba: &rgba,
                }),
            ),
            Err(e) => {
                eprintln!("standard renderer: {e}");
                self.problems.push(e);
                self.renderer.set_picture(gpu, None)
            }
        }
    }
}

impl StandardPart for SkyPart {
    fn name(&self) -> &str {
        "sky"
    }

    fn problems(&self) -> &[String] {
        &self.problems
    }

    fn sky(&self, ctx: &StepContext<'_>) -> Option<SceneSky> {
        Some(SceneSky {
            scene: scene_of(sky_of(ctx.snapshot)?, ctx.fog().as_ref(), true),
            picture: self.renderer.picture().cloned(),
        })
    }

    fn draw(&mut self, step: Step, ctx: &mut StepContext<'_>) -> GraphicsResult<()> {
        let Some(sky) = sky_of(ctx.snapshot) else {
            return Ok(());
        };
        match step {
            Step::Prepare => self.read(ctx.gpu, &sky.picture),
            Step::AfterSolid | Step::Reflections if ctx.target.depth.is_some() => {
                let scene = scene_of(sky, ctx.fog().as_ref(), ctx.realistic().is_some());
                let commands = self.renderer.draw(
                    ctx.gpu,
                    ctx.target,
                    ctx.view.view_projection,
                    ctx.view.eye,
                    &scene,
                )?;
                ctx.submit(commands);
                ctx.count(1, 0);
                Ok(())
            }
            _ => Ok(()),
        }
    }
}

/// How wide the part of the world is that the roof map shows, how high above
/// the camera it begins and how far below it ends.
const ROOF: [f32; 3] = [30.0, 60.0, 60.0];
const ROOF_PIXELS: u32 = 512;

/// Draws the rain, snow and dust of the [`SkyFrame`].
pub(super) struct WeatherPart {
    renderer: FallingRenderer,
    roof: Option<RoofMap>,
    /// Whether the roof map is used this frame.
    used: bool,
}

impl WeatherPart {
    pub fn new(gpu: &Gpu) -> GraphicsResult<Self> {
        Ok(Self {
            renderer: FallingRenderer::new(gpu)?,
            roof: None,
            used: false,
        })
    }
}

/// What falls, with how much light there is for it.
fn falling(sky: &SkyNow, view: &SceneView) -> Vec<Falling> {
    let Some(weather) = &sky.weather else {
        return Vec::new();
    };
    let light = sky
        .light
        .map_or([0.0; 3], |l| l.color.map(|c| c * l.intensity * 0.5));
    let lit = |c: [f32; 4]| {
        let rgb = |i: usize| c[i] * (view.ambient[i] * 1.4 + light[i]).min(1.6);
        [rgb(0), rgb(1), rgb(2), c[3]]
    };
    [
        (FallingKind::Rain, weather.rain, weather.rain_color),
        (FallingKind::Snow, weather.snow, weather.snow_color),
        (FallingKind::Dust, weather.dust, weather.dust_color),
    ]
    .into_iter()
    .filter(|(_, amount, _)| *amount > 0.0)
    .map(|(kind, amount, color)| Falling {
        kind,
        amount,
        color: lit(color),
        wind: sky.wind,
        time: sky.time,
    })
    .collect()
}

impl StandardPart for WeatherPart {
    fn name(&self) -> &str {
        "weather"
    }

    fn shadow_maps(&self) -> Vec<ShadowMap> {
        let roof = self.roof.iter().filter(|_| self.used);
        roof.map(|r| ShadowMap {
            light: 0,
            view_projection: r.view_projection,
            depth: r.depth.clone(),
            front: true,
        })
        .collect()
    }

    fn draw(&mut self, step: Step, ctx: &mut StepContext<'_>) -> GraphicsResult<()> {
        let Some(SkyFrame(sky)) = ctx.snapshot.get::<SkyFrame>() else {
            self.used = false;
            return Ok(());
        };
        match step {
            Step::Prepare => {
                let wet = |w: &quasar_systems::sky::WeatherKind| w.rain > 0.0 || w.snow > 0.0;
                self.used = sky.roofs && sky.weather.as_ref().is_some_and(wet);
                if !self.used {
                    self.roof = None;
                    return Ok(());
                }
                let [width, above, below] = ROOF;
                // In whole pixels, so that the edges of roofs stay put.
                let pixel = width / ROOF_PIXELS as f32;
                let at = (ctx.view.eye / pixel).round() * pixel;
                let half = width / 2.0;
                let projection = orthographic(-half, half, -half, half, 0.0, above + below);
                let view = look_to(at + Vec3::Y * above, Vec3::NEG_Y, Vec3::Z);
                let depth = match self.roof.take() {
                    Some(roof) => roof.depth,
                    None => roof_texture(ctx.gpu)?,
                };
                self.roof = Some(RoofMap {
                    depth,
                    view_projection: projection * view,
                });
                Ok(())
            }
            Step::AfterSeeThrough if ctx.target.depth.is_some() => {
                let facing = Facing::new(ctx.view.view_projection);
                for mut falling in falling(sky, ctx.view) {
                    let [r, g, b, a] = falling.color;
                    let [r, g, b] = ctx.light([r, g, b]);
                    falling.color = [r, g, b, a];
                    let commands = self.renderer.draw(
                        ctx.gpu,
                        ctx.target,
                        ctx.view.view_projection,
                        ctx.view.eye,
                        [facing.right, facing.up],
                        &falling,
                        self.roof.as_ref(),
                    )?;
                    ctx.submit(commands);
                    ctx.count(1, 0);
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }
}

fn roof_texture(gpu: &Gpu) -> GraphicsResult<TextureView> {
    let texture = quasar_frame::texture_2d(
        &gpu.device,
        "roofs",
        ROOF_PIXELS,
        ROOF_PIXELS,
        TextureFormat::Depth32Float,
        TextureUsages::TEXTURE_BINDING | TextureUsages::RENDER_ATTACHMENT,
    )?;
    Ok(texture.create_view(&Default::default()))
}
