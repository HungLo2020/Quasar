//! The computer's clipboard for the text boxes of a game in a window.
use quasar_runtime::{App, WindowState};
use quasar_systems::ui::UiScreen;
use std::sync::{Mutex, PoisonError};

/// Connects to the computer's clipboard when it is first used.
#[derive(Default)]
struct Shared(Mutex<Option<quasar_window::Clipboard>>);

impl Shared {
    fn system(&mut self) -> &mut quasar_window::Clipboard {
        let system = self.0.get_mut().unwrap_or_else(PoisonError::into_inner);
        system.get_or_insert_default()
    }
}

impl quasar_ui::Clipboard for Shared {
    fn get(&mut self) -> Option<String> {
        self.system().get_text()
    }

    fn set(&mut self, text: String) {
        self.system().set_text(text);
    }
}

/// Without a window, as in tests, text stays in the game.
pub(crate) fn give(app: &mut App) {
    let world = app.world_mut();
    if world.contains_resource::<WindowState>()
        && let Some(mut screen) = world.get_resource_mut::<UiScreen>()
    {
        screen.set_clipboard(Box::new(Shared::default()));
    }
}
