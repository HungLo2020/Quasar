//! The `spin` system.
use crate::components::*;
use quasar::prelude::*;

/// Turns every entity with a [`Spin`] at its speed.
pub fn spin(clock: Res<Clock>, mut query: Query<(&Spin, &mut Transform)>) {
    let dt = clock.step_duration().as_secs_f32();
    for (spin, mut transform) in &mut query {
        transform.rotation *= quasar::math::Quat::from_rotation_y(spin.speed * dt);
    }
}

/// Adds [`spin()`] to the app.
pub fn register(app: &mut App) {
    app.add_systems(FixedTick, spin);
}
