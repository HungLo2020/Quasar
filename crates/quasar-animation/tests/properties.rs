use proptest::prelude::*;
use quasar_animation::{
    Clip, Interpolation, Keyframe, LoopMode, Marker, Player, Pose, Track, Value,
};
use std::sync::Arc;

proptest! {
    #![proptest_config(ProptestConfig::with_cases(128))]

    #[test]
    fn linear_scalar_sampling_matches_manual_interpolation(
        a in -100.0f32..100.0,
        b in -100.0f32..100.0,
        t in 0.0f32..1.0,
        sample in 0.0f32..1.0,
    ) {
        let track = Track::new(
            "x",
            Interpolation::Linear,
            vec![Keyframe::new(t, Value::Float(a)), Keyframe::new(1.0, Value::Float(b))],
        ).unwrap();
        let expected = if sample <= t { a } else { a + (b - a) * ((sample - t) / (1.0 - t)) };
        let actual = track.sample(sample).as_f32().unwrap();
        prop_assert!((actual - expected).abs() < 1e-4);
    }

    #[test]
    fn random_advances_stay_finite_and_bounded(
        deltas in proptest::collection::vec(0.0f32..5.0, 200),
        speed in -3.0f32..3.0,
    ) {
        let clip = Arc::new(Clip::new(
            "x",
            0.75,
            vec![Track::new(
                "v",
                Interpolation::Linear,
                vec![
                    Keyframe::new(0.0, Value::Float(0.0)),
                    Keyframe::new(0.75, Value::Float(1.0)),
                ],
            ).unwrap()],
            vec![Marker::new(0.25, "a"), Marker::new(0.5, "b")],
        ).unwrap());
        let mut player = Player::new(clip, LoopMode::PingPong);
        player.set_speed(speed).unwrap();
        for delta in deltas {
            let playback = player.advance(delta).unwrap();
            prop_assert!(player.time().is_finite());
            prop_assert!((0.0..=0.75).contains(&player.time()));
            prop_assert!(playback.events.len() < 10_000);
        }
    }

    #[test]
    fn pose_blend_is_clamped_and_type_safe(
        a in proptest::collection::vec(-10.0f32..10.0, 8),
        b in proptest::collection::vec(-10.0f32..10.0, 8),
        weight in -1.0f32..2.0,
    ) {
        let mut left = Pose::new();
        let mut right = Pose::new();
        for index in 0..8 {
            left.insert(format!("p{index}"), Value::Float(a[index]));
            right.insert(format!("p{index}"), Value::Float(b[index]));
        }
        let w = weight.clamp(0.0, 1.0);
        let blended = left.blend(&right, weight);
        for index in 0..8 {
            let expected = a[index] + (b[index] - a[index]) * w;
            let key = format!("p{index}");
            let actual = blended.f32(&key).unwrap();
            prop_assert!((actual - expected).abs() < 1e-4);
        }
    }
}

#[cfg(feature = "serde")]
#[test]
fn a_key_can_go_on_in_its_own_way() {
    use quasar_animation::{ClipSet, Ease};
    let text = r#"{"wave":{"duration":3.0,"tracks":{
        "a":{"cubic":true,"keys":[[0.0,0.0],[1.0,1.0],[2.0,4.0,"linear"],[3.0,0.0]]},
        "b":{"keys":[[0.0,0.0,[0.5,0.0,1.0,1.0]],[1.0,1.0,"step"],[2.0,2.0]]},
        "c.rotation":{"cubic":true,"keys":[[0.0,[0.0,0.0,0.0,1.0]],[1.0,[0.0,0.0,0.0,-1.0]],[2.0,[0.0,1.0,0.0,0.0]]]}}}}"#;
    let set: ClipSet = serde_json::from_str(text).unwrap();
    let clip = set.get("wave").unwrap();
    let at = |name: &str, time: f32| clip.sample(time).f32(name).unwrap();
    // It is as fast before a key as after it, and doesn't stop there.
    let before = at("a", 1.0) - at("a", 0.99);
    let after = at("a", 1.01) - at("a", 1.0);
    assert!((before - after).abs() < 0.001 && (before - 0.02).abs() < 0.001);
    assert_eq!((at("a", 1.0), at("a", 2.5)), (1.0, 2.0));
    assert!(at("b", 0.5) < 0.3);
    assert_eq!((at("b", 1.9), at("b", 2.0)), (1.0, 2.0));
    // The same rotation with another sign is no turn.
    let still = clip
        .sample(0.2)
        .get("c.rotation")
        .unwrap()
        .as_quat()
        .unwrap();
    assert!(still[3].abs() > 0.99, "{still:?}");
    let again: ClipSet = serde_json::from_str(&serde_json::to_string(&set).unwrap()).unwrap();
    assert_eq!(set, again);
    let own = serde_json::to_string(clip).unwrap();
    assert_eq!(&serde_json::from_str::<Clip>(&own).unwrap(), clip);
    let track = clip.tracks()[0].clone();
    assert!(track.clone().with_ease(9, Ease::Linear).is_err());
    assert!(
        track
            .with_ease(0, Ease::Curve([2.0, 0.0, 0.0, 0.0]))
            .is_err()
    );
}
