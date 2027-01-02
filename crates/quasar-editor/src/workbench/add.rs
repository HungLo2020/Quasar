//! A list with a search field: things to add to a scene, components to add
//! to a node, and files for a field.
use super::*;
use crate::about::about;
use crate::kinds::{self, Kind};
use quasar_ui::search::Search;
use quasar_ui::{Icon, ListRow};

/// The list while it is open.
#[derive(Clone, Debug)]
pub(super) struct Adding {
    what: What,
    text: String,
    /// The highlighted one of [`Adding::choices`].
    index: usize,
}

/// What the list has.
#[derive(Clone, Debug)]
enum What {
    /// Things to add to the scene, or into a node.
    Node { parent: Option<String> },
    /// Components the selected node doesn't have.
    Component,
    /// The files that fit an inspector field.
    File {
        row: Box<PropertyRow>,
        files: Vec<String>,
    },
}

/// Something to choose.
#[derive(Clone, Debug)]
enum Choice {
    Kind(&'static Kind),
    /// A component, and what it is for if it isn't the game's own.
    Component(String, Option<&'static str>),
    File(String),
}

/// A row of the list: a heading, or one of the choices.
enum Row {
    Heading(&'static str),
    Choice(usize, Choice),
}

impl Choice {
    fn group(&self) -> &'static str {
        match self {
            Self::Kind(kind) => kind.group,
            Self::Component(_, None) => "This game",
            Self::Component(_, Some(_)) => "Quasar",
            Self::File(_) => "",
        }
    }

    fn text(&self) -> String {
        match self {
            Self::Kind(kind) => format!("{}: {}", kind.name, kind.about),
            Self::Component(name, Some(about)) => format!("{name}: {about}"),
            Self::Component(name, None) => name.clone(),
            Self::File(path) if path.is_empty() => "No file".to_owned(),
            Self::File(path) => path.clone(),
        }
    }

    fn icon(&self) -> &'static str {
        match self {
            Self::Kind(kind) => crate::marks::icon(&kind.node()),
            Self::Component(name, _) => crate::marks::icon(&quasar_scene::Node {
                components: [(name.clone(), json!({}))].into(),
                ..Default::default()
            }),
            Self::File(path) if path.is_empty() => "close",
            Self::File(path) if crate::assets::is_picture(path) => "image",
            Self::File(path) if crate::assets::is_model(path) => "cube",
            Self::File(path) => match path.rsplit('.').next() {
                Some("ogg" | "wav" | "mp3" | "flac") => "sound",
                Some("ttf" | "otf") => "text",
                _ => "file",
            },
        }
    }
}

impl Adding {
    fn choices(&self, editor: &Editor) -> Vec<Choice> {
        let typed = Search::new(&self.text);
        let mut found: Vec<(u32, Choice)> = match &self.what {
            What::Node { .. } => {
                let mut kinds = kinds::matching(editor.schema().as_ref(), &self.text);
                // What is made for the view that is open comes first.
                let flat = editor.state().camera.mode == ViewMode::TwoD;
                if flat && typed.is_empty() {
                    let order = ["2D", "On screen", "Effects", "Basics"];
                    let rank = |k: &&Kind| order.iter().position(|g| *g == k.group);
                    kinds.sort_by_key(|k| rank(k).unwrap_or(order.len()));
                } else if flat {
                    // Of two characters, the one for this view.
                    let here = |k: &Kind| k.group == "2D" && typed.matches(k.name);
                    kinds.sort_by_key(|k| !here(k));
                } else if !typed.is_empty() {
                    kinds.sort_by_key(|k| k.group == "2D");
                }
                return kinds.into_iter().map(Choice::Kind).collect();
            }
            What::Component => {
                let node = editor.state().primary();
                let node = node.and_then(|id| editor.scene().node(id));
                let has = |name: &String| node.is_some_and(|n| n.components.contains_key(name));
                let all = editor.schema().components().into_iter();
                all.filter(|name| !has(name))
                    .filter_map(|name| {
                        let about = about(&name);
                        let fit = typed.best(std::iter::once(&*name).chain(about))?;
                        Some((fit, Choice::Component(name, about)))
                    })
                    .collect()
            }
            What::File { files, .. } => (files.iter())
                .filter_map(|path| {
                    let name = path.rsplit('/').next().unwrap_or(path);
                    let fit = typed.best([name, path])?;
                    Some((fit, Choice::File(path.clone())))
                })
                .collect(),
        };
        if typed.is_empty() {
            // The game's own components come first.
            found.sort_by_key(|(_, c)| matches!(c, Choice::Component(_, Some(_))));
        } else {
            found.sort_by_key(|(fit, _)| *fit);
        }
        found.into_iter().map(|(_, choice)| choice).collect()
    }

    fn rows(&self, editor: &Editor) -> Vec<Row> {
        let mut rows = Vec::new();
        let mut group = "";
        for (i, choice) in self.choices(editor).into_iter().enumerate() {
            // Results of a search are in another order.
            if self.text.trim().is_empty() && choice.group() != group {
                group = choice.group();
                rows.push(Row::Heading(group));
            }
            rows.push(Row::Choice(i, choice));
        }
        if rows.is_empty() {
            rows.push(Row::Heading("Nothing found"));
        }
        rows
    }
}

/// The selected node that a new thing goes into without being asked to: a
/// panel for what is on the screen (or the one that the selected thing is
/// in), and what a camera follows.
fn home_of(editor: &Editor, kind: &Kind) -> Option<String> {
    let node = |id: &str| editor.scene().node(id);
    let selected = node(editor.state().primary()?)?;
    if kind.id == "follow2d" {
        let moves = selected.components.contains_key("Transform");
        return moves.then(|| selected.id.clone());
    }
    if kind.group != "On screen" {
        return None;
    }
    let panel = |n: &&quasar_scene::Node| n.components.contains_key("UiPanel");
    let above = || node(selected.parent.as_deref()?);
    let found = Some(selected)
        .filter(panel)
        .or_else(|| above().filter(panel));
    found.map(|n| n.id.clone())
}

/// The pictures that cameras of the scene draw.
fn cameras(editor: &Editor) -> impl Iterator<Item = String> {
    let pictures = editor.scene().nodes.iter();
    let names = pictures.filter_map(|n| n.components.get("CameraPicture")?.get("name")?.as_str());
    let names: std::collections::BTreeSet<&str> = names.filter(|n| !n.is_empty()).collect();
    names.into_iter().map(|name| format!("camera:{name}"))
}

impl Workbench {
    /// Opens the list of things to add, to the scene or (`inside`) to the
    /// selected node.
    pub fn open_add(&mut self, editor: &Editor, inside: bool) {
        let parent = editor.state().primary().filter(|_| inside);
        let parent = parent.map(str::to_owned);
        self.open_list(What::Node { parent });
    }

    /// Opens the list of components for the selected node.
    pub(super) fn open_components(&mut self) {
        self.open_list(What::Component);
    }

    /// Opens the list of files for the inspector field `row`.
    pub(super) fn open_files(&mut self, editor: &Editor, row: &PropertyRow) {
        let entries = AssetBrowser::new(editor.assets_root());
        let paths = entries.entries().iter().map(|e| e.path.clone());
        let mut files: Vec<String> = paths
            .filter(|path| inspector::file_fits(&row.path, path))
            .collect();
        if inspector::takes_camera(&row.path) {
            files.extend(cameras(editor));
        }
        if matches!(&row.value, PropertyValue::Text(now) | PropertyValue::Asset(now) if !now.is_empty())
        {
            files.insert(0, String::new());
        }
        if files.is_empty() {
            self.status = format!("no file in {} fits here", editor.assets_root().display());
            self.generation += 1;
            return;
        }
        self.open_list(What::File {
            row: Box::new(row.clone()),
            files,
        });
    }

    fn open_list(&mut self, what: What) {
        self.adding = Some(Adding {
            what,
            text: String::new(),
            index: 0,
        });
        self.picking = None;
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

    /// Takes the highlighted choice. A new node goes to the middle of the
    /// view, or where its parent is.
    pub(super) fn submit_add(&mut self, editor: &mut Editor) {
        let Some(adding) = self.adding.clone() else {
            return;
        };
        let Some(choice) = adding.choices(editor).into_iter().nth(adding.index) else {
            self.status = format!("nothing is called '{}'", adding.text);
            self.generation += 1;
            return;
        };
        self.close_add();
        let action = match (adding.what, choice) {
            (What::Node { parent }, Choice::Kind(kind)) => {
                let parent = parent.or_else(|| home_of(editor, kind));
                let at = match &parent {
                    Some(parent) => self.shown(editor).get(parent).map(|x| x.translation),
                    None => self.middle(editor, kind),
                };
                EditorAction::NodeAdd {
                    kind: kind.id.into(),
                    id: None,
                    parent,
                    at,
                }
            }
            (What::Component, Choice::Component(name, _)) => {
                self.add_component(editor, &name);
                return;
            }
            (What::File { row, .. }, Choice::File(path)) => {
                if self.parts.fields.contains_key(&row.path) {
                    let file = PropertyValue::Asset(path);
                    self.change_property(editor, &PropertyChange::new(row.path, file, true));
                    return;
                }
                let Some(edit) = inspector::file_edit(editor, &row, &path) else {
                    return;
                };
                EditorAction::Edit(edit)
            }
            _ => return,
        };
        self.perform_action(editor, action);
    }

    /// Moves the highlight of the open list up or down.
    pub(super) fn step_add(&mut self, editor: &Editor, by: isize) {
        if let Some(adding) = &mut self.adding {
            let last = adding.choices(editor).len().saturating_sub(1);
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
        if let (Some(Row::Choice(index, _)), Some(adding)) = (chosen, &mut self.adding) {
            adding.index = index;
            self.submit_add(editor);
        }
    }
}

/// Builds the open list. Returns its panel, the search field and the list.
pub(super) fn build(
    ui: &mut Ui,
    editor: &Editor,
    adding: &Adding,
    rect: Rect,
    row: f32,
) -> (NodeId, NodeId, NodeId) {
    let theme = ui.theme().clone();
    let rows = adding.rows(editor);
    let scale = ui.scale().max(1e-3);
    let room = (rect.height / scale - MENU_HEIGHT - 40.0 - row * 2.0).max(row);
    let shown = (room / row).min(rows.len().max(1) as f32).floor();
    let width = 600.0_f32.min(rect.width / scale - 16.0);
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
    let _ = ui.set_style(panel, Some(inspector::popup_style(&theme)));
    let hint = match &adding.what {
        What::Node { parent: None } => "Add to the scene: search...".to_owned(),
        What::Node { parent: Some(p) } => format!("Add inside {p}: search..."),
        What::Component => "Add a component: search...".to_owned(),
        What::File { row, .. } => format!("{}: search files...", row.label),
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
            Row::Choice(index, choice) => {
                if *index == adding.index {
                    selected = i;
                }
                items.push(UiText::literal(choice.text()));
                looks.push(ListRow {
                    icon: Some(Icon::new(choice.icon()).sized(14.0)),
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
    (panel, input, list)
}
