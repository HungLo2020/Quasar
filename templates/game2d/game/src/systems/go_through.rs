//! The `go_through` system.
use crate::components::*;
use quasar::prelude::*;

/// Opens the scene that a [`Door`] leads to when the [`Player`] comes to it.
pub fn go_through(
    doors: Query<(&Door, &Touching)>,
    players: Query<(), With<Player>>,
    mut scenes: ResMut<Scenes>,
) {
    for (door, touching) in &doors {
        let there = touching.iter().any(|e| players.contains(*e));
        if there && !door.to.is_empty() && !scenes.is_loading() {
            scenes.open(&door.to);
        }
    }
}

/// Adds [`go_through()`] to the app.
pub fn register(app: &mut App) {
    app.add_systems(FixedTick, go_through);
}
