use super::*;

fn input_with(bindings: Bindings) -> InputState {
    let mut input = InputState::default();
    input.set_bindings(bindings).unwrap();
    input
}
#[test]
fn short_taps_and_repeats_preserve_action_edges_until_consumed() {
    let mut bindings = Bindings::default();
    bindings.bind("serve", Binding::key(Key::Space));
    let mut input = input_with(bindings);
    input.key(Key::Space, true);
    input.key(Key::Space, false);
    assert_eq!(
        input.action("serve"),
        ActionState {
            value: 0.0,
            pressed: true,
            released: true
        }
    );
    input.consume_edges();
    assert_eq!(input.action("serve"), ActionState::default());
    input.key(Key::Space, true);
    input.consume_edges();
    input.key(Key::Space, true);
    assert!(input.action("serve").held());
    assert!(!input.action("serve").pressed);
}
#[test]
fn alternate_bindings_release_only_when_the_action_becomes_inactive() {
    let mut bindings = Bindings::default();
    bindings.bind("fire", Binding::key(Key::Space)).bind(
        "fire",
        Binding::Button {
            button: Button::Mouse(MouseButton::Left),
        },
    );
    let mut input = input_with(bindings);
    input.key(Key::Space, true);
    input.consume_edges();
    input.mouse_button(MouseButton::Left, true);
    assert!(!input.action("fire").pressed);
    input.key(Key::Space, false);
    assert!(input.action("fire").held());
    assert!(!input.action("fire").released);
    input.mouse_button(MouseButton::Left, false);
    assert!(input.action("fire").released);
}
#[test]
fn axes_cancel_opposing_keys_and_focus_loss_cancels_pending_commands() {
    let mut bindings = Bindings::default();
    bindings.bind("move", Binding::axis(Key::KeyW, Key::KeyS));
    let mut input = input_with(bindings);
    input.key(Key::KeyW, true);
    assert_eq!(input.action("move").value, -1.0);
    input.key(Key::KeyS, true);
    assert_eq!(input.action("move").value, 0.0);
    input.key(Key::KeyW, false);
    assert_eq!(input.action("move").value, 1.0);
    input.text.push_str("unsent chat");
    input.release_all();
    assert!(input.text.is_empty());
    assert_eq!(
        input.action("move"),
        ActionState {
            value: 0.0,
            pressed: false,
            released: true
        }
    );
    assert!(!input.held(Key::KeyS));
    assert!(input.released(Key::KeyS));
    input.consume_edges();
    assert_eq!(input.action("move"), ActionState::default());
    // A key pressed after focus returns must produce a fresh edge, not inherit
    // stale state cleared by release_all.
    input.key(Key::KeyS, true);
    assert!(input.action("move").pressed);
    assert!(input.action("move").held());
}
#[test]
fn chord_edges_are_immediate_and_consumed_without_affecting_other_actions() {
    let mut bindings = Bindings::default();
    bindings
        .bind("fullscreen", Binding::chord([Key::AltLeft, Key::Enter]))
        .bind("serve", Binding::key(Key::Space));
    let mut input = input_with(bindings);
    input.key(Key::Enter, true);
    assert!(!input.take_pressed("fullscreen"));
    input.key(Key::AltLeft, true);
    assert!(input.take_pressed("fullscreen"));
    input.key(Key::Space, true);
    assert!(!input.take_pressed("fullscreen"));
    assert!(input.action("serve").pressed);
    input.key(Key::AltLeft, false);
    assert!(input.action("fullscreen").released);
}
#[test]
fn rebinding_has_no_spurious_press_and_invalid_replacement_keeps_old_bindings() {
    let mut input = InputState::default();
    input.key(Key::KeyW, true);
    let mut bindings = Bindings::default();
    bindings.bind("fire", Binding::key(Key::KeyW));
    input.set_bindings(bindings.clone()).unwrap();
    assert!(input.action("fire").held());
    assert!(!input.action("fire").pressed);
    assert!(!input.button_pressed(Button::Key(Key::KeyW)));
    let mut invalid = bindings.clone();
    invalid.bind("bad", Binding::chord([]));
    assert!(input.set_bindings(invalid).is_err());
    assert_eq!(input.bindings(), &bindings);
    input.key(Key::KeyW, false);
    assert!(input.action("fire").released);
}
#[test]
fn duplicate_keyboard_and_gamepad_events_create_no_duplicate_edges() {
    let mut bindings = Bindings::default();
    bindings
        .bind("fire", Binding::key(Key::Space))
        .bind("fire", Binding::gamepad_button(GamepadButton::South));
    let mut input = input_with(bindings);
    input.key(Key::Space, true);
    input.key(Key::Space, true);
    assert!(input.action("fire").pressed);
    input.consume_edges();
    input.key(Key::Space, true);
    assert!(!input.action("fire").pressed);
    input.key(Key::Space, false);
    assert!(input.action("fire").released);
    input.consume_edges();
    input.key(Key::Space, false);
    assert!(!input.action("fire").released);

    input.gamepad_button(GamepadButton::South, true);
    input.gamepad_button(GamepadButton::South, true);
    assert!(input.action("fire").pressed);
    input.consume_edges();
    input.gamepad_button(GamepadButton::South, false);
    input.gamepad_button(GamepadButton::South, false);
    assert!(input.action("fire").released);
}

#[test]
fn simultaneous_keyboard_and_gamepad_sources_release_only_at_zero() {
    let mut bindings = Bindings::default();
    bindings
        .bind("right", Binding::key(Key::ArrowRight))
        .bind("right", Binding::gamepad_axis(GamepadAxis::LeftStickX));
    let mut input = input_with(bindings);
    input.key(Key::ArrowRight, true);
    input.gamepad_axis(GamepadAxis::LeftStickX, 0.6);
    assert_eq!(input.action("right").value, 1.0);
    input.key(Key::ArrowRight, false);
    assert!(input.action("right").held());
    assert!(!input.action("right").released);
    input.gamepad_axis(GamepadAxis::LeftStickX, 0.0);
    assert!(!input.action("right").held());
    assert!(input.action("right").released);
}

#[test]
fn hub_release_all_clears_inputs_but_keeps_assignments() {
    let mut bindings = Bindings::default();
    bindings
        .bind("fire", Binding::gamepad_button(GamepadButton::South))
        .bind("walk", Binding::key(Key::KeyW));
    let mut hub = GamepadHub::new();
    hub.add_player(PlayerId::new(0)).unwrap();
    hub.player_mut(PlayerId::new(0))
        .unwrap()
        .input
        .set_bindings(bindings)
        .unwrap();
    let device = hub.connect(GamepadFingerprint::new("Focus Pad"));
    hub.assign(PlayerId::new(0), device).unwrap();
    hub.button(device, GamepadButton::South, true);
    hub.player_mut(PlayerId::new(0))
        .unwrap()
        .input
        .key(Key::KeyW, true);
    hub.release_all();
    let player = hub.player(PlayerId::new(0)).unwrap();
    assert!(!player.input.action("fire").held());
    assert!(!player.input.action("walk").held());
    assert!(player.input.action("fire").released);
    assert_eq!(hub.assignment(PlayerId::new(0)), Some(device));
}

#[test]
fn gamepad_buttons_axes_and_keyboard_combine_into_named_actions() {
    let mut bindings = Bindings::default();
    bindings
        .bind("fire", Binding::key(Key::Space))
        .bind("fire", Binding::gamepad_button(GamepadButton::South))
        .bind("move", Binding::axis(Key::KeyA, Key::KeyD))
        .bind("move", Binding::gamepad_axis(GamepadAxis::LeftStickX));
    let mut input = input_with(bindings);
    input.gamepad_button(GamepadButton::South, true);
    assert!(input.action("fire").held());
    assert!(input.action("fire").pressed);
    input.consume_edges();
    input.key(Key::Space, true);
    assert!(!input.action("fire").pressed);
    input.gamepad_axes([
        (GamepadAxis::LeftStickX, 0.8),
        (GamepadAxis::LeftStickY, 0.0),
    ]);
    assert!((input.action("move").value - 0.8).abs() < 1e-6);
    input.key(Key::KeyA, true);
    assert!((input.action("move").value + 0.2).abs() < 1e-6);
    input.gamepad_button(GamepadButton::South, false);
    assert!(input.action("fire").held());
    assert!(!input.action("fire").released);
    input.key(Key::Space, false);
    assert!(!input.action("fire").held());
    assert!(input.action("fire").released);
    input.release_all();
    assert_eq!(input.gamepad_axis_value(GamepadAxis::LeftStickX), 0.0);
    assert!(!input.button_held(Button::Gamepad(GamepadButton::South)));
}

#[test]
fn stick_deadzones_calibration_and_trigger_thresholds_are_deterministic() {
    let mut state = GamepadState::default();
    state.set_axis(GamepadAxis::LeftStickX, 0.1);
    assert_eq!(state.left_stick(), (0.0, 0.0));
    state.set_axis(GamepadAxis::LeftStickX, 0.5);
    let (x, y) = state.left_stick();
    assert!((x - 0.35 / 0.85).abs() < 1e-6);
    assert_eq!(y, 0.0);

    let mut config = GamepadConfig::default();
    config.left_stick.deadzone = 0.0;
    config.left_stick.outer = 0.0;
    assert!(config.validate().is_err());

    config = GamepadConfig::default();
    config.left_trigger = TriggerConfig {
        rest: 0.0,
        pressed: 1.0,
        deadzone: 0.1,
    };
    let mut state = GamepadState::new(config).unwrap();
    state.set_axis(GamepadAxis::LeftTrigger, 0.05);
    assert_eq!(state.left_trigger(), 0.0);
    state.set_axis(GamepadAxis::LeftTrigger, 0.55);
    assert!((state.left_trigger() - 0.5).abs() < 1e-6);

    config.left_stick.invert_x = true;
    config.left_stick.deadzone = 0.0;
    let mut state = GamepadState::new(config).unwrap();
    state.set_axis(GamepadAxis::LeftStickX, 0.5);
    assert!(state.left_stick().0 < 0.0);
}

#[test]
fn player_input_releases_only_gamepad_state_when_unassigned() {
    let mut bindings = Bindings::default();
    bindings
        .bind("move", Binding::gamepad_axis(GamepadAxis::LeftStickY))
        .bind("walk", Binding::key(Key::KeyW));
    let mut player = PlayerInput::new(PlayerId::new(0));
    player.input.set_bindings(bindings).unwrap();
    player.assign(Some(GamepadId::new(7)));
    player.input.key(Key::KeyW, true);
    player.axis(GamepadAxis::LeftStickY, -0.9);
    assert!((player.input.action("move").value + (0.9 - 0.15) / 0.85).abs() < 1e-6);
    assert_eq!(player.input.action("walk").value, 1.0);
    player.assign(None);
    assert_eq!(player.input.action("move").value, 0.0);
    assert!(player.input.action("move").released);
    assert_eq!(player.input.action("walk").value, 1.0);
    assert_eq!(
        player.gamepad_state().raw_axis(GamepadAxis::LeftStickY),
        0.0
    );
}

#[test]
fn hub_routes_multiple_players_and_restores_preferences_after_reconnect() {
    let fingerprint = GamepadFingerprint::new("Test Pad")
        .with_ids(Some(0x1234), Some(0x5678))
        .with_uuid(Some([7; 16]));
    let mut bindings = Bindings::default();
    bindings
        .bind("fire", Binding::gamepad_button(GamepadButton::South))
        .bind("move", Binding::gamepad_axis(GamepadAxis::LeftStickX));
    let mut hub = GamepadHub::new();
    hub.add_player(PlayerId::new(0)).unwrap();
    hub.add_player(PlayerId::new(1)).unwrap();
    hub.player_mut(PlayerId::new(0))
        .unwrap()
        .input
        .set_bindings(bindings.clone())
        .unwrap();
    hub.player_mut(PlayerId::new(1))
        .unwrap()
        .input
        .set_bindings(bindings)
        .unwrap();
    let device = hub.connect(fingerprint.clone());
    hub.assign(PlayerId::new(0), device).unwrap();
    let second = hub.connect(GamepadFingerprint::new("Second Pad"));
    hub.assign(PlayerId::new(1), second).unwrap();
    assert!(hub.button(device, GamepadButton::South, true));
    assert!(
        hub.player(PlayerId::new(0))
            .unwrap()
            .input
            .action("fire")
            .held()
    );
    assert!(
        !hub.player(PlayerId::new(1))
            .unwrap()
            .input
            .action("fire")
            .held()
    );
    assert!(hub.button(second, GamepadButton::South, true));
    assert!(
        hub.player(PlayerId::new(1))
            .unwrap()
            .input
            .action("fire")
            .held()
    );
    hub.disconnect(device);
    assert!(
        !hub.player(PlayerId::new(0))
            .unwrap()
            .input
            .action("fire")
            .held()
    );
    assert!(
        hub.player(PlayerId::new(0))
            .unwrap()
            .input
            .action("fire")
            .released
    );
    // The other player's controller is untouched by the first disconnect.
    assert!(
        hub.player(PlayerId::new(1))
            .unwrap()
            .input
            .action("fire")
            .held()
    );
    let preferences = hub.preferences();
    let encoded = serde_json::to_string(&preferences).unwrap();
    let decoded: GamepadPreferences = serde_json::from_str(&encoded).unwrap();
    let reconnected = hub.connect(fingerprint);
    assert_eq!(hub.assignment(PlayerId::new(0)), Some(reconnected));
    hub.apply_preferences(decoded).unwrap();
    assert_eq!(hub.assignment(PlayerId::new(0)), Some(reconnected));
}

#[test]
fn hub_preserves_ids_for_explicit_reconnect_and_exposes_events() {
    let fingerprint = GamepadFingerprint::new("Reconnect Pad");
    let mut hub = GamepadHub::new();
    hub.add_player(PlayerId::new(0)).unwrap();
    let id = hub.connect(fingerprint.clone());
    hub.assign(PlayerId::new(0), id).unwrap();
    hub.player_mut(PlayerId::new(0))
        .unwrap()
        .input
        .set_bindings({
            let mut bindings = Bindings::default();
            bindings.bind("east", Binding::gamepad_button(GamepadButton::East));
            bindings
        })
        .unwrap();
    hub.handle_event(&GamepadEvent::button(id, GamepadButton::East, true))
        .unwrap();
    assert!(
        hub.player(PlayerId::new(0))
            .unwrap()
            .input
            .action("east")
            .held()
    );
    hub.disconnect(id);
    hub.connect_with_id(id, fingerprint).unwrap();
    assert_eq!(hub.assignment(PlayerId::new(0)), Some(id));
    hub.handle_event(&GamepadEvent::disconnected(id)).unwrap();
    assert_eq!(hub.assignment(PlayerId::new(0)), None);
}

#[cfg(feature = "diagnostics")]
#[test]
fn gamepad_hub_records_hotplug_and_assignment_through_an_explicit_sink() {
    use quasar_diagnostics::{Diagnostics, MemorySink};
    use std::sync::Arc;
    let sink = Arc::new(MemorySink::new(16));
    let mut hub = GamepadHub::new();
    hub.set_diagnostics(Some(Diagnostics::new(sink.clone())));
    hub.add_player(PlayerId::new(0)).unwrap();
    let id = hub.connect(GamepadFingerprint::new("Diagnostic Pad"));
    hub.assign(PlayerId::new(0), id).unwrap();
    hub.disconnect(id);
    let records = sink.records();
    assert!(
        records
            .iter()
            .any(|record| record.name == "gamepad_connected")
    );
    assert!(
        records
            .iter()
            .any(|record| record.name == "gamepad_assigned")
    );
    assert!(
        records
            .iter()
            .any(|record| record.name == "gamepad_disconnected")
    );
}

#[test]
fn invalid_gamepad_config_assignment_and_bindings_are_rejected() {
    let config = GamepadConfig {
        trigger_button_threshold: f32::NAN,
        ..GamepadConfig::default()
    };
    assert!(config.validate().is_err());
    assert!(GamepadState::new(config).is_err());
    let mut hub = GamepadHub::new();
    hub.add_player(PlayerId::new(0)).unwrap();
    assert!(matches!(
        hub.assign(PlayerId::new(0), GamepadId::new(99)),
        Err(GamepadError::UnknownGamepad(_))
    ));
    assert!(matches!(
        hub.prefer(PlayerId::new(9), GamepadFingerprint::new("x")),
        Err(GamepadError::UnknownPlayer(_))
    ));
    let mut bindings = Bindings::default();
    bindings.bind(
        "bad",
        Binding::gamepad_axis_scaled(GamepadAxis::LeftStickX, f32::NAN),
    );
    assert!(bindings.validate().is_err());

    let mut gamepad = Bindings::default();
    gamepad
        .bind("fire", Binding::gamepad_button(GamepadButton::South))
        .bind("move", Binding::gamepad_axis(GamepadAxis::LeftStickX));
    let encoded = serde_json::to_string(&gamepad).unwrap();
    assert!(encoded.contains("gamepad"));
    let restored: Bindings = serde_json::from_str(&encoded).unwrap();
    assert_eq!(restored, gamepad);
    assert!(
        serde_json::from_str::<Bindings>(
            r#"{"actions":{"x":[{"type":"gamepad_axis","axis":"not_an_axis","scale":1.0}]}}"#
        )
        .is_err()
    );
}

#[test]
fn bindings_serialize_and_reject_typographical_errors_and_ambiguous_sources() {
    let mut bindings = Bindings::default();
    bindings
        .bind("move", Binding::axis(Key::KeyW, Key::KeyS))
        .bind("pause", Binding::chord([Key::ControlLeft, Key::KeyP]));
    let json = serde_json::to_string(&bindings).unwrap();
    let restored: Bindings = serde_json::from_str(&json).unwrap();
    restored.validate().unwrap();
    assert_eq!(bindings, restored);
    assert!(serde_json::from_str::<Bindings>(&json.replace("KeyW", "NotAKey")).is_err());
    assert!(serde_json::from_str::<Bindings>(r#"{"actionz":{}}"#).is_err());
    for binding in [
        Binding::axis(Key::KeyW, Key::KeyW),
        Binding::chord([Key::AltLeft, Key::AltLeft]),
    ] {
        let mut invalid = Bindings::default();
        invalid.bind("bad", binding);
        assert!(invalid.validate().is_err());
    }
    let mut invalid = Bindings::default();
    invalid.bind(" ", Binding::key(Key::Space));
    assert!(invalid.validate().is_err());
}

#[test]
fn frame_snapshot_keeps_short_taps_until_a_tick_and_delivers_edges_once() {
    let mut bindings = Bindings::default();
    bindings
        .bind("fire", Binding::key(Key::Space))
        .bind("move", Binding::axis(Key::KeyA, Key::KeyD));
    let mut input = InputState::default();
    input.set_bindings(bindings).unwrap();
    input.key(Key::Space, true);
    input.key(Key::Space, false);
    input.key(Key::KeyD, true);
    let mut frame = input.frame(1);
    assert!(frame.pressed(Key::Space));
    assert!(frame.released(Key::Space));
    assert!(frame.action("fire").pressed);
    assert!(frame.held(Key::KeyD));
    assert_eq!(frame.action("move").value, 1.0);
    // A paused/frame-only frame can inspect the edge without clearing it.
    let still_pending = input.frame(2);
    assert!(still_pending.action("fire").pressed);
    // First simulation tick clears transient edges but keeps held state.
    frame.apply_consumption(&mut input);
    input.consume_edges();
    frame.clear_transient();
    assert!(!frame.pressed(Key::Space));
    assert!(!frame.action("fire").pressed);
    assert!(frame.held(Key::KeyD));
    let next = input.frame(3);
    assert!(!next.action("fire").pressed);
    assert!(next.held(Key::KeyD));
    assert_eq!(next.action("move").value, 1.0);
}

#[test]
fn frame_consumption_is_visible_to_the_next_frame_and_respects_all() {
    let mut bindings = Bindings::default();
    bindings.bind("ui_activate", Binding::key(Key::Enter));
    let mut input = InputState::default();
    input.set_bindings(bindings).unwrap();
    input.key(Key::Enter, true);
    input.mouse_button(MouseButton::Left, true);
    let mut frame = input.frame(1);
    assert!(frame.consume_action("ui_activate"));
    assert!(!frame.action("ui_activate").pressed);
    frame.apply_consumption(&mut input);
    let next = input.frame(2);
    assert!(!next.action("ui_activate").pressed);
    assert!(next.mouse_held(MouseButton::Left));
    let mut frame = input.frame(3);
    frame.consume_all();
    frame.apply_consumption(&mut input);
    let after = input.frame(4);
    assert!(after.mouse_held(MouseButton::Left));
    assert!(!after.mouse_pressed(MouseButton::Left));
    assert_eq!(after.action("ui_activate").value, 1.0);
    assert!(!after.action("ui_activate").pressed);
}

#[test]
fn focus_loss_releases_held_actions_in_the_next_frame() {
    let mut bindings = Bindings::default();
    bindings.bind("move", Binding::key(Key::KeyW));
    let mut input = InputState::default();
    input.set_bindings(bindings).unwrap();
    input.key(Key::KeyW, true);
    input.release_all();
    let frame = input.frame(1);
    assert!(!frame.held(Key::KeyW));
    assert!(frame.released(Key::KeyW));
    assert!(!frame.action("move").pressed);
}

#[test]
fn pointer_consumption_preserves_position_and_holds_until_native_release() {
    let mut input = InputState {
        cursor_physical: Some((12.0, 34.0)),
        ..InputState::default()
    };
    input.mouse_button(MouseButton::Left, true);
    let mut frame = input.frame(1);
    assert!(frame.consume_pointer());
    assert_eq!(frame.cursor_physical(), None);
    assert!(!frame.mouse_held(MouseButton::Left));
    frame.apply_consumption(&mut input);
    let next = input.frame(2);
    assert_eq!(next.cursor_physical(), Some((12.0, 34.0)));
    assert!(next.mouse_held(MouseButton::Left));
    assert!(!next.mouse_pressed(MouseButton::Left));
    input.mouse_button(MouseButton::Left, false);
    assert!(input.frame(3).mouse_released(MouseButton::Left));
}

#[test]
fn keyboard_consumption_does_not_retrigger_a_held_action() {
    let mut bindings = Bindings::default();
    bindings.bind("move", Binding::key(Key::KeyW));
    let mut input = InputState::default();
    input.set_bindings(bindings).unwrap();
    input.key(Key::KeyW, true);
    let mut frame = input.frame(1);
    assert!(frame.consume_keyboard());
    assert!(!frame.held(Key::KeyW));
    frame.apply_consumption(&mut input);
    // An unrelated native transition reevaluates bindings.
    input.key(Key::KeyA, true);
    let next = input.frame(2);
    assert!(next.held(Key::KeyW));
    assert_eq!(next.action("move").value, 1.0);
    assert!(!next.action("move").pressed);
    input.key(Key::KeyW, false);
    assert!(input.frame(3).action("move").released);
}

#[test]
fn taking_the_keyboard_leaves_what_other_devices_drive() {
    let mut bindings = Bindings::default();
    bindings
        .bind("move", Binding::axis(Key::KeyA, Key::KeyD))
        .bind("move", Binding::gamepad_axis(GamepadAxis::LeftStickX))
        .bind("move", Binding::chord([Key::ControlLeft, Key::KeyM]))
        .bind("jump", Binding::key(Key::Space))
        .bind("jump", Binding::gamepad_button(GamepadButton::South))
        .bind(
            "fire",
            Binding::Button {
                button: Button::Mouse(MouseButton::Left),
            },
        )
        .bind("map", Binding::key(Key::Tab));
    let mut input = InputState::default();
    input.set_bindings(bindings).unwrap();
    input.gamepad_axis(GamepadAxis::LeftStickX, 0.5);
    input.gamepad_button(GamepadButton::South, true);
    input.mouse_button(MouseButton::Left, true);
    // Half of a chord doesn't drive its action.
    input.key(Key::KeyM, true);
    // A tap that is over within the frame.
    input.key(Key::Tab, true);
    input.key(Key::Tab, false);
    let whole = input.frame(1);

    let mut frame = whole.clone();
    assert!(frame.consume_keyboard());
    assert_eq!(frame.action("move").value, 0.5);
    assert!(frame.action("jump").pressed && frame.action("fire").pressed);
    assert_eq!(frame.action("map"), ActionState::default());
    let mut copy = whole.clone();
    copy.consume_as(&frame);
    assert!(copy.action("jump").pressed && !copy.action("map").pressed);
    // A press carried over from an earlier frame is still the key's.
    let mut later = InputState::default().frame(2);
    later.prepend_transient(&whole);
    assert!(later.consume_keyboard());
    assert!(later.action("jump").pressed && !later.action("map").pressed);

    let mut frame = whole;
    assert!(frame.consume_button_and_actions(Button::Gamepad(GamepadButton::South)));
    assert!(!frame.button_held(Button::Gamepad(GamepadButton::South)));
    assert_eq!(frame.action("jump"), ActionState::default());
    assert_eq!(frame.action("move").value, 0.5);
    frame.apply_consumption(&mut input);
    assert!(!input.action("jump").pressed && input.action("fire").pressed);

    // A key that drives the action together with the stick takes it along.
    input.key(Key::KeyD, true);
    let mut frame = input.frame(3);
    frame.consume_keyboard();
    assert_eq!(frame.action("move").value, 0.0);
}

fn key_events(events: &[InputEvent]) -> Vec<(Option<Key>, KeyState)> {
    events
        .iter()
        .filter_map(|event| match event {
            InputEvent::Key { key, state, .. } => Some((*key, *state)),
            _ => None,
        })
        .collect()
}

#[test]
fn a_double_press_within_one_frame_is_counted_twice_in_order() {
    let mut input = InputState::default();
    input.key(Key::Space, true);
    input.key(Key::Space, false);
    input.key(Key::Space, true);
    // The snapshot merges both presses into one edge ...
    assert!(input.pressed(Key::Space));
    // ... while the ordered stream keeps every transition.
    assert_eq!(
        key_events(input.events()),
        vec![
            (Some(Key::Space), KeyState::Pressed),
            (Some(Key::Space), KeyState::Released),
            (Some(Key::Space), KeyState::Pressed),
        ]
    );
    assert_eq!(input.press_count(Button::Key(Key::Space)), 2);
    let frame = input.frame(1);
    assert_eq!(frame.press_count(Button::Key(Key::Space)), 2);
    assert_eq!(frame.events(), input.events());
    input.consume_edges();
    assert!(input.events().is_empty());
}

#[test]
fn press_and_release_within_one_frame_stay_visible_as_events() {
    let mut input = InputState::default();
    input.mouse_button(MouseButton::Left, true);
    input.mouse_button(MouseButton::Left, false);
    assert!(input.mouse_pressed(MouseButton::Left));
    assert!(input.mouse_released(MouseButton::Left));
    assert!(!input.mouse_held(MouseButton::Left));
    assert!(matches!(
        input.events(),
        [
            InputEvent::MouseButton { pressed: true, .. },
            InputEvent::MouseButton { pressed: false, .. }
        ]
    ));
    // Duplicate transitions are not events, matching the edge rules.
    input.mouse_button(MouseButton::Left, false);
    assert_eq!(input.events().len(), 2);
}

#[test]
fn backspace_repeats_are_events_but_never_press_edges() {
    let mut bindings = Bindings::default();
    bindings.bind("erase", Binding::key(Key::Backspace));
    let mut input = input_with(bindings);
    input.key_event(Some(Key::Backspace), KeyState::Pressed, None);
    assert!(input.action("erase").pressed);
    input.consume_edges();
    for _ in 0..3 {
        input.key_event(Some(Key::Backspace), KeyState::Repeat, None);
    }
    assert!(input.repeated(Key::Backspace));
    assert!(input.pressed_or_repeated(Key::Backspace));
    assert!(!input.pressed(Key::Backspace));
    assert!(!input.action("erase").pressed, "bindings ignore repeats");
    assert!(input.action("erase").held());
    assert_eq!(input.press_count(Button::Key(Key::Backspace)), 0);
    assert_eq!(
        key_events(input.events()),
        vec![(Some(Key::Backspace), KeyState::Repeat); 3]
    );
    let frame = input.frame(2);
    assert!(frame.repeated(Key::Backspace));
    assert!(frame.pressed_or_repeated(Key::Backspace));
    // A press of a held key (a backend without repeat flags) is a repeat.
    input.consume_edges();
    input.key_event(Some(Key::Backspace), KeyState::Pressed, None);
    assert!(input.repeated(Key::Backspace));
    assert!(!input.pressed(Key::Backspace));
    input.key_event(Some(Key::Backspace), KeyState::Released, None);
    assert!(input.released(Key::Backspace));
    // A release of a key that is not held is ignored.
    let count = input.events().len();
    input.key_event(Some(Key::Backspace), KeyState::Released, None);
    assert_eq!(input.events().len(), count);
}

#[test]
fn mixed_keyboard_and_mouse_events_keep_arrival_order() {
    let mut input = InputState::default();
    input.cursor_moved(10.0, 20.0);
    input.mouse_button(MouseButton::Left, true);
    input.key_event(Some(Key::KeyA), KeyState::Pressed, Some("a"));
    input.mouse_button(MouseButton::Left, false);
    input.scroll((0.0, 1.0), (0.0, 0.0));
    input.commit_text("é");
    input.key_event(None, KeyState::Pressed, Some("ß"));
    let events = input.events();
    assert!(matches!(
        events[0],
        InputEvent::CursorMoved { x: 10.0, y: 20.0 }
    ));
    assert!(matches!(
        events[1],
        InputEvent::MouseButton {
            pressed: true,
            position: Some((10.0, 20.0)),
            ..
        }
    ));
    assert!(matches!(
        &events[2],
        InputEvent::Key { key: Some(Key::KeyA), state: KeyState::Pressed, text: Some(text), .. }
            if text == "a"
    ));
    assert!(matches!(
        events[3],
        InputEvent::MouseButton { pressed: false, .. }
    ));
    assert!(matches!(
        events[4],
        InputEvent::Scroll {
            lines: (0.0, 1.0),
            ..
        }
    ));
    assert!(matches!(&events[5], InputEvent::Text(text) if text == "é"));
    assert!(matches!(&events[6], InputEvent::Key { key: None, .. }));
    assert_eq!(input.text, "aéß");
    // "Type then click" differs from "click then type".
    let mut other = InputState::default();
    other.key(Key::KeyA, true);
    other.mouse_button(MouseButton::Left, true);
    assert!(matches!(other.events()[0], InputEvent::Key { .. }));
    assert!(matches!(other.events()[1], InputEvent::MouseButton { .. }));
}

#[test]
fn modifiers_track_platform_state_and_held_keys_and_reset_on_focus_loss() {
    let mut input = InputState::default();
    assert!(input.modifiers().is_empty());
    input.set_modifiers(Modifiers::CONTROL);
    assert_eq!(input.modifiers(), Modifiers::CONTROL);
    input.key(Key::ShiftLeft, true);
    assert_eq!(input.modifiers(), Modifiers::CONTROL | Modifiers::SHIFT);
    input.mouse_button(MouseButton::Left, true);
    assert!(matches!(
        input.events().last(),
        Some(InputEvent::MouseButton { modifiers, .. }) if *modifiers == Modifiers::CONTROL | Modifiers::SHIFT
    ));
    assert_eq!(
        input.frame(1).modifiers(),
        Modifiers::CONTROL | Modifiers::SHIFT
    );
    input.consume_edges();
    input.focus_changed(false);
    assert!(
        input.modifiers().is_empty(),
        "focus loss drops stale modifiers"
    );
    // The ordered stream says what was released, so event consumers do not
    // keep keys stuck down.
    let events = input.events();
    assert!(matches!(events[0], InputEvent::Focus(false)));
    assert!(events.iter().any(|event| matches!(
        event,
        InputEvent::Key {
            key: Some(Key::ShiftLeft),
            state: KeyState::Released,
            ..
        }
    )));
    assert!(events.iter().any(|event| matches!(
        event,
        InputEvent::MouseButton {
            button: MouseButton::Left,
            pressed: false,
            ..
        }
    )));
    input.focus_changed(true);
    assert!(input.modifiers().is_empty());
}

#[test]
fn consuming_input_also_hides_its_events() {
    let mut input = InputState::default();
    input.key_event(Some(Key::KeyA), KeyState::Pressed, Some("a"));
    input.mouse_button(MouseButton::Left, true);
    input.scroll((0.0, 1.0), (0.0, 0.0));
    let mut frame = input.frame(1);
    assert!(frame.consume_keyboard());
    assert!(frame.events().iter().all(|event| !event.is_keyboard()));
    assert_eq!(frame.events().len(), 2);
    assert!(frame.consume_pointer());
    assert!(frame.consume_scroll());
    assert!(frame.events().is_empty());
    frame.apply_consumption(&mut input);
    assert!(input.events().is_empty());

    let mut input = InputState::default();
    input.key_event(Some(Key::KeyA), KeyState::Pressed, Some("a"));
    let mut frame = input.frame(1);
    assert!(frame.consume_text());
    assert!(matches!(
        &frame.events()[0],
        InputEvent::Key { text: None, .. }
    ));
    frame.apply_consumption(&mut input);
    assert!(matches!(
        &input.events()[0],
        InputEvent::Key { text: None, .. }
    ));
}

#[test]
fn scroll_consumption_propagates_across_frame_copies_without_hiding_other_input() {
    for (lines, pixels) in [
        ((0.0, -3.0), (0.0, 0.0)),
        ((0.0, 0.0), (12.0, -48.0)),
        ((2.0, -1.0), (-24.0, 12.0)),
    ] {
        let mut input = InputState::default();
        input.cursor_moved(10.0, 20.0);
        input.key_event(Some(Key::KeyA), KeyState::Pressed, Some("a"));
        input.scroll(lines, pixels);
        input.relative_motion = (3.0, 4.0);
        let mut frame = input.frame(1);
        let mut ui = frame.clone();
        assert!(ui.consume_scroll());
        assert!(!ui.consume_scroll(), "one consumer must not take it twice");
        frame.consume_as(&ui);
        frame.apply_consumption(&mut input);
        for view in [&ui, &frame, &input.frame(2)] {
            assert_eq!(view.scroll_lines(), (0.0, 0.0));
            assert_eq!(view.scroll_pixels(), (0.0, 0.0));
            assert!(
                view.events()
                    .iter()
                    .all(|event| !matches!(event, InputEvent::Scroll { .. }))
            );
            assert_eq!(view.cursor_physical(), Some((10.0, 20.0)));
            assert_eq!(view.relative_motion(), (3.0, 4.0));
            assert!(view.held(Key::KeyA) && view.pressed(Key::KeyA));
            assert_eq!(view.text(), "a");
            assert!(
                matches!(view.events(), [InputEvent::CursorMoved { .. }, InputEvent::Key { text: Some(text), .. }] if text == "a")
            );
        }
    }
}

#[test]
fn scrolling_back_and_forth_is_consumed_too() {
    let none = (0.0, 0.0);
    let (up, down) = ((0.0, 3.0), (0.0, -3.0));
    let scrolls = |view: &FrameInput| {
        let scrolls = |event: &&InputEvent| matches!(event, InputEvent::Scroll { .. });
        view.events().iter().filter(scrolls).count()
    };
    for [first, second] in [
        [(up, none), (down, none)],
        [(none, up), (none, down)],
        [(up, down), (down, up)],
    ] {
        // In one frame.
        let mut input = InputState::default();
        input.key_event(Some(Key::KeyA), KeyState::Pressed, None);
        input.scroll(first.0, first.1);
        input.scroll(second.0, second.1);
        let mut ui = input.frame(1);
        let mut other = ui.clone();
        assert_eq!((ui.scroll_lines(), ui.scroll_pixels()), (none, none));
        assert!(ui.consume_scroll());
        assert!(!ui.consume_scroll());
        other.consume_as(&ui);
        ui.apply_consumption(&mut input);
        for view in [&ui, &other, &input.frame(2)] {
            assert_eq!(scrolls(view), 0);
            assert!(view.pressed(Key::KeyA));
        }

        // In two frames that become one.
        let mut input = InputState::default();
        input.scroll(first.0, first.1);
        let earlier = input.frame(1);
        input.consume_edges();
        input.scroll(second.0, second.1);
        let mut both = input.frame(2);
        both.prepend_transient(&earlier);
        assert_eq!((both.scroll_lines(), scrolls(&both)), (none, 2));
        assert!(both.consume_scroll());
        assert_eq!(scrolls(&both), 0);
    }
}

#[test]
fn pending_events_are_bounded() {
    let mut input = InputState::default();
    for index in 0..(MAX_PENDING_EVENTS * 2) {
        input.cursor_moved(index as f64, 0.0);
    }
    assert!(input.events().len() <= MAX_PENDING_EVENTS);
    assert!(matches!(
        input.events().last(),
        Some(InputEvent::CursorMoved { x, .. }) if *x == (MAX_PENDING_EVENTS * 2 - 1) as f64
    ));
}

#[test]
fn dropped_files_are_seen_until_taken() {
    let mut input = InputState::default();
    input.cursor_moved(5.0, 6.0);
    input.hover_file("/a");
    input.hover_file("/b");
    assert_eq!(input.frame(1).hovered_files().len(), 2);
    input.drop_file("/a");
    input.drop_file("/b");
    // A second drag before anyone looked is a drop of its own.
    input.cursor_moved(7.0, 8.0);
    input.hover_file("/c");
    input.drop_file("/c");

    let mut frame = input.frame(2);
    assert!(frame.has_transient());
    assert!(frame.hovered_files().is_empty());
    let drops = frame.take_dropped_files();
    assert_eq!(drops.len(), 2);
    assert_eq!(drops[0].paths, ["/a", "/b"].map(std::path::PathBuf::from));
    assert_eq!(drops[0].position, Some((5.0, 6.0)));
    assert_eq!(drops[1].position, Some((7.0, 8.0)));
    assert!(frame.take_dropped_files().is_empty());
    // Untaken drops stay for the next frame; taken ones do not.
    assert_eq!(input.frame(3).dropped_files().len(), 2);
    frame.apply_consumption(&mut input);
    assert!(input.frame(4).dropped_files().is_empty());

    input.hover_file("/d");
    input.files_left();
    assert!(input.hovered_files().is_empty());
    input.drop_file("/e");
    input.consume_edges();
    assert!(input.dropped_files().is_empty());
}

#[test]
fn pending_file_drops_keep_order_and_are_consumed_across_frame_copies() {
    use std::path::PathBuf;

    let mut input = InputState::default();
    input.cursor_moved(10.0, 20.0);
    input.hover_file("/first");
    input.hover_file("/second");
    input.drop_file("/first");
    input.drop_file("/second");
    let earlier = input.frame(1);
    // The runner has captured the first drop for a later tick.
    input.consume_edges();

    input.cursor_moved(30.0, 40.0);
    input.hover_file("/third");
    input.drop_file("/third");
    input.hover_file("/still-hovered");
    input.key(Key::KeyW, true);
    let mut frame = input.frame(2);
    frame.prepend_transient(&earlier);

    let expected = [
        FileDrop {
            paths: ["/first", "/second"].map(PathBuf::from).to_vec(),
            position: Some((10.0, 20.0)),
        },
        FileDrop {
            paths: vec![PathBuf::from("/third")],
            position: Some((30.0, 40.0)),
        },
    ];
    assert_eq!(frame.dropped_files(), &expected);
    assert_eq!(frame.hovered_files(), &[PathBuf::from("/still-hovered")]);

    // A separate UI consumer takes the drops. Propagating its consumption
    // must remove them from the original frame and native state, but leave
    // the current drag hover, pointer and unrelated keyboard edge alone.
    let mut ui = frame.clone();
    assert_eq!(ui.take_dropped_files(), expected);
    assert!(ui.take_dropped_files().is_empty());
    frame.consume_as(&ui);
    assert!(frame.dropped_files().is_empty());
    assert!(frame.consumed().dropped_files);
    assert!(frame.pressed(Key::KeyW));
    assert!(frame.held(Key::KeyW));
    assert_eq!(frame.cursor_physical(), Some((30.0, 40.0)));
    frame.apply_consumption(&mut input);

    // Reuse the same snapshot for a later frame: no stale drop or stale
    // consumption, but the unrelated input and hover are still there.
    input.capture_frame(&mut frame, 3);
    assert!(frame.dropped_files().is_empty());
    assert!(!frame.consumed().dropped_files);
    assert_eq!(frame.hovered_files(), &[PathBuf::from("/still-hovered")]);
    assert!(frame.pressed(Key::KeyW));
    assert!(frame.held(Key::KeyW));

    input.consume_edges();
    input.drop_file("/still-hovered");
    input.capture_frame(&mut frame, 4);
    assert_eq!(
        frame.take_dropped_files(),
        [FileDrop {
            paths: vec![PathBuf::from("/still-hovered")],
            position: Some((30.0, 40.0)),
        }]
    );
    assert!(!frame.pressed(Key::KeyW));
    assert!(frame.held(Key::KeyW));
}

/// A snapshot that is used again copies only what changed. It must not differ
/// from a new one, whatever was done to it or to the state before.
#[test]
fn a_snapshot_used_again_is_like_a_new_one() {
    let buttons = [Key::KeyA, Key::KeyB, Key::KeyC].map(Button::Key);
    let names = ["one", "two", "both", "stick"];
    let mut bindings = Bindings::default();
    bindings.bind("one", Binding::Button { button: buttons[0] });
    bindings.bind("two", Binding::Button { button: buttons[1] });
    bindings.bind("both", Binding::Button { button: buttons[1] });
    bindings.bind("both", Binding::Button { button: buttons[2] });
    let mut fewer = bindings.clone();
    fewer.actions.remove("two");
    bindings.bind("stick", Binding::gamepad_axis(GamepadAxis::LeftStickX));

    let mut state = InputState::default();
    let mut frame = FrameInput::default();
    let mut some = 7u32;
    let mut random = |below: u32| {
        some = some.wrapping_mul(1_103_515_245).wrapping_add(12345);
        (some >> 16) % below
    };
    for index in 0..20_000 {
        let button = buttons[random(3) as usize];
        let name = names[random(4) as usize];
        match random(16) {
            0..=3 => state.button(button, random(2) == 0),
            4 => state.gamepad_axis(GamepadAxis::LeftStickX, random(3) as f32 * 0.5),
            5 => _ = state.take_pressed(name),
            6 | 7 => state.consume_edges(),
            8 => state.release_all(),
            9 => state
                .set_bindings(if random(2) == 0 { &bindings } else { &fewer }.clone())
                .unwrap(),
            10 => frame.clear_transient(),
            11 => {
                frame.consume_action(name);
                frame.apply_consumption(&mut state);
            }
            12 => {
                frame.consume_button_and_actions(button);
                frame.apply_consumption(&mut state);
            }
            13 => _ = frame.consume_keyboard(),
            14 => frame.merge(&state.frame(0)),
            _ => {}
        }
        if random(2) == 0 {
            continue;
        }
        frame.capture(&state, index);
        let new = state.frame(index);
        assert_eq!(frame.has_transient(), new.has_transient(), "{index}");
        for name in names {
            assert_eq!(frame.action(name), new.action(name), "{index} {name}");
            assert_eq!(frame.action(name), state.action(name), "{index} {name}");
        }
        // Which buttons are behind an action.
        for button in buttons {
            let [mut a, mut b] = [frame.clone(), new.clone()];
            let taken = [&mut a, &mut b].map(|f| f.consume_button_and_actions(button));
            assert_eq!(taken[0], taken[1], "{index} {button:?}");
            assert_eq!(a.consumed(), b.consumed(), "{index} {button:?}");
        }
    }
}
