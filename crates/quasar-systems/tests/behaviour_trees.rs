//! Entities that decide by a file.
use quasar_components::behaviour::{BehaviourAppExt, Dice};
use quasar_components::{AssetRoot, BehaviourTree, ComponentsPlugin, Persistent, Transform};
use quasar_ecs::prelude::*;
use quasar_reflect::{reflect_get, reflect_set};
use quasar_runtime::App;
use quasar_systems::behaviour_trees::{
    Act, BehaviourTreeAppExt, BehaviourTreePlugin, BehaviourTreeState, BehaviourTrees, Fact,
    Outcome, Status,
};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// What happened, in order.
#[derive(Resource, Default)]
struct Log(Vec<String>);

#[derive(Component, Default, Serialize, Deserialize)]
struct Hunger(f32);

#[derive(Default, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Say {
    text: String,
    /// Goes on for so long.
    seconds: f32,
}

fn say(In(say): In<Act<Say>>, mut log: ResMut<Log>) -> Outcome {
    if say.step.is_new {
        log.0.push(say.text.clone());
    }
    if say.step.seconds + say.step.delta < say.seconds {
        Outcome::Running
    } else {
        Outcome::Done
    }
}

fn hush(In(say): In<Act<Say>>, mut log: ResMut<Log>) {
    log.0.push(format!("-{}", say.text));
}

/// Is gone.
#[derive(Default, Serialize, Deserialize)]
struct Leave;

fn leave(In(leave): In<Act<Leave>>, mut commands: Commands) {
    commands.entity(leave.me).despawn();
}

#[derive(Default, Serialize, Deserialize)]
struct Hungry;

fn hungry(In(hungry): In<Fact<Hungry>>, all: Query<&Hunger>) -> f32 {
    all.get(hungry.me).map_or(0.0, |hunger| hunger.0)
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Others {
    at_least: usize,
}

fn others(In(others): In<Fact<Others>>, all: Query<Entity, With<BehaviourTree>>) -> bool {
    all.iter().filter(|e| *e != others.me).count() >= others.at_least
}

struct Files(PathBuf);

impl Files {
    fn new(name: &str) -> Self {
        let folder =
            std::env::temp_dir().join(format!("quasar-trees-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        Self(folder)
    }
    fn write(&self, name: &str, json: &str) {
        std::fs::write(self.0.join(name), json).unwrap();
    }
    fn app(&self) -> App {
        let mut app = App::new();
        app.add_plugins((ComponentsPlugin, BehaviourTreePlugin))
            .insert_resource(AssetRoot::folder(&self.0))
            .init_resource::<Log>()
            .add_action::<Say, _, _>(say)
            .on_stop::<Say, _>(hush)
            .add_action::<Leave, _, _>(leave)
            .add_fact::<Hungry, _, _>(hungry)
            .add_fact::<Others, _, _>(others);
        app
    }
}

impl Drop for Files {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn said(app: &mut App, ticks: u64) -> String {
    app.run_ticks(ticks);
    std::mem::take(&mut app.world_mut().resource_mut::<Log>().0).join(" ")
}

const CAT: &str = r#"{"kind": "selector", "of": [
    {"kind": "when", "if": [{"fact": "Hungry", "above": 0.5}],
     "then": {"kind": "do", "action": {"Say": {"text": "meow", "seconds": 100}}}},
    {"kind": "do", "action": {"Say": {"text": "purr", "seconds": 100}}}]}"#;

fn cat(app: &mut App) -> Entity {
    let tree = BehaviourTree::new("cat.tree.json");
    app.world_mut().spawn((tree, Hunger(0.0))).id()
}

#[test]
fn a_file_decides_with_the_actions_of_the_game() {
    let files = Files::new("decides");
    files.write("cat.tree.json", CAT);
    let mut app = files.app();
    let cat = cat(&mut app);
    assert_eq!(said(&mut app, 5), "purr");
    app.world_mut().get_mut::<Hunger>(cat).unwrap().0 = 1.0;
    assert_eq!(said(&mut app, 5), "-purr meow");
    let state = app.world().get::<BehaviourTreeState>(cat).unwrap();
    assert_eq!(state.running().collect::<Vec<_>>(), ["Say"]);
    let all: Vec<_> = state.nodes().map(|(n, s, _)| (n.kind, s)).collect();
    assert_eq!(all[2], ("do", Status::Running));
    assert_eq!(all[3], ("do", Status::Idle));
    // Without a file it stops.
    app.world_mut()
        .get_mut::<BehaviourTree>(cat)
        .unwrap()
        .file
        .clear();
    assert_eq!(said(&mut app, 5), "-meow");
}

#[test]
fn a_changed_file_starts_over_and_a_wrong_one_says_why() {
    let files = Files::new("changes");
    files.write("cat.tree.json", CAT);
    let mut app = files.app();
    cat(&mut app);
    assert_eq!(said(&mut app, 2), "purr");
    let write = |json: &str| {
        std::thread::sleep(std::time::Duration::from_millis(1050));
        files.write("cat.tree.json", json);
    };
    write(&CAT.replace("purr", "snore"));
    assert_eq!(said(&mut app, 2), "-purr snore");
    write(r#"{"kind": "do", "action": "Fly"}"#);
    assert_eq!(said(&mut app, 2), "-snore");
    let trees = app.world().resource::<BehaviourTrees>();
    let (file, why) = trees.problems().next().unwrap();
    assert_eq!(file, "cat.tree.json");
    assert_eq!(why, "the game has no action 'Fly'; it has Say, Leave");
}

#[test]
fn mistakes_in_files_are_explained() {
    let app = Files::new("mistakes").app();
    let trees = app.world().resource::<BehaviourTrees>();
    assert_eq!(trees.check(CAT), Ok(()));
    for (json, why) in [
        (
            r#"{"kind": "do", "action": {"Say": {"txt": "a"}}}"#,
            "action Say: unknown field `txt`",
        ),
        (
            r#"{"kind": "do", "action": {"Say": {}, "Leave": {}}}"#,
            "a node has one action",
        ),
        (
            r#"{"kind": "do", "action": 5}"#,
            "expected a name, or {name: its fields}",
        ),
        (
            r#"{"kind": "when", "if": [{"fact": "Say"}]}"#,
            "the game has no fact 'Say'; it has Hungry, Others",
        ),
        (r#"{"kind": "wait", "seconds": -1}"#, "node 0: "),
    ] {
        let found = trees.check(json).unwrap_err();
        assert!(found.contains(why), "{found}");
    }
    let names: Vec<_> = trees
        .actions()
        .map(|(name, fields)| format!("{name} {fields}"))
        .collect();
    assert_eq!(names, [r#"Say {"seconds":0.0,"text":""}"#, "Leave {}"]);
}

#[test]
fn everyone_decides_in_turn_and_sees_who_is_gone() {
    let files = Files::new("turns");
    files.write(
        "one.tree.json",
        r#"{"kind": "selector", "of": [
            {"kind": "when", "if": [{"fact": {"Others": {"at_least": 1}}}],
             "then": {"kind": "do", "action": "Leave"}},
            {"kind": "do", "action": {"Say": {"text": "alone", "seconds": 9}}}]}"#,
    );
    let mut app = files.app();
    for _ in 0..5 {
        app.world_mut().spawn(BehaviourTree::new("one.tree.json"));
    }
    assert_eq!(said(&mut app, 1), "alone");
}

#[test]
fn deciding_less_often_is_spread_over_the_ticks() {
    let files = Files::new("often");
    files.write(
        "a.tree.json",
        r#"{"kind": "do", "action": {"Say": {"text": "a", "seconds": 0.5}}}"#,
    );
    let mut app = files.app();
    for _ in 0..4 {
        app.world_mut().spawn(BehaviourTree {
            every_ticks: 4,
            ..BehaviourTree::new("a.tree.json")
        });
    }
    for _ in 0..4 {
        assert_eq!(said(&mut app, 1), "a");
    }
    // Seconds are the same however often it decides.
    assert_eq!(said(&mut app, 12), "a a a a");
}

#[test]
fn what_it_does_is_saved() {
    let files = Files::new("saved");
    files.write("cat.tree.json", CAT);
    let mut app = files.app();
    let first = cat(&mut app);
    app.world_mut().entity_mut(first).insert(Persistent);
    assert_eq!(said(&mut app, 3), "purr");
    let state = reflect_get(app.world(), first, "BehaviourTreeState").unwrap();
    let second = cat(&mut app);
    reflect_set(app.world_mut(), second, "BehaviourTreeState", state).unwrap();
    // It goes on and doesn't begin again.
    assert_eq!(said(&mut app, 3), "");
    app.world_mut().get_mut::<Hunger>(second).unwrap().0 = 1.0;
    assert_eq!(said(&mut app, 1), "-purr meow");
}

/// Trees are one behaviour among those of the game.
#[test]
fn behaviours_come_before_and_after_it() {
    #[derive(Component, Serialize, Deserialize)]
    struct Grows;
    let files = Files::new("among");
    files.write("cat.tree.json", CAT);
    let mut app = files.app();
    let grow = |In(me): In<Entity>, mut all: Query<&mut Hunger>| {
        all.get_mut(me).unwrap().0 = 1.0;
    };
    app.add_behaviour_before::<Grows, BehaviourTree, _>(grow);
    let cat = cat(&mut app);
    app.world_mut()
        .entity_mut(cat)
        .insert((Grows, Transform::default()));
    assert_eq!(said(&mut app, 1), "meow");
    assert!(app.world().get::<Dice>(cat).is_some());
}
