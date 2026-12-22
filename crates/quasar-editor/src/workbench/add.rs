//! The list of things to add to a scene, with a search field.
use super::*;
use crate::kinds::{self, Kind};
use quasar_ui::{Icon, ListRow};

/// The list while it is open.
#[derive(Clone, Debug, Default)]
pub(super) struct Adding {
    /// What the new thing goes into.
    parent: Option<String>,
    text: String,
    /// The highlighted one of [`Adding::kinds`].
    index: usize,
}

/// A row of the list: a heading, or one of the kinds.
enum Row {
    Heading(&'static str),
    Kind(usize, &'static Kind),
}

impl Adding {
    fn kinds(&self, editor: &Editor) -> Vec<&'static Kind> {
        kinds::matching(editor.schema().as_ref(), &self.text)
    }

    fn rows(&self, editor: &Editor) -> Vec<Row> {
        let mut rows = Vec::new();
        let mut group = "";
        for (i, kind) in self.kinds(editor).into_iter().enumerate() {
            // Results of a search are in another order.
            if self.text.trim().is_empty() && kind.group != group {
                group = kind.group;
                rows.push(Row::Heading(group));
            }
            rows.push(Row::Kind(i, kind));
        }
        rows
    }
}

impl Workbench {
    /// Opens the list of things to add, to the scene or (`inside`) to the
    /// selected node.
    pub fn open_add(&mut self, editor: &Editor, inside: bool) {
        let parent = editor.state().primary().filter(|_| inside);
        self.adding = Some(Adding {
            parent: parent.map(str::to_owned),
            ..Adding::default()
        });
        self.popup_in = self.current_float;
        self.generation += 1;
    }

    /// Whether the list of things to add is open.
    pub fn add_open(&self) -> bool {
        self.adding.is_some()
    }

    pub(super) fn close_add(&mut self) {
        self.adding = None;
        self.generation += 1;
    }

    /// Adds the highlighted thing in the middle of the view, or where its
    /// parent is.
    pub(super) fn submit_add(&mut self, editor: &mut Editor) {
        let Some(adding) = self.adding.clone() else {
            return;
        };
        let Some(kind) = adding.kinds(editor).get(adding.index).copied() else {
            self.status = format!("nothing is called '{}'", adding.text);
            self.generation += 1;
            return;
        };
        self.close_add();
        let at = match &adding.parent {
            Some(parent) => self.shown(editor).get(parent).map(|x| x.translation),
            None => self.middle(editor, kind),
        };
        let action = EditorAction::NodeAdd {
            kind: kind.id.into(),
            id: None,
            parent: adding.parent,
            at,
        };
        self.perform_action(editor, action);
    }

    /// Moves the highlight of the open list up or down.
    pub(super) fn step_add(&mut self, editor: &Editor, by: isize) {
        if let Some(adding) = &mut self.adding {
            let last = adding.kinds(editor).len().saturating_sub(1);
            adding.index = adding.index.saturating_add_signed(by).min(last);
            self.generation += 1;
        }
    }

    pub(super) fn type_add(&mut self, text: &str) {
        if let Some(adding) = &mut self.adding {
            text.clone_into(&mut adding.text);
            adding.index = 0;
            self.generation += 1;
        }
    }

    /// Adds what was clicked in the list.
    pub(super) fn choose_add(&mut self, editor: &mut Editor, row: usize) {
        let rows = self.adding.as_ref().map(|a| a.rows(editor));
        let chosen = rows.and_then(|rows| rows.into_iter().nth(row));
        if let (Some(Row::Kind(index, _)), Some(adding)) = (chosen, &mut self.adding) {
            adding.index = index;
            self.submit_add(editor);
        }
    }
}

/// Builds the open list. Returns the search field and the list.
pub(super) fn build(
    ui: &mut Ui,
    editor: &Editor,
    adding: &Adding,
    rect: Rect,
    row: f32,
) -> (NodeId, NodeId) {
    let theme = ui.theme().clone();
    let rows = adding.rows(editor);
    let scale = ui.scale().max(1e-3);
    let room = (rect.height / scale - MENU_HEIGHT - 40.0 - row * 2.0).max(row);
    let shown = (room / row).min(rows.len().max(1) as f32).floor();
    let width = 420.0_f32.min(rect.width / scale - 16.0);
    let panel = ui.add_root(
        vstack(4.0, Edges::all(6.0)),
        LayoutItem {
            width: Length::Fixed(width),
            height: Length::Fixed(row * (shown + 1.0) + 18.0),
            offset: Vec2::new((rect.width / scale - width) / 2.0, MENU_HEIGHT + 8.0),
            ..LayoutItem::auto()
        },
        Layer::Overlay,
        false,
    );
    let style = NodeStyle {
        background: Some(theme.panel_alt),
        border: Some(quasar_ui::Border {
            width: 1.0,
            color: theme.accent,
        }),
        radius: 4.0,
        ..NodeStyle::default()
    };
    let _ = ui.set_style(panel, Some(style));
    let hint = match &adding.parent {
        Some(parent) => format!("Add inside {parent}: search..."),
        None => "Add to the scene: search...".to_owned(),
    };
    let size = LayoutItem::size(Length::Fill, Length::Fixed(row));
    let input = add(ui, panel, text_input(&adding.text, &hint), size);
    let mut selected = rows.len();
    let (mut items, mut looks) = (Vec::new(), Vec::new());
    for (i, row) in rows.iter().enumerate() {
        match row {
            Row::Heading(group) => {
                items.push(UiText::literal(*group));
                looks.push(ListRow {
                    color: Some(theme.dim_text),
                    ..ListRow::default()
                });
            }
            Row::Kind(index, kind) => {
                if *index == adding.index {
                    selected = i;
                }
                items.push(UiText::literal(format!("{}: {}", kind.name, kind.about)));
                looks.push(ListRow {
                    icon: Some(Icon::new(crate::marks::icon(&kind.node())).sized(14.0)),
                    ..ListRow::default()
                });
            }
        }
    }
    let list = Widget::List {
        items,
        selected,
        scroll: (selected + 1).saturating_sub(shown as usize),
        action: None,
    };
    let list = add(ui, panel, list, LayoutItem::fill());
    let _ = ui.set_list_rows(list, looks);
    (input, list)
}
