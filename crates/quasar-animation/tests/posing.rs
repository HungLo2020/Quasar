#![cfg(feature = "math")]
//! Changing poses after the animation, and clips that move the whole model.
use quasar_animation::{
    Bone, BoneChange, BoneLimit, BoneStep, Clip, Interpolation, Keyframe, RootMotion, Skeleton,
    SkeletonClip, SkeletonPose, Track, Transform, Value,
};
use quasar_math::{Quat, Vec3};
use std::collections::BTreeMap;

fn at(translation: [f32; 3]) -> Transform {
    Transform {
        translation,
        ..Transform::default()
    }
}

fn turned(rotation: Quat) -> Transform {
    Transform::from_glam(Vec3::ZERO, rotation, Vec3::ONE)
}

/// Numbers that look random and are the same in every run.
struct Dice(u64);

impl Dice {
    fn next(&mut self) -> f32 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 40) as f32 / (1u64 << 24) as f32 * 2.0 - 1.0
    }

    fn vec(&mut self) -> Vec3 {
        Vec3::new(self.next(), self.next(), self.next())
    }

    fn turn(&mut self) -> Quat {
        Quat::from_scaled_axis(self.vec() * 2.0)
    }
}

/// A chain of bones whose own axes lie any way, below a turned and scaled
/// one, as exporters make them.
fn chain(dice: &mut Dice, lengths: &[f32]) -> Skeleton {
    let top = Transform::from_glam(dice.vec(), dice.turn(), Vec3::splat(0.5));
    let mut bones = vec![Bone::new("armature", None, top).unwrap()];
    let mut length = 0.0;
    for (i, next) in lengths.iter().chain(&[0.0]).enumerate() {
        let way = dice.vec().normalize();
        let place = Transform::from_glam(way * length, dice.turn(), Vec3::ONE);
        bones.push(Bone::new(format!("bone{i}"), Some(i), place).unwrap());
        length = *next;
    }
    Skeleton::new(bones).unwrap()
}

fn place(skeleton: &Skeleton, pose: &SkeletonPose, bone: usize) -> Vec3 {
    skeleton.places(pose)[bone].translation.into()
}

fn turn(skeleton: &Skeleton, pose: &SkeletonPose, bone: usize) -> Quat {
    skeleton.places(pose)[bone]
        .to_scale_rotation_translation()
        .1
}

#[test]
fn hands_get_where_they_can_and_point_where_they_cannot() {
    let mut dice = Dice(7);
    for lengths in [&[1.0, 0.7][..], &[0.4, 1.3], &[1.0, 0.8, 0.6, 0.5], &[0.9]] {
        for _ in 0..200 {
            let skeleton = chain(&mut dice, lengths);
            let mut pose = skeleton.rest_pose();
            let end = skeleton.len() - 1;
            let start = place(&skeleton, &pose, 1);
            // The bone on top is half as big.
            let reach: f32 = lengths.iter().sum::<f32>() * 0.5;
            let hole = match lengths {
                [a, b] => (a - b).abs() * 0.5,
                [a] => a * 0.5,
                _ => 0.0,
            };
            let to = start + dice.vec() * reach * 1.5;
            let change = BoneChange::Reach {
                bones: lengths.len() as u32,
                bend: [0.0; 3],
                rotation: false,
                limits: BTreeMap::new(),
            };
            let step = BoneStep::new(end, change, at(to.to_array()));
            skeleton.change(&mut pose, &[step]);
            let far = start.distance(to);
            let hand = place(&skeleton, &pose, end);
            let best = start + (to - start).normalize() * far.clamp(hole, reach);
            assert!(
                hand.distance(best) < reach * 0.02,
                "{lengths:?} {far} of {reach}: {hand} for {best}"
            );
            // Bones keep their length.
            for (now, rest) in pose.bones().iter().zip(skeleton.rest_pose().bones()) {
                assert_eq!(now.translation, rest.translation);
            }
        }
    }
}

#[test]
fn elbows_point_where_they_should_and_never_flip() {
    let skeleton = Skeleton::new(vec![
        Bone::new("upper", None, at([0.0; 3])).unwrap(),
        Bone::new("lower", Some(0), at([0.0, -1.0, 0.0])).unwrap(),
        Bone::new("foot", Some(1), at([0.0, -1.0, 0.0])).unwrap(),
    ])
    .unwrap();
    let mut before: Option<SkeletonPose> = None;
    // The leg is straight to begin with. The foot goes past its reach and back.
    for i in 0..400 {
        let t = i as f32 / 200.0;
        let to = Vec3::new(0.3 * t, -1.0 - t.min(2.0 - t) * 1.2, 0.4 * t);
        let mut pose = skeleton.rest_pose();
        let change = BoneChange::Reach {
            bones: 2,
            bend: [0.0, 0.0, 1.0],
            rotation: false,
            limits: BTreeMap::new(),
        };
        skeleton.change(&mut pose, &[BoneStep::new(2, change, at(to.to_array()))]);
        let knee = place(&skeleton, &pose, 1);
        let foot = place(&skeleton, &pose, 2);
        assert!((knee - foot * 0.5).z >= 0.0, "the knee is in front: {knee}");
        if let Some(before) = &before {
            for (a, b) in before.bones().iter().zip(pose.bones()) {
                let (a, b) = (a.to_glam().1, b.to_glam().1);
                assert!(a.angle_between(b) < 0.25, "jumps at {i}");
            }
        }
        before = Some(pose);
    }
}

#[test]
fn joints_keep_their_limits() {
    let mut dice = Dice(3);
    let knee = BoneLimit::Hinge {
        axis: [1.0, 0.0, 0.0],
        range: [0.0, 120.0],
    };
    let hip = BoneLimit::Cone {
        swing: 60.0,
        twist: 10.0,
    };
    let mut reached = 0;
    for _ in 0..300 {
        // The bones' own axes lie any way; the leg hangs down.
        let (a, b) = (dice.turn(), dice.turn());
        let down = |turn: Quat| (turn.inverse() * Vec3::NEG_Y).to_array();
        let skeleton = Skeleton::new(vec![
            Bone::new("hip", None, turned(a)).unwrap(),
            Bone::new(
                "knee",
                Some(0),
                Transform {
                    translation: down(a),
                    ..turned(a.inverse() * b)
                },
            )
            .unwrap(),
            Bone::new("foot", Some(1), at(down(b))).unwrap(),
        ])
        .unwrap();
        let to = dice.vec() * 1.5 - Vec3::Y * 0.5;
        let limits = [("hip".to_owned(), hip), ("knee".to_owned(), knee)];
        let change = BoneChange::Reach {
            bones: 2,
            bend: [0.0; 3],
            rotation: false,
            limits: limits.into(),
        };
        let mut pose = skeleton.rest_pose();
        skeleton.change(&mut pose, &[BoneStep::new(2, change, at(to.to_array()))]);
        reached += usize::from(place(&skeleton, &pose, 2).distance(to) < 0.02);
        // How each is turned in the model's directions, from the rest pose.
        let hip = turn(&skeleton, &pose, 0) * a.inverse();
        let leg = hip * Vec3::NEG_Y;
        assert!(leg.angle_between(Vec3::NEG_Y).to_degrees() < 60.5, "{leg}");
        let knee = hip.inverse() * turn(&skeleton, &pose, 1) * b.inverse();
        let knee = if knee.w < 0.0 { -knee } else { knee };
        let (axis, angle) = knee.to_axis_angle();
        assert!(angle < 1e-2 || axis.x.abs() > 0.999, "{axis} {angle}");
        let angle = (angle * axis.x.signum()).to_degrees();
        assert!((-0.5..120.5).contains(&angle), "{angle}");
    }
    assert!(reached > 60, "{reached}");
    // The same limit as a step of its own.
    let skeleton = Skeleton::new(vec![Bone::new("knee", None, at([0.0; 3])).unwrap()]).unwrap();
    let mut pose = skeleton.rest_pose();
    let bent = turned(Quat::from_rotation_x(3.0));
    skeleton.change(
        &mut pose,
        &[
            BoneStep::new(0, BoneChange::Add, bent),
            BoneStep::new(0, BoneChange::Limit { limit: knee }, Transform::default()),
        ],
    );
    let (_, angle) = turn(&skeleton, &pose, 0).to_axis_angle();
    assert!((angle.to_degrees() - 120.0).abs() < 0.1, "{angle}");
}

#[test]
fn heads_look_without_tilting_and_only_so_far() {
    let mut dice = Dice(11);
    for _ in 0..200 {
        let skeleton = chain(&mut dice, &[]);
        let front = dice.vec().normalize();
        let head = 1;
        let mut pose = skeleton.rest_pose();
        let eyes = place(&skeleton, &pose, head);
        let to = eyes + dice.vec() * 5.0;
        let look = |limit, weight| BoneStep {
            weight,
            ..BoneStep::new(
                head,
                BoneChange::Look {
                    forward: front.to_array(),
                    limit,
                },
                at(to.to_array()),
            )
        };
        let rest = turn(&skeleton, &pose, head);
        skeleton.change(&mut pose, &[look(180.0, 1.0)]);
        let by = turn(&skeleton, &pose, head) * rest.inverse();
        let sees = by * front;
        assert!(sees.angle_between(to - eyes) < 2e-3, "{sees}");
        let mut pose = skeleton.rest_pose();
        skeleton.change(&mut pose, &[look(20.0, 1.0)]);
        let by = turn(&skeleton, &pose, head) * rest.inverse();
        assert!(by.angle_between(Quat::IDENTITY).to_degrees() < 20.1);
        let mut pose = skeleton.rest_pose();
        skeleton.change(&mut pose, &[look(20.0, 0.0)]);
        assert_eq!(pose, skeleton.rest_pose());
    }
    // Level again after it looked to its side.
    let skeleton = Skeleton::new(vec![Bone::new("head", None, at([0.0; 3])).unwrap()]).unwrap();
    let mut pose = skeleton.rest_pose();
    let step = BoneStep::new(0, BoneChange::LOOK, at([1.0, 1.0, 1.0]));
    skeleton.change(&mut pose, &[step]);
    let ear = turn(&skeleton, &pose, 0) * Vec3::X;
    assert!(ear.y.abs() < 1e-5, "{ear}");
}

#[test]
fn steps_build_on_each_other() {
    let mut dice = Dice(5);
    let skeleton = chain(&mut dice, &[1.0, 1.0, 1.0]);
    let mut pose = skeleton.rest_pose();
    let target = Transform::from_glam(Vec3::new(1.0, 2.0, 3.0), dice.turn(), Vec3::ONE);
    // Bone 4 goes where a grip on bone 2 is, after bone 2 has moved.
    let grip = Transform::from_glam(Vec3::new(0.0, 0.2, 0.0), dice.turn(), Vec3::ONE);
    skeleton.change(
        &mut pose,
        &[
            BoneStep::new(2, BoneChange::PLACE, target),
            BoneStep {
                on: Some(2),
                ..BoneStep::new(4, BoneChange::PLACE, grip)
            },
            BoneStep::new(99, BoneChange::PLACE, grip),
            BoneStep::new(1, BoneChange::PLACE, at([f32::NAN, 0.0, 0.0])),
        ],
    );
    let places = skeleton.places(&pose);
    assert!(
        places[2]
            .translation
            .distance(quasar_math::Vec3A::new(1.0, 2.0, 3.0))
            < 1e-4
    );
    assert!(turn(&skeleton, &pose, 2).angle_between(target.to_glam().1) < 1e-3);
    let there = Vec3::new(1.0, 2.0, 3.0) + target.to_glam().1 * Vec3::new(0.0, 0.2, 0.0);
    assert!(place(&skeleton, &pose, 4).distance(there) < 1e-4);
    // An offset goes along the model's axes, whatever the bone's are.
    let before = place(&skeleton, &pose, 3);
    let up = BoneStep {
        weight: 0.5,
        ..BoneStep::new(3, BoneChange::Add, at([0.0, 1.0, 0.0]))
    };
    skeleton.change(&mut pose, &[up]);
    let moved = place(&skeleton, &pose, 3) - before;
    assert!(moved.distance(Vec3::Y * 0.5) < 1e-4, "{moved}");
}

#[cfg(feature = "serde")]
#[test]
fn changes_are_written_short() {
    let read = |text: &str| serde_json::from_str::<BoneChange>(text).unwrap();
    assert_eq!(read(r#"{"kind": "place"}"#), BoneChange::PLACE);
    assert_eq!(read(r#"{"kind": "look"}"#), BoneChange::LOOK);
    assert_eq!(read(r#"{"kind": "reach"}"#), BoneChange::REACH);
    let knee =
        r#"{"kind": "limit", "limit": {"kind": "hinge", "axis": [1, 0, 0], "range": [0, 90]}}"#;
    let BoneChange::Limit { limit } = read(knee) else {
        panic!()
    };
    let same = serde_json::to_string(&BoneChange::Limit { limit }).unwrap();
    assert_eq!(read(&same), read(knee));
}

/// Hips that walk in a curve, below an armature that lies on its back, as
/// Blender writes them.
fn walk() -> (Skeleton, SkeletonClip, impl Fn(f32) -> (Vec3, Quat)) {
    let lying = Quat::from_rotation_x(-std::f32::consts::FRAC_PI_2);
    let own = Quat::from_rotation_z(0.7);
    let skeleton = Skeleton::new(vec![
        Bone::new("armature", None, turned(lying)).unwrap(),
        Bone::new(
            "hips",
            Some(0),
            Transform {
                translation: [0.0, 0.0, 1.0],
                ..turned(own)
            },
        )
        .unwrap(),
    ])
    .unwrap();
    // In the model's space: the way, and how it is turned.
    let real = |t: f32| {
        let angle = 0.3 + t * 0.8;
        let at = Vec3::new(0.2 + t * t, 1.0 + (t * 9.0).sin() * 0.1, 2.0 * t);
        (at, Quat::from_rotation_y(angle))
    };
    let keys = |f: &dyn Fn(f32) -> Value| {
        let times = (0..=64).map(|i| i as f32 / 64.0);
        times.map(|t| Keyframe::new(t, f(t))).collect::<Vec<_>>()
    };
    let places = keys(&|t| Value::Vec3((lying.inverse() * real(t).0).to_array()));
    let turns = keys(&|t| Value::Quat((lying.inverse() * real(t).1 * lying * own).to_array()));
    let tracks = vec![
        Track::new("bone.hips.translation", Interpolation::Linear, places).unwrap(),
        Track::new("bone.hips.rotation", Interpolation::Linear, turns).unwrap(),
    ];
    let clip = skeleton.bind(&Clip::new("walk", 1.0, tracks, vec![]).unwrap());
    (skeleton, clip, real)
}

#[test]
fn many_small_steps_go_as_far_as_the_clip() {
    let (skeleton, clip, real) = walk();
    let bone = RootMotion::find_bone(&skeleton, &clip).unwrap();
    assert_eq!(bone, 1);
    let motion = RootMotion::new(bone);
    let (start, first) = real(0.0);
    let (mut place, mut heading) = (start * Vec3::new(1.0, 0.0, 1.0), first);
    let mut time = 0.0;
    // Two and a half rounds, in steps that don't fit into it.
    let steps = 77;
    let step = 2.5 / steps as f32;
    for _ in 0..steps {
        let next = time + step;
        let moved = motion.moved(&skeleton, &clip, time, next % 1.0, (next >= 1.0) as i32);
        time = next % 1.0;
        place += heading * Vec3::from_array(moved.translation);
        heading *= Quat::from_array(moved.rotation);
    }
    // The same in one go.
    let whole = motion.moved(&skeleton, &clip, 0.0, 0.5, 2);
    let there = start * Vec3::new(1.0, 0.0, 1.0) + first * Vec3::from_array(whole.translation);
    assert!(place.distance(there) < 1e-2, "{place} {there}");
    assert_eq!(whole.translation[1], 0.0, "up and down stays in the pose");
    let turned = heading.angle_between(first * Quat::from_array(whole.rotation));
    assert!(turned < 1e-2, "{turned}");
    let angle = Quat::from_array(whole.rotation).to_axis_angle().1;
    assert!((angle - 2.5 * 0.8).abs() < 1e-2, "{angle}");
    // And back again.
    let back = motion.moved(&skeleton, &clip, 0.5, 0.0, -2);
    let home =
        there + first * Quat::from_array(whole.rotation) * Vec3::from_array(back.translation);
    assert!(
        home.distance(start * Vec3::new(1.0, 0.0, 1.0)) < 1e-2,
        "{home}"
    );
}

#[test]
fn what_is_taken_out_of_the_pose_is_what_the_model_moves_by() {
    let (skeleton, clip, real) = walk();
    let motion = RootMotion::new(1);
    let rest = place(&skeleton, &skeleton.rest_pose(), 1);
    let own = turn(&skeleton, &skeleton.rest_pose(), 1);
    // The clip starts somewhere else, and turned.
    let (start, first) = real(0.0);
    for i in 0..=10 {
        let time = i as f32 / 10.0;
        let mut pose = skeleton.rest_pose();
        clip.apply(time, &mut pose);
        motion.stay(&skeleton, &clip, time, &mut pose);
        let hips = place(&skeleton, &pose, 1);
        assert!((hips.x - rest.x).abs() < 1e-3 && (hips.z - rest.z).abs() < 1e-3);
        let up = real(time).0.y;
        assert!((hips.y - up).abs() < 2e-2, "it still goes up and down");
        let turned = turn(&skeleton, &pose, 1) * own.inverse();
        assert!(turned.angle_between(Quat::IDENTITY) < 2e-3);
        // Together they are the clip, seen from where it starts.
        let moved = motion.moved(&skeleton, &clip, 0.0, time, 0);
        let (by, turned) = (
            Vec3::from(moved.translation),
            Quat::from_array(moved.rotation),
        );
        let seen = first * (by + turned * hips - rest) + start;
        let (at, _) = real(time);
        assert!(
            (seen.x - at.x).abs() < 1e-2 && (seen.z - at.z).abs() < 1e-2,
            "{seen} {at}"
        );
    }
}

#[test]
fn turning_root_motion_composes_in_the_current_heading() {
    let skeleton =
        Skeleton::new(vec![Bone::new("hips", None, Transform::default()).unwrap()]).unwrap();
    let quarter_turn = std::f32::consts::FRAC_1_SQRT_2;
    let tracks = vec![
        Track::new(
            "bone.hips.translation",
            Interpolation::Linear,
            vec![
                Keyframe::new(0.0, Value::Vec3([0.0; 3])),
                Keyframe::new(1.0, Value::Vec3([2.0, 3.0, 0.0])),
            ],
        )
        .unwrap(),
        Track::new(
            "bone.hips.rotation",
            Interpolation::Linear,
            vec![
                Keyframe::new(0.0, Value::Quat([0.0, 0.0, 0.0, 1.0])),
                Keyframe::new(1.0, Value::Quat([0.0, quarter_turn, 0.0, quarter_turn])),
            ],
        )
        .unwrap(),
    ];
    let clip = skeleton.bind(&Clip::new("turning walk", 1.0, tracks, vec![]).unwrap());

    // A right-handed +90 degree turn about Y maps +X to -Z. After
    // the first round, two more units along local +X go along world -Z.
    // The inverse step likewise rotates the negated displacement.
    let cases = [
        (0, false, true, Vec3::ZERO, Vec3::X),
        (1, false, true, Vec3::new(2.0, 0.0, 0.0), Vec3::NEG_Z),
        (2, false, true, Vec3::new(2.0, 0.0, -2.0), Vec3::NEG_X),
        (-1, false, true, Vec3::new(0.0, 0.0, -2.0), Vec3::Z),
        (2, true, true, Vec3::new(2.0, 6.0, -2.0), Vec3::NEG_X),
        (2, false, false, Vec3::new(4.0, 0.0, 0.0), Vec3::X),
    ];
    for (rounds, height, turn, expected_at, expected_heading) in cases {
        let motion = RootMotion {
            bone: 0,
            height,
            turn,
        };
        let moved = motion.moved(&skeleton, &clip, 0.0, 0.0, rounds);
        let translation = Vec3::from_array(moved.translation);
        let rotation = Quat::from_array(moved.rotation);
        let heading = rotation * Vec3::X;
        let up = rotation * Vec3::Y;
        let context = format!("rounds {rounds}, height {height}, turn {turn}");
        assert!(
            translation.distance(expected_at) < 1e-4,
            "{context}: translation {translation}, expected {expected_at}"
        );
        assert!(
            heading.distance(expected_heading) < 1e-4,
            "{context}: heading {heading}, expected {expected_heading}"
        );
        assert!(up.distance(Vec3::Y) < 1e-4, "{context}: up {up}");
    }
}
