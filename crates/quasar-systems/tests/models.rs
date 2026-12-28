//! Models that are animated without a renderer.
use quasar_animation::Marker;
use quasar_components::animator::{Animator, AnimatorClip, Blend, MotionMatching};
use quasar_components::physics::{Character, Collider};
use quasar_components::{
    Animation, AnimationEvent, AnimationEvents, AnimationState, AssetRoot, BoneChange,
    ComponentsPlugin, Mesh, MovesBone, OnBone, RootMotion, RootMoved, RootMoves, Shape, Transform,
};
use quasar_ecs::prelude::*;
use quasar_math::{Quat, Vec3};
use quasar_runtime::{App, Clock, PostTick};
use quasar_systems::models::{DrawnPoses, ModelPlugin, Models};
use quasar_systems::physics::PhysicsPlugin;
use std::time::Duration;

/// Hips with an arm of two bones along X, and a clip `walk` that takes them
/// two units along Z in a second.
fn folder() -> tempfile::TempDir {
    let folder = tempfile::tempdir().unwrap();
    let numbers = [
        // The times and places of the hips, and a triangle.
        0.0f32, 1.0, 0.0, 1.0, 0.0, 0.0, 1.0, 2.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0,
    ];
    let bytes: Vec<u8> = numbers.iter().flat_map(|n| n.to_le_bytes()).collect();
    std::fs::write(folder.path().join("walker.bin"), bytes).unwrap();
    let model = r#"{
        "asset": {"version": "2.0"},
        "scene": 0, "scenes": [{"nodes": [0]}],
        "nodes": [
            {"name": "hips", "mesh": 0, "children": [1], "translation": [0, 1, 0]},
            {"name": "upper", "children": [2]},
            {"name": "lower", "children": [3], "translation": [1, 0, 0]},
            {"name": "hand", "translation": [1, 0, 0]}
        ],
        "buffers": [{"uri": "walker.bin", "byteLength": 68}],
        "bufferViews": [
            {"buffer": 0, "byteOffset": 0, "byteLength": 8},
            {"buffer": 0, "byteOffset": 8, "byteLength": 24},
            {"buffer": 0, "byteOffset": 32, "byteLength": 36}
        ],
        "meshes": [{"primitives": [{"attributes": {"POSITION": 2}}]}],
        "accessors": [
            {"bufferView": 0, "componentType": 5126, "count": 2, "type": "SCALAR", "min": [0], "max": [1]},
            {"bufferView": 1, "componentType": 5126, "count": 2, "type": "VEC3"},
            {"bufferView": 2, "componentType": 5126, "count": 3, "type": "VEC3", "min": [0, 0, 0], "max": [1, 1, 0]}
        ],
        "animations": [{
            "name": "walk",
            "samplers": [{"input": 0, "output": 1}],
            "channels": [{"sampler": 0, "target": {"node": 0, "path": "translation"}}]
        }]
    }"#;
    std::fs::write(folder.path().join("walker.gltf"), model).unwrap();
    folder
}

fn app(folder: &tempfile::TempDir) -> App {
    let mut app = App::new();
    app.insert_resource(AssetRoot::folder(folder.path()));
    app.add_plugins((ComponentsPlugin, PhysicsPlugin::three_d(), ModelPlugin));
    app.world().resource::<Models>().get("walker.gltf").unwrap();
    app
}

fn walker() -> (Mesh, Animation) {
    let mesh = Mesh {
        shape: Shape::Model("walker.gltf".into()),
        ..Mesh::default()
    };
    (mesh, Animation::new("walk"))
}

fn ticks(app: &mut App, count: u32) {
    let step = app.world().resource::<Clock>().step_duration();
    for _ in 0..count {
        app.frame(step);
    }
}

fn place(app: &App, entity: Entity) -> Vec3 {
    app.world().get::<Transform>(entity).unwrap().translation
}

/// Where a bone of `entity` is drawn, in the model's space.
fn bone(app: &App, entity: Entity, name: &str) -> Vec3 {
    let pose = app.world().resource::<DrawnPoses>().get(entity).unwrap();
    let matrix = pose.model.node(&pose.matrices(), name).unwrap();
    Vec3::new(matrix[3][0], matrix[3][1], matrix[3][2])
}

#[test]
fn a_server_without_a_renderer_hears_the_clips() {
    let folder = folder();
    let mut app = app(&folder);
    let marks = [("walk".into(), vec![Marker::new(0.5, "step")])];
    let marks = AnimationEvents {
        clips: marks.into(),
    };
    app.world_mut().spawn((walker(), marks));
    #[derive(Resource, Default)]
    struct Heard(u32);
    app.init_resource::<Heard>().add_systems(
        PostTick,
        |mut events: MessageReader<AnimationEvent>, mut heard: ResMut<Heard>| {
            heard.0 += events.read().filter(|e| e.event == "step").count() as u32;
        },
    );
    let rate = app.world().resource::<Clock>().rate() as u32;
    ticks(&mut app, rate * 3);
    assert_eq!(app.world().resource::<Heard>().0, 3);
}

#[test]
fn root_motion_moves_the_entity_and_the_feet_stay_put() {
    let folder = folder();
    let mut app = app(&folder);
    let turned = Transform {
        rotation: Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
        scale: Vec3::splat(0.5),
        ..Transform::from_xyz(3.0, 0.0, 0.0)
    };
    let own = app
        .world_mut()
        .spawn((walker(), turned, RootMotion::default()))
        .id();
    let told = RootMotion {
        moves: RootMoves::Nothing,
        ..RootMotion::default()
    };
    let told = app.world_mut().spawn((walker(), told)).id();
    let still = app.world_mut().spawn(walker()).id();
    let rate = app.world().resource::<Clock>().rate() as u32;
    // Over the end of the clip more than once.
    ticks(&mut app, rate * 5 / 2);
    // Turned towards X, and half as big.
    let at = place(&app, own);
    assert!(at.distance(Vec3::new(5.5, 0.0, 0.0)) < 1e-3, "{at}");
    assert!(bone(&app, own, "hips").distance(Vec3::Y) < 1e-3);
    assert_eq!(place(&app, told), Vec3::ZERO);
    let moved = app.world().get::<RootMoved>(told).unwrap().translation;
    assert!(
        moved.distance(Vec3::Z * 2.0 / rate as f32) < 1e-3,
        "{moved}"
    );
    // Without it the picture walks away and the entity doesn't.
    assert!(bone(&app, still, "hips").z > 0.9);
    // Standing still, it goes nowhere.
    app.world_mut().get_mut::<Animation>(own).unwrap().playing = false;
    ticks(&mut app, 1);
    let at = place(&app, own);
    ticks(&mut app, 5);
    assert_eq!(place(&app, own), at);
}

#[test]
fn walls_stop_a_character_with_root_motion() {
    let folder = folder();
    let mut app = app(&folder);
    let world = app.world_mut();
    let block = |at: Transform, size: Vec3| (at, Collider::cuboid(size.x, size.y, size.z));
    world.spawn(block(
        Transform::from_xyz(0.0, -0.5, 0.0),
        Vec3::new(50.0, 1.0, 50.0),
    ));
    world.spawn(block(
        Transform::from_xyz(0.0, 1.0, 5.0),
        Vec3::new(10.0, 4.0, 1.0),
    ));
    let motion = RootMotion {
        moves: RootMoves::Character,
        ..RootMotion::default()
    };
    let hero = world
        .spawn((
            walker(),
            motion,
            Character::default(),
            Collider::capsule(0.4, 1.8),
            Transform::from_xyz(0.0, 1.0, 0.0),
        ))
        .id();
    let rate = app.world().resource::<Clock>().rate() as u32;
    ticks(&mut app, rate);
    let at = place(&app, hero);
    assert!((at.z - 2.0).abs() < 0.2, "{at}");
    ticks(&mut app, rate * 4);
    let at = place(&app, hero);
    assert!((3.9..4.15).contains(&at.z), "the wall is at 4.5: {at}");
}

#[test]
fn bones_go_where_things_in_the_model_are() {
    let folder = folder();
    let mut app = app(&folder);
    let world = app.world_mut();
    let hero = world
        .spawn((walker(), Transform::from_xyz(9.0, 0.0, 0.0)))
        .id();
    world.get_mut::<Animation>(hero).unwrap().playing = false;
    let grip = world
        .spawn((
            MovesBone::new("hand", BoneChange::REACH),
            Transform::from_xyz(0.5, 2.0, 0.5),
            ChildOf(hero),
        ))
        .id();
    ticks(&mut app, 1);
    let there = Vec3::new(0.5, 2.0, 0.5);
    assert!(bone(&app, hero, "hand").distance(there) < 1e-3);
    // Half of it, and then none.
    app.world_mut().get_mut::<MovesBone>(grip).unwrap().weight = 0.0;
    ticks(&mut app, 1);
    let rest = Vec3::new(2.0, 1.0, 0.0);
    assert!(bone(&app, hero, "hand").distance(rest) < 1e-3);
    // On something that hangs on another bone: it comes along, also when
    // that bone is moved before.
    let world = app.world_mut();
    world.spawn((
        MovesBone {
            order: -1,
            ..MovesBone::new("hips", BoneChange::Add)
        },
        Transform::from_xyz(0.0, 1.0, 0.0),
        ChildOf(hero),
    ));
    let bag = world
        .spawn((
            OnBone::new("hips"),
            Transform::from_xyz(0.0, 0.0, 1.0),
            ChildOf(hero),
        ))
        .id();
    world.despawn(grip);
    world.spawn((
        MovesBone::new("hand", BoneChange::REACH),
        Transform::from_xyz(0.5, 0.0, 0.0),
        ChildOf(bag),
    ));
    ticks(&mut app, 2);
    let hand = bone(&app, hero, "hand");
    assert!(hand.distance(Vec3::new(0.5, 2.0, 1.0)) < 1e-3, "{hand}");
}

#[test]
fn poses_are_drawn_between_ticks() {
    let folder = folder();
    let mut app = app(&folder);
    let walker = app.world_mut().spawn(walker()).id();
    let step = app.world().resource::<Clock>().step_duration();
    let mut before = None::<f32>;
    // Four frames to a tick: it moves the same way in each, also around the
    // end of the clip.
    for frame in 0..200u32 {
        app.frame(if frame == 0 { Duration::ZERO } else { step / 4 });
        let now = bone(&app, walker, "hips").z;
        if let Some(before) = before.filter(|_| frame > 12) {
            let moved = (now - before).rem_euclid(2.0);
            let even = step.as_secs_f32() / 4.0 * 2.0;
            assert!(
                (moved - even).abs() < 1e-3,
                "{moved} for {even}, frame {frame}"
            );
        }
        before = Some(now);
    }
    let state = app.world().get::<AnimationState>(walker).unwrap();
    assert!(state.time < state.duration);
}

#[test]
fn a_blend_moves_the_entity_as_fast_as_its_clips_together() {
    let folder = folder();
    let mut app = app(&folder);
    let blend = Blend::new(["speed"])
        .with_speed([0.0], "walk", 0.5)
        .with([1.0], "walk")
        .with([2.0], "swim"); // Not in the file.
    let animator = Animator::default()
        .with_blend("move", blend)
        .with_state("moving", AnimatorClip::new("move"));
    let marks = [("walk".into(), vec![Marker::new(0.5, "step")])];
    let marks = AnimationEvents {
        clips: marks.into(),
    };
    let hero = (walker().0, animator, marks, RootMotion::default());
    let hero = app.world_mut().spawn(hero).id();
    #[derive(Resource, Default)]
    struct Heard(u32);
    app.init_resource::<Heard>().add_systems(
        PostTick,
        |mut events: MessageReader<AnimationEvent>, mut heard: ResMut<Heard>| {
            heard.0 += events.read().count() as u32;
        },
    );
    let set = |app: &mut App, speed: f32| {
        let mut hero = app.world_mut().entity_mut(hero);
        hero.get_mut::<Animator>().unwrap().set("speed", speed);
    };
    let rate = app.world().resource::<Clock>().rate() as u32;
    // Two units in two seconds, then in one, and in 1.5 with both.
    let mut last = 0.0;
    for (speed, seconds, way) in [(0.0, 2, 2.0), (1.0, 2, 4.0), (0.5, 3, 4.0), (5.0, 1, 2.0)] {
        set(&mut app, speed);
        ticks(&mut app, rate * seconds);
        let now = place(&app, hero).z;
        assert!((now - last - way).abs() < 0.01, "{speed}: {}", now - last);
        last = now;
    }
    assert_eq!(app.world().resource::<Heard>().0, 6);
    let state = app.world().get::<AnimationState>(hero).unwrap();
    assert_eq!((state.clip.as_str(), state.mix.parts().len()), ("move", 2));
}

#[test]
fn motion_matching_plays_or_falls_back_to_a_clip() {
    let folder = folder();
    let mut app = app(&folder);
    let marks = [("walk".into(), vec![Marker::new(0.5, "step")])];
    let marks = AnimationEvents {
        clips: marks.into(),
    };
    let spawn = |app: &mut App, bone: &str| {
        let how = MotionMatching::new(["walk"], [bone]);
        let mut animator = Animator::default().with_matching("go", how);
        animator.set("ahead", 2.0);
        let (mesh, _) = walker();
        let figure = (mesh, Animation::new("go"), animator, marks.clone());
        app.world_mut().spawn((figure, RootMotion::default())).id()
    };
    let matches = spawn(&mut app, "hand");
    let without_bone = spawn(&mut app, "hoof");
    let still = spawn(&mut app, "hand");
    app.world_mut().entity_mut(still).remove::<RootMotion>();
    #[derive(Resource, Default)]
    struct Heard(Vec<Entity>);
    app.init_resource::<Heard>().add_systems(
        PostTick,
        |mut events: MessageReader<AnimationEvent>, mut heard: ResMut<Heard>| {
            heard.0.extend(events.read().map(|e| e.entity));
        },
    );
    let rate = app.world().resource::<Clock>().rate() as u32;
    ticks(&mut app, rate * 13 / 5);
    // All walk; two of them with the clip as it is.
    for (figure, matched) in [(matches, true), (without_bone, false), (still, false)] {
        let state = app.world().get::<AnimationState>(figure).unwrap();
        assert_eq!(state.matched.is_empty(), !matched);
        assert_eq!((state.clip.as_str(), state.main_clip()), ("go", "walk"));
        assert!((state.time - 0.6).abs() < 0.01, "{}", state.time);
        let heard = &app.world().resource::<Heard>().0;
        assert_eq!(heard.iter().filter(|e| **e == figure).count(), 3);
        let way = if figure == still { 0.0 } else { 5.2 };
        assert!((place(&app, figure).z - way).abs() < 0.01);
    }
    // It fades out like a clip.
    app.world_mut()
        .get_mut::<Animation>(matches)
        .unwrap()
        .play("walk");
    ticks(&mut app, 1);
    let state = app.world().get::<AnimationState>(matches).unwrap();
    let parts: Vec<_> = state.clips().map(|c| (c.clip, c.weight)).collect();
    assert!(parts.len() == 2 && parts[0].1 > parts[1].1, "{parts:?}");
    assert!((parts[0].1 + parts[1].1 - 1.0).abs() < 1e-5);
    ticks(&mut app, rate);
    let state = app.world().get::<AnimationState>(matches).unwrap();
    assert!(state.matched.is_empty() && state.clips().count() == 1);
}

#[test]
fn a_model_file_shares_the_clips_of_another_model() {
    let folder = folder();
    let write = |name: &str, text: &str| std::fs::write(folder.path().join(name), text).unwrap();
    // Twice as large, with other names, and without any shape.
    write(
        "giant.gltf",
        r#"{
        "asset": {"version": "2.0"},
        "nodes": [
            {"name": "Pelvis", "children": [1], "translation": [0, 2, 0]},
            {"name": "Arm", "children": [2]},
            {"name": "Forearm", "children": [3], "translation": [2, 0, 0]},
            {"name": "Fist", "translation": [2, 0, 0]}
        ],
        "buffers": [{"uri": "walker.bin", "byteLength": 68}],
        "bufferViews": [
            {"buffer": 0, "byteOffset": 0, "byteLength": 8},
            {"buffer": 0, "byteOffset": 8, "byteLength": 24}
        ],
        "accessors": [
            {"bufferView": 0, "componentType": 5126, "count": 2, "type": "SCALAR", "min": [0], "max": [1]},
            {"bufferView": 1, "componentType": 5126, "count": 2, "type": "VEC3"}
        ],
        "animations": [{
            "name": "stride",
            "samplers": [{"input": 0, "output": 1}],
            "channels": [{"sampler": 0, "target": {"node": 0, "path": "translation"}}]
        }]
    }"#,
    );
    let about = |bones: &str| {
        format!(
            r#"{{"model": "walker.gltf", "clips": [{{"from": "giant.gltf", "bones": {{{bones}}}}}]}}"#
        )
    };
    let bones = r#""hips": "Pelvis", "upper": "Arm", "lower": "Forearm", "hand": "Fist""#;
    write("walker.model.json", &about(bones));
    write("wrong.model.json", &about(r#""hips": "Head""#));
    let mut app = app(&folder);
    let models = app.world().resource::<Models>().clone();
    let model = models.get("walker.model.json").unwrap();
    let names: Vec<_> = model.clips().map(|c| c.0).collect();
    assert_eq!(names, ["walk", "stride"]);
    let wrong = models.get("wrong.model.json").unwrap_err();
    assert!(
        wrong.contains("giant.gltf") && wrong.contains("\"Head\""),
        "{wrong}"
    );
    // The giant lowers its hips by one in a second and walks two ahead.
    let mut hero = walker();
    hero.0.shape = Shape::Model("walker.model.json".into());
    hero.1 = Animation::new("stride");
    let hero = app.world_mut().spawn((hero, RootMotion::default())).id();
    let rate = app.world().resource::<Clock>().rate() as u32;
    ticks(&mut app, rate / 2);
    let at = place(&app, hero);
    assert!(
        (at.z - 0.5).abs() < 0.02,
        "half as large, half as far: {at}"
    );
}
