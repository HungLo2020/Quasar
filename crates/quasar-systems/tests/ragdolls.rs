//! Figures that go limp, fall and get up again.
use quasar_components::physics::{Body, Character, CharacterState, Collider, Joint, Velocity};
use quasar_components::{
    Animation, AssetRoot, BoneLimit, ComponentsPlugin, LimbOf, Limbs, Limp, Mesh, Ragdoll,
    RagdollPart, Shape, Transform,
};
use quasar_ecs::prelude::*;
use quasar_math::{Affine3A, Mat4, Quat, Vec3};
use quasar_runtime::{App, Clock};
use quasar_systems::models::{DrawnPoses, ModelPlugin};
use quasar_systems::physics::{Physics, PhysicsPlugin};

/// The bones of a person who looks along Z: name, parent, and where it is on
/// that.
const BONES: &[(&str, Option<usize>, [f32; 3])] = &[
    ("hips", None, [0.0, 0.95, 0.0]),
    ("chest", Some(0), [0.0, 0.2, 0.0]),
    ("head", Some(1), [0.0, 0.4, 0.0]),
    ("arm.L", Some(1), [0.2, 0.3, 0.0]),
    ("fore.L", Some(3), [0.28, 0.0, 0.0]),
    ("hand.L", Some(4), [0.25, 0.0, 0.0]),
    ("arm.R", Some(1), [-0.2, 0.3, 0.0]),
    ("fore.R", Some(6), [-0.28, 0.0, 0.0]),
    ("hand.R", Some(7), [-0.25, 0.0, 0.0]),
    ("thigh.L", Some(0), [0.1, -0.05, 0.0]),
    ("shin.L", Some(9), [0.0, -0.42, 0.0]),
    ("foot.L", Some(10), [0.0, -0.4, 0.0]),
    ("thigh.R", Some(0), [-0.1, -0.05, 0.0]),
    ("shin.R", Some(12), [0.0, -0.42, 0.0]),
    ("foot.R", Some(13), [0.0, -0.4, 0.0]),
    ("crown", Some(2), [0.0, 0.2, 0.0]),
];

/// A model of those bones, whose clip `swing` lifts the left thigh by 60
/// degrees in a second.
fn folder() -> tempfile::TempDir {
    let folder = tempfile::tempdir().unwrap();
    let up = Quat::from_rotation_x(-60f32.to_radians()).to_array();
    let mut numbers = vec![0.0f32, 1.0, 0.0, 0.0, 0.0, 1.0];
    numbers.extend(up);
    // It needs a triangle to be a model.
    numbers.extend([0.0, 0.0, 0.0, 0.1, 0.0, 0.0, 0.0, 0.1, 0.0]);
    let bytes: Vec<u8> = numbers.iter().flat_map(|n| n.to_le_bytes()).collect();
    std::fs::write(folder.path().join("person.bin"), &bytes).unwrap();
    let nodes = BONES.iter().enumerate().map(|(i, (name, _, at))| {
        let on_it: Vec<usize> = (0..BONES.len())
            .filter(|c| BONES[*c].1 == Some(i))
            .collect();
        match on_it.is_empty() {
            true => serde_json::json!({"name": name, "translation": at}),
            false => serde_json::json!({"name": name, "translation": at, "children": on_it}),
        }
    });
    let mut nodes: Vec<_> = nodes.collect();
    nodes[0]["mesh"] = 0.into();
    let model = serde_json::json!({
        "asset": {"version": "2.0"},
        "scene": 0, "scenes": [{"nodes": [0]}],
        "nodes": nodes,
        "meshes": [{"primitives": [{"attributes": {"POSITION": 2}}]}],
        "buffers": [{"uri": "person.bin", "byteLength": bytes.len()}],
        "bufferViews": [
            {"buffer": 0, "byteOffset": 0, "byteLength": 8},
            {"buffer": 0, "byteOffset": 8, "byteLength": 32},
            {"buffer": 0, "byteOffset": 40, "byteLength": 36}
        ],
        "accessors": [
            {"bufferView": 0, "componentType": 5126, "count": 2, "type": "SCALAR", "min": [0], "max": [1]},
            {"bufferView": 1, "componentType": 5126, "count": 2, "type": "VEC4"},
            {"bufferView": 2, "componentType": 5126, "count": 3, "type": "VEC3", "min": [0, 0, 0], "max": [0.1, 0.1, 0]}
        ],
        "animations": [{
            "name": "swing",
            "samplers": [{"input": 0, "output": 1}],
            "channels": [{"sampler": 0, "target": {"node": 9, "path": "rotation"}}]
        }]
    });
    std::fs::write(folder.path().join("person.gltf"), model.to_string()).unwrap();
    folder
}

fn ragdoll() -> Ragdoll {
    let cone = |swing, twist| BoneLimit::Cone { swing, twist };
    let hinge = |axis, range| BoneLimit::Hinge { axis, range };
    let x = [1.0, 0.0, 0.0];
    let y = [0.0, 1.0, 0.0];
    let parts = [
        ("hips", 0.12, cone(0.0, 0.0)),
        ("chest", 0.13, cone(30.0, 25.0)),
        ("head", 0.1, cone(40.0, 40.0)),
        ("arm.L", 0.05, cone(80.0, 40.0)),
        ("fore.L", 0.04, hinge(y, [-140.0, 0.0])),
        ("arm.R", 0.05, cone(80.0, 40.0)),
        ("fore.R", 0.04, hinge(y, [0.0, 140.0])),
        ("thigh.L", 0.07, cone(70.0, 20.0)),
        ("shin.L", 0.05, hinge(x, [0.0, 130.0])),
        ("thigh.R", 0.07, cone(70.0, 20.0)),
        ("shin.R", 0.05, hinge(x, [0.0, 130.0])),
    ];
    Ragdoll {
        parts: parts.map(|(b, r, l)| RagdollPart::new(b, r, l)).into(),
        ..Ragdoll::default()
    }
}

fn app(folder: &tempfile::TempDir) -> App {
    let mut app = App::new();
    app.insert_resource(AssetRoot::folder(folder.path()));
    app.add_plugins((ComponentsPlugin, PhysicsPlugin::three_d(), ModelPlugin));
    let floor = Transform::from_xyz(0.0, -0.5, 0.0);
    app.world_mut()
        .spawn((Collider::cuboid(100.0, 1.0, 100.0), floor));
    app
}

fn person(app: &mut App, at: Transform) -> Entity {
    let mesh = Mesh {
        shape: Shape::Model("person.gltf".into()),
        ..Mesh::default()
    };
    let shape = Collider {
        offset: [0.0, 0.9, 0.0],
        ..Collider::capsule(0.3, 1.8)
    };
    let animation = Animation::new("swing");
    let body = (Character::default(), shape);
    let person = (mesh, animation, ragdoll(), body, at);
    app.world_mut().spawn(person).id()
}

fn ticks(app: &mut App, count: u32) {
    let step = app.world().resource::<Clock>().step_duration();
    for _ in 0..count {
        app.frame(step);
    }
}

fn set_limp(app: &mut App, figure: Entity, limp: bool) {
    app.world_mut().get_mut::<Ragdoll>(figure).unwrap().limp = limp;
}

/// Where every bone is drawn, in the world.
fn bones(app: &App, figure: Entity) -> Vec<Affine3A> {
    let pose = app.world().resource::<DrawnPoses>().get(figure).unwrap();
    let at = *app.world().get::<Transform>(figure).unwrap();
    let place = |m: &[[f32; 4]; 4]| at.affine() * Affine3A::from_mat4(Mat4::from_cols_array_2d(m));
    pose.matrices().iter().map(place).collect()
}

fn index(name: &str) -> usize {
    BONES.iter().position(|b| b.0 == name).unwrap()
}

fn global(app: &App, e: Entity) -> Affine3A {
    let own = app.world().get::<Transform>(e).unwrap().affine();
    match app.world().get::<ChildOf>(e) {
        Some(on) => global(app, on.parent()) * own,
        None => own,
    }
}

/// The bodies of a limp figure, with the bones they move.
fn limbs(app: &App, figure: Entity) -> Vec<(usize, Entity)> {
    let limbs = app.world().get::<Limbs>(figure).expect("it is limp");
    let bone = |e: &Entity| index(&app.world().get::<LimbOf>(*e).unwrap().bone);
    (**limbs).iter().map(|e| (bone(e), *e)).collect()
}

/// How far the limbs are from their joints at worst, and by how many degrees
/// they are bent too far.
fn strain(app: &App, figure: Entity) -> (f32, f32) {
    let limbs = limbs(app, figure);
    let settings = ragdoll();
    let (mut apart, mut bent) = (0f32, 0f32);
    for (bone, limb) in &limbs {
        let Some(joint) = app.world().get::<Joint>(*limb) else {
            continue;
        };
        let parent = app.world().get::<ChildOf>(*limb).unwrap().parent();
        let above = limbs.iter().find(|(_, e)| *e == parent).unwrap().0;
        let own = app.world().get::<Transform>(*limb).unwrap();
        // Where it is on the body above, by the bones between them.
        let mut far = Vec3::ZERO;
        let mut b = *bone;
        while b != above {
            far += Vec3::from_array(BONES[b].2);
            b = BONES[b].1.unwrap();
        }
        apart = apart.max((own.translation.length() - far.length()).abs());
        let by = joint.rest.unwrap().inverse() * own.rotation;
        let part = settings.parts.iter().find(|p| p.bone == BONES[*bone].0);
        let over = match part.unwrap().limit {
            BoneLimit::Cone { swing, .. } => {
                (by * Vec3::Y).angle_between(Vec3::Y).to_degrees() - swing
            }
            BoneLimit::Hinge { range, .. } => {
                let angle = by.to_axis_angle().1.to_degrees();
                angle.min(360.0 - angle) - range[1].max(-range[0])
            }
        };
        bent = bent.max(over);
    }
    (apart, bent)
}

#[test]
fn someone_goes_limp_falls_and_gets_up_again() {
    let folder = folder();
    let mut app = app(&folder);
    let who = person(&mut app, Transform::from_xyz(0.0, 0.0, -2.0));
    app.world_mut().get_mut::<Character>(who).unwrap().walk = Vec3::new(0.0, 0.0, 2.0);
    ticks(&mut app, 12);
    let before = bones(&app, who);
    ticks(&mut app, 1);
    let last = bones(&app, who);

    set_limp(&mut app, who, true);
    ticks(&mut app, 1);
    // Every bone goes on as it moved, but for what gravity and the limits
    // do in a tick.
    let now = bones(&app, who);
    for (i, ((a, b), c)) in before.iter().zip(&last).zip(&now).enumerate() {
        let expected = b.translation + (b.translation - a.translation);
        let off = expected.distance(c.translation);
        assert!(off < 0.02, "{}: {off}", BONES[i].0);
    }
    assert!(app.world().get::<Limp>(who).is_some());

    // It falls without coming apart, and lies still on the ground.
    let mut worst = (0f32, 0f32);
    for _ in 0..200 {
        ticks(&mut app, 1);
        let (apart, bent) = strain(&app, who);
        worst = (worst.0.max(apart), worst.1.max(bent));
    }
    assert!(worst.0 < 0.01, "joints come apart by {}", worst.0);
    assert!(worst.1 < 3.0, "bent {} degrees too far", worst.1);
    let (_, bent) = strain(&app, who);
    assert!(bent < 3.0, "rests bent {bent} degrees too far");
    for (bone, limb) in limbs(&app, who) {
        let speed = app.world().get::<Velocity>(limb).unwrap().linear.length();
        assert!(speed < 0.1, "{} still moves at {speed}", BONES[bone].0);
        let y = global(&app, limb).translation.y;
        assert!((0.02..0.5).contains(&y), "{} lies at {y}", BONES[bone].0);
        // The bones are drawn where the bodies are.
        let drawn = bones(&app, who)[bone].translation;
        let off = drawn.distance(global(&app, limb).translation);
        assert!(off < 0.03, "{} is drawn {off} off", BONES[bone].0);
    }
    // The entity is there too, on the ground.
    let at = app.world().get::<Transform>(who).unwrap().translation;
    let hips = bones(&app, who)[0].translation;
    assert!((at.x - hips.x).abs() < 0.01 && (at.z - hips.z).abs() < 0.01);
    assert!(at.y.abs() < 0.03, "{at}");

    // Up again, without a jump and without anything left behind.
    set_limp(&mut app, who, false);
    app.world_mut().get_mut::<Character>(who).unwrap().walk = Vec3::ZERO;
    let mut last = bones(&app, who);
    let start = last.clone();
    for tick in 0..20 {
        ticks(&mut app, 1);
        let now = bones(&app, who);
        let step = |(a, b): (&Affine3A, &Affine3A)| a.translation.distance(b.translation);
        let most = last.iter().zip(&now).map(step).fold(0.0, f32::max);
        assert!(most < 0.6, "jumped by {most} in tick {tick}");
        last = now;
    }
    assert!(last[2].translation.y > 1.5, "{}", last[2].translation);
    assert!(start[2].translation.y < 0.5);
    assert!(app.world().get::<Limbs>(who).is_none() && app.world().get::<Limp>(who).is_none());
    assert_eq!(
        app.world_mut().query::<&LimbOf>().iter(app.world()).len(),
        0
    );
    let state = app.world().get::<CharacterState>(who).unwrap();
    assert!(state.on_ground, "{state:?}");
}

#[test]
fn limbs_are_hit_and_pushed_one_by_one() {
    let folder = folder();
    let mut app = app(&folder);
    let who = person(&mut app, Transform::IDENTITY);
    set_limp(&mut app, who, true);
    ticks(&mut app, 1);
    let physics = app.world().resource::<Physics>();
    let hit = physics.cast_ray(Vec3::new(0.35, 1.45, 5.0), Vec3::NEG_Z, 10.0);
    let hit = hit.expect("the arm is there").entity;
    let limb = app.world().get::<LimbOf>(hit).expect("a limb");
    assert_eq!((limb.figure, limb.bone.as_str()), (who, "arm.L"));
    let mut velocity = app.world_mut().get_mut::<Velocity>(hit).unwrap();
    velocity.linear.z = -8.0;
    ticks(&mut app, 3);
    let pushed = global(&app, hit).translation.z;
    let hips = limbs(&app, who)[0].1;
    assert!(pushed < global(&app, hips).translation.z - 0.05, "{pushed}");
}

#[test]
fn what_is_gone_leaves_no_limbs() {
    let folder = folder();
    let mut app = app(&folder);
    let all: Vec<Entity> = (0..3)
        .map(|i| person(&mut app, Transform::from_xyz(i as f32 * 3.0, 0.0, 0.0)))
        .collect();
    for who in &all {
        set_limp(&mut app, *who, true);
    }
    ticks(&mut app, 5);
    let count = |app: &mut App| app.world_mut().query::<&LimbOf>().iter(app.world()).len();
    assert_eq!(count(&mut app), 33);
    app.world_mut().entity_mut(all[0]).despawn();
    app.world_mut().entity_mut(all[1]).remove::<Ragdoll>();
    ticks(&mut app, 2);
    assert_eq!(count(&mut app), 11);
    // It walks again at once.
    assert!(app.world().get::<Limp>(all[1]).is_none());
}

#[test]
fn a_heavy_thing_falls_on_a_small_turned_figure() {
    let folder = folder();
    let mut app = app(&folder);
    let half = Transform {
        rotation: Quat::from_rotation_y(2.0),
        scale: Vec3::splat(0.5),
        ..Transform::IDENTITY
    };
    let who = person(&mut app, half);
    set_limp(&mut app, who, true);
    let heavy = Body {
        mass: 300.0,
        ..Body::default()
    };
    let above = Transform::from_xyz(0.0, 3.0, 0.0);
    app.world_mut()
        .spawn((heavy, Collider::cuboid(0.8, 0.8, 0.8), above));
    for _ in 0..120 {
        ticks(&mut app, 1);
        for (bone, limb) in limbs(&app, who) {
            let at = global(&app, limb).translation;
            assert!(at.is_finite(), "{}", BONES[bone].0);
            assert!(at.length() < 5.0, "{} flew to {at}", BONES[bone].0);
        }
    }
    for (bone, limb) in limbs(&app, who) {
        let y = global(&app, limb).translation.y;
        assert!((-0.05..0.6).contains(&y), "{} at {y}", BONES[bone].0);
    }
}
