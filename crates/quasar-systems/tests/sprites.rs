//! Sprite sheets in a running game.
#![cfg(feature = "sprites")]
use quasar_components::{AssetRoot, ComponentsPlugin, Transform};
use quasar_runtime::prelude::*;
use quasar_systems::sprites::*;
use std::path::Path;
use std::time::Duration;

const HERO: &str = r#"{
    "image": "hero.png", "frame": [16, 16],
    "clips": {
        "idle": { "frames": [0, 1], "fps": 5 },
        "run": { "frames": [4, 5, 6, 7], "fps": 10, "events": { "1": "left", "3": "right" } },
        "jump": { "frames": [2, 3], "fps": 10, "events": { "0": "off", "1": "up" } }
    }
}"#;

#[derive(Resource, Default)]
struct Heard(Vec<AnimationEvent>);

/// A game with a sheet of 8 frames in two rows, 10 ticks a second.
fn game(folder: &Path) -> (App, Entity) {
    let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
    png.extend([0, 0, 0, 64, 0, 0, 0, 32]);
    std::fs::write(folder.join("hero.png"), png).unwrap();
    std::fs::write(folder.join("hero.sprites.json"), HERO).unwrap();
    let mut app = App::new();
    app.insert_resource(AssetRoot(folder.into()))
        .init_resource::<Heard>()
        .add_plugins((ComponentsPlugin::default(), SpritePlugin))
        .add_systems(
            FixedTick,
            |mut events: MessageReader<AnimationEvent>, mut heard: ResMut<Heard>| {
                heard.0.extend(events.read().cloned());
            },
        );
    app.set_clock(Clock::new(20.0, 8));
    let sprite = Sprite {
        image: "hero.sprites.json".into(),
        ..Default::default()
    };
    let hero = app
        .world_mut()
        .spawn((sprite, Animation::default(), Transform::IDENTITY))
        .id();
    (app, hero)
}

/// The frame after each of `n` ticks.
fn play(app: &mut App, hero: Entity, n: usize) -> Vec<u32> {
    (0..n)
        .map(|_| {
            app.frame(Duration::from_millis(50));
            app.world().get::<Sprite>(hero).unwrap().frame
        })
        .collect()
}

fn heard(app: &mut App) -> Vec<String> {
    let all = std::mem::take(&mut app.world_mut().resource_mut::<Heard>().0);
    all.into_iter().map(|e| e.event).collect()
}

#[test]
fn clips_play_and_change() {
    let folder = tempfile::tempdir().unwrap();
    let (mut app, hero) = game(folder.path());
    // The first clip of the file, 0.2 seconds a frame.
    let shown = play(&mut app, hero, 10);
    assert_eq!(shown[4..8], [1, 1, 1, 0], "{shown:?}");
    assert!(shown.contains(&0) && heard(&mut app).is_empty());

    let play_clip = |app: &mut App, clip: &str| {
        let mut animation = app.world_mut().get_mut::<Animation>(hero).unwrap();
        animation.play(clip);
    };
    play_clip(&mut app, "run");
    let shown = play(&mut app, hero, 8);
    assert_eq!(shown, [4, 5, 5, 6, 6, 7, 7, 4]);
    play(&mut app, hero, 1);
    assert_eq!(heard(&mut app), ["left", "right"]);

    // Once: it holds its last frame, and each event comes once.
    let mut animation = app.world_mut().get_mut::<Animation>(hero).unwrap();
    animation.play_once("jump");
    let shown = play(&mut app, hero, 9);
    assert_eq!(shown, [2, 3, 3, 3, 3, 3, 3, 3, 3]);
    assert_eq!(heard(&mut app), ["off", "up"]);
    let state = app.world().get::<AnimationState>(hero).unwrap();
    assert!(state.finished());

    // Again from its start.
    app.world_mut()
        .get_mut::<AnimationState>(hero)
        .unwrap()
        .restart();
    play(&mut app, hero, 5);
    assert_eq!(heard(&mut app), ["off", "up"]);
}

#[test]
fn a_fast_clip_loses_no_events() {
    let folder = tempfile::tempdir().unwrap();
    let (mut app, hero) = game(folder.path());
    let mut animation = app.world_mut().get_mut::<Animation>(hero).unwrap();
    animation.play("run");
    // More than one round a tick, and the other way around.
    animation.speed = 10.0;
    play(&mut app, hero, 9);
    let events = heard(&mut app);
    assert_eq!(events.len(), 20, "{events:?}");
    assert!(events.chunks(2).all(|c| c == ["left", "right"]));
    let mut animation = app.world_mut().get_mut::<Animation>(hero).unwrap();
    animation.speed = 0.0;
    play(&mut app, hero, 1);
    heard(&mut app);
    let mut animation = app.world_mut().get_mut::<Animation>(hero).unwrap();
    animation.speed = -1.0;
    play(&mut app, hero, 9);
    assert_eq!(heard(&mut app), ["right", "left"]);
}

#[test]
fn a_mistake_in_a_sheet_is_named_and_can_be_mended() {
    let folder = tempfile::tempdir().unwrap();
    let (mut app, hero) = game(folder.path());
    let file = folder.path().join("hero.sprites.json");
    std::fs::write(&file, HERO.replace("[2, 3]", "[2, 8]")).unwrap();
    play(&mut app, hero, 2);
    let problems = |app: &App| -> Vec<String> {
        let sheets = app.world().resource::<SpriteSheets>();
        sheets.problems().map(|(_, e)| e.to_owned()).collect()
    };
    let found = problems(&app);
    assert_eq!(found, ["clip jump has frame 8, but the last one is 7"]);
    std::fs::write(&file, HERO).unwrap();
    std::thread::sleep(Duration::from_millis(1100));
    play(&mut app, hero, 5);
    assert!(problems(&app).is_empty());
    assert_eq!(app.world().get::<Sprite>(hero).unwrap().frame, 1);
}
