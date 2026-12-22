//! Drawing: Quasar's standard renderer draws the scene's built-in
//! components (`Camera`, `Mesh`, `Sprite`, `Light`, `Text`, `Animation`)
//! and the on-screen UI (`UiPanel`, `UiButton` and the rest).
//!
//! To draw something of your own, give the plugin your features:
//! `StandardRenderPlugin::with_features(|gpu, composer| { composer.add(10,
//! MyFeature::new(gpu)?); Ok(()) })`, with an `Extract` system that puts
//! what they need in the snapshot. The editor's viewport uses the same
//! renderer, with its own camera.
use quasar::prelude::*;
use std::path::PathBuf;

/// Adds the renderer, reading images and models from `assets`.
pub fn add_renderer(app: &mut App, assets: PathBuf) {
    app.insert_resource(AssetRoot::folder(assets))
        .add_plugins(StandardRenderPlugin::default());
}

/// Renders `app`'s current state offscreen as RGBA pixels (the game
/// binary's `--screenshot`).
pub fn screenshot(app: &mut App, size: (u32, u32)) -> Result<Vec<u8>, String> {
    quasar::render_graph::standard::screenshot(app, size)
}
