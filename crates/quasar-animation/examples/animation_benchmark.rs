//! Local animation sampling/state-machine workload probe.
//!
//! ```sh
//! cargo run --release -p quasar-animation --example animation_benchmark
//! ```
use quasar_animation::{
    Clip, Condition, Interpolation, Keyframe, LoopMode, Marker, ParameterValue, Player, Pose,
    StateMachine, Track, Transition, Value,
};
use std::{hint::black_box, sync::Arc, time::Instant};

fn main() {
    let mut tracks = Vec::new();
    for track in 0..128 {
        let keyframes = (0..128)
            .map(|key| {
                Keyframe::new(
                    key as f32 / 127.0,
                    Value::Float((track * key) as f32 * 0.001),
                )
            })
            .collect();
        tracks.push(
            Track::new(
                format!("property.{track}"),
                Interpolation::Linear,
                keyframes,
            )
            .unwrap(),
        );
    }
    let clip = Arc::new(Clip::new("bench", 1.0, tracks, vec![]).unwrap());
    let mut player = Player::new(clip.clone(), LoopMode::Loop);

    let start = Instant::now();
    let mut checksum = 0.0f32;
    for index in 0..200_000 {
        player.advance(1.0 / 240.0).unwrap();
        let pose = player.sample();
        checksum += pose.f32("property.0").unwrap_or(0.0) + index as f32 * 1e-12;
        black_box(&pose);
    }
    println!(
        "sample tracks=128 keys=128 samples=200000 elapsed_ms={:.3} checksum={checksum:.3}",
        start.elapsed().as_secs_f64() * 1_000.0
    );

    let idle = Arc::new(Clip::new("idle", 1.0, vec![], vec![Marker::new(0.0, "loop")]).unwrap());
    let run = Arc::new(Clip::new("run", 0.8, vec![], vec![Marker::new(0.0, "loop")]).unwrap());
    let mut machine = StateMachine::new();
    let layer = machine.add_layer("base");
    machine
        .add_state(layer, "idle", idle, LoopMode::Loop, 1.0)
        .unwrap();
    machine
        .add_state(layer, "run", run, LoopMode::Loop, 1.5)
        .unwrap();
    machine
        .add_transition(
            layer,
            Transition::new(
                Some("idle".into()),
                "run",
                0.15,
                Condition::Float {
                    parameter: "speed".into(),
                    compare: quasar_animation::Compare::Greater,
                    value: 0.1,
                },
            )
            .unwrap(),
        )
        .unwrap();
    machine.set_parameter("speed", ParameterValue::Float(0.0));
    let mut reused = Pose::new();
    let start = Instant::now();
    for _ in 0..200_000 {
        player.advance(1.0 / 240.0).unwrap();
        player.sample_into(&mut reused);
        checksum += reused.f32("property.0").unwrap_or(0.0);
        black_box(&reused);
    }
    println!(
        "sample-into tracks=128 keys=128 samples=200000 elapsed_ms={:.3} checksum={checksum:.3}",
        start.elapsed().as_secs_f64() * 1_000.0
    );

    let start = Instant::now();
    for index in 0..200_000 {
        if index % 1_000 == 0 {
            machine.set_parameter(
                "speed",
                ParameterValue::Float(if index % 2_000 == 0 { 0.0 } else { 1.0 }),
            );
        }
        machine.update(1.0 / 240.0).unwrap();
        black_box(machine.pose());
    }
    println!(
        "state-machine updates=200000 elapsed_ms={:.3} state={:?}",
        start.elapsed().as_secs_f64() * 1_000.0,
        machine.current_state(layer)
    );
    #[cfg(feature = "math")]
    {
        bones();
        blends();
        packed();
    }
}

/// A skeleton of 60 bones with two hands that reach for something and a head
/// that looks at it.
#[cfg(feature = "math")]
fn bones() {
    use quasar_animation::{Bone, BoneChange, BoneStep, Skeleton, Transform};
    let at = |translation| Transform {
        translation,
        ..Transform::default()
    };
    // A spine of 12, with four limbs of 12 on it.
    let bones = (0..60)
        .map(|i| {
            let parent = match i {
                0 => None,
                12 | 24 => Some(11),
                36 | 48 => Some(0),
                i => Some(i - 1),
            };
            Bone::new(format!("bone{i}"), parent, at([0.05, 0.1, 0.0])).unwrap()
        })
        .collect();
    let skeleton = Skeleton::new(bones).unwrap();
    let reach = |bones| BoneChange::Reach {
        bones,
        bend: [0.0, 0.0, -1.0],
        rotation: false,
        limits: Default::default(),
    };
    let target = at([0.8, 1.3, 0.2]);
    let look = BoneStep::new(11, BoneChange::LOOK, target);
    let hands = [14, 26].map(|hand| BoneStep::new(hand, reach(2), target));
    let long = BoneStep::new(23, reach(6), target);
    let steps: [(&str, Vec<BoneStep>); 4] = [
        ("none", vec![]),
        ("look", vec![look.clone()]),
        ("look and two hands", [vec![look], hands.to_vec()].concat()),
        ("reach with 6 bones", vec![long]),
    ];
    for (name, steps) in steps {
        const TIMES: u32 = 100_000;
        let start = Instant::now();
        for _ in 0..TIMES {
            let mut pose = skeleton.rest_pose();
            skeleton.change(&mut pose, black_box(&steps));
            black_box(&pose);
        }
        let each = start.elapsed().as_secs_f64() * 1e6 / f64::from(TIMES);
        println!("pose of 60 bones, steps: {name}: {each:.2} us");
    }
}

/// Six clips along two parameters.
#[cfg(feature = "math")]
fn blends() {
    use quasar_animation::{Blend, Mix, Parameters};
    let names = ["Idle", "Walk", "Run", "Left", "Right", "Back"];
    let places = [
        [0.0, 0.0],
        [0.0, 1.0],
        [0.0, 3.0],
        [-1.0, 0.0],
        [1.0, 0.0],
        [0.0, -1.0],
    ];
    let points = places.into_iter().zip(names);
    let blend = points.fold(Blend::new(["right", "ahead"]), |b, (at, clip)| {
        b.with(at, clip)
    });
    let mut parameters = Parameters::default();
    let mut mix = Mix::default();
    const TIMES: u32 = 1_000_000;
    let start = Instant::now();
    for i in 0..TIMES {
        parameters.set("ahead", (i % 400) as f32 * 0.01 - 1.0);
        mix.update(&blend, &parameters, |clip| {
            names.contains(&clip).then_some(1.0)
        });
        black_box(&mix);
    }
    let each = start.elapsed().as_secs_f64() * 1e6 / f64::from(TIMES);
    println!("weights of 6 clips along 2 parameters: {each:.3} us");
}

/// Clips of a skeleton with 60 bones, as recorded 30 times a second, and
/// packed.
#[cfg(feature = "math")]
fn packed() {
    use quasar_animation::{Bone, Skeleton, Transform};
    let bones = (0..60)
        .map(|i| {
            let parent = match i {
                0 => None,
                12 | 24 => Some(11),
                36 | 48 => Some(0),
                i => Some(i - 1),
            };
            let translation = [0.0, 0.1, 0.0];
            let rest = Transform {
                translation,
                ..Transform::default()
            };
            Bone::new(format!("bone{i}"), parent, rest).unwrap()
        })
        .collect();
    let skeleton = Skeleton::new(bones).unwrap();
    let turn = |bone: usize, key: usize| {
        // Two swings for every bone, at different times, and a little shaking.
        let angle = |speed: f32| (key as f32 / 30.0 * speed + bone as f32).sin();
        let (x, y) = (0.3 * angle(6.3), 0.05 * angle(12.6) + 0.002 * angle(40.0));
        let turn = [x.sin(), y.sin(), 0.0, 1.0];
        let length = turn.iter().map(|v| v * v).sum::<f32>().sqrt();
        Value::Quat(turn.map(|v| v / length))
    };
    let clips: Vec<Clip> = (0..100)
        .map(|clip| {
            let tracks = (0..60).flat_map(|bone| {
                let keys = 0..=90;
                let at = |key: usize| key as f32 / 30.0;
                let turns = keys
                    .clone()
                    .map(|k| Keyframe::new(at(k), turn(bone + clip, k)));
                // Exporters write these for every bone too.
                let still = Value::Vec3([0.0, 0.1, 0.0]);
                let places = keys.clone().map(|k| Keyframe::new(at(k), still));
                let sizes = keys.map(|k| Keyframe::new(at(k), Value::Vec3([1.0; 3])));
                let track = |part: &str, keys| {
                    Track::new(
                        format!("bone.bone{bone}.{part}"),
                        Interpolation::Linear,
                        keys,
                    )
                };
                [
                    track("rotation", turns.collect()).unwrap(),
                    track("translation", places.collect()).unwrap(),
                    track("scale", sizes.collect()).unwrap(),
                ]
            });
            Clip::new(format!("clip{clip}"), 3.0, tracks.collect(), vec![]).unwrap()
        })
        .collect();
    let exact: Vec<_> = clips.iter().map(|c| skeleton.bind(c)).collect();
    println!("100 clips of 60 bones and 3 seconds:");
    for error in [0.0, 0.0001, Skeleton::PACKED_ERROR, 0.002] {
        let start = Instant::now();
        let packed: Vec<_> = clips.iter().map(|c| skeleton.pack(c, error)).collect();
        let load = start.elapsed().as_secs_f64() * 1e3 / 100.0;
        let bytes: usize = packed.iter().map(|c| c.bytes()).sum();
        let mut pose = skeleton.rest_pose();
        let start = Instant::now();
        const ROUNDS: usize = 200;
        for i in 0..ROUNDS {
            for clip in &packed {
                clip.apply(i as f32 / ROUNDS as f32 * 3.0, &mut pose);
                black_box(&pose);
            }
        }
        let sample = start.elapsed().as_secs_f64() * 1e6 / (ROUNDS * packed.len()) as f64;
        let mut most = 0.0f32;
        for (packed, exact) in packed.iter().zip(&exact).take(10) {
            for step in 0..500 {
                let time = step as f32 / 500.0 * 3.0;
                let mut poses = [skeleton.rest_pose(), skeleton.rest_pose()];
                packed.apply(time, &mut poses[0]);
                exact.apply(time, &mut poses[1]);
                let [a, b] = poses.map(|p| skeleton.places(&p));
                for (a, b) in a.iter().zip(&b) {
                    most = most.max(a.translation.distance(b.translation));
                }
            }
        }
        println!(
            "  error {error}: {:.1} MB, packing {load:.2} ms a clip, a pose {sample:.2} us, furthest off {:.2} mm of 2.4 m",
            bytes as f64 / 1e6,
            most * 1000.0,
        );
    }
}
