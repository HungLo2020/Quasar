//! The part `looks`: fog, bloom and colors, from the [`Look`]s in the scene.
//!
//! What the camera sees is one [`SceneLook`], mixed from the look for the
//! whole scene and those of the areas it is in. The fog in it is drawn by
//! every part as it draws its things ([`StepContext::fog`]). The rest needs
//! an HDR target, which the frame gets only while it is needed.

use super::{SceneView, StandardPart, Step, StepContext};
use quasar_components::{
    EdgeSmoothing, GlobalTransform, InLevel, Lighting3d, Look, LookQuality, MeshDetail, Origins,
    RenderScale, ShadowQuality, ToneCurve, ViewedLevel,
};
use quasar_ecs::prelude::*;
use quasar_frame::{Gpu, GraphicsResult, RenderTarget, TargetInfo};
use quasar_math::{Affine3A, Vec3};
use quasar_render_3d::{
    BloomSettings, ColorGrade, EdgeSettings, Fog, GodRaySource, GodRays, HeightFog, Light,
    OutputEncoding, PostChain, PostSettings, SceneLook, SceneTarget, ScreenEffects, Tonemap,
    VignetteSettings,
};
use quasar_render_graph::RenderSnapshot;
use quasar_render_graph::runtime::Extracted;

/// The looks of this frame (in the extracted snapshot), the one that
/// covers the others last.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LookFrame {
    pub looks: Vec<(Look, Affine3A)>,
    pub quality: LookQuality,
    pub edges: EdgeSmoothing,
    pub scale: RenderScale,
    pub shadows: ShadowQuality,
    pub detail: MeshDetail,
}

/// The graphics options that a game set.
type GraphicsOptions<'w> = (
    Option<Res<'w, LookQuality>>,
    Option<Res<'w, EdgeSmoothing>>,
    Option<Res<'w, RenderScale>>,
    Option<Res<'w, ShadowQuality>>,
    Option<Res<'w, MeshDetail>>,
);

/// `Extract`: copies the looks into a [`LookFrame`].
pub fn extract_looks(
    mut out: ResMut<Extracted>,
    (quality, edges, scale, shadows, detail): GraphicsOptions,
    viewed: Option<Res<ViewedLevel>>,
    origins: Option<Res<Origins>>,
    looks: Query<(Entity, &Look, &GlobalTransform, &InLevel)>,
) {
    let viewed = viewed.map_or_else(ViewedLevel::default, |v| *v);
    // Ground fog lies at a height in the world.
    let up = origins.map_or(0.0, |o| o.of(viewed.level()).y);
    let shown = looks.iter().filter(|(.., level)| viewed.shows(Some(level)));
    let mut all: Vec<_> = shown.map(|(e, look, at, _)| (e, look, at)).collect();
    let set = quality.is_some()
        || edges.is_some()
        || scale.is_some()
        || shadows.is_some()
        || detail.is_some();
    if all.is_empty() && !set {
        return;
    }
    // Areas cover the look for everywhere; among equals the first counts.
    let everywhere = |look: &Look| look.area == [0.0; 3];
    all.sort_by_key(|(e, look, _)| (!everywhere(look), look.priority, std::cmp::Reverse(*e)));
    out.insert(LookFrame {
        looks: all
            .into_iter()
            .map(|(_, look, g)| {
                let mut look = *look;
                look.fog.ground_height = (f64::from(look.fog.ground_height) - up) as f32;
                (look, g.0)
            })
            .collect(),
        quality: quality.map_or_else(LookQuality::default, |q| *q),
        edges: edges.map_or_else(EdgeSmoothing::default, |e| *e),
        scale: scale.map_or_else(RenderScale::default, |s| *s),
        shadows: shadows.map_or_else(ShadowQuality::default, |s| *s),
        detail: detail.map_or_else(MeshDetail::default, |d| *d),
    });
}

/// The look that changes nothing.
fn nothing() -> SceneLook {
    SceneLook {
        ambient: [1.0; 3],
        tonemap: Tonemap::None,
        bloom: BloomSettings {
            intensity: 0.0,
            ..Default::default()
        },
        ..Default::default()
    }
}

fn tonemap(tone: ToneCurve) -> Tonemap {
    match tone {
        ToneCurve::None => Tonemap::None,
        ToneCurve::Natural => Tonemap::Neutral,
        ToneCurve::Soft => Tonemap::Reinhard,
        ToneCurve::Film => Tonemap::Aces,
    }
}

/// A look in the renderer's terms, with every number made a sensible one.
/// Its `ambient` is a factor.
fn scene_look(look: &Look, quality: LookQuality) -> SceneLook {
    let least = |v: f32, least: f32| if v.is_finite() { v.max(least) } else { least };
    let rgb = |c: [f32; 3]| c.map(|v| least(v, 0.0));
    let fog = &look.fog;
    let height = (fog.ground > 0.0).then(|| HeightFog {
        base: least(fog.ground_height, f32::MIN),
        density: least(fog.ground, 0.0),
        falloff: least(fog.ground_falloff, 0.0),
    });
    let distance = fog.end > 0.0;
    let start = least(fog.start, 0.0);
    let bloom = quality != LookQuality::Low;
    let reach = if quality == LookQuality::Medium { 4 } else { 8 };
    SceneLook {
        ambient: rgb(look.ambient),
        fog: (distance || height.is_some()).then(|| Fog {
            sunward: None,
            color: rgb(fog.color),
            start,
            end: if distance {
                least(fog.end, start + 0.01)
            } else {
                f32::INFINITY
            },
            height,
            scattering: least(fog.glow, 0.0),
            shafts: 0,
        }),
        exposure: least(look.exposure, 0.0),
        tonemap: tonemap(look.tone),
        bloom: BloomSettings {
            enabled: true,
            threshold: least(look.bloom_from, 0.0),
            intensity: if bloom { least(look.bloom, 0.0) } else { 0.0 },
            levels: look.bloom_reach.clamp(1, reach),
            ..Default::default()
        },
        grade: ColorGrade {
            saturation: least(look.saturation, 0.0),
            contrast: least(look.contrast, 0.0),
            gain: rgb(look.tint),
            lift: [0.0; 3],
        },
        vignette: VignetteSettings {
            strength: least(look.vignette, 0.0).min(1.0),
            ..Default::default()
        },
        god_rays: (look.sun_rays > 0.0 && quality == LookQuality::High).then(|| GodRays {
            intensity: least(look.sun_rays, 0.0),
            ..Default::default()
        }),
        edges: (look.outline > 0.0 && quality != LookQuality::Low).then(|| EdgeSettings {
            width: least(look.outline, 1.0).min(4.0),
            color: look.outline_color.map(|v| least(v, 0.0).min(1.0)),
            ..Default::default()
        }),
        ..nothing()
    }
}

/// How much of an area's look shows at `eye`, from 0 to 1.
fn weight(look: &Look, place: &Affine3A, eye: Vec3) -> f32 {
    if look.area == [0.0; 3] {
        return 1.0;
    }
    let (scale, turn, at) = place.to_scale_rotation_translation();
    let half = (Vec3::from_array(look.area) * scale).abs() / 2.0;
    let inside = turn.inverse() * (eye - at);
    let away = (inside.abs() - half).max(Vec3::ZERO).length();
    if away <= 0.0 {
        1.0
    } else if look.blend > 0.0 {
        let t = (1.0 - away / look.blend).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    } else {
        0.0
    }
}

/// What the scene looks like from `eye`, or `None` when nothing changes.
pub(super) fn look_at(snapshot: &RenderSnapshot<'_>, eye: Vec3) -> Option<SceneLook> {
    // A sky's haze is below all looks. One for the whole scene without a fog
    // of its own leaves it.
    let haze = super::backdrop(snapshot).and_then(|sky| sky.haze);
    let mut mixed = haze.map(|fog| SceneLook {
        fog: Some(fog),
        ..nothing()
    });
    let looks = snapshot.get::<LookFrame>();
    let quality = looks.map_or_else(LookQuality::default, |f| f.quality);
    for (look, place) in looks.map_or(&[][..], |f| &f.looks) {
        let part = weight(look, place, eye);
        if part > 0.0 {
            let everywhere = look.area == [0.0; 3];
            let mut look = scene_look(look, quality);
            if everywhere && look.fog.is_none() {
                look.fog = haze;
            }
            mixed = Some(mixed.unwrap_or_else(nothing).lerp(&look, part));
        }
    }
    // Under water one sees nothing else.
    #[cfg(feature = "water")]
    let light = super::backdrop(snapshot).map_or([0.8; 3], |sky| {
        let sun = sky.light * 0.6;
        sky.ambient.map(|c| c + sun)
    });
    #[cfg(feature = "water")]
    if let Some(fog) = super::water::fog_at(snapshot, eye, light) {
        mixed.get_or_insert_with(nothing).fog = Some(fog);
    }
    mixed
}

/// Applies what a look does to the camera: the ambient light, and the
/// background when it is in fog. A sky takes care of its own.
pub(super) fn applied(look: Option<SceneLook>, mut view: SceneView, sky: bool) -> SceneView {
    let Some(look) = look else {
        return view;
    };
    for (ambient, factor) in view.ambient.iter_mut().zip(look.ambient) {
        *ambient *= factor;
    }
    if let Some(fog) = look.fog.filter(|f| f.end.is_finite() && !sky) {
        // Nothing is further away than the background. It clears up slowly
        // while the camera leaves an area of fog.
        let hidden = (1000.0 / fog.end).clamp(0.0, 1.0);
        for (clear, fog) in view.clear.iter_mut().zip(fog.color) {
            *clear += (fog - *clear) * hidden;
        }
    }
    view
}

impl StepContext<'_> {
    /// How the scene looks from the camera, or `None` without any [`Look`].
    /// Its sun is not used: the scene's lights are in `lights`.
    pub fn look(&self) -> Option<SceneLook> {
        look_at(self.snapshot, self.view.eye)
    }

    /// The fog that things are drawn in. A part that draws with its own
    /// shaders has to add it to them.
    pub fn fog(&self) -> Option<Fog> {
        self.look()?.fog
    }
}

/// Whether the edges in the finished picture are smoothed.
fn smooths(snapshot: &RenderSnapshot<'_>) -> bool {
    let edges = snapshot.get::<LookFrame>().map(|f| f.edges);
    match edges.unwrap_or_default() {
        EdgeSmoothing::Auto => super::lighting_of(snapshot).is_some(),
        EdgeSmoothing::On => true,
        EdgeSmoothing::Off => false,
        // It has done it before this, if it could.
        EdgeSmoothing::Temporal => !super::frames::wanted(snapshot),
    }
}

/// The settings of the pass that finishes the picture, or `None` when they
/// would change nothing.
fn post(look: &SceneLook, lighting: Option<&Lighting3d>, smooth: bool) -> Option<PostSettings> {
    let mut post = look.post_settings();
    post.smooth_edges = smooth;
    if let Some(lighting) = lighting {
        // What was drawn is light, and a screen wants colors.
        if post.tonemap == Tonemap::None {
            post.tonemap = tonemap(lighting.tone);
        }
        post.output = OutputEncoding::Srgb;
        post.bloom.enabled = post.bloom.intensity > 0.0;
        return Some(post);
    }
    // The frame stays as it was drawn.
    post.output = OutputEncoding::Linear;
    let same = !smooth
        && post.exposure == 1.0
        && post.tonemap == Tonemap::None
        && post.bloom.intensity <= 0.0
        && post.vignette.strength <= 0.0
        && post.grade == ColorGrade::default()
        && look.god_rays.is_none()
        && look.edges.is_none();
    post.bloom.enabled = post.bloom.intensity > 0.0;
    (!same).then_some(post)
}

/// The settings of the pass that finishes a picture that a camera at `eye`
/// draws. There is always one, since it isn't drawn where it is shown.
pub(super) fn finish_of(snapshot: &RenderSnapshot<'_>, eye: Vec3) -> PostSettings {
    let look = look_at(snapshot, eye).unwrap_or_else(nothing);
    let edges = snapshot.get::<LookFrame>().map(|f| f.edges);
    // Its frames are not added up.
    let smooth = edges == Some(EdgeSmoothing::Temporal) || smooths(snapshot);
    post(&look, super::lighting_of(snapshot), smooth).unwrap_or_else(|| PostSettings {
        output: OutputEncoding::Linear,
        ..nothing().post_settings()
    })
}

/// Draws the frame in HDR and finishes the picture.
#[derive(Default)]
pub(super) struct Looks {
    scene: Option<SceneTarget>,
    chain: Option<PostChain>,
    effects: Option<ScreenEffects>,
    /// Whether this frame is drawn into `scene`.
    used: bool,
}

impl StandardPart for Looks {
    fn name(&self) -> &str {
        "looks"
    }

    fn scene_target(
        &mut self,
        gpu: &Gpu,
        snapshot: &RenderSnapshot<'_>,
        output: &TargetInfo,
    ) -> GraphicsResult<Option<RenderTarget>> {
        let lighting = super::lighting_of(snapshot);
        let look = look_at(snapshot, super::eye_of(snapshot));
        self.used = lighting.is_some()
            || smooths(snapshot)
            || look.is_some_and(|l| post(&l, None, false).is_some());
        if !self.used {
            self.scene = None;
            return Ok(None);
        }
        let (width, height) = output.size();
        let scene = match self.scene.take() {
            Some(mut scene) => {
                scene.resize(gpu, width, height)?;
                scene
            }
            None => SceneTarget::new(gpu, width, height)?,
        };
        Ok(Some(self.scene.insert(scene).target().clone()))
    }

    fn draw(&mut self, step: Step, ctx: &mut StepContext<'_>) -> GraphicsResult<()> {
        let (Step::AfterSolid | Step::Post, true) = (step, self.used && !ctx.is_picture()) else {
            return Ok(());
        };
        let Some(scene) = &self.scene else {
            return Ok(());
        };
        let look = ctx.look().unwrap_or_else(nothing);
        if step == Step::AfterSolid {
            if look.edges.is_none() && look.god_rays.is_none() {
                return Ok(());
            }
            let effects = match &mut self.effects {
                Some(effects) => effects,
                None => self.effects.insert(ScreenEffects::new(ctx.gpu)?),
            };
            let camera = ctx.view.lit_camera();
            if let Some(edges) = &look.edges {
                let [r, g, b, a] = edges.color;
                let [r, g, b] = ctx.light([r, g, b]);
                let edges = EdgeSettings {
                    color: [r, g, b, a],
                    ..*edges
                };
                ctx.submit(effects.prepare_edges(ctx.gpu, ctx.target, camera, &edges)?);
            }
            let sun = ctx.lights.iter().find_map(|l| match l {
                Light::Directional {
                    direction,
                    color,
                    intensity,
                } => Some((*direction, *color, *intensity)),
                _ => None,
            });
            if let (Some(rays), Some((direction, color, intensity))) = (look.god_rays, sun) {
                let rays = GodRays {
                    source: GodRaySource::Direction(direction),
                    color: ctx.light(color),
                    intensity: rays.intensity * intensity,
                    ..rays
                };
                ctx.submit(effects.prepare_god_rays(ctx.gpu, ctx.target, camera, &rays)?);
            }
            return Ok(());
        }
        let Some(settings) = post(&look, ctx.realistic(), smooths(ctx.snapshot)) else {
            return Ok(());
        };
        let chain = match &mut self.chain {
            Some(chain) => chain,
            None => self.chain.insert(PostChain::new(ctx.gpu)?),
        };
        let (picture, size) = (scene.color_view(), scene.size());
        let mut encoder = ctx.gpu.encoder("looks");
        quasar_frame::validation_scope(ctx.gpu, || {
            let (gpu, output) = (ctx.gpu, ctx.output);
            chain.record_steps(
                gpu,
                &mut encoder,
                picture,
                size,
                output,
                &settings,
                ctx.steps,
            )
        })??;
        ctx.submit(encoder.finish());
        ctx.count(1, 0);
        Ok(())
    }

    fn release(&mut self, gpu: &Gpu) -> GraphicsResult<()> {
        self.scene = None;
        if let Some(chain) = &mut self.chain {
            chain.release(gpu)?;
        }
        if let Some(effects) = &mut self.effects {
            effects.release(gpu)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_look_changes_nothing() {
        for quality in [LookQuality::Low, LookQuality::Medium, LookQuality::High] {
            let look = scene_look(&Look::default(), quality);
            assert!(look.fog.is_none());
            assert_eq!(look.ambient, [1.0; 3]);
            assert!(post(&look, None, false).is_none());
        }
    }

    #[test]
    fn odd_numbers_still_make_valid_settings() {
        let look = Look {
            exposure: -1.0,
            bloom: f32::INFINITY,
            bloom_from: f32::NAN,
            bloom_reach: 99,
            saturation: -3.0,
            tint: [f32::NAN; 3],
            vignette: 7.0,
            fog: quasar_components::Fog {
                start: 50.0,
                end: 10.0,
                ground: 0.1,
                ground_height: f32::NAN,
                ..Default::default()
            },
            ..Default::default()
        };
        let look = scene_look(&look, LookQuality::High);
        let settings = post(&look, None, false).unwrap();
        assert!(settings.validate().is_ok(), "{settings:?}");
        let fog = look.fog.unwrap();
        assert!(fog.end > fog.start);
    }

    #[test]
    fn quality_leaves_out_what_costs_most() {
        let look = Look {
            bloom: 0.5,
            sun_rays: 1.0,
            outline: 2.0,
            saturation: 0.5,
            ..Default::default()
        };
        let low = scene_look(&look, LookQuality::Low);
        assert!(low.bloom.intensity == 0.0 && low.god_rays.is_none() && low.edges.is_none());
        assert_eq!(low.grade.saturation, 0.5);
        let medium = scene_look(&look, LookQuality::Medium);
        assert!(medium.bloom.intensity > 0.0 && medium.god_rays.is_none());
        assert!(scene_look(&look, LookQuality::High).god_rays.is_some());
    }

    #[test]
    fn areas_blend_as_the_camera_comes_near() {
        let look = Look {
            area: [4.0, 2.0, 2.0],
            blend: 2.0,
            ..Default::default()
        };
        // Turned a quarter: long along Y.
        let place = Affine3A::from_scale_rotation_translation(
            Vec3::ONE,
            quasar_math::Quat::from_rotation_z(std::f32::consts::FRAC_PI_2),
            Vec3::new(10.0, 0.0, 0.0),
        );
        let at = |x: f32, y: f32| weight(&look, &place, Vec3::new(x, y, 0.0));
        assert_eq!(at(10.0, 1.9), 1.0);
        assert_eq!(at(10.9, 0.0), 1.0);
        assert!((at(12.0, 0.0) - 0.5).abs() < 1e-3);
        assert_eq!(at(13.1, 0.0), 0.0);
    }
}
