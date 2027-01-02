//! Which camera the player looks through ([`Viewpoint`]), and which draw into
//! pictures ([`PictureCameras`]).
use crate::camera_picture::CameraPicture;
use crate::level::{InLevel, Levels, ViewedLevel};
use crate::motion::DrawnTransforms;
use crate::multiplayer::Elsewhere;
use crate::render::{Camera, PreviewEye};
use crate::transform::GlobalTransform;
// What the `SystemParam` derive writes paths with.
use quasar_ecs::__bevy as bevy_ecs;
use quasar_ecs::prelude::*;
use quasar_ecs::system::SystemParam;
use quasar_math::Vec3;

type Seeing<'a> = (Entity, &'a Camera, &'a GlobalTransform, &'a InLevel);

/// Not those of others, or that draw into a picture.
type ForWindow = (Without<Elsewhere>, Without<CameraPicture>);

/// The cameras of whoever plays at this computer.
pub(crate) type LocalCameras<'w, 's> = Query<'w, 's, Seeing<'static>, ForWindow>;

/// The camera the player looks through (a system parameter). What is drawn,
/// heard and loaded around the player all ask it, so that they agree.
///
/// It is the active one with the lowest [`Camera::order`], and of several the
/// one with the lowest entity index, usually the oldest. Those of players at other computers
/// ([`Elsewhere`]) don't count, nor do those that draw into a [`CameraPicture`].
///
/// ```
/// use quasar_components::view::Viewpoint;
///
/// /// Says where the player is.
/// fn tell(view: Viewpoint) {
///     if let Some(camera) = view.camera() {
///         println!("{}", camera.drawn.translation());
///     }
/// }
/// # quasar_ecs::prelude::IntoSystem::into_system(tell);
/// ```
#[derive(SystemParam)]
pub struct Viewpoint<'w, 's> {
    cameras: LocalCameras<'w, 's>,
    viewed: Option<Res<'w, ViewedLevel>>,
    preview: Option<Res<'w, PreviewEye>>,
    drawn: Option<Res<'w, DrawnTransforms>>,
}

/// What [`Viewpoint`] finds.
#[derive(Clone, Copy, Debug)]
pub struct ViewCamera<'a> {
    pub entity: Entity,
    pub camera: &'a Camera,
    /// Where it was after the last tick.
    pub place: GlobalTransform,
    /// Where it is drawn, between two ticks.
    pub drawn: GlobalTransform,
}

impl Viewpoint<'_, '_> {
    /// The level that is seen.
    pub fn level(&self) -> InLevel {
        self.viewed.as_ref().map_or(InLevel::MAIN, |v| v.level())
    }

    /// The camera that is looked through.
    pub fn camera(&self) -> Option<ViewCamera<'_>> {
        self.camera_in(self.level())
    }

    /// The camera that would be looked through if `level` was the one that
    /// is seen.
    pub fn camera_in(&self, level: InLevel) -> Option<ViewCamera<'_>> {
        let active = self.cameras.iter().filter(|(_, c, ..)| c.active);
        let here = active.filter(|(.., l)| **l == level);
        let (entity, camera, place, _) = here.min_by_key(|(e, c, ..)| (c.order, e.index_u32()))?;
        let drawn = self.drawn.as_ref();
        Some(ViewCamera {
            entity,
            camera,
            place: *place,
            drawn: drawn.map_or(*place, |d| d.get(entity, place)),
        })
    }

    /// Where the scene is seen from: a tool that shows it, or the camera.
    pub fn eye(&self) -> Option<Vec3> {
        match &self.preview {
            Some(eye) => Some(Vec3::from_array(eye.position)),
            None => self.camera().map(|c| c.drawn.translation()),
        }
    }

    /// Whether everything that is seen has to be there at once, for a
    /// picture.
    pub fn waits(&self) -> bool {
        self.preview.as_ref().is_some_and(|p| p.wait)
    }
}

type Drawing<'a> = (
    Entity,
    &'a CameraPicture,
    &'a Camera,
    &'a GlobalTransform,
    &'a InLevel,
);

/// The cameras whose [`CameraPicture`]s can be shown now (a system
/// parameter). What draws the pictures and what has to know their size both
/// ask it, so that they mean the same camera.
///
/// They are in the level that is seen, and not those of players at other
/// computers ([`Elsewhere`]). Of several with one name the one with
/// the lowest entity index counts, usually the oldest.
#[derive(SystemParam)]
pub struct PictureCameras<'w, 's> {
    cameras: Query<'w, 's, Drawing<'static>, Without<Elsewhere>>,
    viewed: Option<Res<'w, ViewedLevel>>,
}

/// What [`PictureCameras`] finds.
#[derive(Clone, Copy, Debug)]
pub struct PictureCamera<'a> {
    pub entity: Entity,
    pub picture: &'a CameraPicture,
    pub camera: &'a Camera,
    /// Where it was after the last tick.
    pub place: GlobalTransform,
}

impl PictureCameras<'_, '_> {
    /// All of them, in no particular order, and also those that share a name.
    pub fn iter(&self) -> impl Iterator<Item = PictureCamera<'_>> {
        let level = self.viewed.as_ref().map_or(InLevel::MAIN, |v| v.level());
        let here = self.cameras.iter().filter(move |(.., l)| **l == level);
        here.map(|(entity, picture, camera, place, _)| PictureCamera {
            entity,
            picture,
            camera,
            place: *place,
        })
    }

    /// The one that draws `camera:name`.
    pub fn find(&self, name: &str) -> Option<PictureCamera<'_>> {
        let named = self.iter().filter(|c| c.picture.name == name);
        named.min_by_key(|c| c.entity.index_u32())
    }
}

/// Finds the [`ViewedLevel`]: where the first camera is, and with several the
/// main level before the others.
pub(crate) fn level_of(cameras: &LocalCameras, levels: &Levels) -> InLevel {
    let active = || cameras.iter().filter(|(_, c, ..)| c.active);
    let first = active().map(|(_, c, ..)| c.order).min();
    let seen = |level: InLevel| active().any(|(_, c, _, l)| Some(c.order) == first && *l == level);
    if first.is_none() || seen(InLevel::MAIN) {
        return InLevel::MAIN;
    }
    let mut others = levels.iter().map(|(l, _)| l);
    others.find(|l| seen(*l)).unwrap_or_default()
}
