//! The sound components in a running game that nobody hears.
use quasar_components::render::Camera;
use quasar_components::{AssetRoot, ComponentsPlugin, Transform};
use quasar_runtime::prelude::*;
use quasar_systems::sound::*;
use std::time::Duration;

/// Writes a mono tone.
fn tone(dir: &std::path::Path, name: &str, seconds: f32, loud: f32) {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 8000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut wav = hound::WavWriter::create(dir.join(name), spec).unwrap();
    for i in 0..(seconds * 8000.0) as usize {
        let v = (i as f32 * 0.4).sin() * loud * 32767.0;
        wav.write_sample(v as i16).unwrap();
    }
    wav.finalize().unwrap();
}

fn game() -> (tempfile::TempDir, App) {
    let dir = tempfile::tempdir().unwrap();
    tone(dir.path(), "half.wav", 0.5, 0.5);
    tone(dir.path(), "long.wav", 5.0, 0.5);
    let mut app = App::new();
    app.insert_resource(AssetRoot::folder(dir.path()));
    app.add_plugins((ComponentsPlugin, SoundPlugin));
    (dir, app)
}

fn seconds(app: &mut App, s: f32) {
    for _ in 0..(s * 20.0).round() as usize {
        app.frame(Duration::from_millis(50));
    }
}

fn state(app: &App, e: Entity) -> SoundState {
    *app.world().get::<SoundState>(e).unwrap()
}

/// How loud the next `s` seconds are, left and right.
fn hear(app: &mut App, s: f32) -> [f32; 2] {
    app.world_mut().resource_mut::<Sounds>().take_peak();
    seconds(app, s);
    app.world_mut().resource_mut::<Sounds>().take_peak()
}

#[test]
fn sounds_play_finish_loop_and_play_again() {
    let (_dir, mut app) = game();
    let once = app.world_mut().spawn(Sound::once("half.wav")).id();
    let kept = app.world_mut().spawn(Sound::new("half.wav")).id();
    let fast = app
        .world_mut()
        .spawn(Sound::new("half.wav").with_pitch(2.0))
        .id();
    let music = app.world_mut().spawn(Sound::music("half.wav")).id();
    seconds(&mut app, 0.2);
    assert_eq!(app.world().resource::<Sounds>().playing(), 4);
    let t = state(&app, kept).time;
    assert!(t > 0.05 && t < 0.25, "{t}");
    seconds(&mut app, 0.2);
    assert!(state(&app, fast).finished && !state(&app, kept).finished);
    seconds(&mut app, 0.3);
    assert!(state(&app, kept).finished);
    assert!(app.world().get_entity(once).is_err());
    assert!(!state(&app, music).finished);
    assert_eq!(app.world().resource::<Sounds>().playing(), 1);

    app.world_mut()
        .get_mut::<SoundState>(kept)
        .unwrap()
        .restart();
    seconds(&mut app, 0.2);
    assert!(!state(&app, kept).finished);
    // Another file starts from its beginning.
    app.world_mut().get_mut::<Sound>(kept).unwrap().file = "long.wav".into();
    seconds(&mut app, 1.0);
    let s = state(&app, kept);
    assert!(!s.finished && s.time > 0.8 && s.time < 1.1, "{s:?}");
    app.world_mut().despawn(kept);
    app.world_mut().entity_mut(music).remove::<Sound>();
    seconds(&mut app, 0.1);
    assert_eq!(app.world().resource::<Sounds>().playing(), 0);
}

#[test]
fn pausing_keeps_the_place() {
    let (_dir, mut app) = game();
    let voice = app.world_mut().spawn(Sound::new("long.wav")).id();
    let menu = app
        .world_mut()
        .spawn(Sound {
            while_paused: true,
            ..Sound::new("long.wav")
        })
        .id();
    seconds(&mut app, 0.5);
    app.world_mut().get_mut::<Sound>(voice).unwrap().playing = false;
    seconds(&mut app, 0.1);
    let at = state(&app, voice).time;
    seconds(&mut app, 0.5);
    assert_eq!(state(&app, voice).time, at);
    app.world_mut().get_mut::<Sound>(voice).unwrap().playing = true;
    seconds(&mut app, 0.5);
    assert!(state(&app, voice).time > at + 0.3);

    app.world_mut().resource_mut::<Clock>().freeze();
    seconds(&mut app, 0.1);
    let (a, b) = (state(&app, voice).time, state(&app, menu).time);
    seconds(&mut app, 0.5);
    assert_eq!(state(&app, voice).time, a);
    assert!(state(&app, menu).time > b + 0.3);
    app.world_mut().resource_mut::<Clock>().unfreeze();
    seconds(&mut app, 0.5);
    assert!(state(&app, voice).time > a + 0.3);
}

#[test]
fn volumes_can_be_set() {
    let (_dir, mut app) = game();
    let music = app.world_mut().spawn(Sound::music("long.wav")).id();
    let near = |a: f32, b: f32| assert!((a - b).abs() < 0.03, "{a} is not {b}");
    // At rest in the middle: the same on both sides.
    let full = hear(&mut app, 0.5);
    near(full[0], full[1]);
    assert!(full[0] > 0.3, "{full:?}");
    app.world_mut().get_mut::<Sound>(music).unwrap().volume = 0.5;
    seconds(&mut app, 0.1);
    near(hear(&mut app, 0.3)[0], full[0] * 0.5);
    let set = |app: &mut App, f: &dyn Fn(&mut SoundSettings)| {
        f(&mut app.world_mut().resource_mut::<SoundSettings>());
        seconds(app, 0.1);
        hear(app, 0.3)[0]
    };
    let quiet = set(&mut app, &|s| {
        s.groups.insert("music".into(), 0.5);
    });
    near(quiet, full[0] * 0.25);
    near(set(&mut app, &|s| s.muted = true), 0.0);
    near(
        set(&mut app, &|s| {
            s.muted = false;
            s.groups.clear();
            s.volume = 0.2;
        }),
        full[0] * 0.1,
    );
}

#[test]
fn sounds_come_from_their_place() {
    for flat in [false, true] {
        let (_dir, mut app) = game();
        let camera = if flat {
            // Far in front of the picture, which must not matter.
            (
                Camera::orthographic(10.0),
                Transform::from_xyz(0.0, 0.0, 100.0),
            )
        } else {
            (Camera::default(), Transform::from_xyz(0.0, 0.0, 0.5))
        };
        app.world_mut().spawn(camera);
        let e = app
            .world_mut()
            .spawn((
                Sound::music("long.wav").from_place(20.0),
                Transform::from_xyz(5.0, 0.0, 0.0),
            ))
            .id();
        let at = |app: &mut App, x: f32| {
            app.world_mut()
                .get_mut::<Transform>(e)
                .unwrap()
                .translation
                .x = x;
            seconds(app, 0.2);
            hear(app, 0.3)
        };
        let right = at(&mut app, 5.0);
        assert!(right[1] > right[0] * 2.0 && right[0] > 0.0, "{right:?}");
        let left = at(&mut app, -5.0);
        assert!(left[0] > left[1] * 2.0, "{left:?}");
        let far = at(&mut app, 15.0);
        assert!(far[1] < right[1] * 0.3 && far[1] > 0.0, "{far:?} {right:?}");
        let beyond = at(&mut app, 21.0);
        assert!(beyond[1] < 1e-3, "{beyond:?}");
        // Other ears.
        app.world_mut().spawn((
            SoundListener::default(),
            Transform::from_xyz(26.0, 0.0, 0.0),
        ));
        let left = at(&mut app, 21.0);
        assert!(left[0] > left[1] * 2.0, "{left:?}");
    }
}

#[test]
fn missing_files_are_told_and_found_later() {
    let (dir, mut app) = game();
    let music = app.world_mut().spawn(Sound::music("late.wav")).id();
    let once = app.world_mut().spawn(Sound::once("none.wav")).id();
    seconds(&mut app, 0.2);
    let problems: Vec<String> = app
        .world()
        .resource::<Sounds>()
        .problems()
        .map(str::to_owned)
        .collect();
    assert!(
        problems.len() == 2 && problems[0].starts_with("late.wav"),
        "{problems:?}"
    );
    assert!(app.world().get_entity(once).is_err());
    tone(dir.path(), "late.wav", 1.0, 0.5);
    std::thread::sleep(Duration::from_millis(1100));
    seconds(&mut app, 0.3);
    assert!(state(&app, music).time > 0.1);
    assert_eq!(app.world().resource::<Sounds>().problems().count(), 1);
    assert_eq!(app.world().resource::<Sounds>().device(), None);
}

/// An Ogg file that is long enough to be decoded while it plays.
fn long_ogg() -> Vec<u8> {
    let mut file = include_bytes!("../../quasar-audio/test-data/tone.ogg").to_vec();
    // Pages of a stream that nobody reads.
    for number in 0u32..5 {
        let mut page = b"OggS\0\0".to_vec();
        page.extend([0; 8]);
        page.extend(99u32.to_le_bytes());
        page.extend(number.to_le_bytes());
        page.extend([0; 4]);
        page.push(255);
        page.extend([255; 255]);
        page.extend([0; 255 * 255]);
        let sum = page.iter().fold(0, |sum, &byte| {
            (0..8).fold(sum ^ (u32::from(byte) << 24), |sum: u32, _| {
                (sum << 1) ^ if sum >> 31 == 1 { 0x04c1_1db7 } else { 0 }
            })
        });
        page[22..26].copy_from_slice(&sum.to_le_bytes());
        file.extend(page);
    }
    file
}

#[test]
fn music_waits_when_its_file_breaks_and_goes_on_with_a_new_one() {
    let (dir, mut app) = game();
    let replace = |bytes: &[u8]| {
        let new = dir.path().join("new");
        std::fs::write(&new, bytes).unwrap();
        std::fs::rename(new, dir.path().join("music.ogg")).unwrap();
    };
    replace(&long_ogg());
    let music = app.world_mut().spawn(Sound::music("music.ogg")).id();
    let problem = |app: &App| {
        let sounds = app.world().resource::<Sounds>();
        sounds.problems().next().map(str::to_owned)
    };
    let wait = |app: &mut App, done: &dyn Fn(&App) -> bool| {
        let start = std::time::Instant::now();
        while !done(app) {
            assert!(start.elapsed() < Duration::from_secs(20));
            app.frame(Duration::from_millis(10));
            std::thread::sleep(Duration::from_millis(1));
        }
    };
    wait(&mut app, &|app| state(app, music).time > 0.1);
    assert_eq!(problem(&app), None);

    // It loops into a file that has nothing to play after its start.
    let broken = [b"OggS".to_vec(), vec![0; 300_000]].concat();
    replace(&broken);
    wait(&mut app, &|app| problem(app).is_some());
    assert!(problem(&app).unwrap().starts_with("music.ogg: "));
    seconds(&mut app, 0.5);
    assert!(!state(&app, music).finished);
    assert_eq!(app.world().resource::<Sounds>().playing(), 0);

    replace(&long_ogg());
    wait(&mut app, &|app| {
        app.world().resource::<Sounds>().playing() == 1 && problem(app).is_none()
    });
}

#[test]
fn many_effects_at_once_never_stop_the_music() {
    let (_dir, mut app) = game();
    let music = app.world_mut().spawn(Sound::music("half.wav")).id();
    for _ in 0..40 {
        for _ in 0..10 {
            app.world_mut().spawn(Sound::once("half.wav"));
        }
        seconds(&mut app, 0.05);
    }
    assert!(!state(&app, music).finished && state(&app, music).time > 0.0);
    seconds(&mut app, 1.0);
    let left = app.world_mut().query::<&Sound>().iter(app.world()).count();
    assert_eq!(left, 1);
}
