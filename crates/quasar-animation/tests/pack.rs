#![cfg(feature = "math")]
//! Clips that take less memory, and how exact they are.
use quasar_animation::{Bone, Clip, Interpolation, Keyframe, Skeleton, Track, Transform, Value};
use quasar_math::{Quat, Vec3};

const BONES: usize = 12;

/// A chain, a hundredth as large as its numbers say, as exporters like to do.
fn tail() -> Skeleton {
    let mut bones = vec![
        Bone::new(
            "armature",
            None,
            Transform {
                scale: [0.01; 3],
                ..Transform::default()
            },
        )
        .unwrap(),
    ];
    for i in 0..BONES {
        let rest = Transform {
            translation: [0.0, 10.0, 0.0],
            ..Transform::default()
        };
        bones.push(Bone::new(format!("b{i}"), Some(i), rest).unwrap());
    }
    Skeleton::new(bones).unwrap()
}

/// It swings, also over the half turn where quaternions change sign.
fn swing(keys: usize) -> Clip {
    let at = |key: usize| key as f32 / 30.0;
    let mut tracks = Vec::new();
    for bone in 0..BONES {
        let turns = (0..keys).map(|key| {
            let angle = (at(key) * 5.0 + bone as f32 * 0.4).sin();
            let turn = match bone {
                0 => Quat::from_rotation_y(at(key) * 4.0),
                _ => Quat::from_euler(quasar_math::EulerRot::XYZ, angle * 0.5, angle * 0.2, 0.0),
            };
            Keyframe::new(at(key), Value::Quat(turn.to_array()))
        });
        let name = format!("bone.b{bone}.rotation");
        tracks.push(Track::new(name, Interpolation::Linear, turns.collect()).unwrap());
    }
    let ways = (0..keys).map(|key| {
        let way = Vec3::new(at(key) * 100.0, 10.0 + (at(key) * 9.0).sin(), 0.0);
        Keyframe::new(at(key), Value::Vec3(way.to_array()))
    });
    tracks.push(Track::new("bone.b0.translation", Interpolation::Linear, ways.collect()).unwrap());
    let blinks = (0..keys).map(|key| {
        let size = if key % 20 < 2 { 0.1 } else { 1.0 };
        Keyframe::new(at(key), Value::Vec3([1.0, size, 1.0]))
    });
    tracks.push(Track::new("bone.b11.scale", Interpolation::Step, blinks.collect()).unwrap());
    Clip::new("swing", at(keys - 1), tracks, vec![]).unwrap()
}

#[test]
fn packed_clips_stay_within_the_error_everywhere() {
    let skeleton = tail();
    let clip = swing(121);
    let exact = skeleton.bind(&clip);
    let size = 0.1 * BONES as f32;
    let mut before = exact.bytes();
    for error in [0.0001, 0.001, 0.01] {
        let packed = skeleton.pack(&clip, error);
        assert!(packed.bytes() < before, "{error}: {}", packed.bytes());
        before = packed.bytes();
        let mut furthest = 0.0f32;
        for step in -20..=2020 {
            let time = step as f32 / 2000.0 * clip.duration();
            let places = [&packed, &exact].map(|clip| {
                let mut pose = skeleton.rest_pose();
                clip.apply(time, &mut pose);
                skeleton.places(&pose)
            });
            for (a, b) in places[0].iter().zip(&places[1]) {
                furthest = furthest.max(a.translation.distance(b.translation));
            }
        }
        // Between two keys it can be a little more.
        assert!(furthest <= error * size * 1.1, "{error}: {furthest}");
    }
    let packed = skeleton.pack(&clip, Skeleton::PACKED_ERROR);
    assert!(packed.bytes() * 3 < exact.bytes(), "{}", packed.bytes());
    assert_eq!(packed.duration(), exact.duration());
    assert!(packed.bones().eq(exact.bones()));
    assert_eq!(packed, skeleton.pack(&clip, Skeleton::PACKED_ERROR));
}

#[test]
fn jumps_stay_at_their_time() {
    let skeleton = tail();
    let clip = swing(121);
    let packed = skeleton.pack(&clip, 0.001);
    let size = |time: f32| {
        let mut pose = skeleton.rest_pose();
        packed.apply(time, &mut pose);
        pose.bones()[12].scale[1]
    };
    let close = |a: f32, b: f32| assert!((a - b).abs() < 1e-3, "{a} {b}");
    close(size(20.0 / 30.0 - 1e-4), 1.0);
    close(size(20.0 / 30.0 + 1e-4), 0.1);
    close(size(22.0 / 30.0 + 1e-4), 1.0);
}

#[test]
fn nothing_is_lost_when_nothing_may_be() {
    let skeleton = tail();
    let clip = swing(40);
    assert_eq!(skeleton.pack(&clip, 0.0), skeleton.bind(&clip));
    let same = skeleton.pack(&clip, 1e-9);
    assert_eq!(same.keys(), skeleton.bind(&clip).keys());
    // A clip that holds one pose needs a key for each track.
    let key = vec![Keyframe::new(0.0, Value::Quat([0.0, 1.0, 0.0, 0.0]))];
    let track = Track::new("bone.b3.rotation", Interpolation::Linear, key).unwrap();
    let pose = Clip::new("pose", 1.0, vec![track], vec![]).unwrap();
    let packed = skeleton.pack(&pose, 0.001);
    let mut now = skeleton.rest_pose();
    packed.apply(0.7, &mut now);
    assert!(now.bones()[4].rotation[1].abs() > 0.9999);
}
