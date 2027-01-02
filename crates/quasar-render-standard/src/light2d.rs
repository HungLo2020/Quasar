//! The part `lights 2d`: darkness and light in 2D scenes with
//! [`Lighting2d`].
//!
//! It copies the components, the tile map and what glows into what
//! [`quasar_render_2d::lights`] takes, which does the rest. In [`Step::Post`],
//! before the looks, the scene is multiplied with the light. Without a
//! [`Lighting2d`] it does nothing at all.
use super::facing::Facing;
use super::particles::ParticleFrame;
use super::pictures::{Image, Pictures};
use super::{
    LIGHTS_2D_ORDER, StandardFrame, StandardPart, StandardParts, Step, StepContext, TileMapFrame,
    TileMapItem,
};
use quasar_assets::AssetFiles;
use quasar_components::{
    BlocksLight, DrawnTransforms, GlobalTransform, InLevel, Light2d, LightWalls, Lighting2d,
    MotionSystems, OutOfSight, Sprite, ViewedLevel,
};
use quasar_ecs::prelude::*;
use quasar_frame::{Gpu, GraphicsResult};
use quasar_math::{Affine2, Affine3A, Mat2, Mat4, Vec2, Vec3};
use quasar_render_2d::lights::{
    Glow, GlowCorner, Lamp, LampWalls, LightScene, LightSettings, Lights2D, flicker,
};
use quasar_render_graph::runtime::Extracted;
use quasar_runtime::{App, Extract, FrameTime};
use quasar_tilemap::GridLight;

/// The lights of a 2D scene (in the extracted snapshot). It is there only
/// when the scene has [`Lighting2d`].
#[derive(Clone, Debug, PartialEq)]
pub struct Light2dFrame {
    pub settings: LightSettings,
    /// See [`Lighting2d::underground`].
    pub underground: f32,
    /// As bright as they are right now.
    pub lamps: Vec<Lamp>,
    /// What throws shadows. See [`LightScene::blockers`].
    pub blockers: Vec<Affine2>,
}

fn settings_of(lighting: &Lighting2d) -> LightSettings {
    LightSettings {
        ambient: lighting.ambient,
        daylight: lighting.daylight,
        reach: lighting.reach,
        wall_depth: lighting.wall_depth,
        pixel: lighting.pixel,
        brightest: lighting.brightest,
        levels: lighting.levels,
    }
}

fn lamp_of(light: &Light2d, place: &Affine3A, seconds: f32, seed: u32) -> Lamp {
    let bright = flicker(seconds, light.flicker, light.flicker_speed, seed);
    let bright = light.intensity.max(0.0) * bright;
    let toward = place.transform_vector3(Vec3::X);
    Lamp {
        at: place.translation.into(),
        color: light.color.map(|c| c.max(0.0) * bright),
        range: light.range,
        walls: match light.walls {
            LightWalls::Around => LampWalls::Around,
            LightWalls::Shadows => LampWalls::Shadows,
            LightWalls::Through => LampWalls::Through,
        },
        softness: light.softness,
        angle: light.angle,
        toward: toward.y.atan2(toward.x),
    }
}

fn flat(place: &Affine3A) -> Affine2 {
    Affine2 {
        matrix2: Mat2::from_cols(
            place.matrix3.x_axis.truncate(),
            place.matrix3.y_axis.truncate(),
        ),
        translation: Vec3::from(place.translation).truncate(),
    }
}

/// Draws the light of 2D scenes.
pub(super) fn install(app: &mut App, parts: &StandardParts, files: &AssetFiles) {
    app.add_systems(Extract, extract_lights_2d.after(MotionSystems));
    let files = files.clone();
    parts.add(LIGHTS_2D_ORDER, "lights 2d", move |gpu| {
        Ok(Box::new(Lights2d {
            lights: Lights2D::new(gpu)?,
            tiles: GridLight::default(),
            pictures: Pictures::new(files.clone()),
        }))
    });
}

/// `Extract`: copies the 2D lights into a [`Light2dFrame`].
#[allow(clippy::type_complexity)]
pub fn extract_lights_2d(
    mut out: ResMut<Extracted>,
    drawn: Option<Res<DrawnTransforms>>,
    time: Option<Res<FrameTime>>,
    viewed: Option<Res<ViewedLevel>>,
    settings: Query<(Entity, &Lighting2d, Option<&InLevel>)>,
    lights: Query<(Entity, &Light2d, &GlobalTransform, &InLevel), Without<OutOfSight>>,
    blockers: Query<
        (
            Entity,
            &BlocksLight,
            &GlobalTransform,
            Option<&Sprite>,
            &InLevel,
        ),
        Without<OutOfSight>,
    >,
) {
    let viewed = viewed.map_or_else(ViewedLevel::default, |v| *v);
    // One without a place is for all levels that have none of their own.
    let settings = settings.iter().filter(|(.., level)| viewed.shows(*level));
    let first = settings.min_by_key(|(e, _, level)| (level.is_none(), *e));
    let Some((_, settings, _)) = first else {
        return;
    };
    let seconds = time.map_or(0.0, |t| t.elapsed.as_secs_f32());
    let at = |e: Entity, g: &GlobalTransform| drawn.as_ref().map_or(*g, |d| d.get(e, g)).0;
    let lights = lights
        .iter()
        .filter(|(.., level)| viewed.shows(Some(level)));
    let mut lights: Vec<_> = lights.collect();
    lights.sort_unstable_by_key(|(e, ..)| *e);
    out.insert(Light2dFrame {
        settings: settings_of(settings),
        underground: settings.underground,
        lamps: lights
            .into_iter()
            .map(|(e, light, g, _)| lamp_of(light, &at(e, g), seconds, e.to_bits() as u32))
            .collect(),
        blockers: blockers
            .iter()
            .filter(|(.., level)| viewed.shows(Some(level)))
            .map(|(e, blocks, g, sprite, _)| {
                let size = match (blocks.size, sprite) {
                    ([0.0, 0.0], Some(sprite)) => sprite.size,
                    (size, _) => size,
                };
                flat(&at(e, g)) * Affine2::from_scale(Vec2::from_array(size))
            })
            .collect(),
    });
}

/// Draws a [`Light2dFrame`].
struct Lights2d {
    lights: Lights2D,
    tiles: GridLight,
    pictures: Pictures,
}

type Shape = (Vec<quasar_render_3d::Vertex>, Vec<u32>);

/// The triangles of a shape; `bright` says how bright each of its corners is.
fn glow(
    picture: Option<&Image>,
    smooth: bool,
    (vertices, indices): &Shape,
    bright: impl Fn(usize) -> f32,
) -> Glow {
    let corner = |&i: &u32| {
        let v = &vertices[i as usize];
        GlowCorner {
            at: v.position.into(),
            uv: v.uv,
            bright: bright(i as usize),
        }
    };
    Glow {
        picture: picture.map(|p| p.view.clone()),
        smooth,
        corners: indices.iter().map(corner).collect(),
    }
}

impl Lights2d {
    /// The shapes of what can be seen in the dark.
    fn glows(&mut self, ctx: &StepContext<'_>) -> Vec<Glow> {
        let mut glows = Vec::new();
        self.pictures.problems.sweep();
        self.pictures.cameras = ctx.camera_pictures().shown();
        let sprites = ctx.snapshot.get::<StandardFrame>();
        for item in sprites.map_or(&[][..], |f| &f.sprites) {
            let sprite = &item.sprite;
            let bright = sprite.glow.clamp(0.0, 1.0) * sprite.tint[3];
            if bright <= 0.0 || !item.world.is_finite() {
                continue;
            }
            if !item.picture.is_empty() {
                self.pictures.need(ctx.gpu, &item.picture, sprite.smooth);
            }
            let picture = self.pictures.get(&item.picture, sprite.smooth);
            let size = picture.map_or((1, 1), |p| p.size);
            let shape = super::sprites::squares(std::iter::once(item), size);
            glows.push(glow(picture, sprite.smooth, &shape, |_| bright));
        }
        let Some(particles) = ctx.snapshot.get::<ParticleFrame>() else {
            return glows;
        };
        let facing = Facing::new(ctx.view.view_projection);
        for item in particles.0.iter().filter(|p| p.effect.glow) {
            let picture = &item.effect.image;
            if !picture.is_empty() {
                self.pictures.need(ctx.gpu, picture, true);
            }
            let picture = self.pictures.get(picture, true);
            let (vertices, colors, indices) =
                super::particles::squares(item, &facing, ctx.view.eye, ctx.view.forward);
            let shape = (vertices, indices);
            glows.push(glow(picture, true, &shape, |i| colors[i][3].min(1.0)));
        }
        glows
    }

    fn light(&mut self, frame: &Light2dFrame, ctx: &mut StepContext<'_>) -> GraphicsResult<()> {
        let glows = self.glows(ctx);
        let to_clip = ctx.view.view_projection;
        let map = ctx.snapshot.get::<TileMapFrame>().and_then(map_of);
        let tiles = map.and_then(|(item, into)| {
            // The deepest row that daylight falls on.
            let under = into.transform_point3(Vec3::new(0.0, frame.underground, 0.0));
            let deepest = under.y.ceil().clamp(-1e9, 1e9) as i32;
            self.tiles.see(&item.grid, to_clip, into, deepest)
        });
        let scene = LightScene {
            settings: frame.settings,
            lamps: &frame.lamps,
            blockers: &frame.blockers,
            tiles,
            glows: &glows,
        };
        let mut encoder = ctx.gpu.encoder("2D light");
        let draws = self
            .lights
            .draw(ctx.gpu, &mut encoder, ctx.target, to_clip, scene)?;
        ctx.submit(encoder.finish());
        ctx.count(draws as u64, 0);
        Ok(())
    }
}

/// The map that stops light, and the way from the world into its tiles: the
/// first one with solid tiles, or the first one.
fn map_of(maps: &TileMapFrame) -> Option<(&TileMapItem, Affine3A)> {
    let solid = |item: &&TileMapItem| item.grid.has_solid();
    let item = maps.0.iter().find(solid).or(maps.0.first())?;
    let [wide, high] = item.grid.tile_size();
    let tile = item.map.tile_size;
    let scale = Vec3::new(tile, -tile * high as f32 / wide as f32, 1.0);
    let place = item.world * Mat4::from_scale(scale);
    let into = Affine3A::from_mat4(place.inverse());
    (place.is_finite() && into.is_finite()).then_some((item, into))
}

impl StandardPart for Lights2d {
    fn name(&self) -> &str {
        "lights 2d"
    }

    fn problems(&self) -> &[String] {
        &self.pictures.problems
    }

    fn draw(&mut self, step: Step, ctx: &mut StepContext<'_>) -> GraphicsResult<()> {
        if step == Step::Post
            && let Some(frame) = ctx.snapshot.get::<Light2dFrame>()
        {
            self.light(frame, ctx)?;
        }
        Ok(())
    }

    fn release(&mut self, _gpu: &Gpu) -> GraphicsResult<()> {
        self.pictures.clear();
        self.lights.release_targets();
        self.tiles = GridLight::default();
        Ok(())
    }
}
