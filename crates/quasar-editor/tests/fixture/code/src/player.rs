//! The player: moves with the arrow keys and collects coins.
use quasar::prelude::*;

/// How fast the player moves, in units per second.
#[derive(Component, Clone, Debug, Reflect)]
pub struct Player {
    pub speed: f32,
    pub coins: u32,
}

impl Default for Player {
    fn default() -> Self {
        Self { speed: 4.5, coins: 0 }
    }
}

pub fn move_player(input: Res<Input>, mut query: Query<(&Player, &mut Transform)>) {
    for (player, mut transform) in &mut query {
        let dir = input.axis2("move");
        transform.translation += Vec3::new(dir.x, 0.0, dir.y) * player.speed;
    }
}
