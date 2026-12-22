//! The whole program without a window or a GPU.
use picture_shelf::app::{App, MEMORY};
use picture_shelf::covers::BROKEN;
use quasar_ui::{PictureProgress, Rect, TextMeasure, UiInput, Vec2};
use std::time::{Duration, Instant};

struct Mono;
impl TextMeasure for Mono {
    fn measure(&self, text: &str, size: f32) -> Vec2 {
        Vec2::new(text.chars().count() as f32 * size * 0.5, size)
    }
}

const SCREEN: Rect = Rect::new(0.0, 0.0, 900.0, 600.0);

fn frame(app: &mut App) {
    app.update(&UiInput::default(), SCREEN, 1.0, &Mono, 1.0 / 60.0);
}

fn progress(app: &App) -> Vec<PictureProgress> {
    let ui = app.ui();
    ui.pictures()
        .iter()
        .filter_map(|wanted| ui.picture_progress(wanted.node))
        .collect()
}

#[test]
fn covers_are_made_found_and_shown_and_a_broken_one_is_not() {
    let folder = tempfile::tempdir().unwrap();
    let mut app = App::new(folder.path().join("covers"), 0).unwrap();
    app.finish();
    assert_eq!(app.status, "No covers yet. Make some!");
    assert!(app.act("make 30"));
    app.finish();
    assert_eq!(app.status, "30 covers");
    for _ in 0..2 {
        frame(&mut app);
        app.pictures.run();
    }
    frame(&mut app);
    let shown = progress(&app);
    assert!(shown.len() > BROKEN && shown.len() < 30, "{}", shown.len());
    for (index, progress) in shown.iter().enumerate() {
        match progress {
            PictureProgress::Failed => assert_eq!(index, BROKEN),
            PictureProgress::Ready { .. } => assert_ne!(index, BROKEN),
            PictureProgress::Loading => panic!("cover {index} is still loading"),
        }
    }
    // At the bottom, only what is there is loaded.
    let shelf = app.shelf().unwrap();
    app.ui_mut()
        .set_scroll(shelf, Vec2::new(0.0, 100_000.0))
        .unwrap();
    frame(&mut app);
    let stats = app.pictures.stats();
    assert!(stats.ready + stats.loading < 30, "{stats:?}");
    assert!(stats.bytes <= MEMORY);
}

/// Runs frames until `done`, as a window would.
fn wait(app: &mut App, done: impl Fn(&App) -> bool) {
    let start = Instant::now();
    while !done(app) {
        assert!(start.elapsed() < Duration::from_secs(60), "{}", app.status);
        std::thread::sleep(Duration::from_millis(2));
        frame(app);
    }
}

#[test]
fn cancelling_keeps_the_old_covers() {
    let folder = tempfile::tempdir().unwrap();
    let covers = folder.path().join("covers");
    let mut app = App::new(&covers, 2).unwrap();
    wait(&mut app, |app| !app.is_busy());
    app.act("make 3");
    wait(&mut app, |app| !app.is_busy());
    assert_eq!(app.covers.len(), 3);
    app.act("make 100000");
    wait(&mut app, |app| app.status.starts_with("Drawing covers: 2"));
    app.act("cancel");
    wait(&mut app, |app| !app.is_busy());
    assert_eq!(app.status, "Cancelled");
    assert_eq!(app.covers.len(), 3);
    assert!(!folder.path().join("covers.new").exists());
}

#[test]
fn the_buttons_work() {
    let folder = tempfile::tempdir().unwrap();
    let mut app = App::new(folder.path().join("covers"), 0).unwrap();
    app.finish();
    let click = |down| UiInput {
        pointer: Some(Vec2::new(40.0, 24.0)),
        primary_pressed: down,
        primary_down: down,
        primary_released: !down,
        ..Default::default()
    };
    frame(&mut app);
    for down in [true, false] {
        app.update(&click(down), SCREEN, 1.0, &Mono, 1.0 / 60.0);
    }
    assert!(app.is_busy());
}
