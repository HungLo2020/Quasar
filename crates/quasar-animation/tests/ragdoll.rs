#![cfg(feature = "math")]
//! From bones to bodies and back.
use quasar_animation::{Bone, BoneLimit, Ragdoll, RagdollPart, Skeleton, SkeletonPose, Transform};
use quasar_math::{Quat, Vec3};

const CONE: BoneLimit = BoneLimit::Cone {
    swing: 45.0,
    twist: 20.0,
};

/// Hips, a spine of two bones with a head, and a leg with a foot. The bones'
/// own axes lie in every direction.
fn skeleton() -> Skeleton {
    let bone = |name, parent, at: [f32; 3], turn: Quat| {
        let rest = Transform {
            translation: at,
            rotation: turn.to_array(),
            ..Transform::default()
        };
        Bone::new(name, parent, rest).unwrap()
    };
    let z = Quat::from_rotation_z(1.2);
    let x = Quat::from_rotation_x(-0.7);
    let on = |turn: Quat, at: [f32; 3]| (turn.inverse() * Vec3::from_array(at)).to_array();
    Skeleton::new(vec![
        bone("hips", None, [0.0, 1.0, 0.0], z),
        bone("spine", Some(0), on(z, [0.0, 0.2, 0.0]), x),
        bone("neck", Some(1), on(z * x, [0.0, 0.3, 0.0]), z.inverse()),
        bone("thigh", Some(0), on(z, [0.1, -0.1, 0.0]), z.inverse() * x),
        bone("shin", Some(3), on(x, [0.0, -0.4, 0.0]), x.inverse()),
        bone("foot", Some(4), [0.0, -0.4, 0.0], Quat::IDENTITY),
    ])
    .unwrap()
}

fn parts() -> Vec<RagdollPart> {
    let knee = BoneLimit::Hinge {
        axis: [1.0, 0.0, 0.0],
        range: [0.0, 130.0],
    };
    vec![
        // In any order.
        RagdollPart::new("shin", 0.05, knee),
        RagdollPart::new("thigh", 0.07, CONE),
        RagdollPart::new("hips", 0.12, CONE),
        RagdollPart::new("neck", 0.1, CONE),
    ]
}

fn turn(pose: &mut SkeletonPose, bone: usize, by: Quat) {
    let bone = &mut pose.bones_mut()[bone];
    bone.rotation = (Quat::from_array(bone.rotation) * by).to_array();
}

#[test]
fn bodies_lie_along_their_bones() {
    let skeleton = skeleton();
    let ragdoll = Ragdoll::new(&skeleton, &parts()).unwrap();
    let bodies = ragdoll.bodies();
    let bones: Vec<usize> = bodies.iter().map(|b| b.bone).collect();
    assert_eq!(bones, [0, 2, 3, 4]);
    let parents: Vec<_> = bodies.iter().map(|b| b.parent).collect();
    // The neck hangs on the hips: the spine has no part.
    assert_eq!(parents, [None, Some(0), Some(0), Some(2)]);
    let places = ragdoll.places(&skeleton, &skeleton.rest_pose());
    let end = |i: usize| {
        let (at, turn, _) = places[i].to_glam();
        at + turn * (Vec3::Y * bodies[i].length)
    };
    let near = |a: Vec3, b: [f32; 3]| assert!(a.distance(b.into()) < 1e-5, "{a} {b:?}");
    near(end(0), [0.0, 1.2, 0.0]);
    near(end(2), [0.1, 0.5, 0.0]);
    near(end(3), [0.1, 0.1, 0.0]);
    // Every joint is at 0 in the rest pose, and the knee's axis is the model's.
    for body in &bodies[1..] {
        let above = places[body.parent.unwrap()].to_glam().1;
        let own = places[bodies.iter().position(|b| b == body).unwrap()]
            .to_glam()
            .1;
        assert!((above * body.rest).angle_between(own) < 1e-3);
    }
    let BoneLimit::Hinge { axis, .. } = bodies[3].limit else {
        panic!("it is a hinge")
    };
    near(
        places[3].to_glam().1 * Vec3::from_array(axis),
        [1.0, 0.0, 0.0],
    );
}

#[test]
fn a_pose_goes_to_bodies_and_back() {
    let skeleton = skeleton();
    let ragdoll = Ragdoll::new(&skeleton, &parts()).unwrap();
    let mut pose = skeleton.rest_pose();
    for (bone, angle) in [(0, 0.4), (2, -0.5), (3, 0.9), (4, 1.3)] {
        turn(&mut pose, bone, Quat::from_rotation_y(angle));
        turn(&mut pose, bone, Quat::from_rotation_x(angle));
    }
    pose.bones_mut()[0].translation = [3.0, 0.2, -1.0];
    let steps = ragdoll.steps(&ragdoll.places(&skeleton, &pose), 1.0);
    let mut back = skeleton.rest_pose();
    skeleton.change(&mut back, &steps);
    let all = skeleton.places(&pose);
    for (bone, (a, b)) in all.iter().zip(skeleton.places(&back)).enumerate() {
        assert!(a.abs_diff_eq(b, 1e-4), "bone {bone}");
    }
    // Half of it is on the way.
    let mut half = skeleton.rest_pose();
    let places = ragdoll.places(&skeleton, &pose);
    skeleton.change(&mut half, &ragdoll.steps(&places, 0.5));
    let hips = Vec3::from_array(half.bones()[0].translation);
    assert!(hips.distance(Vec3::new(1.5, 0.6, -0.5)) < 1e-4, "{hips}");
}

#[test]
fn what_does_not_fit_says_why() {
    let skeleton = skeleton();
    let why = |parts: &[RagdollPart]| Ragdoll::new(&skeleton, parts).unwrap_err().to_string();
    let part = |bone: &str| RagdollPart::new(bone, 0.1, CONE);
    assert!(why(&[]).contains("needs parts"));
    assert!(why(&[part("tail")]).contains("\"tail\""));
    assert!(why(&[part("hips"), part("hips")]).contains("two parts"));
    assert!(why(&[part("neck"), part("shin")]).contains("hangs on none"));
    let flat = RagdollPart::new("hips", 0.0, CONE);
    assert!(why(&[flat]).contains("no size"));
}
