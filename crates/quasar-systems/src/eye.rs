//! Where the scene is seen from.
use quasar_components::{
    Camera, DrawnTransforms, GlobalTransform, InLevel, PreviewEye, ViewedLevel,
};
// What the `SystemParam` derive writes paths with.
use quasar_ecs::__bevy as bevy_ecs;
use quasar_ecs::prelude::*;
use quasar_ecs::system::SystemParam;
use quasar_math::Vec3;

#[derive(SystemParam)]
pub(crate) struct Eye<'w, 's> {
    cameras: Query<
        'w,
        's,
        (
            Entity,
            &'static Camera,
            &'static GlobalTransform,
            &'static InLevel,
        ),
    >,
    viewed: Option<Res<'w, ViewedLevel>>,
    preview: Option<Res<'w, PreviewEye>>,
    drawn: Option<Res<'w, DrawnTransforms>>,
}

impl Eye<'_, '_> {
    /// The level it is in.
    pub fn level(&self) -> InLevel {
        self.viewed.as_ref().map_or(InLevel::MAIN, |v| v.level())
    }

    /// The place, and whether everything has to be loaded now.
    pub fn get(&self) -> (Vec3, bool) {
        let camera = self
            .cameras
            .iter()
            .filter(|(_, c, _, level)| c.active && **level == self.level())
            .min_by_key(|(_, c, ..)| c.order);
        let eye = match (&self.preview, camera) {
            (Some(p), _) => Vec3::from_array(p.position),
            (None, Some((e, _, at, _))) => {
                let drawn = self.drawn.as_ref();
                drawn.map_or(*at, |d| d.get(e, at)).translation()
            }
            (None, None) => Vec3::ZERO,
        };
        (eye, self.preview.as_ref().is_some_and(|p| p.wait))
    }
}
