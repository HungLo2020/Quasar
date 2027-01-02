//! The pictures that [`CameraPicture`] cameras draw.
use super::looks;
use super::pictures::Image;
use super::shadows::Shadows;
use super::steps::SceneView;
use super::{CameraItem, StandardFrame, scene_view};
use quasar_components::{CameraPicture, PictureRefresh};
use quasar_ecs::prelude::Entity;
use quasar_frame::{Gpu, GraphicsResult, RenderTarget};
use quasar_render_3d::{PostChain, SceneTarget};
use quasar_render_graph::RenderSnapshot;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};
use vulkanic_gal::{CommandBuffer, TextureFormat, TextureUsages, TextureView};

/// A camera that draws into a picture.
#[derive(Clone, Debug, PartialEq)]
pub struct PictureItem {
    pub entity: Entity,
    pub picture: CameraPicture,
    pub camera: CameraItem,
}

/// The pictures of all [`CameraPicture`]s by name, as they are now. Clones are
/// the same pictures. A game's own
/// [`RenderFeature`](quasar_render_graph::RenderFeature) gets them from
/// [`StandardFeature::camera_pictures`](super::StandardFeature::camera_pictures).
#[derive(Clone, Default)]
pub struct CameraPictures(Arc<Mutex<Shown>>);

pub(super) type Shown = Arc<BTreeMap<String, Image>>;

/// The name in `camera:name`.
pub(super) fn name_of(path: &str) -> Option<&str> {
    path.strip_prefix(CameraPicture::PREFIX)
}

/// What is wrong with a picture that no camera draws.
pub(super) fn missing(path: &str) -> String {
    format!("{path}: no CameraPicture has this name here")
}

impl CameraPictures {
    fn lock(&self) -> MutexGuard<'_, Shown> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(super) fn shown(&self) -> Shown {
        self.lock().clone()
    }

    /// The picture called `name`, in `Rgba8Unorm` and with its colors as they
    /// look on a screen. It is another view after its size changed
    /// or another camera took over the name.
    pub fn get(&self, name: &str) -> Option<TextureView> {
        self.lock().get(name).map(|image| image.view.clone())
    }
}

/// What is known of a picture besides its pixels.
struct Kept {
    entity: Entity,
    /// When it was last drawn, and its `times` then.
    drawn: Option<(f32, u32)>,
    /// Whether nothing was missing in it.
    is_whole: bool,
    /// Whether its camera is on.
    is_on: bool,
}

/// What pictures of one size are drawn on before they are finished.
struct Desk {
    scene: SceneTarget,
    chain: PostChain,
    is_used: bool,
}

/// Draws the pictures.
#[derive(Default)]
pub(super) struct Cameras {
    pub pictures: CameraPictures,
    kept: BTreeMap<String, Kept>,
    desks: Vec<Desk>,
    /// Theirs alone, because they look from elsewhere.
    pub shadows: Shadows,
    pub problems: Vec<String>,
}

/// A picture to draw in this frame.
pub(super) struct Shot {
    pub name: String,
    pub view: SceneView,
    pub target: RenderTarget,
    pub shadows: bool,
    pub without: Vec<String>,
    desk: usize,
}

fn picture(gpu: &Gpu, (width, height): (u32, u32)) -> GraphicsResult<Image> {
    let texture = quasar_frame::texture_2d(
        &gpu.device,
        "camera picture",
        width,
        height,
        TextureFormat::Rgba8Unorm,
        TextureUsages::RENDER_ATTACHMENT | TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_SRC,
    )?;
    Ok(Image::of(texture))
}

fn is_due(item: &PictureItem, kept: &Kept, time: f32) -> bool {
    if !item.camera.camera.active {
        return false;
    }
    let Some((last, times_then)) = kept.drawn.filter(|_| kept.is_whole) else {
        return true;
    };
    match item.picture.refresh {
        PictureRefresh::Always => true,
        // Half a frame early is nearer than half a frame late. The time starts
        // over now and then.
        PictureRefresh::Times { per_second } => {
            per_second > 0.0 && (time - last).abs() > 1.0 / per_second - 0.004
        }
        PictureRefresh::Asked { times } => times != times_then,
    }
}

impl Cameras {
    /// Makes the pictures of this frame, before anything shows them.
    pub fn start(&mut self, gpu: &Gpu, frame: Option<&StandardFrame>) -> GraphicsResult<()> {
        self.problems.clear();
        let items = frame.map_or(&[][..], |f| &f.pictures);
        if items.is_empty() {
            if !self.kept.is_empty() {
                *self = Self {
                    pictures: self.pictures.clone(),
                    ..Self::default()
                };
                *self.pictures.lock() = Shown::default();
            }
            return Ok(());
        }
        let most = gpu.device.limits().max_texture_dimension_2d;
        let old = self.pictures.shown();
        let mut kept = std::mem::take(&mut self.kept);
        let mut shown = BTreeMap::new();
        for item in items {
            let name = &item.picture.name;
            if shown.contains_key(name) {
                let what = format!("camera:{name}: two CameraPictures have this name");
                self.problems.push(what);
                continue;
            }
            let [width, height] = item.picture.pixels().map(|s| s.min(most));
            // What another camera drew is not this one's picture.
            let same = (kept.remove(name).filter(|k| k.entity == item.entity))
                .zip(old.get(name).filter(|i| i.size == (width, height)));
            let (mut now, image) = match same {
                Some((now, image)) => (now, image.clone()),
                None => {
                    let now = Kept {
                        entity: item.entity,
                        drawn: None,
                        is_whole: false,
                        is_on: true,
                    };
                    (now, picture(gpu, (width, height))?)
                }
            };
            now.is_on = item.camera.camera.active;
            shown.insert(name.clone(), image);
            self.kept.insert(name.clone(), now);
        }
        *self.pictures.lock() = Arc::new(shown);
        Ok(())
    }

    /// The pictures that are due now.
    pub fn shots(
        &mut self,
        gpu: &Gpu,
        snapshot: &RenderSnapshot<'_>,
        frame: Option<&StandardFrame>,
    ) -> GraphicsResult<Vec<Shot>> {
        let Some(frame) = frame.filter(|f| !f.pictures.is_empty()) else {
            return Ok(Vec::new());
        };
        self.desks.iter_mut().for_each(|d| d.is_used = false);
        let shown = self.pictures.shown();
        for item in &frame.pictures {
            let size = shown.get(&item.picture.name).map(|i| i.size);
            let fits = |d: &&mut Desk| Some(d.scene.size()) == size;
            if let Some(desk) = self.desks.iter_mut().find(fits) {
                desk.is_used = true;
            }
        }
        self.desks.retain(|d| d.is_used);
        let mut shots = Vec::new();
        for item in &frame.pictures {
            let name = &item.picture.name;
            let (Some(kept), Some(image)) = (self.kept.get(name), shown.get(name)) else {
                continue;
            };
            if kept.entity != item.entity || !is_due(item, kept, frame.time) {
                continue;
            }
            let (width, height) = image.size;
            let at = self.desks.iter().position(|d| d.scene.size() == image.size);
            let desk = match at {
                Some(at) => at,
                None => {
                    self.desks.push(Desk {
                        scene: SceneTarget::new(gpu, width, height)?,
                        chain: PostChain::new(gpu)?,
                        is_used: true,
                    });
                    self.desks.len() - 1
                }
            };
            shots.push(Shot {
                name: name.clone(),
                view: scene_view(snapshot, &item.camera, width as f32 / height as f32),
                target: self.desks[desk].scene.target().clone(),
                shadows: item.picture.shadows,
                without: item.picture.without.clone(),
                desk,
            });
        }
        Ok(shots)
    }

    /// Turns what was drawn for `shot` into its picture. `loading` is whether
    /// something that is in it was missing.
    pub fn finish(
        &mut self,
        gpu: &Gpu,
        snapshot: &RenderSnapshot<'_>,
        frame: &StandardFrame,
        shot: &Shot,
        loading: bool,
    ) -> GraphicsResult<Option<CommandBuffer>> {
        let shown = self.pictures.shown();
        let Some(image) = shown.get(&shot.name) else {
            return Ok(None);
        };
        let desk = &mut self.desks[shot.desk];
        let settings = looks::finish_of(snapshot, shot.view.eye);
        let target = RenderTarget::from_texture(&image.texture);
        let mut encoder = gpu.encoder("camera picture");
        let (scene, size) = (desk.scene.color_view(), desk.scene.size());
        quasar_frame::validation_scope(gpu, || {
            (desk.chain).record(gpu, &mut encoder, scene, size, &target, &settings)
        })??;
        let item = frame.pictures.iter().find(|p| p.picture.name == shot.name);
        if let (Some(kept), Some(item)) = (self.kept.get_mut(&shot.name), item) {
            // A second time, because it can show itself or another one.
            kept.is_whole = kept.drawn.is_some() && !loading;
            let times = match item.picture.refresh {
                PictureRefresh::Asked { times } => times,
                _ => 0,
            };
            kept.drawn = Some((frame.time, times));
        }
        Ok(Some(encoder.finish()))
    }

    /// Whether a picture still gets better.
    pub fn is_loading(&self) -> bool {
        // One whose camera is off stays as it is.
        let mut on = self.kept.values().filter(|k| k.is_on);
        on.any(|k| k.drawn.is_some() && !k.is_whole)
    }

    pub fn release(&mut self, gpu: &Gpu) -> GraphicsResult<()> {
        *self.pictures.lock() = Shown::default();
        self.kept.clear();
        self.shadows.release();
        for mut desk in self.desks.drain(..) {
            desk.chain.release(gpu)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use quasar_components::Camera;
    use quasar_math::Mat4;

    #[test]
    fn a_picture_is_drawn_as_often_as_it_says() {
        let mut item = PictureItem {
            entity: Entity::PLACEHOLDER,
            picture: CameraPicture::default(),
            camera: CameraItem {
                camera: Camera::default(),
                world: Mat4::IDENTITY,
            },
        };
        let mut kept = Kept {
            entity: item.entity,
            drawn: None,
            is_whole: false,
            is_on: true,
        };
        assert!(is_due(&item, &kept, 5.0));
        kept.drawn = Some((5.0, 0));
        item.picture.refresh = PictureRefresh::Asked { times: 0 };
        assert!(is_due(&item, &kept, 5.0), "something was missing");
        kept.is_whole = true;
        assert!(!is_due(&item, &kept, 99.0));
        item.picture.draw_again();
        assert!(is_due(&item, &kept, 5.0));
        item.picture.refresh = PictureRefresh::Times { per_second: 10.0 };
        assert!(!is_due(&item, &kept, 5.09) && is_due(&item, &kept, 5.1));
        assert!(is_due(&item, &kept, 0.0), "the time started over");
        for wrong in [0.0, -1.0, f32::NAN] {
            item.picture.refresh = PictureRefresh::Times { per_second: wrong };
            assert!(!is_due(&item, &kept, 99.0));
        }
        item.picture.refresh = PictureRefresh::Always;
        assert!(is_due(&item, &kept, 5.0));
        item.camera.camera.active = false;
        assert!(!is_due(&item, &kept, 5.0));
    }
}
