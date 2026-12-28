//! Clips that change components, without a renderer.
use quasar_components::animator::{Animator, AnimatorClip, Blend};
use quasar_components::{
    Animation, AnimationEvent, AssetRoot, ComponentsPlugin, Light, Material, PropertyClips,
    Transform,
};
use quasar_ecs::prelude::*;
use quasar_math::{Quat, Vec3};
use quasar_runtime::{App, Clock, PostTick};
use quasar_scene::ecs::SceneId;
use quasar_systems::models::ModelPlugin;
use quasar_systems::property_clips::{ClipSets, PropertyClipPlugin};

const DOOR: &str = r#"{
  "open": {
    "tracks": {
      "Transform.translation": {"keys": [[0, [0, 0, 0]], [1, [0, 4, 0]]]},
      "wheel:Transform.rotation": {"keys": [[0, [0, 0, 0]], [1, [0, 0, 720]]]},
      "lamp:Light.intensity": {"keys": [[0, 0], [1, 8]]},
      "lamp:Light.color": {"smooth": true, "keys": [[0, [1, 0, 0]], [1, [0, 1, 0]]]},
      "lamp:Light.shadows": {"keys": [[0, false], [0.75, true]]},
      "Material.roughness": {"keys": [[0, 1], [1, 0]]}
    },
    "markers": [{"time": 0.5, "name": "creak"}]
  },
  "shut": {"tracks": {"Transform.translation": {"keys": [[0, [0, 0, 0]]]}}},
  "wrong": {"tracks": {
    "Transform.scale": {"keys": [[0, [1, 1, 1]], [1, [3, 1, 1]]]},
    "Transform.weight": {"keys": [[0, 1], [1, 2]]},
    "lamp:Light.intensity": {"keys": [[0, true], [1, false]]},
    "lamp:Light.range": {"keys": [[0, 1], [1, 2]]},
    "bell:Light.range": {"keys": [[0, 1], [1, 2]]}
  }}
}"#;

struct Door {
    app: App,
    door: Entity,
    wheel: Entity,
    lamp: Entity,
    _folder: tempfile::TempDir,
}

#[derive(Resource, Default)]
struct Heard(Vec<String>);

fn door(animation: Animation) -> Door {
    let folder = tempfile::tempdir().unwrap();
    std::fs::write(folder.path().join("door.clips.json"), DOOR).unwrap();
    let mut app = App::new();
    app.insert_resource(AssetRoot::folder(folder.path()));
    app.add_plugins((ComponentsPlugin, ModelPlugin, PropertyClipPlugin));
    app.init_resource::<Heard>().add_systems(
        PostTick,
        |mut events: MessageReader<AnimationEvent>, mut heard: ResMut<Heard>| {
            heard.0.extend(events.read().map(|e| e.event.clone()));
        },
    );
    let world = app.world_mut();
    let clips = PropertyClips::new("door.clips.json");
    let door = (SceneId("hall/door".into()), clips, animation);
    let door = world
        .spawn((door, Transform::default(), Material::default()))
        .id();
    let wheel = (SceneId("hall/wheel".into()), Transform::default());
    let wheel = world.spawn((wheel, ChildOf(door))).id();
    let lamp = (SceneId("hall/lamp".into()), Light::default());
    let lamp = world.spawn((lamp, ChildOf(wheel))).id();
    Door {
        app,
        door,
        wheel,
        lamp,
        _folder: folder,
    }
}

impl Door {
    fn seconds(&mut self, seconds: f32) {
        let clock = self.app.world().resource::<Clock>();
        let (step, rate) = (clock.step_duration(), clock.rate() as f32);
        for _ in 0..(seconds * rate).round() as u32 {
            self.app.frame(step);
        }
    }

    fn at(&self, entity: Entity) -> Transform {
        *self.app.world().get(entity).unwrap()
    }

    fn lamp(&self) -> Light {
        *self.app.world().get(self.lamp).unwrap()
    }
}

#[test]
fn a_clip_moves_a_door_and_lights_its_lamp() {
    let mut door = door(Animation {
        clip: "open".into(),
        looping: false,
        ..Animation::default()
    });
    door.seconds(0.5);
    let close = |a: f32, b: f32| assert!((a - b).abs() < 0.01, "{a} {b}");
    close(door.at(door.door).translation.y, 2.0);
    let turned = Quat::from_rotation_z(std::f32::consts::TAU);
    assert!(door.at(door.wheel).rotation.angle_between(turned) < 0.01);
    let lamp = door.lamp();
    close(lamp.intensity, 4.0);
    close(lamp.color[0], 0.5);
    assert!(!lamp.shadows);
    // What it doesn't name stays.
    assert_eq!(lamp.range, Light::default().range);
    let material = |d: &Door| d.app.world().get::<Material>(d.door).unwrap().roughness;
    close(material(&door), 0.5);
    door.seconds(1.0);
    assert_eq!(door.at(door.door).translation, Vec3::Y * 4.0);
    assert_eq!(material(&door), 0.0);
    assert!(door.lamp().shadows);
    assert_eq!(door.app.world().resource::<Heard>().0, ["creak"]);
    // It has ended: now the game can move it.
    let own = Transform::from_xyz(7.0, 0.0, 0.0);
    let (world, entity) = (door.app.world_mut(), door.door);
    world.entity_mut(entity).insert(own);
    door.seconds(0.2);
    assert_eq!(door.at(door.door), own);
}

#[test]
fn clips_fade_and_blend() {
    let mut door = door(Animation {
        clip: "open".into(),
        looping: false,
        fade: 1.0,
        ..Animation::default()
    });
    door.seconds(1.5);
    let entity = door.door;
    let play = |door: &mut Door, clip: &str| {
        let world = door.app.world_mut();
        world.get_mut::<Animation>(entity).unwrap().play(clip);
    };
    play(&mut door, "shut");
    door.seconds(0.5);
    let y = door.at(entity).translation.y;
    assert!((y - 2.0).abs() < 0.1, "halfway back: {y}");
    door.seconds(0.6);
    assert_eq!(door.at(entity).translation.y, 0.0);
    // A lamp that nothing changes now stays as it was.
    assert_eq!(door.lamp().intensity, 8.0);
    let blend = Blend::new(["wide"]).with([0.0], "shut").with([1.0], "open");
    let mut animator = Animator::default()
        .with_blend("ajar", blend)
        .with_state("ajar", AnimatorClip::once("ajar"));
    animator.set("wide", 0.25);
    door.app.world_mut().entity_mut(entity).insert(animator);
    door.seconds(3.0);
    assert!((door.at(entity).translation.y - 1.0).abs() < 1e-4);
}

#[test]
fn what_does_not_fit_leaves_the_rest_alone() {
    let mut door = door(Animation::new("wrong"));
    door.seconds(0.5);
    let range = Light {
        range: 1.5,
        ..Light::default()
    };
    assert_eq!(door.lamp(), range);
    assert_eq!(door.at(door.door).scale, Vec3::new(2.0, 1.0, 1.0));
    let sets = door.app.world().resource::<ClipSets>();
    assert_eq!(sets.problems().count(), 0);
}
