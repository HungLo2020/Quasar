use quasar_animation::{
    Clip, Compare, Condition, Interpolation, Keyframe, LoopMode, Marker, ParameterValue,
    StateMachine, Track, Transition, Value,
};
use std::sync::Arc;

fn clip(name: &str, value: f32) -> Arc<Clip> {
    Arc::new(
        Clip::new(
            name,
            1.0,
            vec![
                Track::new(
                    "x",
                    Interpolation::Step,
                    vec![Keyframe::new(0.0, Value::Float(value))],
                )
                .unwrap(),
            ],
            vec![Marker::new(0.5, "half")],
        )
        .unwrap(),
    )
}

fn machine() -> (StateMachine, usize) {
    let mut machine = StateMachine::new();
    let layer = machine.add_layer("base");
    machine
        .add_state(layer, "idle", clip("idle", 0.0), LoopMode::Loop, 1.0)
        .unwrap();
    machine
        .add_state(layer, "run", clip("run", 10.0), LoopMode::Loop, 1.0)
        .unwrap();
    machine
        .add_transition(
            layer,
            Transition::new(
                Some("idle".into()),
                "run",
                0.2,
                Condition::Float {
                    parameter: "speed".into(),
                    compare: Compare::Greater,
                    value: 0.5,
                },
            )
            .unwrap(),
        )
        .unwrap();
    (machine, layer)
}

#[test]
fn transitions_crossfade_and_switch_state() {
    let (mut machine, layer) = machine();
    assert_eq!(machine.current_state(layer), Some("idle"));
    machine.set_parameter("speed", ParameterValue::Float(0.0));
    machine.update(0.05).unwrap();
    assert_eq!(machine.current_state(layer), Some("idle"));

    machine.set_parameter("speed", ParameterValue::Float(1.0));
    machine.update(0.01).unwrap();
    assert_eq!(machine.current_state(layer), Some("run"));
    assert!(machine.is_fading(layer));
    let blended = machine.value("x").unwrap().as_f32().unwrap();
    assert!((0.0..10.0).contains(&blended), "blend={blended}");
    machine.update(0.3).unwrap();
    assert!(!machine.is_fading(layer));
    assert_eq!(machine.value("x"), Some(Value::Float(10.0)));
}

#[test]
fn triggers_fire_once_and_conditions_are_validated() {
    let mut machine = StateMachine::new();
    let layer = machine.add_layer("base");
    machine
        .add_state(layer, "idle", clip("idle", 0.0), LoopMode::Loop, 1.0)
        .unwrap();
    machine
        .add_state(layer, "attack", clip("attack", 5.0), LoopMode::Loop, 1.0)
        .unwrap();
    machine
        .add_transition(
            layer,
            Transition::new(
                Some("idle".into()),
                "attack",
                0.0,
                Condition::Trigger("fire".into()),
            )
            .unwrap(),
        )
        .unwrap();
    machine.trigger("fire");
    machine.update(0.01).unwrap();
    assert_eq!(machine.current_state(layer), Some("attack"));
    assert_eq!(machine.parameter("fire"), Some(ParameterValue::Bool(false)));
    assert!(
        !Condition::Float {
            parameter: "x".into(),
            compare: Compare::Greater,
            value: f32::NAN
        }
        .is_valid()
    );
    assert!(Transition::new(None, "missing", 0.0, Condition::Always).is_ok());
}

#[test]
fn layers_blend_by_normalized_weight() {
    let mut machine = StateMachine::new();
    let base = machine.add_layer("base");
    let overlay = machine.add_layer("overlay");
    machine
        .add_state(base, "a", clip("a", 0.0), LoopMode::Loop, 1.0)
        .unwrap();
    machine
        .add_state(overlay, "b", clip("b", 10.0), LoopMode::Loop, 1.0)
        .unwrap();
    machine.set_layer_weight(base, 1.0).unwrap();
    machine.set_layer_weight(overlay, 1.0).unwrap();
    machine.update(0.01).unwrap();
    assert_eq!(machine.value("x"), Some(Value::Float(5.0)));
    machine.set_layer_weight(overlay, 0.0).unwrap();
    assert_eq!(machine.value("x"), Some(Value::Float(0.0)));
    assert_eq!(machine.layer_name(base), Some("base"));
    assert!(machine.set_layer_weight(99, 1.0).is_err());
}

#[test]
fn state_machine_updates_are_deterministic() {
    fn run() -> (Option<&'static str>, Option<Value>, f32) {
        let (mut first, layer) = machine();
        let mut values = Vec::new();
        for tick in 0..200u32 {
            if tick.is_multiple_of(37) {
                first.set_parameter(
                    "speed",
                    ParameterValue::Float(if tick % 2 == 0 { 1.0 } else { 0.0 }),
                );
            }
            first.update(1.0 / 60.0).unwrap();
            if let Some(value) = first.value("x") {
                values.push(value);
            }
        }
        // Leak the state name only for the test comparison; both sides produce
        // the same deterministic sequence.
        let name = match first.current_state(layer) {
            Some("idle") => Some("idle"),
            Some("run") => Some("run"),
            _ => None,
        };
        let last = values.last().copied();
        let time = first.state_time(layer).unwrap_or(-1.0);
        (name, last, time)
    }
    assert_eq!(run(), run());
}

#[test]
fn state_time_is_in_seconds_whatever_the_clip_does() {
    for (loop_mode, speed) in [
        (LoopMode::Loop, 1.0),
        (LoopMode::Once, 1.0),
        (LoopMode::Loop, 0.1),
        (LoopMode::Loop, 0.0),
    ] {
        let mut machine = StateMachine::new();
        let layer = machine.add_layer("base");
        for name in ["wait", "leave"] {
            machine
                .add_state(layer, name, clip(name, 0.0), loop_mode, speed)
                .unwrap();
        }
        let later = Condition::StateTimeGreater(3.0);
        machine
            .add_transition(layer, Transition::from_any("leave", 0.0, later).unwrap())
            .unwrap();
        for _ in 0..12 {
            machine.update(0.25).unwrap();
        }
        assert_eq!(machine.current_state(layer), Some("wait"));
        assert_eq!(machine.state_time(layer), Some(3.0));
        machine.update(0.25).unwrap();
        assert_eq!(machine.current_state(layer), Some("leave"));
        assert_eq!(machine.state_time(layer), Some(0.0));
    }
}

#[test]
fn a_state_can_play_its_clip_backwards_once() {
    let mut machine = StateMachine::new();
    let layer = machine.add_layer("base");
    let open = Clip::new(
        "open",
        1.0,
        vec![
            Track::new(
                "x",
                Interpolation::Linear,
                vec![
                    Keyframe::new(0.0, Value::Float(0.0)),
                    Keyframe::new(1.0, Value::Float(8.0)),
                ],
            )
            .unwrap(),
        ],
        vec![],
    );
    let open = Arc::new(open.unwrap());
    machine
        .add_state(layer, "opening", open.clone(), LoopMode::Once, 1.0)
        .unwrap();
    machine
        .add_state(layer, "closing", open, LoopMode::Once, -1.0)
        .unwrap();
    let close = Condition::Trigger("close".into());
    machine
        .add_transition(layer, Transition::from_any("closing", 0.0, close).unwrap())
        .unwrap();
    machine.update(1.0).unwrap();
    machine.trigger("close");
    machine.update(0.25).unwrap();
    assert_eq!(machine.value("x"), Some(Value::Float(8.0)));
    machine.update(0.25).unwrap();
    assert_eq!(machine.value("x"), Some(Value::Float(6.0)));
    machine.update(1.0).unwrap();
    assert_eq!(machine.value("x"), Some(Value::Float(0.0)));
}

#[test]
fn markers_come_in_the_order_they_are_passed() {
    let steps = vec![Marker::new(0.1, "left"), Marker::new(0.9, "right")];
    let walk = Arc::new(Clip::new("walk", 1.0, vec![], steps).unwrap());
    let mut machine = StateMachine::new();
    let layer = machine.add_layer("base");
    machine
        .add_state(layer, "walk", walk, LoopMode::Loop, 1.0)
        .unwrap();
    machine.update(0.85).unwrap();
    let events = machine.update(0.3).unwrap().events;
    let names: Vec<_> = events.iter().map(|event| event.marker.as_str()).collect();
    assert_eq!(names, ["right", "left"]);
}
