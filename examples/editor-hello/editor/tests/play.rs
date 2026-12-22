//! Play mode runs the game's own plugin on a copy of the scene.
use quasar::editor::{ActionRequest, PlayMode};
use serde_json::json;

fn act(e: &mut quasar::editor::Editor, action: &str, args: serde_json::Value) -> serde_json::Value {
    e.perform(ActionRequest::new(action, args)).unwrap()
}

#[test]
fn the_play_world_runs_the_game_systems_and_leaves_the_scene_alone() {
    // The project is found from the package folder's parent.
    let context = quasar::editor::game_context(editor_hello::HelloGame).unwrap();
    let project = context
        .project
        .clone()
        .expect("quasar.toml above the package");
    let path = project.main_scene_path();
    let scene = quasar::editor::cli::load_or_new(&path).unwrap();
    let before = scene.to_text();
    let mut e = context.editor(scene, Some(path)).unwrap();

    act(&mut e, "play", json!({}));
    assert_eq!(e.state().play.mode, PlayMode::Playing);
    // Real-time frames advance the play world.
    for _ in 0..30 {
        e.advance(1.0 / 60.0).unwrap();
    }
    assert!(e.state().play.tick > 0);
    let live = e.live_scene().expect("a live scene while playing");
    let turned = live.get("spinner:Transform.rotation").unwrap()[1]
        .as_f64()
        .unwrap();
    assert!(turned > 0.0);
    // Live values through the inspector API, and edits refused.
    let values = e.live_components("spinner").unwrap();
    assert!(values.contains_key("Spin"));
    assert!(
        e.perform(ActionRequest::new(
            "transform.translate",
            json!({"ids": ["spinner"], "delta": [1, 0, 0]})
        ))
        .is_err()
    );
    // Pause freezes the clock; step runs exact ticks.
    act(&mut e, "pause", json!({}));
    let tick = e.state().play.tick;
    for _ in 0..10 {
        e.advance(1.0 / 60.0).unwrap();
    }
    assert_eq!(e.state().play.tick, tick);
    assert_eq!(
        act(&mut e, "step", json!({"ticks": 5}))["tick"],
        json!(tick + 5)
    );

    act(&mut e, "stop", json!({}));
    assert_eq!(e.state().play.mode, PlayMode::Stopped);
    assert!(e.live_scene().is_none());
    assert_eq!(e.scene().to_text(), before);
}

#[test]
fn the_game_can_play_as_its_own_process() {
    let context = quasar::editor::game_context(editor_hello::HelloGame).unwrap();
    let project = context.project.clone().unwrap();
    assert!(project.play_command.is_some());
    let path = project.main_scene_path();
    let scene = quasar::editor::cli::load_or_new(&path).unwrap();
    let before = scene.to_text();
    let mut e = context.editor(scene, Some(path)).unwrap();

    act(&mut e, "play", json!({"process": true}));
    assert!(e.state().play.process);
    act(&mut e, "pause", json!({}));
    let tick = e.state().play.tick;
    assert_eq!(
        act(&mut e, "step", json!({"ticks": 10}))["tick"],
        json!(tick + 10)
    );
    let live = e.live_scene().expect("the process's scene");
    assert!(
        live.get("spinner:Transform.rotation").unwrap()[1]
            .as_f64()
            .unwrap()
            > 0.0
    );
    assert!(e.live_components("coin").unwrap().contains_key("Pickup"));
    // Keep the process's values as one undoable edit.
    let kept = act(&mut e, "stop", json!({"keep": true}));
    assert!(kept["kept"].as_u64().unwrap() >= 1, "{kept}");
    assert!(!e.state().play.process);
    act(&mut e, "undo", json!({}));
    assert_eq!(e.scene().to_text(), before);
}

#[test]
fn separate_process_play_restarts_when_watched_game_code_changes() {
    let context = quasar::editor::game_context(editor_hello::HelloGame).unwrap();
    let project = context.project.clone().unwrap();
    let path = project.main_scene_path();
    let scene = quasar::editor::cli::load_or_new(&path).unwrap();
    let mut e = context.editor(scene, Some(path)).unwrap();
    // Watch a scratch folder instead of game/src, so the test edits nothing real.
    let watched = tempfile::tempdir().unwrap();
    std::fs::write(watched.path().join("lib.rs"), "// v1").unwrap();
    let host = quasar::editor::play::ProcessPlay::new(
        project.play_command.clone().unwrap(),
        project.root.clone(),
    )
    .with_watch(vec![watched.path().to_path_buf()]);
    e.set_process_play_host(Some(Box::new(host)));

    act(&mut e, "play", json!({"process": true}));
    act(&mut e, "pause", json!({}));
    act(&mut e, "step", json!({"ticks": 40}));
    act(&mut e, "play", json!({"process": true}));
    assert!(e.state().play.tick >= 40);
    std::thread::sleep(std::time::Duration::from_millis(1100));
    std::fs::write(watched.path().join("lib.rs"), "// v2").unwrap();
    std::thread::sleep(std::time::Duration::from_millis(600));
    e.advance(1.0 / 60.0).unwrap();
    // The game started again from the edited scene.
    act(&mut e, "pause", json!({}));
    assert!(e.state().play.tick < 40, "tick {}", e.state().play.tick);
    let tick = e.state().play.tick;
    assert_eq!(
        act(&mut e, "step", json!({"ticks": 3}))["tick"],
        json!(tick + 3)
    );
    act(&mut e, "stop", json!({}));
}

/// In a window, starting the game must not hold the editor up: `play`
/// returns at once, `advance` finishes the start, a pause asked for
/// meanwhile holds, and a game that never comes up ends play and says why.
#[cfg(unix)]
#[test]
fn a_window_goes_on_while_the_game_is_built() {
    use std::time::{Duration, Instant};
    let context = quasar::editor::game_context(editor_hello::HelloGame).unwrap();
    let project = context.project.clone().unwrap();
    let path = project.main_scene_path();
    let play = |command: Vec<String>| {
        let scene = quasar::editor::cli::load_or_new(&path).unwrap();
        let mut e = context.editor(scene, Some(path.clone())).unwrap();
        e.set_process_play_host(Some(Box::new(quasar::editor::play::ProcessPlay::new(
            command,
            project.root.clone(),
        ))));
        e.set_windowed(true);
        let asked = Instant::now();
        act(&mut e, "play", json!({"process": true}));
        assert!(asked.elapsed() < Duration::from_secs(1));
        assert!(e.play_starting());
        assert_eq!(e.state_json()["play_starting"], json!(true));
        e
    };
    let wait = |e: &mut quasar::editor::Editor| -> Result<(), String> {
        let asked = Instant::now();
        while e.play_starting() {
            assert!(asked.elapsed() < Duration::from_secs(300));
            e.advance(0.02)?;
            std::thread::sleep(Duration::from_millis(20));
        }
        Ok(())
    };

    // `env` keeps the test's game from opening a window.
    let mut command = vec!["env".to_owned(), "QUASAR_HEADLESS=1".to_owned()];
    command.extend(project.play_command.clone().unwrap());
    let mut e = play(command);
    wait(&mut e).unwrap();
    act(&mut e, "play.input", json!({"events": "tap Space"}));
    act(&mut e, "pause", json!({}));
    let tick = e.state().play.tick;
    assert_eq!(
        act(&mut e, "step", json!({"ticks": 2}))["tick"],
        json!(tick + 2)
    );
    act(&mut e, "stop", json!({}));

    let mut e = play(vec!["sh".into(), "-c".into(), "sleep 0.3; exit 3".into()]);
    let why = wait(&mut e).unwrap_err();
    assert!(why.contains("did not build or start"), "{why}");
    assert_eq!(e.state().play.mode, quasar::editor::PlayMode::Stopped);

    // Stopping cancels a start at once.
    let mut e = play(vec!["sleep".into(), "60".into()]);
    let asked = Instant::now();
    act(&mut e, "stop", json!({}));
    assert!(asked.elapsed() < Duration::from_secs(1));
}
