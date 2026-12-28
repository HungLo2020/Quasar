use quasar_animation::{
    AnimationError, Blend, Clip, Interpolation, Keyframe, LoopMode, Marker, Mix, Parameters,
    StateMachine, Track, Value,
};
use std::sync::Arc;

fn mix(blend: &Blend, set: &[(&str, f32)], missing: &str) -> Mix {
    let mut parameters = Parameters::default();
    for (name, value) in set {
        parameters.set(name, *value);
    }
    Mix::new(blend, &parameters, |clip| match clip {
        _ if clip == missing => None,
        "Idle" => Some(4.0),
        "Run" => Some(0.6),
        _ => Some(1.0),
    })
}

fn weights(mix: &Mix) -> Vec<(&str, f32)> {
    let parts = mix.parts().iter();
    parts.map(|p| (p.clip(), p.weight())).collect()
}

fn along_speed() -> Blend {
    // The order doesn't matter.
    Blend::new(["speed"])
        .with([5.0], "Run")
        .with([0.0], "Idle")
        .with([1.0], "Walk")
}

#[test]
fn one_parameter_mixes_neighbours() {
    let blend = along_speed();
    for (speed, expected) in [
        (-3.0, [0.0, 1.0, 0.0]),
        (0.0, [0.0, 1.0, 0.0]),
        (0.25, [0.0, 0.75, 0.25]),
        (1.0, [0.0, 0.0, 1.0]),
        (4.0, [0.75, 0.0, 0.25]),
        (100.0, [1.0, 0.0, 0.0]),
        (f32::NAN, [0.0, 1.0, 0.0]),
    ] {
        let mix = mix(&blend, &[("speed", speed)], "");
        let got = weights(&mix).into_iter().map(|w| w.1);
        for (got, expected) in got.zip(expected) {
            assert!((got - expected).abs() < 1e-6, "{speed}: {mix:?}");
        }
    }
}

#[test]
fn two_parameters_mix_smoothly_and_the_weights_are_one() {
    let blend = Blend::new(["right", "ahead"])
        .with([0.0, 0.0], "Idle")
        .with([0.0, 1.0], "Walk")
        .with([0.0, 3.0], "Run")
        .with([1.0, 0.0], "Right")
        .with([-1.0, 0.0], "Left")
        .with([0.0, -1.0], "Back");
    for point in &blend.points {
        let at = [("right", point.at[0]), ("ahead", point.at[1])];
        let mix = mix(&blend, &at, "");
        let alone = mix.main().unwrap();
        assert_eq!(alone.weight(), 1.0);
        assert_eq!(quasar_animation::Plays::from(alone.clip()), point.plays);
    }
    let mut last: Option<Mix> = None;
    for step in 0..=800 {
        // Through all of it and beyond its ends.
        let along = step as f32 / 100.0 - 4.0;
        let at = [("right", along * 0.5), ("ahead", along)];
        let now = mix(&blend, &at, "");
        let sum: f32 = now.parts().iter().map(|p| p.weight()).sum();
        assert!((sum - 1.0).abs() < 1e-5, "{sum}");
        for (a, b) in last.iter().flat_map(|l| l.parts()).zip(now.parts()) {
            assert!((a.weight() - b.weight()).abs() < 0.05, "{along}: {now:?}");
        }
        last = Some(now);
    }
}

#[test]
fn what_is_missing_leaves_its_place() {
    let half = mix(&along_speed(), &[("speed", 2.5)], "Walk");
    assert_eq!(weights(&half), [("Run", 0.5), ("Idle", 0.5)]);
    let none = Mix::new(&along_speed(), &Parameters::default(), |_| None);
    assert!(none.is_empty() && none.main().is_none() && none.duration() == 0.0);
}

#[test]
fn a_blend_can_be_in_another() {
    let limping = Blend::new(["speed"])
        .with([0.0], "HurtIdle")
        .with_speed([1.0], "Walk", 0.5);
    let blend = Blend::new(["hurt"])
        .with([0.0], along_speed())
        .with([1.0], limping);
    assert_eq!(blend.problem(), None);
    let mix = mix(&blend, &[("hurt", 0.25), ("speed", 1.0)], "");
    let expected = [
        ("Run", 0.0),
        ("Idle", 0.0),
        ("Walk", 0.75),
        ("HurtIdle", 0.0),
        ("Walk", 0.25),
    ];
    assert_eq!(weights(&mix), expected);
    // The slow walk takes 2 seconds.
    assert!((mix.duration() - 1.25).abs() < 1e-6);
}

#[test]
fn problems_are_found() {
    assert!(Blend::new(["speed"]).problem().is_some());
    let place = along_speed().with([0.0, 1.0], "Jump");
    assert!(place.problem().unwrap().contains("[0.0, 1.0]"));
    let speed = along_speed().with_speed([9.0], "Jump", 0.0);
    assert!(speed.problem().is_some());
    let inside = Blend::new(["a"]).with([0.0], Blend::default());
    assert!(inside.problem().is_some());
}

/// `x` goes from 0 to 1 over the clip.
fn clip(name: &str, seconds: f32) -> Arc<Clip> {
    let keys = [(0.0, 0.0), (seconds, 1.0)];
    let keys = keys.map(|(time, x)| Keyframe::new(time, Value::Float(x)));
    let track = Track::new("x", Interpolation::Linear, keys.to_vec()).unwrap();
    let step = Marker::new(seconds / 2.0, "step");
    Arc::new(Clip::new(name, seconds, vec![track], vec![step]).unwrap())
}

#[test]
fn a_state_plays_a_blend_in_step() {
    let clips = [clip("Idle", 4.0), clip("Walk", 1.0), clip("Run", 0.6)];
    let mut machine = StateMachine::new();
    let layer = machine.add_layer("body");
    machine
        .add_blend(layer, "move", along_speed(), &clips, LoopMode::Loop, 1.0)
        .unwrap();
    let missing = machine.add_blend(layer, "b", along_speed(), &clips[..2], LoopMode::Loop, 1.0);
    assert!(matches!(missing, Err(AnimationError::InvalidBlend(_))));
    // Half walking and half running takes 0.8 seconds.
    machine.set_parameter("speed", 3.0);
    let mut steps = Vec::new();
    for tick in 1..=80 {
        let played = machine.update(0.01).unwrap();
        steps.extend(played.events.into_iter().map(|e| (tick, e.clip)));
        // All are at the same part of their clip.
        let part = tick as f32 / 80.0;
        let x = machine.value("x").unwrap().as_f32().unwrap();
        assert!(tick > 78 || (x - part).abs() < 1e-3, "{tick}: {x}");
        if tick == 70 {
            // Slower, from where it is.
            machine.set_parameter("speed", 1.0);
            let before = x;
            machine.update(0.0).unwrap();
            let after = machine.value("x").unwrap().as_f32().unwrap();
            assert!((after - before).abs() < 1e-5);
            break;
        }
    }
    assert_eq!(steps.len(), 1, "one clip tells of its steps: {steps:?}");
    // 0.125 of a round is left, and a round of walking takes a second.
    assert_eq!(machine.update(0.12).unwrap().wraps, 0);
    assert_eq!(machine.update(0.01).unwrap().wraps, 1);
}
