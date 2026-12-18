//! The editor shell: hierarchy, inspector, asset browser, viewport and
//! toolbar on `quasar-ui`.
//!
//! The shell owns no window or renderer. The host feeds it a
//! [`UiInput`] per frame, draws its paint list (and the scene into
//! [`ShellOutput::viewport`]), and saves when asked. Every change the shell
//! makes is an [`EditCommand`] applied through the [`EditSession`], so what
//! a person does in the shell is the same command list an agent or the
//! command line would send.
use crate::assets::AssetBrowser;
use crate::command::{EditCommand, EditSession};
use crate::inspect::{FieldView, hierarchy, inspect};
use quasar_ui::{
    ActionId, Edges, Layer, LayoutItem, Length, NodeId, PanelLayout, Rect, StackDirection,
    TextMeasure, TextStyle, Theme, Ui, UiEvent, UiInput, UiText, UiValue, Vec2, Widget,
};
use serde_json::json;

/// `Widget::Custom` kind of the viewport cell.
pub const VIEWPORT_KIND: u64 = 0x5155_4544_5650; // "QUEDVP"

const UNDO: ActionId = ActionId::new(1);
const REDO: ActionId = ActionId::new(2);
const SAVE: ActionId = ActionId::new(3);
const DELETE: ActionId = ActionId::new(4);
const ADD: ActionId = ActionId::new(5);
const ADD_COMPONENT: ActionId = ActionId::new(6);
const USE_ASSET: ActionId = ActionId::new(7);

/// A part of the shell, for hosts and tests that need its rectangle.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ShellPart {
    Undo,
    Redo,
    Save,
    Delete,
    /// The new node's ID field.
    NewId,
    Add,
    Hierarchy,
    /// The selected node's name field.
    Name,
    /// The selected node's parent field.
    Parent,
    /// The component chooser.
    ComponentChoice,
    AddComponent,
    /// An inspector field by address (`node:Component.path`).
    Field(String),
    Assets,
    UseAsset,
    Viewport,
    Status,
}

/// What one shell frame did.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ShellOutput {
    /// Commands applied this frame, in order.
    pub applied: Vec<EditCommand>,
    /// Commands undone this frame.
    pub undone: Vec<EditCommand>,
    /// The person pressed Save.
    pub save_requested: bool,
    /// Where the host draws the scene view.
    pub viewport: Option<Rect>,
    /// Viewport-local pointer presses (for picking).
    pub viewport_clicks: Vec<Vec2>,
    /// The latest refusal, if a command was refused.
    pub error: Option<String>,
}

#[derive(Default)]
struct Parts {
    undo: Option<NodeId>,
    redo: Option<NodeId>,
    save: Option<NodeId>,
    delete: Option<NodeId>,
    new_id: Option<NodeId>,
    add: Option<NodeId>,
    hierarchy: Option<NodeId>,
    name: Option<NodeId>,
    parent: Option<NodeId>,
    component_choice: Option<NodeId>,
    add_component: Option<NodeId>,
    fields: Vec<(NodeId, FieldView)>,
    assets: Option<NodeId>,
    use_asset: Option<NodeId>,
    viewport: Option<NodeId>,
    status: Option<NodeId>,
}

/// See the module docs.
pub struct EditorShell {
    ui: Ui,
    theme: Theme,
    parts: Parts,
    rows: Vec<String>,
    selected: Option<String>,
    browser: Option<AssetBrowser>,
    asset_index: usize,
    component_index: usize,
    asset_field: Option<String>,
    status: String,
    built: Option<(u64, Option<String>, u64)>,
    generation: u64,
    rect: Rect,
    scale: f32,
    issued: Vec<EditCommand>,
}

impl EditorShell {
    pub fn new(theme: Theme) -> Self {
        Self {
            ui: Ui::new(theme.clone()),
            theme,
            parts: Parts::default(),
            rows: Vec::new(),
            selected: None,
            browser: None,
            asset_index: 0,
            component_index: 0,
            asset_field: None,
            status: String::from("ready"),
            built: None,
            generation: 0,
            rect: Rect::new(0.0, 0.0, 1280.0, 720.0),
            scale: 1.0,
            issued: Vec::new(),
        }
    }

    /// Shows the assets under `browser`'s root.
    pub fn set_assets(&mut self, browser: AssetBrowser) {
        self.browser = Some(browser);
        self.generation += 1;
    }

    /// The selected node.
    pub fn selected(&self) -> Option<&str> {
        self.selected.as_deref()
    }

    /// Selects a node (for example from viewport picking).
    pub fn select(&mut self, id: Option<&str>) {
        self.selected = id.map(str::to_owned);
    }

    /// The component the chooser shows (an index into the schema's
    /// components).
    pub fn component_choice(&self) -> usize {
        self.component_index
    }

    /// The status line.
    pub fn status(&self) -> &str {
        &self.status
    }

    /// Every command this shell applied (undone ones included), in order.
    pub fn issued(&self) -> &[EditCommand] {
        &self.issued
    }

    /// The UI, for painting (`ui().paint_list(measure)`).
    pub fn ui(&self) -> &Ui {
        &self.ui
    }

    /// A part's rectangle after the last update.
    pub fn rect(&self, part: &ShellPart) -> Option<Rect> {
        let p = &self.parts;
        let id = match part {
            ShellPart::Undo => p.undo,
            ShellPart::Redo => p.redo,
            ShellPart::Save => p.save,
            ShellPart::Delete => p.delete,
            ShellPart::NewId => p.new_id,
            ShellPart::Add => p.add,
            ShellPart::Hierarchy => p.hierarchy,
            ShellPart::Name => p.name,
            ShellPart::Parent => p.parent,
            ShellPart::ComponentChoice => p.component_choice,
            ShellPart::AddComponent => p.add_component,
            ShellPart::Field(address) => p
                .fields
                .iter()
                .find(|(_, f)| f.address == *address)
                .map(|(id, _)| *id),
            ShellPart::Assets => p.assets,
            ShellPart::UseAsset => p.use_asset,
            ShellPart::Viewport => p.viewport,
            ShellPart::Status => p.status,
        }?;
        self.ui
            .layout_entries()
            .iter()
            .find(|e| e.id == id)
            .map(|e| e.rect)
    }

    /// The centre of row `row` of a list part (hierarchy or assets).
    pub fn row_point(&self, part: &ShellPart, row: usize) -> Option<Vec2> {
        let rect = self.rect(part)?;
        let height = self.ui.theme().row_height * self.scale;
        Some(Vec2::new(
            rect.x + rect.width / 2.0,
            rect.y + height * (row as f32 + 0.5),
        ))
    }

    /// Runs one frame: rebuilds the panels if the scene or selection
    /// changed, handles `input`, and applies resulting commands to
    /// `session`.
    pub fn update(
        &mut self,
        session: &mut EditSession,
        input: &UiInput,
        rect: Rect,
        scale: f32,
        measure: &dyn TextMeasure,
        dt: f32,
    ) -> ShellOutput {
        self.rect = rect;
        self.scale = scale;
        self.ensure_built(session, measure);
        let frame = self.ui.update(input, rect, scale, Edges::ZERO, measure, dt);
        // The last focused asset (or text) field is where "Use asset"
        // writes a reference.
        if let Some(focus) = frame.focus
            && let Some((_, f)) = self.parts.fields.iter().find(|(n, _)| *n == focus)
            && matches!(
                f.kind,
                crate::inspect::FieldKind::Asset | crate::inspect::FieldKind::String
            )
        {
            self.asset_field = Some(f.address.clone());
        }
        let mut out = ShellOutput::default();
        for event in frame.events {
            self.handle(session, event, &mut out);
        }
        self.ensure_built(session, measure);
        if let Some(status) = self.parts.status {
            let _ = self.ui.set_text(status, UiText::literal(&self.status));
        }
        out.viewport = self.rect(&ShellPart::Viewport);
        out
    }

    fn apply(&mut self, session: &mut EditSession, command: EditCommand, out: &mut ShellOutput) {
        match session.apply(command.clone()) {
            Ok(()) => {
                self.status = format!("applied {}", command.to_line());
                self.issued.push(command.clone());
                out.applied.push(command);
            }
            Err(e) => {
                self.status = format!("refused: {e}");
                out.error = Some(e.to_string());
                self.generation += 1;
            }
        }
    }

    fn handle(&mut self, session: &mut EditSession, event: UiEvent, out: &mut ShellOutput) {
        let p = &self.parts;
        match event {
            UiEvent::Pressed(UNDO) => match session.undo() {
                Ok(c) => {
                    self.status = format!("undid {}", c.to_line());
                    out.undone.push(c);
                }
                Err(e) => self.status = e.to_string(),
            },
            UiEvent::Pressed(REDO) => match session.redo() {
                Ok(c) => {
                    self.status = format!("redid {}", c.to_line());
                    out.applied.push(c);
                }
                Err(e) => self.status = e.to_string(),
            },
            UiEvent::Pressed(SAVE) => {
                out.save_requested = true;
                self.status = "save requested".into();
            }
            UiEvent::Pressed(DELETE) => {
                if let Some(id) = self.selected.take() {
                    self.apply(session, EditCommand::RemoveNode { id }, out);
                }
            }
            UiEvent::Pressed(ADD) => {
                let text = self.text_of(self.parts.new_id);
                self.add_node(session, &text, out);
            }
            UiEvent::Pressed(ADD_COMPONENT) => {
                let Some(id) = self.selected.clone() else {
                    return;
                };
                let components = session.schema().components();
                let Some(component) = components.get(self.component_index).cloned() else {
                    return;
                };
                let value = session
                    .schema()
                    .default_value(&component)
                    .unwrap_or_else(|| json!({}));
                self.apply(
                    session,
                    EditCommand::SetComponent {
                        id,
                        component,
                        value,
                    },
                    out,
                );
            }
            UiEvent::Pressed(USE_ASSET) => self.use_asset(session, out),
            UiEvent::Submitted { id, text } if Some(id) == p.new_id => {
                self.add_node(session, &text, out);
            }
            UiEvent::Submitted { id, text } if Some(id) == p.name => {
                if let Some(node) = self.selected.clone() {
                    self.apply(
                        session,
                        EditCommand::Rename {
                            id: node,
                            name: text,
                        },
                        out,
                    );
                }
            }
            UiEvent::Submitted { id, text } if Some(id) == p.parent => {
                if let Some(node) = self.selected.clone() {
                    let parent = Some(text.trim().to_owned()).filter(|t| !t.is_empty());
                    self.apply(session, EditCommand::Reparent { id: node, parent }, out);
                }
            }
            UiEvent::Submitted { id, text } => {
                let Some(field) = p
                    .fields
                    .iter()
                    .find(|(n, _)| *n == id)
                    .map(|(_, f)| f.clone())
                else {
                    return;
                };
                match field.parse(&text) {
                    Ok(value) => self.apply(
                        session,
                        EditCommand::SetField {
                            address: field.address,
                            value,
                        },
                        out,
                    ),
                    Err(e) => {
                        self.status = format!("refused: {e}");
                        out.error = Some(e);
                        self.generation += 1;
                    }
                }
            }
            UiEvent::Changed {
                id,
                value: UiValue::UInt(row),
            } => {
                if Some(id) == p.hierarchy {
                    self.selected = self.rows.get(row as usize).cloned();
                } else if Some(id) == p.assets {
                    self.asset_index = row as usize;
                } else if Some(id) == p.component_choice {
                    self.component_index = row as usize;
                }
            }
            UiEvent::PointerPressed { id, position, .. } if Some(id) == p.viewport => {
                out.viewport_clicks.push(position);
            }
            _ => {}
        }
    }

    fn text_of(&self, id: Option<NodeId>) -> String {
        match id.and_then(|id| self.ui.node(id)).map(|n| &n.widget) {
            Some(Widget::TextInput { text, .. }) => text.clone(),
            _ => String::new(),
        }
    }

    fn add_node(&mut self, session: &mut EditSession, text: &str, out: &mut ShellOutput) {
        let id = text.trim().to_owned();
        if id.is_empty() {
            return;
        }
        let command = EditCommand::AddNode {
            id: id.clone(),
            parent: self.selected.clone(),
            name: String::new(),
        };
        let before = out.applied.len();
        self.apply(session, command, out);
        if out.applied.len() > before {
            self.selected = Some(id);
        }
    }

    fn use_asset(&mut self, session: &mut EditSession, out: &mut ShellOutput) {
        let Some(entry) = self
            .browser
            .as_ref()
            .and_then(|b| b.entries().get(self.asset_index))
            .cloned()
        else {
            return;
        };
        if let Some(address) = self.asset_field.clone() {
            self.apply(
                session,
                EditCommand::SetField {
                    address,
                    value: json!({ "$asset": entry.path }),
                },
                out,
            );
        } else if entry.scene
            && let Some(id) = self.selected.clone()
        {
            self.apply(
                session,
                EditCommand::SetInstance {
                    id,
                    scene: Some(entry.path),
                },
                out,
            );
        } else {
            self.status = "select an asset field, or a node for a scene asset".into();
        }
    }

    fn ensure_built(&mut self, session: &EditSession, measure: &dyn TextMeasure) {
        if self
            .selected
            .as_deref()
            .is_some_and(|id| session.scene().node(id).is_none())
        {
            self.selected = None;
        }
        let key = (session.revision(), self.selected.clone(), self.generation);
        if self.built.as_ref() == Some(&key) {
            return;
        }
        if self.built.as_ref().map(|b| b.1.clone()) != Some(self.selected.clone()) {
            self.asset_field = None;
        }
        self.build(session);
        self.built = Some(key);
        self.ui.layout(self.rect, self.scale, Edges::ZERO, measure);
    }

    fn build(&mut self, session: &EditSession) {
        let mut ui = Ui::new(self.theme.clone());
        let mut parts = Parts::default();
        let label = |text: &str| Widget::Label {
            text: UiText::literal(text),
            style: TextStyle::Body,
            wrap: quasar_ui::LabelWrap::None,
            max_width: None,
        };
        let button = |text: &str, action| Widget::Button {
            text: UiText::literal(text),
            action: Some(action),
        };
        let input = |text: &str, placeholder: &str| Widget::TextInput {
            text: text.to_owned(),
            placeholder: UiText::literal(placeholder),
            cursor: text.chars().count(),
            anchor: text.chars().count(),
            max_len: 4096,
            password: false,
            action: None,
        };
        let stack = |direction, gap| Widget::Panel {
            layout: PanelLayout::Stack { direction, gap },
            padding: Edges::all(4.0),
            clip: true,
            scrollable: false,
        };
        let row_height = self.theme.row_height + 8.0;
        let root = ui.add_root(
            stack(StackDirection::Vertical, 4.0),
            LayoutItem::fill(),
            Layer::Normal,
            false,
        );
        // Every add below targets a node just created, so it cannot fail.
        let add = |ui: &mut Ui, parent, widget, item| {
            ui.add_child(parent, widget, item).expect("shell parent")
        };
        let toolbar = add(
            &mut ui,
            root,
            stack(StackDirection::Horizontal, 4.0),
            LayoutItem::size(Length::Fill, Length::Fixed(row_height + 8.0)),
        );
        let fixed = |w: f32| LayoutItem::size(Length::Fixed(w), Length::Fixed(row_height));
        parts.undo = Some(add(&mut ui, toolbar, button("Undo", UNDO), fixed(80.0)));
        parts.redo = Some(add(&mut ui, toolbar, button("Redo", REDO), fixed(80.0)));
        parts.save = Some(add(&mut ui, toolbar, button("Save", SAVE), fixed(80.0)));
        parts.delete = Some(add(&mut ui, toolbar, button("Delete", DELETE), fixed(90.0)));
        parts.new_id = Some(add(
            &mut ui,
            toolbar,
            input("", "new node id"),
            fixed(220.0),
        ));
        parts.add = Some(add(&mut ui, toolbar, button("Add node", ADD), fixed(120.0)));
        let main = add(
            &mut ui,
            root,
            stack(StackDirection::Horizontal, 4.0),
            LayoutItem::fill(),
        );
        // Hierarchy.
        let rows = hierarchy(session.scene());
        self.rows = rows.iter().map(|r| r.id.clone()).collect();
        let selected_row = self
            .selected
            .as_ref()
            .and_then(|s| self.rows.iter().position(|r| r == s))
            .unwrap_or(0);
        parts.hierarchy = Some(add(
            &mut ui,
            main,
            Widget::List {
                items: rows.iter().map(|r| UiText::literal(r.label())).collect(),
                selected: selected_row,
                scroll: 0,
                action: None,
            },
            LayoutItem::size(Length::Percent(0.22), Length::Fill),
        ));
        // Viewport.
        parts.viewport = Some(add(
            &mut ui,
            main,
            Widget::Custom {
                kind: VIEWPORT_KIND,
                size: Vec2::new(64.0, 64.0),
                focusable: false,
            },
            LayoutItem::fill(),
        ));
        // Inspector.
        let inspector = add(
            &mut ui,
            main,
            stack(StackDirection::Vertical, 2.0),
            LayoutItem::size(Length::Percent(0.3), Length::Fill),
        );
        let field_row = LayoutItem::size(Length::Fill, Length::Fixed(row_height));
        if let Some(id) = self.selected.clone()
            && let Some(node) = session.scene().node(&id)
        {
            add(&mut ui, inspector, label(&format!("Node {id}")), field_row);
            parts.name = Some(add(
                &mut ui,
                inspector,
                input(&node.name, "name"),
                field_row,
            ));
            parts.parent = Some(add(
                &mut ui,
                inspector,
                input(node.parent.as_deref().unwrap_or(""), "parent id"),
                field_row,
            ));
            for component in inspect(session.scene(), &id).unwrap_or_default() {
                add(&mut ui, inspector, label(&component.name), field_row);
                for field in component.fields {
                    let row = add(
                        &mut ui,
                        inspector,
                        stack(StackDirection::Horizontal, 4.0),
                        field_row,
                    );
                    let short = field
                        .path
                        .split_once('.')
                        .map_or("value", |(_, rest)| rest)
                        .to_owned();
                    add(
                        &mut ui,
                        row,
                        label(&short),
                        LayoutItem::size(Length::Percent(0.4), Length::Fill),
                    );
                    let node = add(&mut ui, row, input(&field.text(), ""), LayoutItem::fill());
                    parts.fields.push((node, field));
                }
            }
            let components = session.schema().components();
            if !components.is_empty() {
                self.component_index = self.component_index.min(components.len() - 1);
                parts.component_choice = Some(add(
                    &mut ui,
                    inspector,
                    Widget::Select {
                        label: UiText::literal("Component"),
                        options: components.iter().map(UiText::literal).collect(),
                        selected: self.component_index,
                        action: None,
                    },
                    field_row,
                ));
                parts.add_component = Some(add(
                    &mut ui,
                    inspector,
                    button("Add component", ADD_COMPONENT),
                    field_row,
                ));
            }
        } else {
            add(&mut ui, inspector, label("No node selected"), field_row);
        }
        // Assets.
        if let Some(browser) = &self.browser {
            let entries = browser.entries();
            self.asset_index = self.asset_index.min(entries.len().saturating_sub(1));
            parts.assets = Some(add(
                &mut ui,
                inspector,
                Widget::List {
                    items: entries.iter().map(|e| UiText::literal(&e.path)).collect(),
                    selected: self.asset_index,
                    scroll: 0,
                    action: None,
                },
                LayoutItem::size(Length::Fill, Length::Fixed(160.0)),
            ));
            parts.use_asset = Some(add(
                &mut ui,
                inspector,
                button("Use asset", USE_ASSET),
                field_row,
            ));
        }
        parts.status = Some(add(
            &mut ui,
            root,
            label(&self.status),
            LayoutItem::size(Length::Fill, Length::Fixed(row_height)),
        ));
        self.ui = ui;
        self.parts = parts;
    }
}
