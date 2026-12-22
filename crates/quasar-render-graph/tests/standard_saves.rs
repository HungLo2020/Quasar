//! Saves with a picture.
#![cfg(all(feature = "standard", feature = "saves"))]
use quasar_components::Transform;
use quasar_components::render::{Camera, Sprite};
use quasar_components::ui::{UiPanel, UiPlace};
use quasar_frame::Gpu;
use quasar_render_graph::runtime::{LastFrame, RenderRequests, RenderSetup, Renderer};
use quasar_render_graph::standard::StandardRenderPlugin;
use quasar_runtime::prelude::*;
use quasar_systems::saves::{Saves, SavesPlugin};
use std::time::{Duration, Instant};

#[test]
#[ignore = "requires a GPU"]
fn a_save_shows_the_game_without_its_menu() {
    let folder = tempfile::tempdir().unwrap();
    let mut app = App::new();
    app.add_plugins((
        StandardRenderPlugin::default(),
        SavesPlugin::new(folder.path()),
    ));
    let world = app.world_mut();
    let camera = Camera {
        clear_color: [0.0, 0.0, 1.0, 1.0],
        ..Camera::orthographic(8.0)
    };
    world.spawn((camera, Transform::from_xyz(0.0, 0.0, 100.0)));
    world.spawn((
        Sprite {
            size: [4.0, 4.0],
            tint: [1.0, 0.0, 0.0, 1.0],
            ..Default::default()
        },
        Transform::IDENTITY,
    ));
    // Over everything.
    let green = UiPanel {
        color: [0.0, 1.0, 0.0, 1.0],
        ..Default::default()
    };
    world.spawn((UiPlace::everywhere(), green));
    let gpu = Gpu::headless().unwrap();
    let composer = world.resource::<RenderSetup>().build(&gpu).unwrap();
    let renderer = Renderer::inline_offscreen(gpu, composer, 200, 100).unwrap();
    world.insert_non_send(renderer);
    world.resource_mut::<RenderRequests>().readback = true;
    let mut saves = world.resource_mut::<Saves>();
    saves.background = Some(true);
    saves.picture_size = Some((80, 40));
    saves.start("a", "A");
    let step = Duration::from_millis(50);
    app.frame(step);
    app.world_mut().resource_mut::<Saves>().save();
    let start = Instant::now();
    while app.world().resource::<Saves>().is_saving() {
        assert!(start.elapsed() < Duration::from_secs(60));
        app.frame(step);
        // The game's own picture stays as large as it is.
        let last = app.world().resource::<LastFrame>();
        let rgba = last.rgba.as_ref().unwrap();
        assert_eq!(rgba.len(), 200 * 100 * 4);
        let middle = (50 * 200 + 100) * 4;
        assert_eq!(rgba[middle..][..3], [0, 255, 0]);
    }
    let saves = app.world().resource::<Saves>();
    let saved = saves.slots().newest("a").unwrap().unwrap();
    let picture = std::fs::File::open(saved.picture().expect("it has one")).unwrap();
    let mut reader = png::Decoder::new(std::io::BufReader::new(picture))
        .read_info()
        .unwrap();
    let mut rgba = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut rgba).unwrap();
    assert_eq!((info.width, info.height), (80, 40));
    let pixel = |x: usize, y: usize| <[u8; 3]>::try_from(&rgba[(y * 80 + x) * 4..][..3]).unwrap();
    assert_eq!(pixel(40, 20), [255, 0, 0]);
    assert_eq!(pixel(2, 2), [0, 0, 255]);
}
