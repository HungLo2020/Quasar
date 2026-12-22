//! The `collect` system.
use crate::components::*;
use quasar::prelude::*;

/// Points so far (a resource). They stay when the player goes to another
/// scene.
#[derive(Resource, Clone, Debug, Default)]
pub struct Score(pub u32);

/// Lets the [`Player`] pick up every [`Coin`] it touches, and shows the points
/// in the label with the name `score`.
pub fn collect(
    coins: Query<(Entity, &Coin, &Touching)>,
    players: Query<(), With<Player>>,
    mut labels: Query<(&Name, &mut UiLabel)>,
    mut score: ResMut<Score>,
    mut commands: Commands,
) {
    for (coin, worth, touching) in &coins {
        if touching.iter().any(|e| players.contains(*e)) {
            score.0 += worth.points;
            commands.entity(coin).despawn();
            commands.spawn(Sound::once("sounds/coin.wav"));
        }
    }
    let text = score.0.to_string();
    for (name, mut label) in &mut labels {
        if name.as_str() == "score" && label.text != text {
            label.text.clone_from(&text);
        }
    }
}

/// Adds [`collect()`] to the app.
pub fn register(app: &mut App) {
    app.init_resource::<Score>().add_systems(FixedTick, collect);
}
