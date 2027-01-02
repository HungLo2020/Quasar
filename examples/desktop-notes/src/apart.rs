//! A note in a window of its own. What is written there is kept apart from
//! the note until it is saved, so closing the window asks about it first.
use crate::app::{button, stack};
use crate::notes::{Note, is_conflict};
use quasar_storage::SaveError;
use quasar_ui::{
    ActionId, Anchor, Color, Command, Commands, Edges, Layer, LayoutItem, Length, NodeId,
    NodeStyle, Rect, StackDirection, TextMeasure, TextStyle, Theme, Ui, UiEvent, UiFrame, UiInput,
    UiResult, UiText, Widget,
};

const SAVE: ActionId = ActionId::new(0);
const SAVE_AND_CLOSE: ActionId = ActionId::new(1);
const DISCARD: ActionId = ActionId::new(2);
const CANCEL: ActionId = ActionId::new(3);

/// What the person wants done with the text.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Wish {
    Save,
    SaveAndClose,
    Close,
}

pub struct NoteWindow {
    /// The [`Note::id`] of the note.
    pub note: u64,
    pub text: String,
    pub changed: bool,
    /// Why the text could not be saved.
    pub problem: Option<SaveError>,
    /// Asks whether to save before closing.
    asking: bool,
    ui: Ui,
    keys: Commands,
    stale: bool,
    field: Option<NodeId>,
    wish: Option<Wish>,
}

impl NoteWindow {
    pub fn new(note: &Note) -> Self {
        Self {
            note: note.id,
            text: note.text.clone(),
            changed: note.changed,
            problem: None,
            asking: false,
            ui: Ui::new(Theme::modern()),
            keys: Commands::new([
                Command::new("save").key("Ctrl+S"),
                Command::new("close").key("Ctrl+W"),
            ]),
            stale: true,
            field: None,
            wish: None,
        }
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

    /// The first line, for the window's title.
    pub fn title(&self) -> &str {
        crate::notes::title(&self.text)
    }

    /// The person wants to close the window. Returns whether it can close at
    /// once; otherwise it asks what to do with the text.
    pub fn close(&mut self) -> bool {
        self.asking = self.changed;
        self.stale = true;
        !self.asking
    }

    /// Does one of the window's own commands.
    pub fn act(&mut self, command: &str) {
        match command {
            "save" => self.wish = Some(Wish::Save),
            "close" if self.close() => self.wish = Some(Wish::Close),
            _ => {}
        }
    }

    pub fn take_wish(&mut self) -> Option<Wish> {
        self.wish.take()
    }

    /// Whether the next save writes over what another program has saved.
    pub fn saves_over(&self) -> bool {
        self.problem.as_ref().is_some_and(is_conflict)
    }

    /// The text is in the note's file, or it is not and this is why.
    pub fn saved(&mut self, result: Result<(), SaveError>) {
        self.changed = result.is_err();
        self.problem = result.err();
        self.asking = false;
        self.stale = true;
    }

    /// One frame: takes the input and brings the interface up to date.
    pub fn update(
        &mut self,
        input: &UiInput,
        look: (&Theme, f32),
        viewport: Rect,
        scale: f32,
        measure: &dyn TextMeasure,
        seconds: f32,
    ) -> UiFrame {
        self.refresh(look, viewport, scale, measure);
        let frame = (self.ui).update(input, viewport, scale, Edges::ZERO, measure, seconds);
        for event in &frame.events {
            match event {
                UiEvent::TextChanged { id, text } if Some(*id) == self.field => {
                    self.text.clone_from(text);
                    self.ui.set_edited(*id, false);
                    self.changed = true;
                    if !self.problem.as_ref().is_some_and(is_conflict) {
                        self.problem = None;
                    }
                    self.stale = true;
                }
                UiEvent::Pressed(SAVE) => self.wish = Some(Wish::Save),
                UiEvent::Pressed(SAVE_AND_CLOSE) => self.wish = Some(Wish::SaveAndClose),
                UiEvent::Pressed(DISCARD) => self.wish = Some(Wish::Close),
                UiEvent::Pressed(CANCEL) => {
                    self.asking = false;
                    self.stale = true;
                }
                UiEvent::Cancelled if self.asking => {
                    self.asking = false;
                    self.stale = true;
                }
                _ => {}
            }
        }
        self.refresh(look, viewport, scale, measure);
        frame
    }

    /// Shows what changed.
    pub fn refresh(
        &mut self,
        (theme, text_size): (&Theme, f32),
        viewport: Rect,
        scale: f32,
        measure: &dyn TextMeasure,
    ) {
        if !std::mem::take(&mut self.stale) && self.ui.theme() == theme {
            return;
        }
        let mut old = std::mem::replace(&mut self.ui, Ui::new(theme.clone()));
        let built = self.build(theme, text_size);
        debug_assert!(built.is_ok(), "{built:?}");
        self.ui.layout(viewport, scale, Edges::ZERO, measure);
        self.ui.carry_from(&old);
        let clipboard = old.replace_clipboard(Box::<quasar_ui::MemoryClipboard>::default());
        self.ui.set_clipboard(clipboard);
        self.ui.set_caret_blink(Some(1.0));
        if !self.asking {
            self.ui.focus(self.field);
        }
        self.ui.layout(viewport, scale, Edges::ZERO, measure);
    }

    fn build(&mut self, theme: &Theme, text_size: f32) -> UiResult<()> {
        let ui = &mut self.ui;
        let page = ui.add_root(
            stack(StackDirection::Vertical, 0.0, 0.0),
            LayoutItem::fill(),
            Layer::Normal,
            false,
        );
        ui.set_style(page, Some(NodeStyle::filled(theme.background)))?;
        let end = self.text.chars().count();
        let area = Widget::TextArea {
            text: self.text.clone(),
            placeholder: UiText::literal("Write something…"),
            cursor: end,
            anchor: end,
            max_len: 1_000_000,
            rows: 10,
            action: None,
        };
        let mut item = LayoutItem::fill();
        item.margin = Edges::all(10.0);
        let field = ui.add_child(page, area, item)?;
        ui.set_key(field, Some("note".into()))?;
        ui.set_text_size(field, Some(text_size))?;
        ui.set_access_name(field, Some("Note".into()))?;
        self.field = Some(field);

        let bar = stack(StackDirection::Horizontal, 8.0, 6.0);
        let tall = LayoutItem::size(Length::Fill, Length::fixed(42.0));
        let bar = ui.add_child(page, bar, tall)?;
        ui.set_style(bar, Some(NodeStyle::filled(theme.panel)))?;
        let status = match (&self.problem, self.changed) {
            (Some(problem), _) => format!("Could not save: {problem}"),
            (None, true) => "Not saved".into(),
            (None, false) => "Saved".into(),
        };
        let wide = LayoutItem::size(Length::Fill, Length::Auto);
        let status = Widget::shortened_label(UiText::literal(status), TextStyle::Dim, 1);
        ui.add_child(bar, status, wide)?;
        let save = match self.problem.as_ref().is_some_and(is_conflict) {
            true => "Save anyway",
            false => "Save",
        };
        let save = ui.add_child(bar, button(save, SAVE), LayoutItem::auto())?;
        ui.set_enabled(save, self.changed)?;

        if self.asking {
            self.build_question(theme)?;
        }
        Ok(())
    }

    fn build_question(&mut self, theme: &Theme) -> UiResult<()> {
        let title = format!("Save \"{}\" before closing?", self.title());
        let save = match self.saves_over() {
            true => "Save anyway",
            false => "Save",
        };
        let ui = &mut self.ui;
        // It covers the window, so nothing behind it can be pressed.
        let shade = Widget::Panel {
            layout: quasar_ui::PanelLayout::Absolute,
            padding: Edges::ZERO,
            clip: false,
            scrollable: false,
        };
        let shade = ui.add_root(shade, LayoutItem::fill(), Layer::Overlay, true);
        ui.set_modal(Some(shade));
        let dark = Color::rgba(0, 0, 0, 130);
        ui.set_style(shade, Some(NodeStyle::filled(dark)))?;
        let size = LayoutItem::size(Length::fixed(340.0), Length::Auto);
        let sheet = stack(StackDirection::Vertical, 14.0, 18.0);
        let sheet = ui.add_child(shade, sheet, size.with_anchor(Anchor::Center))?;
        let style = NodeStyle::filled(theme.panel).with_radius(8.0);
        ui.set_style(sheet, Some(style.with_border(1.0, theme.dim_text)))?;
        let wide = LayoutItem::size(Length::Fill, Length::Auto);
        let title = Widget::shortened_label(UiText::literal(title), TextStyle::Body, 2);
        ui.add_child(sheet, title, wide)?;
        let row = stack(StackDirection::Horizontal, 8.0, 0.0);
        let row = ui.add_child(sheet, row, wide)?;
        ui.set_style(row, Some(NodeStyle::transparent()))?;
        for (text, action, key) in [
            (save, SAVE_AND_CLOSE, "save and close"),
            ("Don't save", DISCARD, "discard"),
            ("Cancel", CANCEL, "cancel"),
        ] {
            let id = ui.add_child(row, button(text, action), wide)?;
            ui.set_key(id, Some(key.into()))?;
        }
        Ok(())
    }
}
