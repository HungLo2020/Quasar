//! Sprites from a sheet, and how many are drawn at once.
#![cfg(feature = "standard")]
use quasar_assets::{AssetFiles, MemorySource};
use quasar_components::render::{Animation, Camera, Sprite};
use quasar_components::{AssetRoot, Transform};
use quasar_frame::{Gpu, Image, OffscreenTarget};
use quasar_render_graph::runtime::{Extracted, RenderSetup};
use quasar_render_graph::standard::{StandardRenderPlugin, screenshot};
use quasar_runtime::prelude::*;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

const SIZE: (u32, u32) = (120, 80);

/// Four frames of 8 by 8 pixels: red, green, blue and one that is white at
/// the left and black at the right.
fn sheet(folder: &Path) {
    let mut rgba = Vec::new();
    for _y in 0..8 {
        for x in 0..32 {
            rgba.extend_from_slice(match (x / 8, x % 8) {
                (0, _) => &[255, 0, 0, 255],
                (1, _) => &[0, 255, 0, 255],
                (2, _) => &[0, 0, 255, 255],
                (_, 0..4) => &[255, 255, 255, 255],
                _ => &[0, 0, 0, 255],
            });
        }
    }
    Image::new(32, 8, rgba)
        .unwrap()
        .write_png(folder.join("hero.png"))
        .unwrap();
    let json = r#"{ "image": "hero.png", "frame": [8, 8],
        "clips": { "turn": { "frames": [1, 2], "fps": 5 } } }"#;
    std::fs::write(folder.join("hero.sprites.json"), json).unwrap();
}

fn app(files: AssetRoot) -> App {
    let mut app = App::new();
    app.insert_resource(files)
        .add_plugins(StandardRenderPlugin::default());
    let camera = Camera {
        clear_color: [0.0, 0.0, 0.0, 1.0],
        ..Camera::orthographic(8.0)
    };
    app.world_mut()
        .spawn((camera, Transform::from_xyz(0.0, 0.0, 100.0)));
    app
}

fn hero(frame: u32, smooth: bool) -> Sprite {
    Sprite {
        image: "hero.sprites.json".into(),
        frame,
        smooth,
        size: [2.0, 2.0],
        ..Default::default()
    }
}

/// The color at a place in the world.
fn at(rgba: &[u8], x: f32, y: f32) -> [u8; 3] {
    let (px, py) = ((x * 10.0 + 60.0) as usize, (40.0 - y * 10.0) as usize);
    let i = (py * SIZE.0 as usize + px) * 4;
    [rgba[i], rgba[i + 1], rgba[i + 2]]
}

const RED: [u8; 3] = [255, 0, 0];
const GREEN: [u8; 3] = [0, 255, 0];
const BLUE: [u8; 3] = [0, 0, 255];
const WHITE: [u8; 3] = [255; 3];
const BLACK: [u8; 3] = [0; 3];

#[test]
#[ignore = "needs a GPU"]
fn each_shows_its_frame() {
    let folder = tempfile::tempdir().unwrap();
    sheet(folder.path());
    let mut app = app(AssetRoot::folder(folder.path()));
    let w = app.world_mut();
    w.spawn((hero(0, true), Transform::from_xyz(-4.0, 0.0, 0.0)));
    w.spawn((hero(1, false), Transform::from_xyz(-1.0, 0.0, 0.0)));
    let turned = Sprite {
        flip_x: true,
        ..hero(3, false)
    };
    w.spawn((turned, Transform::from_xyz(2.0, 0.0, 0.0)));
    // A part of a plain picture.
    let part = Sprite {
        image: "hero.png".into(),
        area: [16.0, 0.0, 8.0, 8.0],
        smooth: false,
        ..Default::default()
    };
    w.spawn((part, Transform::from_xyz(5.0, 0.0, 0.0)));
    // A frame there is not shows nothing.
    w.spawn((hero(4, false), Transform::from_xyz(0.0, 3.0, 0.0)));
    let rgba = screenshot(&mut app, SIZE).unwrap();
    assert_eq!(at(&rgba, -4.0, 0.0), RED);
    // To its very edges.
    for x in [-1.9, -1.0, -0.15] {
        assert_eq!(at(&rgba, x, 0.9), GREEN, "{x}");
    }
    assert_eq!(at(&rgba, 1.5, 0.0), BLACK);
    assert_eq!(at(&rgba, 2.5, 0.0), WHITE);
    assert_eq!(at(&rgba, 5.0, 0.0), BLUE);
    assert_eq!(at(&rgba, 0.0, 3.0), BLACK);
}

#[test]
#[ignore = "needs a GPU"]
fn an_animation_moves_it() {
    let folder = tempfile::tempdir().unwrap();
    sheet(folder.path());
    let mut app = app(AssetRoot::folder(folder.path()));
    app.set_clock(Clock::new(20.0, 8));
    app.world_mut()
        .spawn((hero(0, false), Animation::new("turn"), Transform::IDENTITY));
    // Before the game runs it is at the clip's start.
    let still = screenshot(&mut app, SIZE).unwrap();
    assert_eq!(at(&still, 0.0, 0.0), GREEN);
    for _ in 0..5 {
        app.frame(Duration::from_millis(50));
    }
    let later = screenshot(&mut app, SIZE).unwrap();
    assert_eq!(at(&later, 0.0, 0.0), BLUE);
}

#[test]
#[ignore = "needs a GPU"]
fn many_from_one_sheet_are_one_draw() {
    use quasar_render_graph::runtime::{Extracted, RenderSetup};
    let folder = tempfile::tempdir().unwrap();
    sheet(folder.path());
    let mut app = app(AssetRoot::folder(folder.path()));
    let gpu = quasar_frame::Gpu::headless().unwrap();
    let setup = app.world().resource::<RenderSetup>().clone();
    let mut composer = setup.build(&gpu).unwrap();
    let target = quasar_frame::OffscreenTarget::new(&gpu, SIZE.0, SIZE.1).unwrap();
    let mut draws = |app: &mut App| {
        quasar_components::propagate_transforms(app.world_mut());
        app.world_mut().insert_resource(Extracted::default());
        quasar_components::propagate_transforms(app.world_mut());
        app.world_mut().run_schedule(Extract);
        let snapshot = std::mem::take(&mut app.world_mut().resource_mut::<Extracted>().0);
        composer
            .render_offscreen(&gpu, &target, &snapshot.view())
            .unwrap();
        composer.last_report().totals().draws
    };
    let empty = draws(&mut app);
    for i in 0..1000 {
        let place = Transform::from_xyz((i % 40) as f32 * 0.3 - 6.0, (i / 40) as f32 * 0.3, 0.0);
        app.world_mut().spawn((hero(i % 4, false), place));
    }
    assert_eq!(draws(&mut app) - empty, 1);
}

/// The files of a packed game: the sheet, and a picture of one color.
fn packed(color: [u8; 4]) -> Arc<MemorySource> {
    let folder = tempfile::tempdir().unwrap();
    sheet(folder.path());
    let one = Image::new(1, 1, color.to_vec()).unwrap();
    one.write_png(folder.path().join("one.png")).unwrap();
    let mut packed = MemorySource::new("packed");
    for file in ["hero.png", "hero.sprites.json", "one.png"] {
        let bytes = std::fs::read(folder.path().join(file)).unwrap();
        packed.insert(file, bytes).unwrap();
    }
    Arc::new(packed)
}

#[test]
#[ignore = "needs a GPU"]
fn a_packed_game_is_drawn_and_a_pack_changes_it_while_it_runs() {
    let mut app = app(AssetRoot(AssetFiles::new(packed([255, 0, 0, 255]))));
    let one = Sprite {
        image: "one.png".into(),
        ..hero(0, false)
    };
    for (sprite, x) in [(one, -3.0), (hero(1, false), 3.0)] {
        app.world_mut()
            .spawn((sprite, Transform::from_xyz(x, 0.0, 0.0)));
    }
    let gpu = Gpu::headless().unwrap();
    let setup = app.world().resource::<RenderSetup>().clone();
    let mut composer = setup.build(&gpu).unwrap();
    let target = OffscreenTarget::new(&gpu, SIZE.0, SIZE.1).unwrap();
    let mut colors = |app: &mut App| {
        quasar_components::propagate_transforms(app.world_mut());
        app.world_mut().run_schedule(Extract);
        let snapshot = std::mem::take(&mut app.world_mut().resource_mut::<Extracted>().0);
        let drawn = composer.render_offscreen(&gpu, &target, &snapshot.view());
        let rgba = drawn.unwrap().rgba;
        [at(&rgba, -3.0, 0.0), at(&rgba, 3.0, 0.0)]
    };
    assert_eq!(colors(&mut app), [RED, GREEN]);
    let files = app.world().resource::<AssetRoot>().clone();
    files.set(packed([0, 0, 255, 255]));
    assert_eq!(colors(&mut app), [BLUE, GREEN]);
    composer.release(&gpu).unwrap();
    target.release(&gpu).unwrap();
}
