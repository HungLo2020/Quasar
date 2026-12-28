#![cfg(feature = "math")]
//! Two figures of different build that share clips.
use quasar_animation::{
    Bone, BoneMap, Clip, Interpolation, Keyframe, Marker, MovedBones, Retarget, Skeleton,
    SkeletonPose, Track, Transform, Value,
};
use quasar_math::{Quat, Vec3};
use std::f32::consts::{FRAC_PI_2, PI};

fn bone(name: &str, parent: Option<usize>, at: [f32; 3], turn: Quat) -> Bone {
    let rest = Transform {
        translation: at,
        rotation: turn.to_array(),
        ..Transform::default()
    };
    Bone::new(name, parent, rest).unwrap()
}

/// One unit to a leg, arms held out along X, and no bone is turned.
fn dancer() -> Skeleton {
    let none = Quat::IDENTITY;
    Skeleton::new(vec![
        bone("Hips", None, [0.0, 2.0, 0.0], none),
        bone("Spine", Some(0), [0.0, 0.5, 0.0], none),
        bone("Arm", Some(1), [0.2, 0.5, 0.0], none),
        bone("Forearm", Some(2), [1.0, 0.0, 0.0], none),
        bone("Hand", Some(3), [1.0, 0.0, 0.0], none),
        bone("Thigh", Some(0), [0.2, 0.0, 0.0], none),
        bone("Shin", Some(5), [0.0, -1.0, 0.0], none),
        bone("Foot", Some(6), [0.0, -1.0, 0.0], none),
    ])
    .unwrap()
}

/// Half as high with long arms that hang down. Every bone lies along its own
/// Y, there is a node above the hips and a twist bone in the arm, which the
/// other one doesn't have.
fn robot() -> Skeleton {
    let down = Quat::from_rotation_x(PI);
    let none = Quat::IDENTITY;
    Skeleton::new(vec![
        bone("armature", None, [0.0; 3], Quat::from_rotation_y(FRAC_PI_2)),
        bone(
            "pelvis",
            Some(0),
            [0.0, 1.0, 0.0],
            Quat::from_rotation_y(-FRAC_PI_2),
        ),
        bone("back", Some(1), [0.0, 0.25, 0.0], none),
        bone("upper", Some(2), [0.1, 0.25, 0.0], down),
        bone("twist", Some(3), [0.0, 0.5, 0.0], none),
        bone("lower", Some(4), [0.0, 0.5, 0.0], none),
        bone("grip", Some(5), [0.0, 1.0, 0.0], none),
        bone("leg", Some(1), [0.1, 0.0, 0.0], down),
        bone("knee", Some(7), [0.0, 0.5, 0.0], none),
        bone("sole", Some(8), [0.0, 0.5, 0.0], none),
    ])
    .unwrap()
}

fn names() -> BoneMap {
    let bones = [
        ("pelvis", "Hips"),
        ("back", "Spine"),
        ("upper", "Arm"),
        ("lower", "Forearm"),
        ("grip", "Hand"),
        ("leg", "Thigh"),
        ("knee", "Shin"),
        ("sole", "Foot"),
    ];
    BoneMap {
        bones: bones.map(|(a, b)| (a.into(), b.into())).into(),
        ..BoneMap::default()
    }
}

fn turn(bone: &str, to: Quat) -> Track {
    let keys = [(0.0, Quat::IDENTITY), (1.0, to)];
    let keys = keys.map(|(time, q)| Keyframe::new(time, Value::Quat(q.to_array())));
    let name = format!("bone.{bone}.rotation");
    Track::new(name, Interpolation::Linear, keys.to_vec()).unwrap()
}

/// It walks 4 units, bends a knee, and lifts the forearm to point ahead.
fn walk() -> Clip {
    let ways = [(0.0, [0.0, 2.0, 0.0]), (1.0, [0.0, 1.8, 4.0])];
    let ways = ways.map(|(time, at)| Keyframe::new(time, Value::Vec3(at)));
    let tracks = vec![
        Track::new(
            "bone.Hips.translation",
            Interpolation::Linear,
            ways.to_vec(),
        )
        .unwrap(),
        turn("Hips", Quat::from_rotation_y(0.4)),
        turn("Shin", Quat::from_rotation_x(1.2)),
        turn("Forearm", Quat::from_rotation_y(-FRAC_PI_2)),
    ];
    Clip::new("walk", 1.0, tracks, vec![Marker::new(0.5, "step")]).unwrap()
}

fn pose(skeleton: &Skeleton, clip: &Clip, time: f32) -> SkeletonPose {
    let mut pose = skeleton.rest_pose();
    skeleton.bind(clip).apply(time, &mut pose);
    pose
}

fn way(skeleton: &Skeleton, pose: &SkeletonPose, from: &str, to: &str) -> Vec3 {
    let at = |name| {
        let place = skeleton.places(pose)[skeleton.find(name).unwrap()];
        Vec3::from(place.translation)
    };
    (at(to) - at(from)).normalize()
}

#[test]
fn another_figure_walks_the_same_way() {
    let (dancer, robot) = (dancer(), robot());
    let retarget = Retarget::new(&dancer, &robot, &names()).unwrap();
    let clip = retarget.clip(&walk()).unwrap();
    assert_eq!((clip.name(), clip.duration()), ("walk", 1.0));
    assert_eq!(clip.markers(), walk().markers());
    let without: Vec<_> = retarget.without_counterpart().collect();
    assert_eq!(without, ["armature", "twist"]);
    let limbs = [
        (("Arm", "Forearm"), ("upper", "lower")),
        (("Forearm", "Hand"), ("lower", "grip")),
        (("Thigh", "Shin"), ("leg", "knee")),
        (("Shin", "Foot"), ("knee", "sole")),
    ];
    for time in [0.0, 0.31, 0.5, 0.99, 1.0] {
        let theirs = pose(&dancer, &walk(), time);
        let own = pose(&robot, &clip, time);
        for ((a, b), (c, d)) in limbs {
            let (theirs, own) = (way(&dancer, &theirs, a, b), way(&robot, &own, c, d));
            assert!(theirs.distance(own) < 1e-3, "{time} {c}: {theirs} {own}");
        }
        // Its bones are as long as before.
        let places = robot.places(&own);
        assert!((places[3].translation.distance(places[5].translation) - 1.0).abs() < 1e-4);
        // Half as large, so half as far; its longer arms count a little.
        let size = retarget.size();
        assert!((0.4..0.7).contains(&size));
        let hips = places[1].translation;
        let expected = Vec3::new(0.0, 1.0 - 0.2 * time * size, 4.0 * time * size);
        assert!(Vec3::from(hips).distance(expected) < 1e-3, "{hips}");
    }
    // The same every time.
    assert_eq!(clip, retarget.clip(&walk()).unwrap());
}

#[test]
fn what_moves_and_what_keeps_its_rest_pose_can_be_chosen() {
    let (dancer, robot) = (dancer(), robot());
    let still = BoneMap {
        moves: MovedBones::None,
        keep: vec!["upper".into(), "lower".into()],
        ..names()
    };
    let clip = Retarget::new(&dancer, &robot, &still).unwrap();
    let clip = clip.clip(&walk()).unwrap();
    assert!(
        clip.tracks()
            .iter()
            .all(|t| t.property().ends_with("rotation"))
    );
    let start = pose(&robot, &clip, 0.0);
    // The arm hangs as it does in its own file.
    assert!(way(&robot, &start, "upper", "lower").distance(Vec3::NEG_Y) < 1e-4);
    // A face that stretches goes as far as its own bones are long.
    let stretch = [(0.0, [1.0, 0.0, 0.0]), (1.0, [2.0, 0.0, 0.0])];
    let stretch = stretch.map(|(time, at)| Keyframe::new(time, Value::Vec3(at)));
    let name = "bone.Hand.translation";
    let track = Track::new(name, Interpolation::Linear, stretch.to_vec()).unwrap();
    let stretch = Clip::new("stretch", 1.0, vec![track], vec![]).unwrap();
    let all = BoneMap {
        moves: MovedBones::All,
        ..names()
    };
    let clip = Retarget::new(&dancer, &robot, &all).unwrap();
    let clip = clip.clip(&stretch).unwrap();
    let places = robot.places(&pose(&robot, &clip, 1.0));
    assert!((places[5].translation.distance(places[6].translation) - 2.0).abs() < 1e-3);
}

#[test]
fn skeletons_that_do_not_fit_say_why() {
    let (dancer, robot) = (dancer(), robot());
    let why = |map: &BoneMap| match Retarget::new(&dancer, &robot, map) {
        Ok(_) => panic!("it fits"),
        Err(e) => e.to_string(),
    };
    assert!(why(&BoneMap::default()).contains("no bones with the same names"));
    let mut map = names();
    map.bones.insert("tail".into(), "Hips".into());
    assert!(why(&map).contains("\"tail\""));
    let mut map = names();
    map.bones.insert("grip".into(), "Fist".into());
    assert!(why(&map).contains("\"Fist\""));
    let mut map = names();
    map.bones.insert("knee".into(), "Hand".into());
    assert!(why(&map).contains("\"knee\" hangs on \"leg\""));
    // Without a hand it still works.
    let mut map = names();
    map.bones.insert("grip".into(), String::new());
    map.bones.remove("lower");
    let retarget = Retarget::new(&dancer, &robot, &map).unwrap();
    assert!(retarget.without_counterpart().any(|b| b == "grip"));
    // The same skeleton takes the clip as it is.
    let same = Retarget::new(&dancer, &dancer, &BoneMap::default()).unwrap();
    assert_eq!(same.clip(&walk()).unwrap(), walk());
}
