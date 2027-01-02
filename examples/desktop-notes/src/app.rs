//! The program without its window: state, commands and interface.
use crate::apart::{NoteWindow, Wish};
use crate::notes::{Note, Notes, is_conflict};
use quasar_desktop::{Appearance, Opener, Pick, PickKind, PickRequest, Picker};
use quasar_input::KeyLayout;
use quasar_storage::{SaveError, SaveOptions, SaveProblem, save_file};
use quasar_ui::menu::{Menu, MenuBar, MenuEvent, MenuItem};
use quasar_ui::{
    ActionId, Anchor, Color, Command, Commands, Edges, Icon, Layer, LayoutItem, Length, NodeId,
    NodeStyle, PanelLayout, Rect, StackDirection, TextMeasure, TextStyle, Theme, Tooltip, Ui,
    UiEvent, UiFrame, UiInput, UiResult, UiText, UiValue, Vec2, Widget, WidgetColors,
};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::Arc;

const ROW: f32 = 30.0;
/// What the start page offers: a name, an icon and the first text.
const TEMPLATES: [(&str, &str, &str); 4] = [
    ("Empty note", "file-new", ""),
    ("Shopping list", "list", "Shopping\n\n- \n- \n- "),
    ("Meeting", "user", "Meeting\n\nWho:\n\nWhat we decided:\n"),
    ("Journal", "edit", "Today\n\n"),
];

/// Dark, light, or whatever the desktop uses.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Look {
    #[default]
    Desktop,
    Dark,
    Light,
}

/// What is remembered between runs, apart from the notes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub look: Look,
    pub text_size: f64,
    pub settings_open: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            look: Look::Desktop,
            text_size: 15.0,
            settings_open: false,
        }
    }
}

/// What the program was asked to pick a file for.
enum Asked {
    Import,
    Export,
}

pub struct App {
    pub notes: Notes,
    pub settings: Settings,
    /// The open note; `None` shows the start page.
    pub selected: Option<usize>,
    /// The last thing that happened, at the bottom of the window.
    pub status: String,
    pub quit: bool,
    /// Why the last command did not do its work.
    failure: Option<String>,
    /// Asks what to do with notes that could not be saved before quitting.
    asking: bool,
    /// Files held over the window.
    hovering: usize,
    pub picker: Picker,
    pub opener: Opener,
    appearance: Appearance,
    pick: Option<(Asked, Pick)>,
    /// Called from another thread when a picker is answered.
    wake: Arc<dyn Fn() + Send + Sync>,
    /// The window a picker belongs to (`GameWindow::portal_parent`).
    pub window_name: Option<String>,
    ui: Ui,
    menu: MenuBar,
    /// Give the note the keyboard: it was just opened, or a menu or button
    /// has done its work.
    to_editor: bool,
    /// The interface no longer shows the state.
    stale: bool,
    /// Commands of the buttons in the interface; the action is the index.
    buttons: Vec<String>,
    /// The keys of the commands, for the menus and for pressing them.
    keys: Commands,
    /// Notes in windows of their own.
    pub apart: Vec<NoteWindow>,
    /// How many of them had unsaved text when this was last shown.
    changed_apart: usize,
    editor: Option<NodeId>,
    text_size: Option<NodeId>,
    look: Option<NodeId>,
    settings_heading: Option<NodeId>,
}

impl App {
    pub fn new(folder: impl Into<PathBuf>, settings: Settings) -> std::io::Result<Self> {
        let notes = Notes::open(folder)?;
        Ok(Self {
            selected: (!notes.list.is_empty()).then_some(0),
            notes,
            settings,
            status: String::new(),
            quit: false,
            failure: None,
            asking: false,
            hovering: 0,
            picker: Picker::system(),
            opener: Opener::system(),
            appearance: Appearance::default(),
            pick: None,
            wake: Arc::new(|| {}),
            window_name: None,
            ui: Ui::new(Theme::modern()),
            menu: MenuBar::default(),
            to_editor: true,
            stale: true,
            buttons: Vec::new(),
            keys: Commands::new([
                Command::new("new").key("Ctrl+N"),
                Command::new("open").key("Ctrl+O"),
                Command::new("save").key("Ctrl+S"),
                Command::new("quit").key("Ctrl+Q"),
                Command::new("window").key("Ctrl+Shift+W"),
                Command::new("undo").key("Ctrl+Z"),
                Command::new("redo").key("Ctrl+Shift+Z").key("Ctrl+Y"),
            ]),
            apart: Vec::new(),
            changed_apart: 0,
            editor: None,
            text_size: None,
            look: None,
            settings_heading: None,
        })
    }

    pub fn ui(&self) -> &Ui {
        &self.ui
    }
    pub fn ui_mut(&mut self) -> &mut Ui {
        &mut self.ui
    }
    pub fn keys(&self) -> &Commands {
        &self.keys
    }
    pub fn set_wake(&mut self, wake: impl Fn() + Send + Sync + 'static) {
        self.wake = Arc::new(wake);
    }
    pub fn set_appearance(&mut self, appearance: Appearance) {
        self.stale |= self.appearance != appearance;
        self.appearance = appearance;
    }

    /// Does one command, as the menu, a button, a shortcut or a script line
    /// would. Returns whether there is such a command. Whether it worked is in
    /// [`App::take_failure`].
    pub fn act(&mut self, command: &str) -> bool {
        let (name, rest) = command.split_once(' ').unwrap_or((command, ""));
        let number = rest.trim().parse::<usize>().ok();
        self.stale = true;
        self.status.clear();
        self.failure = None;
        self.asking = false;
        match (name, number) {
            ("new", _) => {
                let text = number.and_then(|i| TEMPLATES.get(i)).map_or("", |t| t.2);
                self.selected = Some(self.notes.add(text));
                self.to_editor = true;
            }
            ("select", Some(index)) if index < self.notes.list.len() => {
                self.selected = Some(index);
                self.to_editor = true;
            }
            ("start", _) => self.selected = None,
            // Adds to the open note; `\n` breaks the line.
            ("write", _) => {
                if self.is_apart() {
                    return false;
                }
                let Some(note) = self.selected.and_then(|i| self.notes.list.get_mut(i)) else {
                    return false;
                };
                note.text.push_str(&rest.replace("\\n", "\n"));
                note.changed = true;
            }
            ("save", _) => self.save(),
            // Of two versions of a note, the one here or the one in its file.
            ("mine" | "theirs", _) => {
                let Some(index) = self.selected.filter(|_| !self.is_apart()) else {
                    return false;
                };
                if name == "mine" {
                    let note = &self.notes.list[index];
                    let (id, text) = (note.id, note.text.clone());
                    match self.notes.save_text(id, &text, true) {
                        Ok(()) => self.status = "Saved this text".into(),
                        Err(error) => self.fail(format!("Could not save: {error}")),
                    }
                } else {
                    match self.notes.read_again(index) {
                        Ok(()) => self.status = "Took what the file has".into(),
                        Err(error) => self.fail(format!("Could not read the file: {error}")),
                    }
                    self.select_near(index);
                }
            }
            ("undo" | "redo", _) => {
                let Some(editor) = self.editor else {
                    return true;
                };
                let done = match name {
                    "undo" => self.ui.undo_text(editor),
                    _ => self.ui.redo_text(editor),
                };
                let field = self.ui.node(editor).map(|node| &node.widget);
                if done && let Some(Widget::TextArea { text, .. }) = field {
                    self.take_text(editor, text.clone());
                }
                self.to_editor = true;
            }
            ("window", _) => {
                let note = self.selected.and_then(|i| self.notes.list.get(i));
                if let Some(note) = note
                    && !self.is_apart()
                {
                    self.apart.push(NoteWindow::new(note));
                }
            }
            ("delete", _) => {
                let Some(index) = self.selected.filter(|_| !self.is_apart()) else {
                    return true;
                };
                match self.notes.delete(index) {
                    Ok(()) => self.status = "Note deleted".into(),
                    Err(error) => self.fail(format!("Could not delete the note: {error}")),
                }
                self.select_near(index);
            }
            ("open", _) => {
                let request = PickRequest::new(PickKind::OpenFile)
                    .title("Open a text file")
                    .filter("Text", &["txt", "md"]);
                self.ask(Asked::Import, request);
            }
            ("import", _) if !rest.is_empty() => self.import(&[PathBuf::from(rest)]),
            ("export", _) => {
                let request = PickRequest::new(PickKind::Save)
                    .title("Save a copy")
                    .filter("Text", &["txt"])
                    .file_name("note.txt");
                if self.selected.is_some() {
                    self.ask(Asked::Export, request);
                }
            }
            // In the file manager.
            ("folder", _) => {
                if let Err(error) = self.opener.open_path(self.notes.folder()) {
                    self.fail(format!("Could not show the folder: {error}"));
                }
            }
            ("look", _) => {
                self.settings.look = match rest {
                    "dark" => Look::Dark,
                    "light" => Look::Light,
                    "desktop" => Look::Desktop,
                    // Without a name: the other one.
                    "" if self.dark() => Look::Light,
                    "" => Look::Dark,
                    _ => return false,
                };
            }
            ("size", Some(size)) => self.settings.text_size = (size as f64).clamp(8.0, 40.0),
            ("settings", _) => self.settings.settings_open = !self.settings.settings_open,
            ("quit", _) => {
                self.save();
                // With text that is saved nowhere, the person decides.
                self.asking = self.unsaved() > 0;
                self.quit = !self.asking;
            }
            ("leave", _) => self.quit = true,
            ("stay", _) => self.to_editor = true,
            _ => return false,
        }
        true
    }

    /// Opens copies of files that were dropped on the window or named by
    /// another launch.
    pub fn import(&mut self, files: &[PathBuf]) {
        self.stale = true;
        let mut opened = 0;
        let mut problem = None;
        for file in files {
            match self.notes.import(file) {
                Ok(index) => {
                    self.selected = Some(index);
                    self.to_editor = true;
                    opened += 1;
                }
                Err(error) => problem = Some(format!("{}: {error}", name(file))),
            }
        }
        self.status = match (problem, files) {
            (Some(problem), _) => {
                self.failure = Some(problem.clone());
                problem
            }
            (None, [file]) => format!("Opened {}", name(file)),
            (None, _) => format!("Opened {opened} files"),
        };
    }

    /// Says what letting go of this many dragged files would do.
    pub fn hover_files(&mut self, count: usize) {
        if self.hovering != count {
            self.hovering = count;
            self.stale = true;
        }
    }

    /// Whether the open note is in a window of its own.
    fn is_apart(&self) -> bool {
        let note = self.selected.and_then(|i| self.notes.list.get(i));
        note.is_some_and(|note| self.apart.iter().any(|window| window.note == note.id))
    }

    /// Puts the text of a note's own window into the note, not yet saved.
    fn take_back(&mut self, window: &NoteWindow) {
        let mut notes = self.notes.list.iter_mut();
        if let Some(note) = notes.find(|note| note.id == window.note)
            && window.changed
        {
            note.text.clone_from(&window.text);
            note.changed = true;
        }
    }

    /// Does what a note's own window asked for. Returns whether the window
    /// closes; it stays when its text could not be saved.
    pub fn answer_window(&mut self, note: u64) -> bool {
        let Some(window) = self.apart.iter_mut().find(|window| window.note == note) else {
            return false;
        };
        let Some(wish) = window.take_wish() else {
            return false;
        };
        self.stale = true;
        if wish == Wish::Close {
            window.changed = false;
            return true;
        }
        let over = window.saves_over();
        let saved = self.notes.save_text(note, &window.text, over);
        let worked = saved.is_ok();
        window.saved(saved);
        worked && wish == Wish::SaveAndClose
    }

    /// A note's own window has closed. When nobody was asked, because the
    /// program ends, the note gets the text.
    pub fn window_closed(&mut self, note: u64) {
        let windows = self.apart.iter().position(|window| window.note == note);
        if let Some(index) = windows {
            let window = self.apart.remove(index);
            self.take_back(&window);
        }
        self.stale = true;
    }

    /// Saves all notes, each where it is open.
    fn save(&mut self) {
        let apart = &self.apart;
        let is_apart = |note: &Note| apart.iter().any(|window| window.note == note.id);
        let saved = self.notes.save(is_apart) + self.save_apart();
        let problems: Vec<_> = self.problems().collect();
        match (&problems[..], saved) {
            ([], 0) => self.status = "Nothing to save".into(),
            ([], 1) => self.status = "Saved 1 note".into(),
            ([], count) => self.status = format!("Saved {count} notes"),
            ([first], _) => self.fail(format!("Could not save: {first}")),
            ([first, more @ ..], _) => {
                let text = format!("Could not save: {first} (and {} more)", more.len());
                self.fail(text);
            }
        }
    }

    /// Saves what was written in the notes' own windows and returns how many it
    /// saved. What fails stays there.
    fn save_apart(&mut self) -> usize {
        let mut count = 0;
        for window in self.apart.iter_mut().filter(|window| window.changed) {
            let saved = self.notes.save_text(window.note, &window.text, false);
            count += usize::from(saved.is_ok());
            window.saved(saved);
        }
        count
    }

    /// Why notes could not be saved, here and in windows of their own.
    fn problems(&self) -> impl Iterator<Item = String> {
        let notes = self.not_saved().filter_map(|note| note.problem.as_ref());
        let windows = self.apart.iter().filter(|window| window.changed);
        let windows = windows.filter_map(|window| window.problem.as_ref());
        notes.chain(windows).map(ToString::to_string)
    }

    /// The changed notes, without those in windows of their own.
    fn not_saved(&self) -> impl Iterator<Item = &Note> {
        let is_apart = |note: &Note| self.apart.iter().any(|window| window.note == note.id);
        let changed = self.notes.list.iter().filter(|note| note.changed);
        changed.filter(move |note| !is_apart(note))
    }

    /// How many notes have text that is in no file.
    fn unsaved(&self) -> usize {
        self.not_saved().count() + self.apart.iter().filter(|window| window.changed).count()
    }

    fn fail(&mut self, problem: String) {
        self.status.clone_from(&problem);
        self.failure = Some(problem);
    }

    /// Why the last command did not do its work, for a script.
    pub fn take_failure(&mut self) -> Option<String> {
        self.failure.take()
    }

    /// Selects the note at `index`, or the last one.
    fn select_near(&mut self, index: usize) {
        let last = self.notes.list.len().checked_sub(1);
        self.selected = last.map(|last| index.min(last));
    }

    fn ask(&mut self, asked: Asked, request: PickRequest) {
        let wake = self.wake.clone();
        let request = request.parent(self.window_name.clone());
        self.pick = Some((asked, self.picker.ask(request, move || wake())));
    }

    /// Takes a picker's answer, if there is one.
    pub fn answer(&mut self) {
        let Some((_, pick)) = &mut self.pick else {
            return;
        };
        let Some(answer) = pick.take() else {
            return;
        };
        let Some((asked, _)) = self.pick.take() else {
            return;
        };
        self.stale = true;
        let file = match answer {
            Ok(files) => files.into_iter().next(),
            Err(error) => {
                self.fail(error.to_string());
                return;
            }
        };
        let Some(file) = file else {
            return; // cancelled
        };
        match asked {
            Asked::Import => self.import(&[file]),
            Asked::Export => match self.export(&file) {
                Ok(()) => self.status = format!("Saved a copy as {}", name(&file)),
                Err(error) => self.fail(format!("Could not save a copy: {error}")),
            },
        }
    }

    /// The picker asked before it gave the name of a file that exists.
    fn export(&self, file: &Path) -> Result<(), SaveError> {
        let note = self.selected.and_then(|i| self.notes.list.get(i));
        let text = note.map_or("", |note| &note.text);
        save_file(file, text.as_bytes(), &SaveOptions::default()).map(drop)
    }

    /// One frame: takes the input and brings the interface up to date.
    pub fn update(
        &mut self,
        input: &UiInput,
        viewport: Rect,
        scale: f32,
        measure: &dyn TextMeasure,
        seconds: f32,
    ) -> UiFrame {
        self.answer();
        self.refresh(viewport, scale, measure);
        let frame = self
            .ui
            .update(input, viewport, scale, Edges::ZERO, measure, seconds);
        for event in &frame.events {
            self.event(event);
        }
        // Show at once what the events changed.
        self.refresh(viewport, scale, measure);
        frame
    }

    /// Shows what commands have changed.
    pub fn refresh(&mut self, viewport: Rect, scale: f32, measure: &dyn TextMeasure) {
        let changed = self.apart.iter().filter(|window| window.changed).count();
        if changed > self.changed_apart {
            // "Saved" no longer holds.
            self.status.clear();
        }
        self.stale |= changed != self.changed_apart;
        self.changed_apart = changed;
        if self.stale {
            self.rebuild(viewport, scale, measure);
        }
    }

    /// The open note has this text now.
    fn take_text(&mut self, editor: NodeId, text: String) {
        if let Some(note) = self.selected.and_then(|i| self.notes.list.get_mut(i)) {
            note.text = text;
            note.changed = true;
            // The note has the text now, so a rebuild may show it.
            self.ui.set_edited(editor, false);
            self.stale = true;
        }
    }

    fn event(&mut self, event: &UiEvent) {
        match self.menu.handle(event) {
            Some(MenuEvent::Chosen(command)) => {
                self.act(&command);
                self.to_editor = true;
            }
            Some(change) => {
                self.stale = true;
                self.to_editor = change == MenuEvent::Closed;
            }
            None => {}
        }
        match event {
            UiEvent::Pressed(ActionId(index)) => {
                if let Some(command) = self.buttons.get(*index as usize).cloned() {
                    self.act(&command);
                    self.to_editor = true;
                }
            }
            UiEvent::TextChanged { id, text } if Some(*id) == self.editor => {
                self.take_text(*id, text.clone());
            }
            UiEvent::Changed { id, value } => {
                if Some(*id) == self.text_size
                    && let Some(size) = value.as_f64()
                {
                    self.settings.text_size = size;
                    self.stale = true;
                } else if Some(*id) == self.look
                    && let UiValue::UInt(index) = value
                {
                    let looks = [Look::Desktop, Look::Dark, Look::Light];
                    self.settings.look = looks[(*index as usize).min(2)];
                    self.stale = true;
                } else if Some(*id) == self.settings_heading {
                    self.settings.settings_open = value.as_bool().unwrap_or(false);
                }
            }
            UiEvent::Cancelled if self.asking => {
                self.act("stay");
            }
            _ => {}
        }
    }

    fn dark(&self) -> bool {
        match self.settings.look {
            Look::Desktop => self.appearance.dark_or(true),
            Look::Dark => true,
            Look::Light => false,
        }
    }

    pub fn theme(&self) -> Theme {
        let accent = self.appearance.accent.map(|[r, g, b]| Color::rgb(r, g, b));
        Theme::for_desktop(self.dark(), accent)
    }

    // ---- The interface ----

    fn rebuild(&mut self, viewport: Rect, scale: f32, measure: &dyn TextMeasure) {
        self.stale = false;
        self.buttons.clear();
        let theme = self.theme();
        let old = std::mem::replace(&mut self.ui, Ui::new(theme.clone()));
        let built = self.build(&theme, &old, measure);
        debug_assert!(built.is_ok(), "{built:?}");
        self.ui.layout(viewport, scale, Edges::ZERO, measure);
        // Focus, the caret and scrolling go on where they were.
        self.ui.carry_from(&old);
        let mut old = old;
        let clipboard = old.replace_clipboard(Box::<quasar_ui::MemoryClipboard>::default());
        self.ui.set_clipboard(clipboard);
        self.ui.set_caret_blink(Some(1.0));
        if std::mem::take(&mut self.to_editor) && self.editor.is_some() && !self.asking {
            self.ui.focus(self.editor);
        }
        self.ui.layout(viewport, scale, Edges::ZERO, measure);
    }

    fn build(&mut self, theme: &Theme, old: &Ui, measure: &dyn TextMeasure) -> UiResult<()> {
        let root = self.ui.add_root(
            stack(StackDirection::Vertical, 0.0, 0.0),
            LayoutItem::fill(),
            Layer::Normal,
            false,
        );
        self.ui
            .set_style(root, Some(NodeStyle::filled(theme.background)))?;
        self.build_menu(root, old, measure)?;
        self.build_toolbar(root, theme)?;
        let body = self.panel(
            root,
            stack(StackDirection::Horizontal, 0.0, 0.0),
            LayoutItem::fill(),
            None,
        )?;
        self.build_side(body, theme)?;
        self.editor = None;
        match self.selected.filter(|i| *i < self.notes.list.len()) {
            Some(_) if self.is_apart() => {
                let text = UiText::literal("This note is open in its own window.");
                let label = Widget::label(text, TextStyle::Dim);
                let mut item = LayoutItem::fill();
                item.margin = Edges::all(20.0);
                self.ui.add_child(body, label, item)?;
            }
            Some(index) => self.build_editor(body, index, theme)?,
            None => self.build_start(body)?,
        }
        let status = self.panel(
            root,
            stack(StackDirection::Horizontal, 0.0, 6.0),
            LayoutItem::size(Length::Fill, Length::fixed(26.0)),
            Some(theme.panel),
        )?;
        let text = if self.hovering > 0 {
            match self.hovering {
                1 => "Let go to open the file as a note".to_owned(),
                count => format!("Let go to open {count} files as notes"),
            }
        } else if self.status.is_empty() {
            match self.unsaved() {
                0 => "All notes are saved".to_owned(),
                1 => "1 note is not saved".to_owned(),
                count => format!("{count} notes are not saved"),
            }
        } else {
            self.status.clone()
        };
        let label = Widget::shortened_label(UiText::literal(text), TextStyle::Dim, 1);
        self.ui
            .add_child(status, label, LayoutItem::size(Length::Fill, Length::Auto))?;
        if self.asking {
            self.build_question(theme)?;
        }
        Ok(())
    }

    /// Quitting would lose text: what to do with it.
    fn build_question(&mut self, theme: &Theme) -> UiResult<()> {
        // It covers the window, so nothing behind it can be pressed.
        let shade = self
            .ui
            .add_root(absolute(), LayoutItem::fill(), Layer::Overlay, true);
        self.ui.set_modal(Some(shade));
        let dark = NodeStyle::filled(Color::rgba(0, 0, 0, 130));
        self.ui.set_style(shade, Some(dark))?;
        let size = LayoutItem::size(Length::fixed(460.0), Length::Auto);
        let sheet = stack(StackDirection::Vertical, 12.0, 18.0);
        let sheet = self
            .ui
            .add_child(shade, sheet, size.with_anchor(Anchor::Center))?;
        let style = NodeStyle::filled(theme.panel).with_radius(8.0);
        let style = style.with_border(1.0, theme.dim_text);
        self.ui.set_style(sheet, Some(style))?;
        let wide = LayoutItem::size(Length::Fill, Length::Auto);
        let title = match self.unsaved() {
            1 => "1 note is not saved. Quit anyway?".to_owned(),
            count => format!("{count} notes are not saved. Quit anyway?"),
        };
        let title = Widget::label(UiText::literal(title), TextStyle::Body);
        self.ui.add_child(sheet, title, wide)?;
        let problems: Vec<String> = self.problems().take(4).collect();
        for problem in problems {
            let problem = Widget::shortened_label(UiText::literal(problem), TextStyle::Dim, 2);
            self.ui.add_child(sheet, problem, wide)?;
        }
        let row = stack(StackDirection::Horizontal, 8.0, 0.0);
        let row = self.panel(sheet, row, wide, None)?;
        for (text, command) in [
            ("Try again", "quit"),
            ("Quit without saving", "leave"),
            ("Cancel", "stay"),
        ] {
            let action = self.action(command);
            let text = UiText::literal(text);
            let button = Widget::Button { text, action };
            let id = self.ui.add_child(row, button, LayoutItem::auto())?;
            self.ui.set_key(id, Some(format!("ask {command}")))?;
        }
        Ok(())
    }

    /// Another program changed the file of the open note: which text to keep.
    fn build_conflict(
        &mut self,
        page: NodeId,
        problem: SaveProblem,
        theme: &Theme,
    ) -> UiResult<()> {
        let bar = self.panel(
            page,
            stack(StackDirection::Horizontal, 8.0, 6.0),
            LayoutItem::size(Length::Fill, Length::fixed(42.0)),
            Some(theme.panel_alt),
        )?;
        let problem = match problem {
            SaveProblem::Removed => "The file of this note was deleted.",
            SaveProblem::ReadOnly => "The file of this note is read-only.",
            _ => "Another program changed this note.",
        };
        let mut wide = LayoutItem::size(Length::Fill, Length::Auto);
        wide.margin = Edges::new(4.0, 6.0, 4.0, 0.0);
        let problem = Widget::shortened_label(UiText::literal(problem), TextStyle::Body, 1);
        self.ui.add_child(bar, problem, wide)?;
        for (text, command) in [("Keep this text", "mine"), ("Use the file's", "theirs")] {
            let action = self.action(command);
            let text = UiText::literal(text);
            let button = Widget::Button { text, action };
            let id = self.ui.add_child(bar, button, LayoutItem::auto())?;
            self.ui.set_key(id, Some(format!("conflict {command}")))?;
        }
        Ok(())
    }

    fn panel(
        &mut self,
        parent: NodeId,
        widget: Widget,
        item: LayoutItem,
        fill: Option<Color>,
    ) -> UiResult<NodeId> {
        let id = self.ui.add_child(parent, widget, item)?;
        let style = fill.map_or_else(NodeStyle::transparent, NodeStyle::filled);
        self.ui.set_style(id, Some(style))?;
        Ok(id)
    }

    fn action(&mut self, command: impl Into<String>) -> Option<ActionId> {
        self.buttons.push(command.into());
        Some(ActionId::new(self.buttons.len() as u64 - 1))
    }

    fn build_menu(&mut self, root: NodeId, old: &Ui, measure: &dyn TextMeasure) -> UiResult<()> {
        let open = self.selected.is_some() && !self.is_apart();
        let look = self.settings.look;
        // The new interface has no text field yet, so ask the old one.
        let field = self.editor_key().and_then(|key| old.node_with_key(&key));
        for (command, works) in [
            ("undo", field.is_some_and(|id| old.can_undo_text(id))),
            ("redo", field.is_some_and(|id| old.can_redo_text(id))),
            ("window", open),
        ] {
            self.keys.enable(command, works);
        }
        self.menu.menus = vec![
            Menu::new(
                "File",
                vec![
                    MenuItem::new("New note", "new").icon("file-new"),
                    MenuItem::new("Open a file…", "open").icon("open"),
                    MenuItem::new("Save all", "save").icon("save"),
                    MenuItem::new("Save a copy…", "export").enabled(open),
                    MenuItem::new("Show the folder", "folder"),
                    MenuItem::new("Delete note", "delete")
                        .icon("delete")
                        .enabled(open)
                        .separated(),
                    MenuItem::new("Quit", "quit").icon("close").separated(),
                ],
            ),
            Menu::new(
                "Edit",
                vec![
                    MenuItem::new("Undo", "undo").icon("undo"),
                    MenuItem::new("Redo", "redo").icon("redo"),
                ],
            ),
            Menu::new(
                "View",
                vec![
                    MenuItem::new("Start page", "start").icon("home"),
                    MenuItem::new("Note in its own window", "window"),
                    MenuItem::new("Like the desktop", "look desktop")
                        .checked(look == Look::Desktop)
                        .separated(),
                    MenuItem::new("Dark", "look dark").checked(look == Look::Dark),
                    MenuItem::new("Light", "look light").checked(look == Look::Light),
                ],
            ),
        ];
        self.keys.fill(&mut self.menu.menus, &KeyLayout::new());
        let theme = self.ui.theme().clone();
        let bar = self.panel(
            root,
            stack(StackDirection::Horizontal, 2.0, 0.0),
            LayoutItem::size(Length::Fill, Length::fixed(ROW)),
            Some(theme.panel),
        )?;
        let title = |id| old.layout_entries().iter().find(|e| e.id == id);
        let scale = old.scale();
        let title = |id| {
            // The menu wants logical units.
            title(id).map(|entry| {
                let r = entry.rect;
                Rect::new(r.x / scale, r.y / scale, r.width / scale, r.height / scale)
            })
        };
        self.menu
            .build(&mut self.ui, bar, ROW, measure, Some(&title))
    }

    fn build_toolbar(&mut self, root: NodeId, theme: &Theme) -> UiResult<()> {
        let bar = self.panel(
            root,
            stack(StackDirection::Horizontal, 6.0, 6.0),
            LayoutItem::size(Length::Fill, Length::fixed(48.0)),
            Some(theme.panel),
        )?;
        let open = self.selected.is_some() && !self.is_apart();
        for (text, icon, command, enabled) in [
            ("New", "file-new", "new", true),
            ("Open", "open", "open", true),
            ("Save", "save", "save", true),
        ] {
            self.icon_button(bar, text, icon, command, enabled)?;
        }
        let fill = LayoutItem::size(Length::Fill, Length::Auto);
        self.ui.add_child(bar, Widget::Spacer, fill)?;
        let look = if self.dark() { "sun" } else { "moon" };
        let delete = self.icon_button(bar, "", "delete", "delete", open)?;
        let look = self.icon_button(bar, "", look, "look", true)?;
        for (id, name) in [
            (delete, "Delete this note"),
            (look, "Switch dark and light"),
        ] {
            self.ui.set_access_name(id, Some(name.into()))?;
            self.ui.set_tooltip(id, Some(Tooltip::text(name)))?;
        }
        Ok(())
    }

    fn icon_button(
        &mut self,
        parent: NodeId,
        text: &str,
        icon: &str,
        command: &str,
        enabled: bool,
    ) -> UiResult<NodeId> {
        let action = self.action(command);
        let button = Widget::Button {
            text: UiText::literal(text),
            action,
        };
        let id = self.ui.add_child(parent, button, LayoutItem::auto())?;
        self.ui.set_key(id, Some(format!("tool {command}")))?;
        self.ui.set_icon(id, Some(Icon::new(icon)))?;
        self.ui
            .set_style(id, Some(NodeStyle::transparent().with_radius(5.0)))?;
        self.ui.set_enabled(id, enabled)?;
        Ok(id)
    }

    fn build_side(&mut self, body: NodeId, theme: &Theme) -> UiResult<()> {
        let side = self.panel(
            body,
            stack(StackDirection::Vertical, 6.0, 8.0),
            LayoutItem::size(Length::fixed(230.0), Length::Fill),
            Some(theme.panel_alt),
        )?;
        let mut list = stack(StackDirection::Vertical, 2.0, 0.0);
        if let Widget::Panel {
            clip, scrollable, ..
        } = &mut list
        {
            (*clip, *scrollable) = (true, true);
        }
        let list = self.panel(side, list, LayoutItem::fill(), None)?;
        self.ui.set_key(list, Some("notes".into()))?;
        for index in 0..self.notes.list.len() {
            self.build_row(list, index, theme)?;
        }
        let (heading, content) = self.ui.add_section(
            side,
            UiText::literal("Settings"),
            self.settings.settings_open,
            stack(StackDirection::Vertical, 6.0, 4.0),
            LayoutItem::size(Length::Fill, Length::Auto),
        )?;
        self.ui.set_key(heading, Some("settings".into()))?;
        self.ui.set_style(content, Some(NodeStyle::transparent()))?;
        self.settings_heading = Some(heading);
        let wide = LayoutItem::size(Length::Fill, Length::Auto);
        let size = Widget::NumberInput {
            label: UiText::literal("Text size"),
            value: self.settings.text_size,
            min: 8.0,
            max: 40.0,
            step: 1.0,
            decimals: 0,
            action: None,
        };
        let size = self.ui.add_child(content, size, wide)?;
        self.ui.set_key(size, Some("text size".into()))?;
        self.text_size = Some(size);
        let look = Widget::Select {
            label: UiText::literal("Look"),
            options: ["Desktop", "Dark", "Light"].map(UiText::literal).into(),
            selected: self.settings.look as usize,
            action: None,
        };
        let look = self.ui.add_child(content, look, wide)?;
        self.ui.set_key(look, Some("look".into()))?;
        self.look = Some(look);
        Ok(())
    }

    /// One note in the list: a flat button under an icon and a title that is
    /// cut to the room there is.
    fn build_row(&mut self, list: NodeId, index: usize, theme: &Theme) -> UiResult<()> {
        let note = &self.notes.list[index];
        let title = note.title().to_owned();
        let icon = if note.changed { "edit" } else { "file" };
        let row = LayoutItem::size(Length::Fill, Length::fixed(ROW));
        let row = self.panel(list, absolute(), row, None)?;
        let action = self.action(format!("select {index}"));
        let button = Widget::Button {
            text: UiText::literal(title.clone()),
            action,
        };
        let button = self.ui.add_child(row, button, LayoutItem::fill())?;
        self.ui.set_key(button, Some(format!("note {index}")))?;
        let clear = Color::TRANSPARENT;
        let selected = self.selected == Some(index);
        self.ui.set_colors(
            button,
            Some(WidgetColors {
                // Its text is for screen readers; the label below is seen.
                text: Some(clear),
                background: Some(if selected { theme.selection } else { clear }),
                hover: Some(if selected {
                    theme.selection
                } else {
                    theme.button_hover
                }),
                active: Some(theme.button_active),
                ..Default::default()
            }),
        )?;
        let label = Widget::shortened_label(UiText::literal(title), TextStyle::Body, 1);
        let mut item =
            LayoutItem::size(Length::fixed(198.0), Length::Auto).with_anchor(Anchor::Left);
        item.offset = Vec2::new(8.0, 0.0);
        let label = self.ui.add_child(row, label, item)?;
        self.ui.set_icon(label, Some(Icon::new(icon)))
    }

    fn build_editor(&mut self, body: NodeId, index: usize, theme: &Theme) -> UiResult<()> {
        let page = stack(StackDirection::Vertical, 0.0, 0.0);
        let page = self.panel(body, page, LayoutItem::fill(), None)?;
        let note = &self.notes.list[index];
        let text = note.text.clone();
        let problem = note.problem.as_ref().filter(|error| is_conflict(error));
        if let Some(problem) = problem.map(|error| error.problem) {
            self.build_conflict(page, problem, theme)?;
        }
        let end = text.chars().count();
        let area = Widget::TextArea {
            text,
            placeholder: UiText::literal("Write something…"),
            cursor: end,
            anchor: end,
            max_len: 1_000_000,
            rows: 10,
            action: None,
        };
        let mut item = LayoutItem::fill();
        item.margin = Edges::all(10.0);
        let editor = self.ui.add_child(page, area, item)?;
        self.ui.set_key(editor, self.editor_key())?;
        self.ui
            .set_text_size(editor, Some(self.settings.text_size as f32))?;
        self.ui.set_access_name(editor, Some("Note".into()))?;
        self.editor = Some(editor);
        Ok(())
    }

    /// The key of the text field of the open note.
    fn editor_key(&self) -> Option<String> {
        let note = self.selected.and_then(|i| self.notes.list.get(i))?;
        Some(format!("editor {}", note.id))
    }

    fn build_start(&mut self, body: NodeId) -> UiResult<()> {
        let page = self.panel(
            body,
            stack(StackDirection::Vertical, 14.0, 24.0),
            LayoutItem::fill(),
            None,
        )?;
        let title = Widget::label(UiText::literal("Start a note"), TextStyle::Heading);
        self.ui.add_child(page, title, LayoutItem::auto())?;
        let grid = Widget::Panel {
            layout: PanelLayout::AutoGrid {
                min_width: 170.0,
                gap: 12.0,
            },
            padding: Edges::ZERO,
            clip: false,
            scrollable: false,
        };
        let wide = LayoutItem::size(Length::Fill, Length::Auto);
        let grid = self.panel(page, grid, wide, None)?;
        for (index, (name, icon, _)) in TEMPLATES.iter().enumerate() {
            let action = self.action(format!("new {index}"));
            let card = Widget::Button {
                text: UiText::literal(*name),
                action,
            };
            let item = LayoutItem::size(Length::Fill, Length::fixed(84.0));
            let card = self.ui.add_child(grid, card, item)?;
            self.ui
                .set_style(card, Some(NodeStyle::transparent().with_radius(8.0)))?;
            self.ui.set_icon(card, Some(Icon::new(*icon).sized(20.0)))?;
        }
        Ok(())
    }
}

/// A file's name without its folder.
fn name(file: &Path) -> std::borrow::Cow<'_, str> {
    file.file_name().unwrap_or_default().to_string_lossy()
}

pub(crate) fn button(text: &str, action: ActionId) -> Widget {
    Widget::Button {
        text: UiText::literal(text),
        action: Some(action),
    }
}

pub(crate) fn stack(direction: StackDirection, gap: f32, padding: f32) -> Widget {
    Widget::Panel {
        layout: PanelLayout::Stack { direction, gap },
        padding: Edges::all(padding),
        clip: false,
        scrollable: false,
    }
}

fn absolute() -> Widget {
    Widget::Panel {
        layout: PanelLayout::Absolute,
        padding: Edges::ZERO,
        clip: true,
        scrollable: false,
    }
}
