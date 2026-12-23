//! The native backend, made with `gilrs`.
use super::{
    GamepadAxis, GamepadButton, GamepadError, GamepadEvent, GamepadEventKind, GamepadFingerprint,
    GamepadHub, GamepadId, Vibration,
};
use gilrs::ff;
use std::{collections::HashMap, fmt};

/// Optional `gilrs`/evdev/XInput/GameController native backend.
///
/// Call [`Self::poll`] once per frame. The adapter preserves a Quasar
/// [`GamepadId`] when `gilrs` reuses its id for a reconnected device.
pub struct GilrsGamepads {
    inner: gilrs::Gilrs,
    ids: HashMap<gilrs::GamepadId, GamepadId>,
    /// The latest vibration of each controller; dropping one ends it.
    vibrations: HashMap<GamepadId, ff::Effect>,
}
impl fmt::Debug for GilrsGamepads {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("GilrsGamepads")
            .field("gamepads", &self.ids.len())
            .finish()
    }
}
impl GilrsGamepads {
    pub fn new() -> Result<Self, GamepadError> {
        let inner =
            gilrs::Gilrs::new().map_err(|error| GamepadError::Backend(error.to_string()))?;
        Ok(Self {
            inner,
            ids: HashMap::new(),
            vibrations: HashMap::new(),
        })
    }
    /// Whether this controller is connected and can vibrate. Never on macOS.
    pub fn can_vibrate(&self, id: GamepadId) -> bool {
        self.motors(id).is_some()
    }
    /// Shakes one controller. A new vibration replaces the one that runs,
    /// and [`Vibration::STOP`] ends it. It ends by itself, and when the
    /// controller is unplugged. Times are rounded up to 50 ms.
    ///
    /// Returns `false`, and does nothing, where [`Self::can_vibrate`] is
    /// `false`.
    pub fn vibrate(&mut self, id: GamepadId, vibration: Vibration) -> bool {
        let Some(backend) = self.motors(id) else {
            return false;
        };
        self.vibrations.remove(&id);
        // The conversion saturates, and turns NaN into 0.
        let magnitude = |strength: f32| (strength * f32::from(u16::MAX)) as u16;
        let (strong, weak) = (magnitude(vibration.strong), magnitude(vibration.weak));
        if (strong, weak) == (0, 0) || vibration.duration.is_zero() {
            return true;
        }
        // Under an hour, so that no conversion to ticks can overflow, and
        // at least the 1 ms that rounds up to a tick.
        let time = vibration.duration.as_millis().clamp(1, 3_600_000) as u32;
        let play_for = ff::Ticks::from_ms(time);
        let scheduling = ff::Replay {
            play_for,
            // gilrs stops an effect up to two ticks late. A pause at its
            // end keeps it from starting over in them.
            with_delay: ff::Ticks::from_ms(1000),
            ..Default::default()
        };
        let motor = |kind| ff::BaseEffect {
            kind,
            scheduling,
            ..Default::default()
        };
        let effect = ff::EffectBuilder::new()
            .add_effect(motor(ff::BaseEffectType::Strong { magnitude: strong }))
            .add_effect(motor(ff::BaseEffectType::Weak { magnitude: weak }))
            .repeat(ff::Repeat::For(play_for))
            .gamepads(&[backend])
            .finish(&mut self.inner);
        let Ok(effect) = effect else { return false };
        let started = effect.play().is_ok();
        self.vibrations.insert(id, effect);
        started
    }
    /// The native id of a connected controller that can vibrate.
    fn motors(&self, id: GamepadId) -> Option<gilrs::GamepadId> {
        let (backend, _) = self.ids.iter().find(|(_, known)| **known == id)?;
        let gamepad = self.inner.connected_gamepad(*backend)?;
        gamepad.is_ff_supported().then_some(*backend)
    }
    /// Polls all pending native events into the hub. Returns the number of
    /// backend events consumed.
    pub fn poll(&mut self, hub: &mut GamepadHub) -> Result<usize, GamepadError> {
        // Register controllers that are already present even if the backend
        // has not queued a Connected event for them.
        let current: Vec<gilrs::GamepadId> = self.inner.gamepads().map(|(id, _)| id).collect();
        for id in current {
            self.connect_gamepad(hub, id);
        }
        let mut count = 0;
        while let Some(event) = self.inner.next_event() {
            count += 1;
            match event.event {
                gilrs::EventType::Connected => {
                    self.connect_gamepad(hub, event.id);
                }
                gilrs::EventType::Disconnected => {
                    if let Some(id) = self.ids.get(&event.id).copied() {
                        hub.disconnect(id);
                        self.vibrations.remove(&id);
                    }
                }
                gilrs::EventType::ButtonPressed(button, _) => {
                    self.route(hub, event.id, button_event(button, true));
                }
                gilrs::EventType::ButtonReleased(button, _) => {
                    self.route(hub, event.id, button_event(button, false));
                }
                gilrs::EventType::AxisChanged(axis, value, _) => {
                    self.route(hub, event.id, axis_event(axis, value));
                }
                gilrs::EventType::ButtonChanged(button, value, _) => {
                    self.route(hub, event.id, button_value_event(button, value));
                }
                _ => {}
            }
        }
        Ok(count)
    }
    /// Registers currently connected controllers without consuming events.
    pub fn connected(&mut self, hub: &mut GamepadHub) -> usize {
        let ids: Vec<gilrs::GamepadId> = self.inner.gamepads().map(|(id, _)| id).collect();
        ids.into_iter()
            .filter(|id| self.connect_gamepad(hub, *id).is_some())
            .count()
    }
    fn route(
        &mut self,
        hub: &mut GamepadHub,
        backend: gilrs::GamepadId,
        event: Option<GamepadEventKind>,
    ) {
        if let (Some(device), Some(kind)) = (self.ensure(hub, backend), event) {
            // Only fails for a device that connects twice.
            let _ = hub.handle_event(&GamepadEvent { device, kind });
        }
    }
    fn ensure(&mut self, hub: &mut GamepadHub, backend: gilrs::GamepadId) -> Option<GamepadId> {
        if let Some(id) = self.ids.get(&backend).copied()
            && hub.device(id).is_some()
        {
            return Some(id);
        }
        self.connect_gamepad(hub, backend)
    }
    fn connect_gamepad(
        &mut self,
        hub: &mut GamepadHub,
        backend: gilrs::GamepadId,
    ) -> Option<GamepadId> {
        let gamepad = self.inner.gamepad(backend);
        let fingerprint = GamepadFingerprint {
            name: gamepad.name().to_owned(),
            vendor_id: gamepad.vendor_id(),
            product_id: gamepad.product_id(),
            uuid: Some(gamepad.uuid()),
        };
        if let Some(id) = self.ids.get(&backend).copied() {
            if hub.device(id).is_none() && hub.connect_with_id(id, fingerprint).is_err() {
                return None;
            }
            return Some(id);
        }
        let id = hub.connect(fingerprint);
        self.ids.insert(backend, id);
        Some(id)
    }
}

/// A button that goes down or up. Triggers give `None`: gilrs always sends
/// their value too, and the player's own threshold decides when they are
/// held.
fn button_event(button: gilrs::Button, pressed: bool) -> Option<GamepadEventKind> {
    let button = map_button(button);
    (!matches!(
        button,
        GamepadButton::LeftTrigger | GamepadButton::RightTrigger
    ))
    .then_some(GamepadEventKind::Button { button, pressed })
}
/// How far a trigger is pulled. gilrs counts from 0 to 1 and raw axes
/// from -1 to 1.
fn button_value_event(button: gilrs::Button, value: f32) -> Option<GamepadEventKind> {
    Some(GamepadEventKind::Axis {
        axis: trigger_axis(button)?,
        value: value * 2.0 - 1.0,
    })
}
fn axis_event(axis: gilrs::Axis, value: f32) -> Option<GamepadEventKind> {
    Some(GamepadEventKind::Axis {
        axis: map_axis(axis)?,
        value,
    })
}
fn map_button(button: gilrs::Button) -> GamepadButton {
    match button {
        gilrs::Button::South => GamepadButton::South,
        gilrs::Button::East => GamepadButton::East,
        gilrs::Button::North => GamepadButton::North,
        gilrs::Button::West => GamepadButton::West,
        gilrs::Button::C => GamepadButton::C,
        gilrs::Button::Z => GamepadButton::Z,
        gilrs::Button::LeftTrigger => GamepadButton::LeftBumper,
        gilrs::Button::LeftTrigger2 => GamepadButton::LeftTrigger,
        gilrs::Button::RightTrigger => GamepadButton::RightBumper,
        gilrs::Button::RightTrigger2 => GamepadButton::RightTrigger,
        gilrs::Button::Select => GamepadButton::Select,
        gilrs::Button::Start => GamepadButton::Start,
        gilrs::Button::Mode => GamepadButton::Mode,
        gilrs::Button::LeftThumb => GamepadButton::LeftStick,
        gilrs::Button::RightThumb => GamepadButton::RightStick,
        gilrs::Button::DPadUp => GamepadButton::DPadUp,
        gilrs::Button::DPadDown => GamepadButton::DPadDown,
        gilrs::Button::DPadLeft => GamepadButton::DPadLeft,
        gilrs::Button::DPadRight => GamepadButton::DPadRight,
        _ => GamepadButton::Unknown,
    }
}
fn map_axis(axis: gilrs::Axis) -> Option<GamepadAxis> {
    Some(match axis {
        gilrs::Axis::LeftStickX => GamepadAxis::LeftStickX,
        gilrs::Axis::LeftStickY => GamepadAxis::LeftStickY,
        gilrs::Axis::RightStickX => GamepadAxis::RightStickX,
        gilrs::Axis::RightStickY => GamepadAxis::RightStickY,
        gilrs::Axis::LeftZ => GamepadAxis::LeftTrigger,
        gilrs::Axis::RightZ => GamepadAxis::RightTrigger,
        _ => return None,
    })
}
fn trigger_axis(button: gilrs::Button) -> Option<GamepadAxis> {
    match button {
        gilrs::Button::LeftTrigger2 => Some(GamepadAxis::LeftTrigger),
        gilrs::Button::RightTrigger2 => Some(GamepadAxis::RightTrigger),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Binding, Bindings, PlayerId};

    #[test]
    fn a_pull_of_a_trigger_is_one_press_and_ends_at_zero() {
        let player = PlayerId::new(0);
        let mut bindings = Bindings::default();
        bindings
            .bind("gas", Binding::gamepad_axis(GamepadAxis::RightTrigger))
            .bind("fire", Binding::gamepad_button(GamepadButton::RightTrigger));
        let mut hub = GamepadHub::new();
        hub.add_player(player).unwrap();
        let input = &mut hub.player_mut(player).unwrap().input;
        input.set_bindings(bindings).unwrap();
        let pad = hub.connect(GamepadFingerprint::new("Pad"));
        hub.assign(player, pad).unwrap();

        // What gilrs sends: the press at 0.75 and the release at 0.65, each
        // before the value it belongs to.
        let trigger = gilrs::Button::RightTrigger2;
        let events = [
            button_value_event(trigger, 0.0),
            button_event(trigger, true),
            button_value_event(trigger, 1.0),
            button_event(trigger, false),
            button_value_event(trigger, 0.65),
            button_value_event(trigger, 0.0),
        ];
        let (mut gas, mut presses, mut releases) = (Vec::new(), 0, 0);
        for kind in events.into_iter().flatten() {
            hub.handle_event(&GamepadEvent { device: pad, kind })
                .unwrap();
            let input = &mut hub.player_mut(player).unwrap().input;
            gas.push(input.action("gas").value);
            presses += u32::from(input.action("fire").pressed);
            releases += u32::from(input.action("fire").released);
            input.consume_edges();
        }
        assert_eq!((gas[0], gas[1], gas[3]), (0.0, 1.0, 0.0), "{gas:?}");
        assert!((gas[2] - 0.55 / 0.9).abs() < 1e-6, "{gas:?}");
        assert_eq!((presses, releases), (1, 1));
    }

    #[test]
    fn buttons_and_sticks_pass_as_they_are() {
        assert_eq!(
            button_event(gilrs::Button::LeftTrigger, true),
            Some(GamepadEventKind::Button {
                button: GamepadButton::LeftBumper,
                pressed: true
            })
        );
        assert_eq!(button_value_event(gilrs::Button::South, 1.0), None);
        assert_eq!(
            axis_event(gilrs::Axis::LeftStickX, -0.5),
            Some(GamepadEventKind::Axis {
                axis: GamepadAxis::LeftStickX,
                value: -0.5
            })
        );
    }
}
