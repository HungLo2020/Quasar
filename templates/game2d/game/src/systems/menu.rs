//! The `menu` system.
use quasar::prelude::*;
use quasar::runtime::AppExit;

/// Does what a button's action says: `open:cave` opens the scene `cave`, and
/// `quit` ends the game.
pub fn menu(
    mut actions: MessageReader<UiAction>,
    mut scenes: ResMut<Scenes>,
    mut exit: ResMut<AppExit>,
) {
    for used in actions.read() {
        if used.kind != UiActionKind::Clicked {
            continue;
        }
        if let Some(scene) = used.action.strip_prefix("open:") {
            scenes.open(scene);
        } else if used.action == "quit" {
            exit.request(0);
        }
    }
}

/// Adds [`menu()`] to the app.
pub fn register(app: &mut App) {
    app.add_systems(Frame, menu);
}
