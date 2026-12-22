//! The `walk` system.
use crate::components::*;
use quasar::input::{Button, GamepadAxis, GamepadButton};
use quasar::prelude::*;

/// Moves the [`Player`]: A and D or the arrow keys walk, Space jumps, W and S
/// climb a ladder and S drops through a platform. The left stick and the
/// bottom button of a gamepad do the same.
pub fn walk(
    input: Res<Input>,
    mut players: Query<(
        &Player,
        &mut Character,
        &CharacterState,
        &mut Sprite,
        &mut Animation,
    )>,
    mut commands: Commands,
) {
    let input = &input.0;
    let held = |keys: [Key; 2]| f32::from(keys.iter().any(|k| input.held(*k)));
    let stick = |axis| {
        let v = input.gamepad_axis(axis);
        if v.abs() > 0.3 { v } else { 0.0 }
    };
    let x = held([Key::KeyD, Key::ArrowRight]) - held([Key::KeyA, Key::ArrowLeft])
        + stick(GamepadAxis::LeftStickX);
    let y = held([Key::KeyW, Key::ArrowUp]) - held([Key::KeyS, Key::ArrowDown])
        + stick(GamepadAxis::LeftStickY);
    let jump =
        input.pressed(Key::Space) || input.button_pressed(Button::Gamepad(GamepadButton::South));
    for (player, mut character, state, mut sprite, mut animation) in &mut players {
        character.walk.x = x.clamp(-1.0, 1.0) * player.speed;
        character.climb = y.clamp(-1.0, 1.0) * player.speed * 0.7;
        character.drop = y < -0.5;
        if jump && (state.on_ground || state.climbing) {
            character.jump = player.jump;
            commands.spawn(Sound::once("sounds/jump.wav"));
        }
        if x != 0.0 {
            sprite.flip_x = x < 0.0;
        }
        animation.play(if state.climbing {
            "climb"
        } else if !state.on_ground {
            "jump"
        } else if x != 0.0 {
            "run"
        } else {
            "idle"
        });
    }
}

/// Adds [`walk()`] to the app.
pub fn register(app: &mut App) {
    app.add_systems(Frame, walk);
}
