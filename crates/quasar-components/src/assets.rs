//! Where a game's asset files are.
use quasar_ecs::prelude::*;
use std::path::PathBuf;

/// The folder that images, models, sounds and other assets are read from (a
/// resource; `assets` in the working directory when missing).
#[derive(Resource, Clone, Debug, PartialEq, Eq)]
pub struct AssetRoot(pub PathBuf);

impl Default for AssetRoot {
    fn default() -> Self {
        Self(PathBuf::from("assets"))
    }
}
