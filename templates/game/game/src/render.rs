//! Drawing: Quasar's standard renderer draws the scene's built-in
//! components (`Camera`, `Mesh`, `Sprite`, `Light`, `Text`).
//!
//! To draw something of your own, give the plugin your features:
//! `StandardRenderPlugin::with_features(|gpu, composer| { composer.add(10,
//! MyFeature::new(gpu)?); Ok(()) })`, with an `Extract` system that puts
//! what they need in the snapshot. The editor's viewport uses the same
//! renderer, with its own camera.
use quasar::frame::Gpu;
use quasar::prelude::*;
use quasar::render_graph::runtime::{Extracted, RenderSetup};
use std::path::PathBuf;

/// Adds the renderer, reading images and models from `assets`.
pub fn add_renderer(app: &mut App, assets: PathBuf) {
    app.insert_resource(AssetRoot(assets))
        .add_plugins(StandardRenderPlugin::default());
}

/// Renders `app`'s current state offscreen as RGBA pixels (the game
/// binary's `--screenshot`).
pub fn screenshot(app: &mut App, size: (u32, u32)) -> Result<Vec<u8>, String> {
    let gpu = Gpu::headless().map_err(|e| e.to_string())?;
    let setup = app.world().resource::<RenderSetup>().clone();
    let mut composer = setup.build(&gpu).map_err(|e| e.to_string())?;
    let target =
        quasar::frame::OffscreenTarget::new(&gpu, size.0, size.1).map_err(|e| e.to_string())?;
    let world = app.world_mut();
    quasar::components::propagate_transforms(world);
    world.resource_mut::<Extracted>().0 = Default::default();
    world.run_schedule(Extract);
    let snapshot = std::mem::take(&mut world.resource_mut::<Extracted>().0);
    let report = composer
        .render_offscreen(&gpu, &target, &snapshot.view())
        .map_err(|e| e.to_string())?;
    composer.release(&gpu).map_err(|e| e.to_string())?;
    target.release(&gpu).map_err(|e| e.to_string())?;
    gpu.wait().map_err(|e| e.to_string())?;
    Ok(report.rgba)
}
