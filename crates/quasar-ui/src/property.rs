//! Property grids: labelled rows of typed editors, built into a panel.
//!
//! The host describes rows ([`PropertyRow`]: a path, a label and a
//! [`PropertyValue`]); [`PropertyGrid::build`] adds a label column and an
//! editor per row to a parent node (number fields, checkboxes, choice
//! lists, text fields, vectors and colours as several number fields), and
//! [`PropertyGrid::handle`] turns the frame's events into
//! [`PropertyChange`]s naming the row's path and the new value. The label
//! of a number and the letters before a vector's fields are drag handles:
//! dragging one sideways changes the value by `speed` per logical unit, and
//! a tenth of that with Shift. Colours have a swatch, files a button to
//! choose one, and changed rows a button to take the change back:
//! [`PropertyGrid::asked`] says when one is pressed.
use crate::math::{Edges, Vec2};
use crate::widget::*;
use crate::{Align, Color, PointerButton, TextStyle, Tooltip, Ui, UiResult};

/// A value shown in a property row.
#[derive(Clone, Debug, PartialEq)]
pub enum PropertyValue {
    Number {
        value: f64,
        speed: f64,
        integer: bool,
    },
    Bool(bool),
    Text(String),
    /// One of `options` (by index).
    Choice {
        options: Vec<String>,
        selected: usize,
    },
    /// Several numbers (a vector, a quaternion, a colour).
    Numbers {
        values: Vec<f64>,
        speed: f64,
        color: bool,
    },
    /// An asset path (edited as text; the host may offer a picker).
    Asset(String),
    /// Shown, not editable (nested data, null).
    ReadOnly(String),
}

/// A row: a path the host knows the value by, a label and the value.
#[derive(Clone, Debug, PartialEq)]
pub struct PropertyRow {
    pub path: String,
    pub label: String,
    pub value: PropertyValue,
    /// Indent level (nested fields).
    pub depth: usize,
    /// Changed from a default or a prefab: it has a button to take the
    /// change back ([`PropertyAsk::Reset`]).
    pub modified: bool,
    /// Its text is a file: it has a button to choose one
    /// ([`PropertyAsk::File`]).
    pub file: bool,
    /// A letter for each of several numbers; `None` is `xyzw`, or nothing
    /// for a colour.
    pub letters: Option<String>,
    /// What it is for, shown under the pointer.
    pub about: Option<String>,
    /// Several numbers that can keep their proportions, such as a size: it
    /// has a button for that ([`PropertyAsk::Link`]). With `Some(true)`
    /// changing one changes the others as much.
    pub linked: Option<bool>,
}

impl PropertyRow {
    pub fn new(path: impl Into<String>, label: impl Into<String>, value: PropertyValue) -> Self {
        Self {
            path: path.into(),
            label: label.into(),
            value,
            depth: 0,
            modified: false,
            file: false,
            letters: None,
            about: None,
            linked: None,
        }
    }

    /// Its value with the number at `index` set to `number`, and with the
    /// others changed as much when it is [linked](Self::linked). `from` are
    /// the numbers that the proportions are taken from.
    fn with_numbers(&self, from: &[f64; 4], index: usize, number: f64) -> PropertyValue {
        let mut out = with_number(&self.value, index, number);
        if let PropertyValue::Numbers { values, speed, .. } = &mut out
            && self.linked == Some(true)
            && let Some(old) = from.get(index).filter(|old| **old != 0.0)
        {
            for (i, (value, from)) in values.iter_mut().zip(from).enumerate() {
                if i != index {
                    *value = rounded(from * number / old, *speed);
                }
            }
        }
        out
    }

    fn letter(&self, index: usize) -> Option<char> {
        let color = matches!(self.value, PropertyValue::Numbers { color: true, .. });
        let letters = self
            .letters
            .as_deref()
            .unwrap_or(if color { "" } else { "xyzw" });
        letters.chars().nth(index)
    }
}

/// What a button of a row asks for ([`PropertyGrid::asked`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PropertyAsk {
    /// The swatch of a colour: open a [`crate::ColorPicker`].
    Color,
    /// Choose a file.
    File,
    /// Take the change back ([`PropertyRow::modified`]).
    Reset,
    /// Keep the proportions, or no longer ([`PropertyRow::linked`]).
    Link,
}

/// A row's new value. For [`PropertyValue::Numbers`], `index` names the
/// element that changed and `value` holds the whole new list.
#[derive(Clone, Debug, PartialEq)]
pub struct PropertyChange {
    pub path: String,
    pub value: PropertyValue,
    /// Whether the change is final (Enter, toggle, choice, drag release) or
    /// a live preview during a drag.
    pub commit: bool,
}

/// `Widget::Custom` kind of number drag handles.
pub const DRAG_HANDLE_KIND: u64 = 0x5155_5052_4448; // "QUPRDH"

#[derive(Clone, Debug)]
enum Editor {
    Number(NodeId),
    Bool(NodeId),
    Text(NodeId),
    Choice(NodeId),
    Numbers(Vec<NodeId>),
    None,
}

/// See the module docs.
#[derive(Clone, Debug, Default)]
pub struct PropertyGrid {
    rows: Vec<Row>,
    dragging: Option<Dragging>,
}

#[derive(Clone, Debug)]
struct Row {
    row: PropertyRow,
    editor: Editor,
    /// The drag handles, one for each number.
    handles: Vec<NodeId>,
    buttons: Vec<(PropertyAsk, NodeId)>,
}

/// A handle that is held.
#[derive(Clone, Copy, Debug)]
struct Dragging {
    row: usize,
    /// Which of the row's numbers.
    element: usize,
    value: f64,
    /// The row's numbers when it began.
    from: [f64; 4],
    x: f32,
}

/// Width of a letter before a number field, in logical units.
const LETTER: f32 = 9.0;
/// Width of a row's buttons, in logical units.
const BUTTON: f32 = 18.0;

fn number_text(v: f64, integer: bool) -> String {
    if integer {
        return format!("{}", v.round() as i64);
    }
    // Four digits after the point, and no more than needed: there is little
    // room for three numbers in a row.
    let v = (v * 1e4).round() / 1e4;
    format!("{}", if v == 0.0 { 0.0 } else { v })
}

/// `v` without the noise of adding up: four digits after the point, or as
/// many as dragging in steps of `speed` needs.
fn rounded(v: f64, speed: f64) -> f64 {
    let digits = (-speed.abs().log10()).ceil().clamp(4.0, 15.0);
    let digits = 10f64.powf(digits);
    (v * digits).round() / digits
}

fn hint(key: &str, text: &str) -> Option<Tooltip> {
    let text = RichSpan::Text(UiText::keyed(key, text));
    Some(Tooltip::rich(vec![text]))
}

fn text_input(text: String) -> Widget {
    let n = text.chars().count();
    Widget::TextInput {
        text,
        placeholder: UiText::literal(""),
        cursor: n,
        anchor: n,
        max_len: 4096,
        password: false,
        action: None,
    }
}

/// A handle to drag with a label under it. Returns the label and the handle.
fn drag_handle(
    ui: &mut Ui,
    parent: NodeId,
    label: Widget,
    item: LayoutItem,
    width: f32,
    height: f32,
) -> UiResult<(NodeId, NodeId)> {
    let cell = Widget::Panel {
        layout: PanelLayout::Absolute,
        padding: Edges::ZERO,
        clip: true,
        scrollable: false,
    };
    let cell = ui.add_child(parent, cell, item)?;
    let fill = LayoutItem::size(Length::Fill, Length::Fill);
    let label = ui.add_child(cell, label, fill)?;
    let handle = Widget::Custom {
        kind: DRAG_HANDLE_KIND,
        size: Vec2::new(width, height),
        focusable: false,
    };
    Ok((label, ui.add_child(cell, handle, fill)?))
}

/// A small flat button at the side of a row; `text` stands in for the icon
/// without feature `icons`.
fn row_button(
    ui: &mut Ui,
    parent: NodeId,
    icon: &str,
    text: &str,
    height: f32,
) -> UiResult<NodeId> {
    let icons = cfg!(feature = "icons") && !icon.is_empty();
    let button = Widget::Button {
        text: UiText::literal(if icons { "" } else { text }),
        action: None,
    };
    let item = LayoutItem::size(Length::Fixed(BUTTON), Length::Fixed(height - 4.0))
        .with_align(Align::Center);
    let button = ui.add_child(parent, button, item)?;
    if icons {
        ui.set_icon(button, Some(crate::Icon::new(icon).sized(13.0)))?;
    }
    ui.set_style(button, Some(NodeStyle::transparent().with_radius(3.0)))?;
    let flat = WidgetColors {
        text: Some(ui.theme().dim_text),
        background: Some(Color::TRANSPARENT),
        ..WidgetColors::default()
    };
    ui.set_colors(button, Some(flat))?;
    ui.set_pointer_events(button, true)?;
    Ok(button)
}

fn letter_color(letter: char, theme: &crate::Theme) -> Color {
    match letter {
        'x' => Color::rgb(235, 105, 100),
        'y' => Color::rgb(130, 200, 95),
        'z' => Color::rgb(95, 155, 245),
        _ => theme.dim_text,
    }
}

impl PropertyGrid {
    /// Adds a row per property under `parent` (a vertical stack works
    /// best), each `row_height` tall with labels `label_width` wide.
    pub fn build(
        ui: &mut Ui,
        parent: NodeId,
        rows: Vec<PropertyRow>,
        label_width: f32,
        row_height: f32,
    ) -> UiResult<Self> {
        let mut out = Self::default();
        for row in rows {
            let line = ui.add_child(
                parent,
                Widget::Panel {
                    layout: PanelLayout::Stack {
                        direction: StackDirection::Horizontal,
                        gap: 3.0,
                    },
                    padding: Edges::ZERO,
                    clip: true,
                    scrollable: false,
                },
                LayoutItem::size(Length::Fill, Length::Fixed(row_height)),
            )?;
            let indent = 10.0 * row.depth as f32;
            let mut label_item = LayoutItem::size(
                Length::Fixed(label_width - indent),
                Length::Fixed(row_height),
            );
            label_item.margin = Edges {
                left: indent,
                ..Edges::ZERO
            };
            let mut handles = Vec::new();
            let mut buttons = Vec::new();
            let label = Widget::label(UiText::literal(row.label.clone()), TextStyle::Small);
            let label = if matches!(row.value, PropertyValue::Number { .. }) {
                let (cell, handle) = drag_handle(
                    ui,
                    line,
                    label,
                    label_item,
                    label_width - indent,
                    row_height,
                )?;
                handles.push(handle);
                cell
            } else {
                ui.add_child(line, label, label_item)?
            };
            if let Some(about) = &row.about {
                let over = handles.first().copied().unwrap_or(label);
                ui.set_tooltip(over, Some(Tooltip::text(about.as_str())))?;
            }
            let fill = LayoutItem::size(Length::Fill, Length::Fixed(row_height));
            let editor = match &row.value {
                PropertyValue::Number { value, integer, .. } => {
                    let field = text_input(number_text(*value, *integer));
                    let field = ui.add_child(line, field, fill)?;
                    ui.set_select_on_focus(field, true)?;
                    Editor::Number(field)
                }
                PropertyValue::Bool(b) => Editor::Bool(ui.add_child(
                    line,
                    Widget::Checkbox {
                        label: UiText::literal(""),
                        checked: *b,
                        action: None,
                    },
                    fill,
                )?),
                PropertyValue::Text(t) | PropertyValue::Asset(t) => {
                    Editor::Text(ui.add_child(line, text_input(t.clone()), fill)?)
                }
                PropertyValue::Choice { options, selected } => Editor::Choice(ui.add_child(
                    line,
                    Widget::Select {
                        label: UiText::literal(""),
                        options: options.iter().map(UiText::literal).collect(),
                        selected: *selected,
                        action: None,
                    },
                    fill,
                )?),
                PropertyValue::Numbers { values, color, .. } => {
                    if *color && (3..=4).contains(&values.len()) {
                        let seen: Vec<f32> = values.iter().map(|v| *v as f32).collect();
                        let swatch = row_button(ui, line, "", "", row_height)?;
                        let mut style = NodeStyle::filled(crate::color_picker::shown(&seen));
                        style.radius = 3.0;
                        let edge = ui.theme().dim_text;
                        ui.set_style(swatch, Some(style.with_border(1.0, edge)))?;
                        ui.set_tooltip(swatch, hint("property.color", "Choose a colour"))?;
                        buttons.push((PropertyAsk::Color, swatch));
                    }
                    let mut ids = Vec::new();
                    for (i, v) in values.iter().enumerate() {
                        if let Some(letter) = row.letter(i) {
                            let text = UiText::literal(letter.to_string());
                            let label = Widget::label(text, TextStyle::Small);
                            let item =
                                LayoutItem::size(Length::Fixed(LETTER), Length::Fixed(row_height));
                            let (cell, handle) =
                                drag_handle(ui, line, label, item, LETTER, row_height)?;
                            ui.set_text_color(cell, Some(letter_color(letter, ui.theme())))?;
                            handles.push(handle);
                        }
                        let field = text_input(number_text(*v, false));
                        let field = ui.add_child(line, field, fill)?;
                        ui.set_select_on_focus(field, true)?;
                        ids.push(field);
                    }
                    Editor::Numbers(ids)
                }
                PropertyValue::ReadOnly(t) => {
                    ui.add_child(
                        line,
                        Widget::label(UiText::literal(t.clone()), TextStyle::Small),
                        fill,
                    )?;
                    Editor::None
                }
            };
            if row.file {
                let button = row_button(ui, line, "folder", "…", row_height)?;
                ui.set_tooltip(button, hint("property.file", "Choose a file"))?;
                buttons.push((PropertyAsk::File, button));
            }
            if let Some(linked) = row.linked {
                let (icon, about) = match linked {
                    true => {
                        let about = "Keeps its proportions: click to change one number alone";
                        ("link", hint("property.linked", about))
                    }
                    false => {
                        let about = "Click to keep its proportions";
                        ("unlink", hint("property.unlinked", about))
                    }
                };
                let button = row_button(ui, line, icon, "=", row_height)?;
                ui.set_tooltip(button, about)?;
                buttons.push((PropertyAsk::Link, button));
            }
            if row.modified {
                let button = row_button(ui, line, "undo", "↺", row_height)?;
                ui.set_tooltip(button, hint("property.reset", "Reset"))?;
                buttons.push((PropertyAsk::Reset, button));
            } else {
                // The fields keep their width when a button appears.
                let item = LayoutItem::size(Length::Fixed(BUTTON), Length::Fixed(row_height));
                ui.add_child(line, Widget::Spacer, item)?;
            }
            // Keys, so an edit under way survives a rebuild
            // ([`Ui::carry_from`]).
            let keyed = |suffix: String| Some(format!("field:{}{suffix}", row.path));
            match &editor {
                Editor::Number(n) | Editor::Bool(n) | Editor::Text(n) | Editor::Choice(n) => {
                    ui.set_key(*n, keyed(String::new()))?;
                }
                Editor::Numbers(ids) => {
                    for (i, n) in ids.iter().enumerate() {
                        ui.set_key(*n, keyed(format!("[{i}]")))?;
                    }
                }
                Editor::None => {}
            }
            for (i, handle) in handles.iter().enumerate() {
                ui.set_key(*handle, keyed(format!("#handle{i}")))?;
            }
            for (ask, button) in &buttons {
                ui.set_key(*button, keyed(format!("#{ask:?}")))?;
            }
            out.rows.push(Row {
                row,
                editor,
                handles,
                buttons,
            });
        }
        Ok(out)
    }

    fn row(&self, path: &str) -> Option<&Row> {
        self.rows.iter().find(|r| r.row.path == path)
    }

    /// Whether `id` is one of this grid's text or number fields.
    pub fn owns_text(&self, id: NodeId) -> bool {
        self.rows.iter().any(|r| match &r.editor {
            Editor::Number(n) | Editor::Text(n) => *n == id,
            Editor::Numbers(ids) => ids.contains(&id),
            _ => false,
        })
    }

    /// Continues a handle drag under way in `old`, the grid this one was
    /// rebuilt from.
    pub fn carry_from(&mut self, old: &Self) {
        let Some(drag) = old.dragging else {
            return;
        };
        let path = &old.rows[drag.row].row.path;
        if let Some(row) = self.rows.iter().position(|r| r.row.path == *path) {
            self.dragging = Some(Dragging { row, ..drag });
        }
    }

    /// Whether a handle is held.
    pub fn is_dragging(&self) -> bool {
        self.dragging.is_some()
    }

    /// The editor node of the row at `path` (the first field for vectors).
    pub fn editor_node(&self, path: &str) -> Option<NodeId> {
        match &self.row(path)?.editor {
            Editor::Number(n) | Editor::Bool(n) | Editor::Text(n) | Editor::Choice(n) => Some(*n),
            Editor::Numbers(ids) => ids.first().copied(),
            Editor::None => None,
        }
    }

    /// The `index`th field of a vector row.
    pub fn element_node(&self, path: &str, index: usize) -> Option<NodeId> {
        match &self.row(path)?.editor {
            Editor::Numbers(ids) => ids.get(index).copied(),
            _ => None,
        }
    }

    /// The drag handle of the `index`th number of a row.
    pub fn handle_node(&self, path: &str, index: usize) -> Option<NodeId> {
        self.row(path)?.handles.get(index).copied()
    }

    /// The button of the row at `path` that asks for `ask`.
    pub fn button_node(&self, path: &str, ask: PropertyAsk) -> Option<NodeId> {
        let mut buttons = self.row(path)?.buttons.iter();
        buttons.find(|(a, _)| *a == ask).map(|(_, id)| *id)
    }

    /// The rows as built.
    pub fn rows(&self) -> impl Iterator<Item = &PropertyRow> {
        self.rows.iter().map(|r| &r.row)
    }

    /// The row whose button `event` presses, and what the button asks for.
    pub fn asked(&self, event: &UiEvent) -> Option<(&PropertyRow, PropertyAsk)> {
        let UiEvent::PointerReleased {
            id,
            button: PointerButton::Primary,
            inside: true,
            ..
        } = event
        else {
            return None;
        };
        self.rows.iter().find_map(|r| {
            let (ask, _) = r.buttons.iter().find(|(_, button)| button == id)?;
            Some((&r.row, *ask))
        })
    }

    /// Turns one event into a change, if it belongs to this grid. Bad
    /// numbers return `Err` with the text, and a number that was not edited
    /// `None`: its field does not show all of its digits.
    pub fn handle(&mut self, event: &UiEvent) -> Option<Result<PropertyChange, String>> {
        let change = |path: &str, value: PropertyValue, commit: bool| PropertyChange {
            path: path.to_owned(),
            value,
            commit,
        };
        match event {
            UiEvent::Submitted { id, text } => self.rows.iter().find_map(|r| {
                let index = match &r.editor {
                    Editor::Number(n) | Editor::Text(n) if n == id => 0,
                    Editor::Numbers(ids) => ids.iter().position(|n| n == id)?,
                    _ => return None,
                };
                let shown = match &r.row.value {
                    PropertyValue::Number { value, integer, .. } => {
                        Some(number_text(*value, *integer))
                    }
                    PropertyValue::Numbers { values, .. } => {
                        values.get(index).map(|v| number_text(*v, false))
                    }
                    _ => None,
                };
                if shown.is_some_and(|shown| shown == text.trim()) {
                    return None;
                }
                let value = match &r.row.value {
                    PropertyValue::Text(_) => Ok(PropertyValue::Text(text.clone())),
                    PropertyValue::Asset(_) => Ok(PropertyValue::Asset(text.clone())),
                    PropertyValue::Numbers { values, .. } => parse_number(text)
                        .map(|v| r.row.with_numbers(&first_four(values), index, v)),
                    value => parse_number(text).map(|v| with_number(value, index, v)),
                };
                Some(value.map(|value| change(&r.row.path, value, true)))
            }),
            UiEvent::Changed { id, value } => self.rows.iter().find_map(|r| {
                let value = match (&r.editor, &r.row.value, value) {
                    (Editor::Bool(n), PropertyValue::Bool(_), UiValue::Bool(b)) if n == id => {
                        PropertyValue::Bool(*b)
                    }
                    (
                        Editor::Choice(n),
                        PropertyValue::Choice { options, .. },
                        UiValue::UInt(i),
                    ) if n == id => PropertyValue::Choice {
                        options: options.clone(),
                        selected: *i as usize,
                    },
                    _ => return None,
                };
                Some(Ok(change(&r.row.path, value, true)))
            }),
            UiEvent::PointerPressed {
                id,
                position,
                button: PointerButton::Primary,
                ..
            } => {
                let (row, element) = self.rows.iter().enumerate().find_map(|(i, r)| {
                    let element = r.handles.iter().position(|h| h == id)?;
                    Some((i, element))
                })?;
                let value = match &self.rows[row].row.value {
                    PropertyValue::Number { value, .. } => *value,
                    PropertyValue::Numbers { values, .. } => *values.get(element)?,
                    _ => return None,
                };
                let from = match &self.rows[row].row.value {
                    PropertyValue::Numbers { values, .. } => first_four(values),
                    _ => [0.0; 4],
                };
                self.dragging = Some(Dragging {
                    row,
                    element,
                    value,
                    from,
                    x: position.x,
                });
                None
            }
            UiEvent::Dragged {
                id,
                position,
                modifiers,
                button: PointerButton::Primary,
                ..
            }
            | UiEvent::PointerReleased {
                id,
                position,
                modifiers,
                button: PointerButton::Primary,
                ..
            } => {
                let drag = self.dragging?;
                let r = &self.rows[drag.row];
                if r.handles.get(drag.element) != Some(id) {
                    return None;
                }
                let commit = matches!(event, UiEvent::PointerReleased { .. });
                if commit {
                    self.dragging = None;
                }
                let dx = f64::from(position.x - drag.x);
                if dx == 0.0 && commit {
                    return None;
                }
                let speed = match &r.row.value {
                    PropertyValue::Number { speed, .. } | PropertyValue::Numbers { speed, .. } => {
                        *speed
                    }
                    _ => return None,
                };
                let speed = if modifiers.shift { speed * 0.1 } else { speed };
                let value = rounded(drag.value + dx * speed, speed);
                let value = r.row.with_numbers(&drag.from, drag.element, value);
                Some(Ok(change(&r.row.path, value, commit)))
            }
            _ => None,
        }
    }
}

fn parse_number(text: &str) -> Result<f64, String> {
    text.trim()
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite())
        .ok_or_else(|| format!("'{text}' is not a number"))
}

fn first_four(values: &[f64]) -> [f64; 4] {
    std::array::from_fn(|i| values.get(i).copied().unwrap_or(0.0))
}

/// `value` with the number at `index` set to `number`.
fn with_number(value: &PropertyValue, index: usize, number: f64) -> PropertyValue {
    let mut out = value.clone();
    match &mut out {
        PropertyValue::Number { value, integer, .. } => {
            *value = if *integer { number.round() } else { number };
        }
        PropertyValue::Numbers { values, .. } => {
            if let Some(value) = values.get_mut(index) {
                *value = number;
            }
        }
        _ => {}
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Layer, Theme};

    fn grid() -> (Ui, PropertyGrid) {
        let mut ui = Ui::new(Theme::modern());
        let root = ui.add_root(
            Widget::Panel {
                layout: PanelLayout::default(),
                padding: Edges::ZERO,
                clip: true,
                scrollable: false,
            },
            LayoutItem::fill(),
            Layer::Normal,
            false,
        );
        let rows = vec![
            PropertyRow::new(
                "range",
                "Range",
                PropertyValue::Number {
                    value: 8.0,
                    speed: 0.1,
                    integer: false,
                },
            ),
            PropertyRow::new("on", "On", PropertyValue::Bool(true)),
            PropertyRow::new(
                "pos",
                "Position",
                PropertyValue::Numbers {
                    values: vec![1.0, 2.0, 3.0],
                    speed: 0.1,
                    color: false,
                },
            ),
            PropertyRow::new(
                "mode",
                "Mode",
                PropertyValue::Choice {
                    options: vec!["a".into(), "b".into()],
                    selected: 0,
                },
            ),
        ];
        let g = PropertyGrid::build(&mut ui, root, rows, 120.0, 22.0).unwrap();
        (ui, g)
    }

    #[test]
    fn edits_become_changes_by_path() {
        let (_ui, mut g) = grid();
        let n = g.editor_node("range").unwrap();
        let c = g
            .handle(&UiEvent::Submitted {
                id: n,
                text: "12.5".into(),
            })
            .unwrap()
            .unwrap();
        assert_eq!((c.path.as_str(), c.commit), ("range", true));
        assert!(matches!(c.value, PropertyValue::Number { value, .. } if value == 12.5));
        assert!(
            g.handle(&UiEvent::Submitted {
                id: n,
                text: "far".into()
            })
            .unwrap()
            .is_err()
        );
        let y = g.element_node("pos", 1).unwrap();
        let c = g
            .handle(&UiEvent::Submitted {
                id: y,
                text: "5".into(),
            })
            .unwrap()
            .unwrap();
        assert!(
            matches!(c.value, PropertyValue::Numbers { ref values, .. } if values == &[1.0, 5.0, 3.0])
        );
        let b = g.editor_node("on").unwrap();
        let c = g
            .handle(&UiEvent::Changed {
                id: b,
                value: UiValue::Bool(false),
            })
            .unwrap()
            .unwrap();
        assert_eq!(c.value, PropertyValue::Bool(false));
    }

    #[test]
    fn dragging_a_label_changes_numbers() {
        let (_ui, mut g) = grid();
        let h = g.handle_node("range", 0).unwrap();
        let press = UiEvent::PointerPressed {
            id: h,
            button: crate::PointerButton::Primary,
            position: Vec2::new(10.0, 5.0),
            modifiers: Default::default(),
            clicks: 1,
        };
        assert!(g.handle(&press).is_none());
        let drag = UiEvent::Dragged {
            id: h,
            button: crate::PointerButton::Primary,
            position: Vec2::new(30.0, 5.0),
            delta: Vec2::new(20.0, 0.0),
            modifiers: Default::default(),
        };
        let c = g.handle(&drag).unwrap().unwrap();
        assert!(!c.commit);
        assert!(
            matches!(c.value, PropertyValue::Number { value, .. } if (value - 10.0).abs() < 1e-9)
        );
        let release = UiEvent::PointerReleased {
            id: h,
            button: crate::PointerButton::Primary,
            position: Vec2::new(30.0, 5.0),
            modifiers: Default::default(),
            inside: true,
        };
        assert!(g.handle(&release).unwrap().unwrap().commit);
    }

    fn small_number() -> (PropertyGrid, NodeId, NodeId) {
        let mut ui = Ui::new(Theme::modern());
        let root = ui.add_root(Widget::Spacer, LayoutItem::fill(), Layer::Normal, false);
        let value = PropertyValue::Number {
            value: 0.333_333_34,
            speed: 0.000_01,
            integer: false,
        };
        let rows = vec![PropertyRow::new("small", "Small", value)];
        let grid = PropertyGrid::build(&mut ui, root, rows, 80.0, 24.0).unwrap();
        let (field, handle) = (grid.editor_node("small"), grid.handle_node("small", 0));
        let (field, handle) = (field.unwrap(), handle.unwrap());
        (grid, field, handle)
    }

    #[test]
    fn a_field_that_was_not_edited_changes_nothing() {
        let (mut grid, field, _) = small_number();
        let mut submit = |text: &str| {
            let text = text.to_owned();
            grid.handle(&UiEvent::Submitted { id: field, text })
        };
        assert_eq!(submit("0.3333"), None);
        assert!(submit("0.333").unwrap().unwrap().commit);
    }

    #[test]
    fn dragging_keeps_the_digits_of_small_steps_and_needs_the_primary_button() {
        let (mut grid, _, id) = small_number();
        let mut drag = |button, dx| {
            let modifiers = Default::default();
            let position = Vec2::new(0.0, 0.0);
            grid.handle(&UiEvent::PointerPressed {
                id,
                button,
                position,
                modifiers,
                clicks: 1,
            });
            let delta = Vec2::new(dx, 0.0);
            grid.handle(&UiEvent::Dragged {
                id,
                button,
                position: delta,
                delta,
                modifiers,
            })
        };
        assert_eq!(drag(PointerButton::Secondary, 3.0), None);
        let change = drag(PointerButton::Primary, 3.0).unwrap().unwrap();
        assert!(matches!(change.value, PropertyValue::Number { value, .. } if value == 0.33336));
    }

    #[test]
    fn linked_numbers_keep_their_proportions() {
        let numbers = |values: &[f64]| PropertyValue::Numbers {
            values: values.to_vec(),
            speed: 0.1,
            color: false,
        };
        let mut row = PropertyRow::new("scale", "Scale", numbers(&[1.0, 2.0, 0.5]));
        let from = [1.0, 2.0, 0.5, 0.0];
        row.linked = Some(true);
        assert_eq!(row.with_numbers(&from, 1, 4.0), numbers(&[2.0, 4.0, 1.0]));
        row.linked = Some(false);
        assert_eq!(row.with_numbers(&from, 1, 4.0), numbers(&[1.0, 4.0, 0.5]));
        // Nothing is as much bigger than nothing.
        let mut flat = PropertyRow::new("scale", "Scale", numbers(&[0.0, 2.0]));
        flat.linked = Some(true);
        let from = [0.0, 2.0, 0.0, 0.0];
        assert_eq!(flat.with_numbers(&from, 0, 3.0), numbers(&[3.0, 2.0]));
    }
}
