//! Keyboard shortcuts for the commands of a program's menus.
//!
//! A program names what it can do with command ids, and its menus use the
//! same ids ([`MenuItem::command`]). [`Commands`] says which keys give a
//! command and whether it can be used now. It turns key presses into ids
//! ([`Commands::pressed`]) and puts the keys into the menus
//! ([`Commands::fill`]), so a menu always shows the keys that work. Carrying
//! out a command stays with the program.
//!
//! ```
//! use quasar_input::{InputState, Key, KeyLayout, KeyState};
//! use quasar_ui::menu::{Menu, MenuItem};
//! use quasar_ui::{Command, Commands, UiFrame};
//!
//! let mut commands = Commands::new([
//!     Command::new("save").key("Ctrl+S"),
//!     Command::new("note.delete").key("Delete").only_in("notes"),
//! ]);
//! let mut menus = [Menu::new("File", vec![MenuItem::new("Save", "save")])];
//! commands.fill(&mut menus, &KeyLayout::new());
//!
//! let mut keyboard = InputState::default();
//! keyboard.key_event(Some(Key::ControlLeft), KeyState::Pressed, None);
//! keyboard.key_event(Some(Key::KeyS), KeyState::Pressed, Some("s"));
//! // After `Ui::update`, with the frame it returned.
//! let pressed = commands.pressed(&keyboard.frame(0), &UiFrame::default(), &["notes"]);
//! assert_eq!(pressed, ["save"]);
//! ```
use crate::menu::{Menu, MenuItem};
use crate::{UiFrame, input::ui_key};
use quasar_input::{FrameInput, InputEvent, KeyLayout, KeyState, Shortcut};
use std::collections::BTreeMap;

/// Something a program can do, with the keys for it.
#[derive(Clone, Debug, PartialEq)]
pub struct Command {
    pub id: String,
    /// The first one is shown in menus.
    pub shortcuts: Vec<Shortcut>,
    /// A disabled command does nothing, and its keys do nothing else either.
    pub enabled: bool,
    /// The place it belongs to, such as `"notes"`; `None` works everywhere.
    /// See [`Commands::pressed`].
    pub context: Option<String>,
    /// Holding the key gives it again and again.
    pub repeats: bool,
    /// It also works while a dialog or menu is open.
    pub in_dialogs: bool,
}

impl Command {
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            shortcuts: Vec::new(),
            enabled: true,
            context: None,
            repeats: false,
            in_dialogs: false,
        }
    }

    /// Adds keys, such as `"Ctrl+S"` or [`Shortcut::new(Key::F5)`](Shortcut::new).
    ///
    /// # Panics
    ///
    /// When text is no shortcut: it is part of the program. For text from a
    /// file, use [`Shortcut`]'s `parse` or [`Commands::set_shortcuts`].
    pub fn key<S>(mut self, shortcut: S) -> Self
    where
        S: TryInto<Shortcut>,
        S::Error: std::fmt::Display,
    {
        match shortcut.try_into() {
            Ok(shortcut) => self.shortcuts.push(shortcut),
            Err(error) => panic!("command {}: {error}", self.id),
        }
        self
    }

    /// Works only where the program says that `context` is active, and goes
    /// before a command with the same keys that works everywhere.
    pub fn only_in(mut self, context: impl Into<String>) -> Self {
        self.context = Some(context.into());
        self
    }

    pub fn repeats(mut self) -> Self {
        self.repeats = true;
        self
    }

    pub fn in_dialogs(mut self) -> Self {
        self.in_dialogs = true;
        self
    }
}

/// The commands of a program and their keys.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Commands {
    list: Vec<Command>,
}

/// Commands of one place with the same keys: only the first one gets them.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CommandConflict {
    pub shortcut: Shortcut,
    pub commands: Vec<String>,
}

impl Commands {
    pub fn new(commands: impl IntoIterator<Item = Command>) -> Self {
        Self {
            list: commands.into_iter().collect(),
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = &Command> {
        self.list.iter()
    }

    pub fn get(&self, id: &str) -> Option<&Command> {
        self.list.iter().find(|command| command.id == id)
    }

    pub fn get_mut(&mut self, id: &str) -> Option<&mut Command> {
        self.list.iter_mut().find(|command| command.id == id)
    }

    /// Says whether a command can be used now. Unknown ids are ignored.
    pub fn enable(&mut self, id: &str, enabled: bool) {
        if let Some(command) = self.get_mut(id) {
            command.enabled = enabled;
        }
    }

    /// The commands given with the keyboard this frame, in order; each key
    /// press gives at most one.
    ///
    /// Call it once for each window, with the window's own input and the
    /// frame that its [`Ui::update`](crate::Ui::update) returned:
    ///
    /// - The interface goes first. While a text field has the keyboard,
    ///   letters are typed and Ctrl+C copies text; Ctrl+S and F5 still work.
    ///   Enter goes to a focused button.
    /// - While a dialog or menu is open, only commands with
    ///   [`Command::in_dialogs`] work, with keys the dialog doesn't use itself,
    ///   and none while an input method
    ///   composes a word or a key is being chosen.
    /// - `contexts` are the places active now, the innermost first. Its
    ///   commands go before those that work everywhere.
    /// - A held key gives a command once, unless [`Command::repeats`].
    pub fn pressed(&self, input: &FrameInput, frame: &UiFrame, contexts: &[&str]) -> Vec<String> {
        if frame.capturing || !input.preedit().is_empty() {
            return Vec::new();
        }
        let presses = input.events().iter().filter_map(|event| {
            let shortcut = Shortcut::of_event(event)?;
            if frame.consumed_keyboard && interface_uses(event) {
                return None;
            }
            let command = self.with_shortcut(shortcut, contexts)?;
            let repeat = matches!(
                event,
                InputEvent::Key {
                    state: KeyState::Repeat,
                    ..
                }
            );
            let works = command.enabled
                && (command.repeats || !repeat)
                && (command.in_dialogs || !frame.modal);
            works.then(|| command.id.clone())
        });
        presses.collect()
    }

    /// The command that `shortcut` gives where `contexts` are active, enabled
    /// or not.
    pub fn with_shortcut(&self, shortcut: Shortcut, contexts: &[&str]) -> Option<&Command> {
        let places = contexts.iter().map(|context| Some(*context)).chain([None]);
        places.into_iter().find_map(|place| {
            self.list.iter().find(|command| {
                command.context.as_deref() == place && command.shortcuts.contains(&shortcut)
            })
        })
    }

    /// Gives the items of `menus` the keys of their commands, and disables
    /// those that can't be used. Items without a command here stay as they
    /// are.
    pub fn fill(&self, menus: &mut [Menu], layout: &KeyLayout) {
        for menu in menus {
            self.fill_items(&mut menu.items, layout);
        }
    }

    /// [`Self::fill`] for the items of a [`ContextMenu`](crate::menu::ContextMenu).
    pub fn fill_items(&self, items: &mut [MenuItem], layout: &KeyLayout) {
        for item in items {
            if let Some(command) = self.get(&item.command) {
                item.shortcut = command.shortcuts.first().map(|keys| keys.label(layout));
                item.enabled &= command.enabled;
            }
        }
    }

    /// The keys of every command, to write to a settings file. In JSON:
    /// `{"save": ["Ctrl+S"]}`.
    pub fn shortcuts(&self) -> BTreeMap<String, Vec<Shortcut>> {
        let keys = self.list.iter();
        keys.map(|command| (command.id.clone(), command.shortcuts.clone()))
            .collect()
    }

    /// Takes the keys a person chose. Commands that `chosen` doesn't name
    /// keep theirs, and an empty list leaves a command without keys.
    pub fn set_shortcuts(&mut self, chosen: &BTreeMap<String, Vec<Shortcut>>) {
        for command in &mut self.list {
            if let Some(keys) = chosen.get(&command.id) {
                command.shortcuts.clone_from(keys);
            }
        }
    }

    /// Keys that several commands of one place have, to warn about when a
    /// person chooses keys. The same keys in a place and everywhere are meant
    /// to be, so they are left out.
    pub fn conflicts(&self) -> Vec<CommandConflict> {
        let mut users: Vec<(&Option<String>, CommandConflict)> = Vec::new();
        for command in &self.list {
            for shortcut in &command.shortcuts {
                let same = users.iter_mut().find(|(context, conflict)| {
                    **context == command.context && conflict.shortcut == *shortcut
                });
                match same {
                    Some((_, conflict)) => conflict.commands.push(command.id.clone()),
                    None => users.push((
                        &command.context,
                        CommandConflict {
                            shortcut: *shortcut,
                            commands: vec![command.id.clone()],
                        },
                    )),
                }
            }
        }
        let conflicts = users.into_iter().map(|(_, conflict)| conflict);
        conflicts.filter(|c| c.commands.len() > 1).collect()
    }
}

/// Whether the interface has a use for this key press: it moves, edits or
/// types.
fn interface_uses(event: &InputEvent) -> bool {
    let InputEvent::Key {
        text, modifiers, ..
    } = event
    else {
        return false;
    };
    let types = |text: &String| text.chars().any(|c| !c.is_control());
    let typed = !modifiers.is_command() && text.as_ref().is_some_and(types);
    let key = event.shortcut_key();
    // Ctrl+Enter and the like do what Enter does.
    typed || key.is_some_and(|key| ui_key(key, *modifiers).is_some())
}
