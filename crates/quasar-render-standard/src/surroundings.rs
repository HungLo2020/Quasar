//! What is all around a scene with `Lighting3d`: it lights things softly and
//! mirrors in them.
use super::SceneSky;
use quasar_components::Lighting3d;
use quasar_frame::{Gpu, GraphicsResult};
use quasar_render_3d::{IndirectLight, SkyLight, SkyScene, SurroundingsRenderer, chosen_light};
use vulkanic_gal::{CommandBuffer, TextureView};

/// How bright the ground is, next to the horizon.
const GROUND: f32 = 0.4;
/// A sky that changes all the time is made again once in so many frames.
const PATIENCE: u64 = 8;

/// What the pictures were made of.
#[derive(PartialEq)]
struct Made {
    scene: Option<(SkyScene, Option<TextureView>)>,
    ambient: [f32; 3],
}

/// The pictures of the surroundings, kept while they stay the same.
#[derive(Default)]
pub(super) struct Around {
    renderer: Option<SurroundingsRenderer>,
    made: Option<(Made, u64)>,
}

/// Whether two amounts of light are so different that one sees it at once.
fn jumps(a: [f32; 3], b: [f32; 3]) -> bool {
    a.iter().zip(b).any(|(a, b)| (a - b).abs() > 0.02 + a * 0.1)
}

impl Around {
    pub fn renderer(&self) -> Option<&SurroundingsRenderer> {
        self.renderer.as_ref()
    }

    /// The light from all around in this frame, and the work that makes it.
    /// `ambient` is how it looks on a screen; `shade` asks solid things for
    /// what ambient occlusion needs, and `rooms` is for how many pictures of
    /// rooms there has to be space.
    #[allow(clippy::too_many_arguments)]
    pub fn update(
        &mut self,
        gpu: &Gpu,
        lighting: Option<&Lighting3d>,
        sky: Option<SceneSky>,
        ambient: [f32; 3],
        shade: bool,
        rooms: u32,
        frame: u64,
    ) -> GraphicsResult<(Option<IndirectLight>, Option<CommandBuffer>)> {
        let Some(lighting) = lighting else {
            *self = Self::default();
            return Ok((None, None));
        };
        if self.renderer.as_ref().is_none_or(|r| r.rooms() < rooms) {
            self.renderer = Some(SurroundingsRenderer::new(gpu, rooms)?);
            self.made = None;
        }
        let renderer = self.renderer.as_ref().expect("just made");
        let now = Made {
            scene: sky.map(|s| (s.scene, s.picture)),
            ambient: chosen_light(ambient),
        };
        let due = match &self.made {
            None => true,
            Some((old, _)) if *old == now => false,
            Some((old, at)) => {
                old.scene.is_some() != now.scene.is_some()
                    || jumps(old.ambient, now.ambient)
                    || frame.wrapping_sub(*at) >= PATIENCE
            }
        };
        let mut work = None;
        if due {
            let light = match &now.scene {
                Some((scene, picture)) => SkyLight::Sky {
                    scene,
                    picture: picture.as_ref(),
                    ambient: now.ambient,
                    ground: GROUND,
                },
                None => SkyLight::Plain {
                    ambient: now.ambient,
                },
            };
            work = Some(renderer.sky(gpu, light));
            self.made = Some((now, frame));
        }
        let least = |v: f32| if v.is_finite() { v.max(0.0) } else { 1.0 };
        let light = IndirectLight {
            surroundings: renderer.surroundings().clone(),
            sky: least(lighting.sky_light),
            reflections: least(lighting.reflections),
            bounced: None,
            rooms: Vec::new(),
            screen: None,
            ambient_alpha: shade,
        };
        Ok((Some(light), work))
    }
}
