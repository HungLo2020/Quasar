//! The inspector: the components of the selected node with a field for each
//! value, the colour picker, and taking changes back.
use super::*;
use crate::assets::is_picture;
use crate::editor::prefabs::{component_of, overrides_of};
use quasar_ui::{ColorPicker, Icon, PointerButton};
use std::collections::BTreeSet;

/// The colour picker while it is open.
#[derive(Clone, Debug)]
pub(super) struct Picking {
    /// The field it changes.
    path: String,
    picker: ColorPicker,
    /// The swatch it belongs to, on screen.
    swatch: Rect,
    /// Whether a part of it is held.
    held: bool,
}

/// What the inspector is built with.
pub(super) struct Look<'a> {
    /// Components that are folded away.
    pub folded: &'a BTreeSet<String>,
    pub link_scale: Option<bool>,
    pub row: f32,
    pub width: f32,
}

/// The default of the field at `path` (`node:Mesh.color`), when the value it
/// has now is another.
fn changed_from(editor: &Editor, component: &str, full: &Value, path: &str) -> Option<Value> {
    let default = editor.schema().default_value(component)?;
    #[cfg(feature = "gui")]
    let default = match component {
        // The settings of its shader are what the shader has them as.
        "Material" => {
            let mut own = default.clone();
            own["shader"] = full["shader"].clone();
            let own = crate::tools::shaders::with_settings(editor, &own);
            own.map_or(default.clone(), |own| {
                let mut default = default;
                default["parameters"] = own["parameters"].clone();
                default
            })
        }
        _ => default,
    };
    let address = path.split('#').next()?;
    let field = address.split_once(':')?.1;
    let field = field.split_once('.').map_or("", |(_, field)| field);
    let default = choices::at(&default, field)?;
    (!choices::same(choices::at(full, field)?, default)).then(|| choices::tidy(default.clone()))
}

/// `command` as a change to a prefab instance, when it is for a node inside
/// one (`crate1/box`).
fn through_prefab(editor: &Editor, command: EditCommand) -> EditCommand {
    match command {
        EditCommand::SetField { address, value } => {
            let inside = address.split_once(':').and_then(|(id, path)| {
                let (instance, inner) = id.split_once('/')?;
                let there = editor.scene().node(id).is_none();
                there.then(|| (instance.to_owned(), format!("{inner}:{path}")))
            });
            match inside {
                Some((id, key)) => EditCommand::SetOverride {
                    id,
                    key,
                    value: Some(value),
                },
                None => EditCommand::SetField { address, value },
            }
        }
        other => other,
    }
}

/// `command` for every selected node that has the component, when several
/// nodes are selected. Of a few numbers only those that changed are written,
/// so moving nodes up leaves them where they are sideways.
///
/// Of several numbers only the one that `change` says goes to the others, and
/// dragging one adds as much to each.
fn for_selection(
    editor: &Editor,
    command: EditCommand,
    change: Option<(&PropertyRow, &PropertyChange)>,
) -> EditCommand {
    let EditCommand::SetField { address, value } = &command else {
        return command;
    };
    let Some((id, path)) = address.split_once(':') else {
        return command;
    };
    if editor.scene().node(id).is_none() {
        // It is inside a prefab.
        return through_prefab(editor, command);
    }
    let selection = &editor.state().selection;
    let nodes = xform::Finder::new(editor.scene(), selection.len());
    let others = selection.iter().filter(|o| *o != id);
    let (component, field) = path.split_once('.').unwrap_or((path, ""));
    let now = |id: &str| {
        let value = nodes.get(id)?.components.get(component)?;
        let full = choices::complete(editor.schema(), component, value);
        choices::at(&full, field).cloned()
    };
    let mut commands = Vec::new();
    for other in others {
        let node = nodes.get(other);
        if node.is_none_or(|n| !n.components.contains_key(component)) {
            continue;
        }
        let theirs = now(other).map(choices::tidy);
        let own = (change.zip(theirs)).and_then(|((row, change), theirs)| {
            // A rotation is written in other numbers than it is shown in.
            let numbers = field != "rotation";
            numbers.then(|| changed_numbers(row, change, value, &theirs))?
        });
        let value = own.unwrap_or_else(|| value.clone());
        commands.push(EditCommand::SetField {
            address: format!("{other}:{path}"),
            value,
        });
    }
    commands.insert(0, command.clone());
    // A picture on a plain sprite brings its size.
    if let (true, Some(image)) = (
        path == "Sprite.image",
        value.as_str().filter(|i| !i.is_empty()),
    ) {
        let ids = commands.iter().filter_map(|c| match c {
            EditCommand::SetField { address, .. } => address.split(':').next(),
            _ => None,
        });
        commands = ids.flat_map(|id| editor.show_picture(id, image)).collect();
    }
    match commands.len() {
        1 => command,
        _ => EditCommand::Batch { commands },
    }
}

/// What `change` makes of `theirs`, if that, and the `new` value of the node
/// it was made in, are as many numbers as it shows.
fn changed_numbers(
    row: &PropertyRow,
    change: &PropertyChange,
    new: &Value,
    theirs: &Value,
) -> Option<Value> {
    let numbers = |value: &Value| -> Option<Vec<f64>> {
        match value {
            Value::Array(all) => all.iter().map(Value::as_f64).collect(),
            _ => Some(vec![value.as_f64()?]),
        }
    };
    let before = numbers(theirs)?;
    if new.is_array() != theirs.is_array() || numbers(new)?.len() != before.len() {
        return None;
    }
    let whole = |v: &Value| v.is_i64() || v.is_u64();
    let ints = theirs
        .as_array()
        .map_or(whole(theirs), |all| all.iter().all(whole));
    let json = |v: f64| {
        if ints {
            json!(v.round() as i64)
        } else {
            json!(v)
        }
    };
    match &change.value {
        PropertyValue::Number { speed, integer, .. } => {
            let (value, speed, integer) = (before[0], *speed, *integer);
            let before = PropertyValue::Number {
                value,
                speed,
                integer,
            };
            match row.changed(change, &before) {
                PropertyValue::Number { value, .. } => Some(json(value)),
                _ => None,
            }
        }
        PropertyValue::Numbers { speed, color, .. } => {
            let before = PropertyValue::Numbers {
                values: before,
                speed: *speed,
                color: *color,
            };
            match row.changed(change, &before) {
                PropertyValue::Numbers { values, .. } => {
                    Some(values.into_iter().map(json).collect())
                }
                _ => None,
            }
        }
        _ => None,
    }
}

/// Marks what the other selected nodes have another value for. `value` is the
/// component with all its fields.
fn mark_mixed(editor: &Editor, id: &str, component: &str, value: &Value, rows: &mut [PropertyRow]) {
    let selection = &editor.state().selection;
    if selection.len() < 2 {
        return;
    }
    let nodes = xform::Finder::new(editor.scene(), selection.len());
    let own = nodes
        .get(id)
        .and_then(|node| node.components.get(component));
    // Most of them are often alike.
    let mut others: Vec<&Value> = Vec::new();
    for other in selection.iter().filter(|other| *other != id) {
        let theirs = nodes
            .get(other)
            .and_then(|node| node.components.get(component));
        if let Some(theirs) = theirs
            && Some(theirs) != own
            && others.last() != Some(&theirs)
        {
            others.push(theirs);
        }
    }
    for theirs in others {
        let theirs = choices::complete(editor.schema(), component, theirs);
        for row in rows.iter_mut() {
            let address = row.path.split('#').next().unwrap_or_default();
            let field = address.split_once(':').map_or("", |(_, field)| field);
            let field = field.split_once('.').map_or("", |(_, field)| field);
            let (Some(own), Some(theirs)) =
                (choices::at(value, field), choices::at(&theirs, field))
            else {
                row.mixed = vec![true; row.mixed.len().max(1)];
                continue;
            };
            let numbers = match (&row.value, own, theirs) {
                (
                    PropertyValue::Numbers { values, .. },
                    Value::Array(own),
                    Value::Array(theirs),
                ) if own.len() == values.len() && theirs.len() == values.len() => {
                    Some((own, theirs))
                }
                _ => None,
            };
            if let Some((own, theirs)) = numbers {
                row.mixed.resize(own.len(), false);
                for ((own, theirs), mixed) in own.iter().zip(theirs).zip(&mut row.mixed) {
                    *mixed |= !choices::same(own, theirs);
                }
                continue;
            }
            let same = match &row.value {
                PropertyValue::Choice { options, .. } => {
                    let option = |value| choices::selected(options, value).map(|(at, _)| at);
                    option(own) == option(theirs)
                }
                // A heading: what is under it says what differs.
                PropertyValue::ReadOnly(text) if text.is_empty() => true,
                _ => choices::same(own, theirs),
            };
            let count = match &row.value {
                PropertyValue::Numbers { values, .. } => values.len(),
                _ => 1,
            };
            row.mixed.resize(count, false);
            row.mixed.iter_mut().for_each(|mixed| *mixed |= !same);
        }
    }
}

/// The edit that `change` of an inspector field is, for every selected node.
fn property_edit(
    editor: &Editor,
    row: &PropertyRow,
    change: &PropertyChange,
) -> Option<EditCommand> {
    let mut command = property_command(editor, &change.path, &change.value)?;
    if let EditCommand::SetField { value, .. } = &mut command {
        *value = choices::tidy(value.take());
    }
    Some(for_selection(editor, command, Some((row, change))))
}

/// The edit that puts the file at `path` in the inspector field `row`.
pub(super) fn file_edit(editor: &Editor, row: &PropertyRow, path: &str) -> Option<EditCommand> {
    let (address, value) = asset_edit(editor, &row.path, &row.value, path)?;
    let command = EditCommand::SetField { address, value };
    Some(for_selection(editor, command, None))
}

impl Workbench {
    /// Shows a changed value, or writes it when it is the last one.
    pub(super) fn change_property(&mut self, editor: &mut Editor, change: &PropertyChange) {
        let (path, value, last) = (change.path.as_str(), &change.value, change.commit);
        // A field of a plugin's panel asks for its action.
        if let Some((request, key)) = self.parts.fields.get(path) {
            let Some(request) = field_request(request, key, value) else {
                return;
            };
            if last {
                self.perform(editor, request);
            } else if let Err(e) = editor.try_out(Some(&request)) {
                self.status = e;
            }
            self.generation += 1;
            return;
        }
        // What is dragged is counted from where it began.
        if editor.session().is_trying() {
            let _ = editor.session_mut().try_out(None);
        }
        let rows = self.parts.grids.iter().flat_map(PropertyGrid::rows);
        let row = rows.into_iter().find(|row| row.path == path).cloned();
        let row = row.unwrap_or_else(|| PropertyRow::new(path, "", value.clone()));
        let Some(command) = property_edit(editor, &row, change) else {
            return;
        };
        if last {
            self.perform_action(editor, EditorAction::Edit(command));
        } else if let Err(e) = editor.try_edit(command) {
            self.status = e;
            self.generation += 1;
        }
    }

    /// Handles what happens to the inspector's fields and the colour picker.
    /// Returns whether `event` was theirs.
    pub(super) fn inspector_event(&mut self, editor: &mut Editor, event: &UiEvent) -> bool {
        if let Some(picking) = &mut self.picking
            && let Some(result) = picking.picker.handle(&self.ui, event)
        {
            match result {
                Ok(last) => {
                    picking.held = !last;
                    let color = picking.picker.color().into_iter();
                    let value = PropertyValue::Numbers {
                        values: color.map(|v| (f64::from(v) * 1e4).round() / 1e4).collect(),
                        speed: 0.0,
                        color: true,
                    };
                    let path = picking.path.clone();
                    self.change_property(editor, &PropertyChange::new(path, value, last));
                }
                Err(e) => self.status = e,
            }
            self.generation += 1;
            return true;
        }
        if let UiEvent::PointerReleased {
            id,
            button,
            inside: true,
            position,
            ..
        } = event
            && let Some((_, component)) = self.parts.heads.iter().find(|(head, _)| head == id)
        {
            let component = component.clone();
            if *button == PointerButton::Secondary {
                if component.contains([OPENED, ':']) {
                    return true;
                }
                let origin = self.node_rect(*id).unwrap_or(self.rect);
                let at = Vec2::new(origin.x + position.x, origin.y + position.y);
                self.open_component_menu(editor, &component, at);
            } else if !self.folded.remove(&component) {
                self.folded.insert(component);
            }
            self.generation += 1;
            return true;
        }
        let asked = self.parts.grids.iter().find_map(|g| {
            let (row, ask) = g.asked(event)?;
            Some((row.clone(), ask, g.button_node(&row.path, ask)?))
        });
        if let Some((row, ask, button)) = asked {
            let rect = self.node_rect(button).unwrap_or(self.rect);
            match ask {
                PropertyAsk::Color => self.open_picker(&row, rect),
                PropertyAsk::File => self.open_files(editor, &row),
                PropertyAsk::Reset => self.reset_property(editor, &row.path),
                PropertyAsk::Link => {
                    self.link_scale = Some(row.linked != Some(true));
                    self.generation += 1;
                }
            }
            return true;
        }
        for i in 0..self.parts.grids.len() {
            if let Some(change) = self.parts.grids[i].handle(event) {
                match change {
                    Ok(change) => self.change_property(editor, &change),
                    Err(e) => {
                        self.status = e;
                        self.generation += 1;
                    }
                }
                return true;
            }
        }
        false
    }

    /// Takes a value back that was only shown, once nothing is held. A
    /// written one has replaced it already.
    pub(super) fn settle_property(&mut self, editor: &mut Editor) {
        let held = self.picking.as_ref().is_some_and(|p| p.held)
            || matches!(self.drag, Some(Drag::Keys(_) | Drag::Blocks(_)))
            || self.parts.grids.iter().any(PropertyGrid::is_dragging);
        if !held && editor.session().is_trying() {
            let _ = editor.session_mut().try_out(None);
        }
        if !held && editor.documents().is_trying() {
            let _ = editor.try_out(None);
            self.generation += 1;
        }
    }

    /// Puts the field at `path` back to its default.
    fn reset_property(&mut self, editor: &mut Editor, path: &str) {
        let address = path.split('#').next().unwrap_or(path).to_owned();
        if let Some((id, field)) = address.split_once(':') {
            let clear = overrides_of(editor, id, field).into_iter();
            let clear = clear.map(|key| EditCommand::SetOverride {
                id: id.split('/').next().unwrap_or(id).to_owned(),
                key,
                value: None,
            });
            let clear: Vec<_> = clear.collect();
            if !clear.is_empty() {
                self.perform_edits(editor, clear);
                return;
            }
        }
        let default = (|| {
            let (id, field) = address.split_once(':')?;
            let component = field.split('.').next()?;
            let value = &component_of(editor, id, component)?;
            let full = choices::complete(editor.schema(), component, value);
            changed_from(editor, component, &full, path)
        })();
        if let Some(value) = default {
            let command = EditCommand::SetField { address, value };
            let command = for_selection(editor, command, None);
            self.perform_action(editor, EditorAction::Edit(command));
        }
    }

    /// The right-click menu of a component.
    fn open_component_menu(&mut self, editor: &Editor, component: &str, at: Vec2) {
        let Some(id) = editor.state().primary() else {
            return;
        };
        let set = |component: &str, value: Value| {
            act_text(EditorAction::Edit(EditCommand::SetComponent {
                id: id.to_owned(),
                component: component.to_owned(),
                value: choices::tidy(value),
            }))
        };
        let default = editor.schema().default_value(component);
        let mut items = vec![
            MenuItem::new("Copy", format!("ui:copy_component:{component}")).icon("copy"),
            match self.copied_component() {
                Some((name, value)) => {
                    MenuItem::new(format!("Paste {name}"), set(&name, value)).icon("paste")
                }
                None => MenuItem::new("Paste", "").icon("paste").enabled(false),
            },
        ];
        items.push(match default {
            Some(value) => MenuItem::new("Reset", set(component, value)).icon("undo"),
            None => MenuItem::new("Reset", "").icon("undo").enabled(false),
        });
        items.push(
            MenuItem::new(
                format!("Remove {component}"),
                format!("ui:remove_component:{component}"),
            )
            .icon("delete")
            .separated(),
        );
        self.open_menu_near(items, Rect::new(at.x, at.y, 0.0, 0.0));
    }

    /// Copies a component of the selected node, as text.
    pub(super) fn copy_component(&mut self, editor: &Editor, component: &str) {
        let node = editor
            .state()
            .primary()
            .and_then(|id| editor.scene().node(id));
        let Some(value) = node.and_then(|n| n.components.get(component)) else {
            return;
        };
        let text = json!({ "component": component, "value": value });
        self.code
            .clipboard_set(serde_json::to_string_pretty(&text).unwrap_or_default());
        self.status = format!("Copied {component}");
        self.generation += 1;
    }

    fn copied_component(&mut self) -> Option<(String, Value)> {
        let mut copied: Value = serde_json::from_str(&self.code.clipboard_get()?).ok()?;
        let name = copied["component"].as_str()?.to_owned();
        Some((name, copied.get_mut("value")?.take()))
    }

    fn open_picker(&mut self, row: &PropertyRow, swatch: Rect) {
        let PropertyValue::Numbers { values, .. } = &row.value else {
            return;
        };
        let color: Vec<f32> = values.iter().map(|v| *v as f32).collect();
        self.picking = Some(Picking {
            path: row.path.clone(),
            picker: ColorPicker::new(&color),
            swatch,
            held: false,
        });
        self.popup_in = self.current_float;
        self.generation += 1;
    }

    /// Whether the colour picker is open.
    pub fn picker_open(&self) -> bool {
        self.picking.is_some()
    }

    /// Closes the popups of the inspector and the Add list at a press
    /// outside them.
    pub(super) fn close_popups(&mut self, input: &UiInput) {
        let pressed = input.primary_pressed || input.secondary.pressed || input.middle.pressed;
        let (Some(at), true) = (input.pointer, pressed) else {
            return;
        };
        if self.picking.is_none() && self.adding.is_none() {
            return;
        }
        // It may be in another window.
        let popup = self.parts.popup.and_then(|id| self.node_rect(id));
        if popup.is_none_or(|rect| !rect.contains(at)) {
            self.picking = None;
            self.adding = None;
            self.generation += 1;
        }
    }
}

/// Builds the open colour picker by its swatch. Returns its panel.
pub(super) fn build_picker(
    ui: &mut Ui,
    grids: &[PropertyGrid],
    picking: &mut Picking,
    rect: Rect,
    row: f32,
) -> Option<NodeId> {
    const WIDTH: f32 = 220.0;
    const PAD: f32 = 8.0;
    // The field may have changed otherwise, or be gone.
    let field = (grids.iter()).find_map(|g| g.rows().find(|r| r.path == picking.path))?;
    let PropertyValue::Numbers { values, .. } = &field.value else {
        return None;
    };
    if !picking.held {
        let color: Vec<f32> = values.iter().map(|v| *v as f32).collect();
        picking.picker.set(&color);
    }
    let scale = ui.scale().max(1e-3);
    let height = picking.picker.height(WIDTH, row) + PAD * 2.0;
    let (across, down) = (rect.width / scale, rect.height / scale);
    let x = (picking.swatch.x - rect.x) / scale;
    let below = (picking.swatch.bottom() - rect.y) / scale + 4.0;
    let above = (picking.swatch.y - rect.y) / scale - height - 4.0;
    let panel = ui.add_root(
        vstack(0.0, Edges::all(PAD)),
        LayoutItem {
            width: Length::Fixed(WIDTH + PAD * 2.0),
            height: Length::Fixed(height),
            offset: Vec2::new(
                x.min(across - WIDTH - PAD * 3.0).max(0.0),
                if below + height <= down {
                    below
                } else {
                    above.max(0.0)
                },
            ),
            ..LayoutItem::auto()
        },
        Layer::Overlay,
        false,
    );
    let _ = ui.set_style(panel, Some(popup_style(ui.theme())));
    let _ = ui.set_pointer_events(panel, true);
    picking.picker.build(ui, panel, WIDTH, row).ok()?;
    Some(panel)
}

/// The looks of a small panel over the others.
pub(super) fn popup_style(theme: &Theme) -> NodeStyle {
    NodeStyle::filled(theme.panel_alt)
        .with_border(1.0, theme.accent)
        .with_radius(4.0)
}

/// The components of a node, the one that places it first.
fn in_order(components: &BTreeMap<String, Value>) -> Vec<(&String, &Value)> {
    let mut all: Vec<_> = components.iter().collect();
    all.sort_by_key(|(name, _)| *name != xform::TRANSFORM);
    all
}

pub(super) fn build_inspector(
    ui: &mut Ui,
    content: NodeId,
    editor: &Editor,
    parts: &mut Parts,
    cmd: &mut dyn FnMut(&mut Parts, Command) -> ActionId,
    look: &Look<'_>,
) {
    let (row, width) = (look.row, look.width);
    let line = LayoutItem::size(Length::Fill, Length::Fixed(row));
    let state = editor.state();
    let Some(id) = state.primary().map(str::to_owned) else {
        let hint = "Select a node to inspect it.";
        add(ui, content, label(hint, TextStyle::Dim), line);
        return;
    };
    let Some(node) = editor.scene().node(&id) else {
        return;
    };
    // In play mode the inspector shows the play world's values.
    let live = editor.live_scene().and_then(|s| s.node(&id));
    let components = live.map_or(&node.components, |n| &n.components);
    let title = add(ui, content, label(&id, TextStyle::Heading), line);
    let icon = Icon::new(crate::marks::icon(node)).sized(16.0);
    let _ = ui.set_icon(title, Some(icon));
    let mut note = |text: &str| {
        add(ui, content, label(text, TextStyle::Small), line);
    };
    if state.selection.len() > 1 {
        let others = state.selection.len() - 1;
        let s = if others == 1 { "" } else { "s" };
        note(&format!("and {others} more node{s}: changes go to all"));
    }
    if live.is_some() {
        note("Live values from the play world (stop to edit)");
    }
    if let Some(instance) = &node.instance {
        build_prefab(ui, content, instance, parts, cmd, row);
    }
    let label_width = (width * 0.32).clamp(64.0, 130.0);
    let name_row = add(ui, content, hstack(4.0, Edges::ZERO), line);
    add(
        ui,
        name_row,
        label("Name", TextStyle::Small),
        fixed(label_width, row).with_align(quasar_ui::Align::Center),
    );
    parts.name = Some(add(
        ui,
        name_row,
        text_input(&node.name, "display name"),
        LayoutItem::fill(),
    ));
    let mut fields = Fields {
        ui,
        content,
        editor,
        parts,
        cmd,
        look,
        live: live.is_some(),
        label_width,
    };
    for (component, value) in in_order(components) {
        fields.component(&id, component, value);
    }
    if !editor.schema().components().is_empty() {
        add(ui, content, Widget::Spacer, fixed(1.0, 6.0));
        let a = cmd(parts, Command::AddComponent);
        let b = add(ui, content, button("Add component", a), line);
        let _ = ui.set_icon(b, Some(Icon::new("add").sized(14.0)));
        accent_button(ui, b);
        parts.named.push(("button:Add component".into(), b));
    }
    if live.is_none() && node.instance.is_some() {
        add(ui, content, Widget::Spacer, fixed(1.0, 6.0));
        let text = label("In this prefab", TextStyle::Small);
        add(ui, content, text, line);
        let mut fields = Fields {
            ui,
            content,
            editor,
            parts,
            cmd,
            look,
            live: false,
            label_width,
        };
        fields.prefab(&id);
    }
}

/// Builds the fields of components.
struct Fields<'a> {
    ui: &'a mut Ui,
    content: NodeId,
    editor: &'a Editor,
    parts: &'a mut Parts,
    cmd: &'a mut dyn FnMut(&mut Parts, Command) -> ActionId,
    look: &'a Look<'a>,
    /// Whether these are the values of a game that is played.
    live: bool,
    label_width: f32,
}

impl Fields<'_> {
    fn component(&mut self, id: &str, component: &str, value: &Value) {
        let (editor, row) = (self.editor, self.look.row);
        add(self.ui, self.content, Widget::Spacer, fixed(1.0, 2.0));
        let inside = editor.scene().node(id).is_none();
        let head = Head {
            key: if inside {
                format!("{id}:{component}")
            } else {
                component.to_owned()
            },
            title: component,
            icon: crate::marks::icon(&quasar_scene::Node {
                components: [(component.to_owned(), json!({}))].into(),
                ..Default::default()
            }),
            depth: usize::from(inside),
            removable: !inside,
        };
        let folded = self.look.folded.contains(&head.key);
        build_head(
            self.ui,
            self.content,
            &head,
            folded,
            self.parts,
            self.cmd,
            row,
        );
        if folded {
            return;
        }
        // Fields the scene file leaves out still show, with the defaults the
        // game will use (editing one writes it to the file).
        let filled;
        let value = match editor.schema().default_value(component) {
            Some(default) if !self.live => {
                filled = if editor.schema().normalize(component, value).is_some() {
                    choices::complete(editor.schema(), component, value)
                } else {
                    choices::with_defaults(default, value)
                };
                &filled
            }
            _ => value,
        };
        // What a clip shows in the viewport, shows here.
        let posed;
        let shown = editor.posed().get(id);
        let value = match shown.filter(|_| !self.live && component != "Animation") {
            Some(shown) => {
                posed = crate::posed::with_posed(Some(shown), component, value);
                &posed
            }
            None => value,
        };
        #[cfg(feature = "gui")]
        let whole;
        #[cfg(feature = "gui")]
        let value = match crate::tools::shaders::with_settings(editor, value) {
            Some(all) if component == "Material" => {
                whole = all;
                &whole
            }
            _ => value,
        };
        let mut rows = property_rows(editor.schema(), id, component, value);
        if ["Animation", "AnimationLayers", "Animator"].contains(&component) {
            clip_choices(editor, id, &mut rows);
        }
        #[cfg(feature = "terrain")]
        if component == "Terrain" {
            generator_choices(editor, id, &mut rows);
        }
        if ["MovesBone", "OnBone", "Ragdoll", "RootMotion"].contains(&component) {
            bone_choices(editor, id, &mut rows);
        }
        if component == "Material" && !value["file"].as_str().unwrap_or_default().is_empty() {
            // The others don't count: the file says it all.
            rows.retain(|row| row.path.ends_with(":Material.file"));
        }
        for row in &mut rows {
            if component == xform::TRANSFORM && row.path.ends_with(".scale") {
                let node = editor.scene().node(id);
                let whole = node.is_some_and(|n| {
                    let mesh = n.components.get("Mesh");
                    n.instance.is_some() || mesh.is_some_and(|m| m["shape"].get("model").is_some())
                });
                row.linked = Some(self.look.link_scale.unwrap_or(whole));
            }
            row.modified = if inside {
                let address = row.path.split('#').next().unwrap_or_default();
                let field = address.split_once(':').map_or("", |(_, field)| field);
                !overrides_of(editor, id, field).is_empty()
            } else {
                !self.live && changed_from(editor, component, value, &row.path).is_some()
            };
        }
        if !inside && !self.live {
            mark_mixed(editor, id, component, value, &mut rows);
        }
        if let Ok(grid) = PropertyGrid::build(self.ui, self.content, rows, self.label_width, row) {
            self.parts.grids.push(grid);
        }
        if inside {
            return;
        }
        for (name, build) in &editor.plugins().inspectors {
            if name == component {
                let items = build(editor, id, value);
                plugin_items(self.ui, self.content, &items, self.parts, self.cmd, row);
            }
        }
    }

    /// The nodes inside the prefab that `id` is, each folded until it is
    /// opened.
    fn prefab(&mut self, id: &str) {
        for node in self.editor.inside_prefab(id).iter().take(INSIDE) {
            let head = Head {
                key: format!("{OPENED}{}", node.path),
                title: node.path.split_once('/').map_or("", |(_, inner)| inner),
                icon: crate::marks::icon(&quasar_scene::Node {
                    components: node.components.clone(),
                    ..Default::default()
                }),
                depth: 0,
                removable: false,
            };
            let opened = self.look.folded.contains(&head.key);
            add(self.ui, self.content, Widget::Spacer, fixed(1.0, 2.0));
            build_head(
                self.ui,
                self.content,
                &head,
                !opened,
                self.parts,
                self.cmd,
                self.look.row,
            );
            if opened {
                for (component, value) in in_order(&node.components) {
                    self.component(&node.path, component, value);
                }
            }
        }
    }
}

/// How many nodes of a prefab the inspector lists at most.
const INSIDE: usize = 64;
/// Starts the key of a band that is folded until it is clicked.
const OPENED: char = '+';

/// What a node that is a prefab can do.
fn build_prefab(
    ui: &mut Ui,
    content: NodeId,
    instance: &quasar_scene::Instance,
    parts: &mut Parts,
    cmd: &mut dyn FnMut(&mut Parts, Command) -> ActionId,
    row: f32,
) {
    let line = LayoutItem::size(Length::Fill, Length::Fixed(row));
    let changes = instance.overrides.len();
    let text = match changes {
        0 => format!("Prefab {}", instance.scene),
        1 => format!("Prefab {}, 1 change", instance.scene),
        n => format!("Prefab {}, {n} changes", instance.scene),
    };
    add(ui, content, label(&text, TextStyle::Small), line);
    let band = add(ui, content, hstack(4.0, Edges::ZERO), line);
    let open = EditorAction::PrefabOpen {
        id: None,
        path: None,
    };
    let buttons = [
        ("Open", open, "Change the prefab, for all that use it"),
        (
            "Unpack",
            EditorAction::PrefabUnpack { ids: None },
            "Make ordinary nodes of it",
        ),
        (
            "Apply",
            EditorAction::PrefabApply { id: None },
            "Write the changes made here into the prefab, for all that use it",
        ),
    ];
    for (name, action, tip) in buttons {
        let a = cmd(parts, Command::Act(action.into()));
        let b = add(ui, band, button(name, a), LayoutItem::fill());
        let _ = ui.set_tooltip(b, Some(quasar_ui::Tooltip::text(tip)));
        if name == "Apply" && changes == 0 {
            let _ = ui.set_enabled(b, false);
        }
        parts.named.push((format!("button:prefab {name}"), b));
    }
}

/// The band above some fields.
struct Head<'a> {
    /// What [`Look::folded`] knows it by.
    key: String,
    title: &'a str,
    icon: &'static str,
    depth: usize,
    removable: bool,
}

/// The band above a component's fields: a click folds them away, and a
/// right click opens its menu.
fn build_head(
    ui: &mut Ui,
    content: NodeId,
    of: &Head<'_>,
    folded: bool,
    parts: &mut Parts,
    cmd: &mut dyn FnMut(&mut Parts, Command) -> ActionId,
    row: f32,
) {
    let line = LayoutItem::size(Length::Fill, Length::Fixed(row));
    let theme = ui.theme().clone();
    let band = add(ui, content, hstack(0.0, Edges::ZERO), line);
    let style = NodeStyle::filled(theme.panel_alt).with_radius(4.0);
    let _ = ui.set_style(band, Some(style));
    let head = add(
        ui,
        band,
        hstack(4.0, Edges::new(4.0 + 10.0 * of.depth as f32, 0.0, 2.0, 0.0)),
        LayoutItem::fill(),
    );
    let _ = ui.set_style(head, Some(NodeStyle::transparent()));
    let _ = ui.set_pointer_events(head, true);
    let _ = ui.set_key(head, Some(format!("head:{}", of.key)));
    if let Some(about) = crate::about::about(of.title) {
        let tip = quasar_ui::Tooltip::text(format!("{}: {about}", of.title));
        let _ = ui.set_tooltip(head, Some(tip));
    }
    let middle = quasar_ui::Align::Center;
    let arrow = if folded {
        "chevron-right"
    } else {
        "chevron-down"
    };
    let looks = [(arrow, 14.0, theme.dim_text), (of.icon, 14.0, theme.accent)];
    for (name, size, color) in looks {
        let icon = Icon::new(name).sized(size).tinted(color);
        let place = fixed(size + 2.0, row - 4.0).with_align(middle);
        let node = add(ui, head, label("", TextStyle::Body), place);
        let _ = ui.set_icon(node, Some(icon));
    }
    let text = label(of.title, TextStyle::Body);
    add(ui, head, text, LayoutItem::fill().with_align(middle));
    if of.removable {
        let a = cmd(parts, Command::RemoveComponent(of.title.to_owned()));
        let place = fixed(24.0, row - 4.0).with_align(middle);
        let b = add(ui, band, button("", a), place);
        let _ = ui.set_icon(b, Some(Icon::new("close").sized(12.0)));
        flat_button(ui, b);
        let tip = quasar_ui::Tooltip::text(format!("Remove {}", of.title));
        let _ = ui.set_tooltip(b, Some(tip));
        parts.named.push((format!("button:remove {}", of.title), b));
    }
    parts.named.push((format!("head:{}", of.key), head));
    parts.heads.push((head, of.key.clone()));
}

/// Where a component declares its fields, for showing them in that order.
struct Order(BTreeMap<String, usize>);

impl Order {
    fn new(paths: Vec<String>) -> Self {
        Self(paths.into_iter().zip(0..).collect())
    }

    /// The fields of the object at `path`; those it doesn't know come last.
    fn of<'v>(
        &self,
        fields: &'v serde_json::Map<String, Value>,
        path: &str,
    ) -> Vec<(&'v String, &'v Value)> {
        let dot = if path.is_empty() { "" } else { "." };
        let place = |name: &str| self.0.get(&format!("{path}{dot}{name}")).copied();
        let mut fields: Vec<_> = fields.iter().collect();
        fields.sort_by_key(|(name, _)| place(name).unwrap_or(usize::MAX));
        fields
    }
}

/// `shadow_distance` as people write it: "Shadow distance".
fn words(name: &str) -> String {
    let text = name.replace('_', " ");
    let mut letters = text.chars();
    match letters.next() {
        Some(first) => first.to_uppercase().chain(letters).collect(),
        None => text,
    }
}

/// Whether `component` is one of Quasar's: what its fields mean is known. A
/// game's own may use the same words for something else.
fn is_ours(component: &str) -> bool {
    crate::about::about(component).is_some()
}

/// Whether three or four numbers called `name` are a colour.
fn is_color(component: &str, name: &str) -> bool {
    const OURS: &[&str] = &[
        "ambient", "daylight", "deep", "emissive", "haze", "horizon", "top",
    ];
    name.contains("color")
        || name.contains("colour")
        || name == "tint"
        || (OURS.contains(&name) && is_ours(component))
}

/// Whether the text at `field` (`Mesh.shape.model`) names a file.
fn takes_file(component: &str, field: &str, value: &PropertyValue) -> bool {
    let PropertyValue::Text(text) = value else {
        return matches!(value, PropertyValue::Asset(_));
    };
    let name = field.rsplit('.').next().unwrap_or(field);
    if field.starts_with("Material.parameters.") {
        // A shader's settings that are text are its pictures.
        return true;
    }
    let known = match name {
        // A label's, and what else is written out.
        "text" | "title" | "name" | "action" | "hint" | "tip" => false,
        "file" | "font" | "image" | "material" | "model" | "picture" | "texture" => true,
        "grounds" | "heights" | "map" | "plants" | "rules" | "scene" | "shader" | "thunder" => {
            is_ours(component)
        }
        "sound" => component != "Sound",
        _ => name.ends_with("_map") || name.ends_with("_texture"),
    };
    let extension = text.rsplit_once('.').map(|(_, end)| end);
    let written = extension.is_some_and(|e| {
        (2..=5).contains(&e.len()) && e.bytes().all(|b| b.is_ascii_alphanumeric())
    });
    known || (written && !text.contains(' ') && !matches!(name, "text" | "title" | "hint" | "tip"))
}

/// Whether the field `address` can show what a camera draws.
pub(super) fn takes_camera(address: &str) -> bool {
    let field = address.split(':').next_back().unwrap_or(address);
    let component = field.split('.').next().unwrap_or(field);
    let name = field.rsplit('.').next().unwrap_or(field);
    is_ours(component) && matches!(name, "texture" | "image" | "glow_map")
}

/// Whether the file at `path` is one for the field `address`.
pub(super) fn file_fits(address: &str, path: &str) -> bool {
    let field = address.split(':').next_back().unwrap_or(address);
    let component = field.split('.').next().unwrap_or(field);
    let name = field.rsplit('.').next().unwrap_or(field);
    // A plugin's panel names the field alone.
    let known = component == name || is_ours(component);
    let low = path.to_ascii_lowercase();
    let ends = |ends: &[&str]| ends.iter().any(|end| low.ends_with(end));
    let sound = || ends(&[".ogg", ".wav", ".mp3", ".flac"]);
    match name {
        _ if field.contains("parameters.") && known => is_picture(path),
        "shader" if known => ends(&[".wgsl", ".shader.json"]),
        // Only a component's may be a sheet.
        "image" => is_picture(path) || (component != name && low.ends_with(crate::assets::SHEET)),
        "texture" | "picture" => is_picture(path),
        "model" => crate::assets::is_model(path),
        "font" => ends(&[".ttf", ".otf", ".fnt"]),
        "sound" => sound(),
        "material" => ends(&[".material.json"]),
        "file" => match component {
            "Sound" => sound(),
            "Particles" => ends(&[".particles.json"]),
            "PropertyClips" => ends(&[crate::assets::CLIPS]),
            "BehaviourTree" => ends(&[".tree.json"]),
            "Material" => ends(&[".material.json"]),
            _ => !is_picture(path) && !sound(),
        },
        "thunder" if known => sound(),
        "scene" if known => ends(&[".scene.json"]),
        "map" if known => ends(&[".tmj", ".tilemap.json"]),
        "heights" if known => is_picture(path) || ends(&[".json"]),
        "grounds" | "plants" | "rules" if known => ends(&[".json"]),
        _ if name.ends_with("_map") || name.ends_with("_texture") => is_picture(path),
        _ => true,
    }
}

/// Inspector rows for a component value. Paths are field addresses
/// (`node:Component.field`); `Transform.rotation` shows as Euler degrees
/// under the path `node:Transform.rotation#euler`.
///
/// A field with a fixed set of options (an enum) shows as a dropdown, and
/// an option's data (`Mesh.shape`'s model file) as a row under it. A list
/// of names shows as text with commas under the path `...#list`, and a few
/// switches as a row each.
pub fn property_rows(
    schema: &dyn crate::Schema,
    node: &str,
    component: &str,
    value: &Value,
) -> Vec<PropertyRow> {
    /// The options of the field at a path inside the component.
    type Options<'a> = &'a dyn Fn(&str) -> Vec<String>;
    struct Fields<'a> {
        options: Options<'a>,
        /// Whether the field at a path takes a list of names.
        names: &'a dyn Fn(&str) -> bool,
        /// Whether it takes a list of things with fields that all can be left
        /// out.
        things: &'a dyn Fn(&str) -> bool,
        order: Order,
        component: &'a str,
    }
    fn walk(
        fields: &Fields<'_>,
        path: String,
        key: &str,
        value: &Value,
        depth: usize,
        out: &mut Vec<PropertyRow>,
    ) {
        let label = words(key);
        let field = path.split_once(':').map_or("", |(_, p)| p);
        let field = field.split_once('.').map_or("", |(_, p)| p);
        if value.is_string() || matches!(value, Value::Object(o) if o.len() == 1) {
            let options_here = (fields.options)(field);
            if let Some((selected, data)) = choices::selected(&options_here, value) {
                let name = options_here[selected].clone();
                let mut r = PropertyRow::new(
                    path.clone(),
                    label,
                    PropertyValue::Choice {
                        options: options_here,
                        selected,
                    },
                );
                r.depth = depth;
                out.push(r);
                if let Some(data) = data {
                    walk(
                        fields,
                        format!("{path}.{name}"),
                        &name,
                        data,
                        depth + 1,
                        out,
                    );
                }
                return;
            }
        }
        // Part of a picture, unlike the size of a box.
        let rect = key == "area" && value.as_array().is_some_and(|a| a.len() == 4);
        let mut push = |v: PropertyValue| {
            let mut r = PropertyRow::new(path.clone(), label.clone(), v);
            r.depth = depth;
            r.letters = rect.then(|| "xywh".to_owned());
            out.push(r);
        };
        match value {
            Value::Number(n) => {
                let integer = n.is_i64() || n.is_u64();
                let value = n.as_f64().unwrap_or(0.0);
                push(PropertyValue::Number {
                    value,
                    speed: match value.abs() {
                        _ if integer => 1.0,
                        // Often a share of something, from 0 to 1.
                        v if v <= 1.0 => 0.01,
                        v => (v * 0.01).max(0.05),
                    },
                    integer,
                });
            }
            Value::Bool(b) => push(PropertyValue::Bool(*b)),
            Value::String(s) => push(PropertyValue::Text(s.clone())),
            Value::Object(o) if o.len() == 1 && o.get("$asset").is_some_and(Value::is_string) => {
                push(PropertyValue::Asset(
                    o["$asset"].as_str().unwrap_or_default().to_owned(),
                ));
            }
            Value::Array(a) if (1..=4).contains(&a.len()) && a.iter().all(Value::is_number) => {
                push(PropertyValue::Numbers {
                    values: a.iter().map(|v| v.as_f64().unwrap_or(0.0)).collect(),
                    speed: 0.05,
                    color: a.len() > 2 && is_color(fields.component, key),
                });
            }
            Value::Array(a) if (1..=4).contains(&a.len()) && a.iter().all(Value::is_boolean) => {
                push(PropertyValue::ReadOnly(String::new()));
                for (i, on) in a.iter().enumerate() {
                    let mut r = PropertyRow::new(
                        format!("{path}.{i}"),
                        ["x", "y", "z", "w"][i],
                        PropertyValue::Bool(on.as_bool() == Some(true)),
                    );
                    r.depth = depth + 1;
                    out.push(r);
                }
            }
            Value::Array(a) if a.iter().all(Value::is_string) && (fields.names)(field) => {
                let list: Vec<&str> = a.iter().filter_map(Value::as_str).collect();
                let mut r = PropertyRow::new(
                    format!("{path}#list"),
                    label,
                    PropertyValue::Text(list.join(", ")),
                );
                r.depth = depth;
                out.push(r);
            }
            // A list of things with fields: how many, and then each.
            Value::Array(a) if is_list(a) || a.is_empty() && (fields.things)(field) => {
                let mut r = PropertyRow::new(
                    format!("{path}#count"),
                    label,
                    PropertyValue::Number {
                        value: a.len() as f64,
                        speed: 0.05,
                        integer: true,
                    },
                );
                r.depth = depth;
                r.about = Some("how many there are; one more is like the last".into());
                out.push(r);
                for (i, item) in a.iter().enumerate() {
                    let at = format!("{path}.{i}");
                    walk(fields, at, &(i + 1).to_string(), item, depth + 1, out);
                }
            }
            Value::Object(o) if !o.is_empty() && depth < 6 => {
                push(PropertyValue::ReadOnly(String::new()));
                for (k, v) in fields.order.of(o, field) {
                    let path = format!("{path}.{k}");
                    walk(fields, path, k, v, depth + 1, out);
                }
            }
            other => push(PropertyValue::ReadOnly(other.to_string())),
        }
    }
    let mut out = Vec::new();
    let prefix = format!("{node}:{component}");
    let options = |path: &str| schema.choices(component, value, path);
    let names = |path: &str| {
        choices::with(value, path, json!([""])).is_some_and(|v| schema.check(component, &v).is_ok())
    };
    let things = |path: &str| {
        choices::with(value, path, json!([{}])).is_some_and(|v| schema.check(component, &v).is_ok())
    };
    let fields = Fields {
        options: &options,
        names: &names,
        things: &things,
        order: Order::new(schema.field_order(component, value)),
        component,
    };
    match value {
        Value::Object(o) => {
            for (k, v) in fields.order.of(o, "") {
                if component == xform::TRANSFORM && k == "rotation" {
                    let q = Xform::from_value(value).rotation;
                    let e = xform::quat_to_euler_degrees(q);
                    let mut r = PropertyRow::new(
                        format!("{prefix}.rotation#euler"),
                        "Rotation°",
                        PropertyValue::Numbers {
                            values: e
                                .iter()
                                .map(|v| (f64::from(*v) * 1000.0).round() / 1000.0)
                                .collect(),
                            speed: 1.0,
                            color: false,
                        },
                    );
                    r.depth = 0;
                    out.push(r);
                    continue;
                }
                let path = format!("{prefix}.{k}");
                walk(&fields, path, k, v, 0, &mut out);
            }
        }
        // A component that is only a name, a number or a switch.
        other => walk(&fields, prefix, "value", other, 0, &mut out),
    }
    for row in &mut out {
        let address = row.path.split('#').next().unwrap_or(&row.path);
        let field = address.split_once(':').map_or(address, |(_, field)| field);
        row.file = takes_file(component, field, &row.value);
        row.about = Some(field.to_owned());
    }
    out
}

/// The clips of a node's model or sprite sheet, as what `clip` can be in its
/// `Animation`, `AnimationLayers` and `Animator`.
pub fn clip_choices(editor: &Editor, node: &str, rows: &mut [PropertyRow]) {
    let model = editor.scene().node(node).and_then(|n| {
        let sheet = n.components.get("Sprite").and_then(|s| s["image"].as_str());
        let model = n.components.get("Mesh");
        let model = model.and_then(|m| m["shape"]["model"].as_str());
        let clips = n.components.get("PropertyClips");
        let clips = clips.and_then(|c| c["file"].as_str());
        let sheet = sheet.filter(|s| s.ends_with(crate::assets::SHEET));
        model.or(sheet).or(clips.filter(|c| !c.is_empty()))
    });
    let clips = model.map(|m| editor.shapes().clip_names(editor.assets_root(), m));
    let mut clips = clips.unwrap_or_default();
    // What a blend plays is in the file; all else can name a blend or motion
    // matching too.
    let blends = format!("{node}:Animator.blends.");
    let plays = |r: &&PropertyRow| r.path.starts_with(&blends) && r.path.ends_with(".plays");
    let plays: Vec<_> = rows.iter().filter(plays).map(|r| r.path.clone()).collect();
    for address in plays {
        name_choices(rows, &address, clips.clone(), FIRST_CLIP);
    }
    let animator = editor
        .scene()
        .node(node)
        .and_then(|n| n.components.get("Animator"));
    for named in ["blends", "matches"] {
        let named = animator.and_then(|a| a[named].as_object());
        clips.extend(named.into_iter().flat_map(|b| b.keys().cloned()));
    }
    let own = |path: &str| {
        let field = path.strip_prefix(node)?.strip_prefix(':')?;
        let layer = field.starts_with("AnimationLayers.");
        let known = layer || field == "Animation.clip" || field.starts_with("Animator.states.");
        let none = if layer { NOTHING } else { FIRST_CLIP };
        (known && field.ends_with(".clip")).then_some(none)
    };
    let found = rows
        .iter()
        .filter_map(|r| Some((r.path.clone(), own(&r.path)?)));
    for (address, none) in found.collect::<Vec<_>>() {
        name_choices(rows, &address, clips.clone(), none);
    }
}

/// The game's generators, as what `Terrain.generator` can be.
#[cfg(feature = "terrain")]
pub fn generator_choices(editor: &Editor, node: &str, rows: &mut [PropertyRow]) {
    let names = crate::tools::terrain::generators(editor);
    name_choices(rows, &format!("{node}:Terrain.generator"), names, "(flat)");
}

/// The bones of a node's model, or of the one it is in, as what `bone` can be
/// in its `RootMotion`, `OnBone`, `MovesBone` and the parts of its `Ragdoll`.
pub fn bone_choices(editor: &Editor, node: &str, rows: &mut [PropertyRow]) {
    let above = |id: &str| editor.scene().node(id).and_then(|n| n.parent.as_deref());
    let model = |id: &str| {
        let mesh = editor.scene().node(id)?.components.get("Mesh")?;
        let model = mesh["shape"]["model"].as_str()?;
        Some(editor.shapes().bone_names(editor.assets_root(), model))
    };
    let nearest = || std::iter::successors(above(node), |id| above(id)).find_map(model);
    let parts = format!("{node}:Ragdoll.parts.");
    let part = |r: &&PropertyRow| r.path.starts_with(&parts) && r.path.ends_with(".bone");
    let parts: Vec<_> = rows.iter().filter(part).map(|r| r.path.clone()).collect();
    if !parts.is_empty() {
        let bones = model(node).unwrap_or_default();
        for address in parts {
            name_choices(rows, &address, bones.clone(), NOTHING);
        }
    }
    let of = [
        ("RootMotion", model(node), FIRST_CLIP),
        ("OnBone", above(node).and_then(model), NOTHING),
        // What the model holds can be a model too.
        ("MovesBone", nearest(), NOTHING),
    ];
    for (component, bones, none) in of {
        let address = format!("{node}:{component}.bone");
        name_choices(rows, &address, bones.unwrap_or_default(), none);
    }
}

/// Lets the text at `address` be one of `options`, or empty, which is shown
/// as `none`.
fn name_choices(rows: &mut [PropertyRow], address: &str, mut options: Vec<String>, none: &str) {
    let Some(row) = rows.iter_mut().find(|r| r.path == address) else {
        return;
    };
    let PropertyValue::Text(now) = &row.value else {
        return;
    };
    options.retain(|name| !name.is_empty());
    if options.is_empty() {
        return;
    }
    options.insert(0, none.to_owned());
    if !now.is_empty() && !options.contains(now) {
        options.push(now.clone());
    }
    let selected = options.iter().position(|o| o == now).unwrap_or(0);
    row.path = format!("{address}#name");
    row.value = PropertyValue::Choice { options, selected };
}

/// Whether the inspector shows a list as so many things, each with its fields.
fn is_list(all: &[Value]) -> bool {
    let has_fields = |v: &Value| v.as_object().is_some_and(|o| !o.is_empty());
    (1..=MOST).contains(&all.len()) && all.iter().all(has_fields)
}

/// How long a list the inspector shows; a longer one is for the file.
const MOST: usize = 64;

const NOTHING: &str = "(none)";

/// What no clip name means, except in `AnimationLayers`, and no bone in
/// `RootMotion`.
const FIRST_CLIP: &str = "(the first one)";

/// The field and value that select `option` at an address, with `data` as
/// the option's text (see [`choices::choose`]).
fn choice_edit(
    editor: &Editor,
    address: &str,
    option: &str,
    data: Option<&str>,
) -> Option<(String, Value)> {
    let (id, path) = address.split_once(':')?;
    let (component, field) = path.split_once('.').unwrap_or((path, ""));
    let value = &component_of(editor, id, component)?;
    let (field, value) = choices::choose(editor.schema(), component, value, field, option, data)?;
    let dot = if field.is_empty() { "" } else { "." };
    Some((format!("{id}:{component}{dot}{field}"), value))
}

/// The edit that puts the asset `file` in the field at `address`, whose
/// row shows `value`: a path as text, an asset reference where the
/// component wants one, or the option that takes a file (a mesh's
/// `model`).
pub(super) fn asset_edit(
    editor: &Editor,
    address: &str,
    value: &PropertyValue,
    file: &str,
) -> Option<(String, Value)> {
    let reference = json!({ "$asset": file });
    match value {
        PropertyValue::Asset(_) => Some((address.to_owned(), reference)),
        PropertyValue::Text(_) => {
            let (id, path) = address.split_once(':')?;
            let (component, field) = path.split_once('.').unwrap_or((path, ""));
            let current = &component_of(editor, id, component)?;
            let full = choices::complete(editor.schema(), component, current);
            let accepts = |new: &Value| {
                choices::with(&full, field, new.clone())
                    .is_some_and(|v| editor.schema().check(component, &v).is_ok())
            };
            let text = json!(file);
            let value = if accepts(&text) || !accepts(&reference) {
                text
            } else {
                reference
            };
            Some((address.to_owned(), value))
        }
        PropertyValue::Choice { options, .. } => options
            .iter()
            .find_map(|option| choice_edit(editor, address, option, Some(file))),
        _ => None,
    }
}

/// The request an inspector edit makes: an `edit` action setting the field.
pub fn property_request(
    editor: &Editor,
    path: &str,
    value: &PropertyValue,
) -> Option<ActionRequest> {
    let command = property_command(editor, path, value)?;
    Some(EditorAction::Edit(through_prefab(editor, command)).into())
}

fn property_command(editor: &Editor, path: &str, value: &PropertyValue) -> Option<EditCommand> {
    let command = field_command(editor, path, value)?;
    let EditCommand::SetField { address, value } = &command else {
        return Some(command);
    };
    // Something in a list: the scene may leave the list out, so it is written
    // whole.
    Some(whole_list(editor, address, value).unwrap_or(command))
}

fn whole_list(editor: &Editor, address: &str, value: &Value) -> Option<EditCommand> {
    let (id, path) = address.split_once(':')?;
    let (component, field) = path.split_once('.')?;
    let parts: Vec<&str> = field.split('.').collect();
    let first = parts.iter().position(|p| p.parse::<usize>().is_ok())?;
    let (list, inside) = (parts[..first].join("."), parts[first..].join("."));
    let now = &component_of(editor, id, component)?;
    let full = choices::complete(editor.schema(), component, now);
    let list_now = choices::at(&full, &list).filter(|l| l.is_array())?;
    Some(EditCommand::SetField {
        address: format!("{id}:{component}.{list}"),
        value: choices::with(list_now, &inside, value.clone())?,
    })
}

fn field_command(editor: &Editor, path: &str, value: &PropertyValue) -> Option<EditCommand> {
    if let (Some(address), PropertyValue::Number { value, .. }) =
        (path.strip_suffix("#count"), value)
    {
        let (id, field) = address.split_once(':')?;
        let (component, field) = field.split_once('.')?;
        let now = &component_of(editor, id, component)?;
        let full = choices::complete(editor.schema(), component, now);
        let mut list = choices::at(&full, field)?.as_array()?.clone();
        let more = list.last().cloned().unwrap_or(json!({}));
        list.resize(value.round().clamp(0.0, MOST as f64) as usize, more);
        let address = address.to_owned();
        let value = json!(list);
        return Some(EditCommand::SetField { address, value });
    }
    if let (Some(address), PropertyValue::Text(names)) = (path.strip_suffix("#list"), value) {
        let names: Vec<&str> = names
            .split(',')
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .collect();
        let address = address.to_owned();
        let value = json!(names);
        return Some(EditCommand::SetField { address, value });
    }
    if let (Some(address), PropertyValue::Choice { options, selected }) =
        (path.strip_suffix("#name"), value)
    {
        let name = options.get(*selected).filter(|_| *selected > 0);
        let address = address.to_owned();
        let value = json!(name.map_or("", String::as_str));
        return Some(EditCommand::SetField { address, value });
    }
    let (address, euler) = match path.strip_suffix("#euler") {
        Some(a) => (a, true),
        None => (path, false),
    };
    let json = match value {
        PropertyValue::Number { value, integer, .. } => {
            if *integer {
                json!(value.round() as i64)
            } else {
                json!(value)
            }
        }
        PropertyValue::Bool(b) => json!(b),
        PropertyValue::Text(t) => json!(t),
        PropertyValue::Asset(a) => json!({ "$asset": a }),
        PropertyValue::Choice { options, selected } => {
            let (address, value) = choice_edit(editor, address, options.get(*selected)?, None)?;
            return Some(EditCommand::SetField { address, value });
        }
        PropertyValue::Numbers { values, .. } if euler => {
            let e = [0, 1, 2].map(|i| values.get(i).copied().unwrap_or(0.0) as f32);
            let q = xform::quat_from_euler_degrees(e);
            json!(q.map(|v| (f64::from(v) * 1e6).round() / 1e6))
        }
        PropertyValue::Numbers { values, .. } => {
            // Keep integer arrays integer.
            let old = editor.scene().get(address);
            let ints = old
                .and_then(Value::as_array)
                .is_some_and(|a| a.iter().all(|v| v.is_i64() || v.is_u64()));
            if ints {
                json!(values.iter().map(|v| v.round() as i64).collect::<Vec<_>>())
            } else {
                json!(values)
            }
        }
        PropertyValue::ReadOnly(_) | PropertyValue::Custom(_) => return None,
    };
    Some(EditCommand::SetField {
        address: address.to_owned(),
        value: json,
    })
}
