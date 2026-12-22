//! Property grids: labelled rows of typed editors, built into a panel.
//!
//! The host describes rows ([`PropertyRow`]: a path, a label and a
//! [`PropertyValue`]); [`PropertyGrid::build`] adds a label column and an
//! editor per row to a parent node (number fields, checkboxes, choice
//! lists, text fields, vectors and colours as several number fields), and
//! [`PropertyGrid::handle`] turns the frame's events into
//! [`PropertyChange`]s naming the row's path and the new value. Number
//! labels are drag handles: dragging one sideways changes the value by
//! `speed` per logical unit.
use crate::math::{Edges, Vec2};
use crate::widget::*;
use crate::{TextStyle, Ui, UiResult};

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
    /// Marked as changed from a default or prefab (drawn highlighted).
    pub modified: bool,
}

impl PropertyRow {
    pub fn new(path: impl Into<String>, label: impl Into<String>, value: PropertyValue) -> Self {
        Self {
            path: path.into(),
            label: label.into(),
            value,
            depth: 0,
            modified: false,
        }
    }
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
    rows: Vec<(PropertyRow, Editor, Option<NodeId>)>,
    dragging: Option<(usize, Option<usize>, f64, f32)>,
}

fn number_text(v: f64, integer: bool) -> String {
    if integer {
        format!("{}", v.round() as i64)
    } else {
        let s = format!("{v:.4}");
        let s = s.trim_end_matches('0');
        s.strip_suffix('.')
            .map(|t| format!("{t}.0"))
            .unwrap_or_else(|| s.to_owned())
    }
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
                        gap: 4.0,
                    },
                    padding: Edges::ZERO,
                    clip: true,
                    scrollable: false,
                },
                LayoutItem::size(Length::Fill, Length::Fixed(row_height)),
            )?;
            let indent = 10.0 * row.depth as f32;
            let label_item = LayoutItem::size(
                Length::Fixed(label_width - indent),
                Length::Fixed(row_height),
            );
            let mut label_item = label_item;
            label_item.margin = Edges {
                left: indent,
                ..Edges::ZERO
            };
            let label_text = if row.modified {
                format!("{} *", row.label)
            } else {
                row.label.clone()
            };
            let is_number = matches!(
                row.value,
                PropertyValue::Number { .. } | PropertyValue::Numbers { .. }
            );
            let handle = if is_number {
                // A drag handle with the label drawn over it.
                let h = ui.add_child(
                    line,
                    Widget::Panel {
                        layout: PanelLayout::Absolute,
                        padding: Edges::ZERO,
                        clip: true,
                        scrollable: false,
                    },
                    label_item,
                )?;
                ui.add_child(
                    h,
                    Widget::label(UiText::literal(label_text), TextStyle::Small),
                    LayoutItem::size(Length::Fill, Length::Fill),
                )?;
                let cell = ui.add_child(
                    h,
                    Widget::Custom {
                        kind: DRAG_HANDLE_KIND,
                        size: Vec2::new(label_width - indent, row_height),
                        focusable: false,
                    },
                    LayoutItem::size(Length::Fill, Length::Fill),
                )?;
                Some(cell)
            } else {
                ui.add_child(
                    line,
                    Widget::label(UiText::literal(label_text), TextStyle::Small),
                    label_item,
                )?;
                None
            };
            let fill = LayoutItem::size(Length::Fill, Length::Fixed(row_height));
            let editor = match &row.value {
                PropertyValue::Number { value, integer, .. } => Editor::Number(ui.add_child(
                    line,
                    text_input(number_text(*value, *integer)),
                    fill,
                )?),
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
                PropertyValue::Numbers { values, .. } => {
                    let mut ids = Vec::new();
                    for v in values {
                        ids.push(ui.add_child(line, text_input(number_text(*v, false)), fill)?);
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
            if let Some(handle) = handle {
                ui.set_key(handle, keyed("#handle".into()))?;
            }
            out.rows.push((row, editor, handle));
        }
        Ok(out)
    }

    /// Whether `id` is one of this grid's text or number fields.
    pub fn owns_text(&self, id: NodeId) -> bool {
        self.rows.iter().any(|(_, editor, _)| match editor {
            Editor::Number(n) | Editor::Text(n) => *n == id,
            Editor::Numbers(ids) => ids.contains(&id),
            _ => false,
        })
    }

    /// Continues a handle drag under way in `old`, the grid this one was
    /// rebuilt from.
    pub fn carry_from(&mut self, old: &Self) {
        let Some((row, element, start, x)) = old.dragging else {
            return;
        };
        let path = &old.rows[row].0.path;
        if let Some(row) = self.rows.iter().position(|(r, _, _)| r.path == *path) {
            self.dragging = Some((row, element, start, x));
        }
    }

    /// The editor node of the row at `path` (the first field for vectors).
    pub fn editor_node(&self, path: &str) -> Option<NodeId> {
        self.rows
            .iter()
            .find(|(r, _, _)| r.path == path)
            .and_then(|(_, e, _)| match e {
                Editor::Number(n) | Editor::Bool(n) | Editor::Text(n) | Editor::Choice(n) => {
                    Some(*n)
                }
                Editor::Numbers(v) => v.first().copied(),
                Editor::None => None,
            })
    }

    /// The `index`th field of a vector row.
    pub fn element_node(&self, path: &str, index: usize) -> Option<NodeId> {
        self.rows
            .iter()
            .find(|(r, _, _)| r.path == path)
            .and_then(|(_, e, _)| match e {
                Editor::Numbers(v) => v.get(index).copied(),
                _ => None,
            })
    }

    /// The drag handle of a number row.
    pub fn handle_node(&self, path: &str) -> Option<NodeId> {
        self.rows
            .iter()
            .find(|(r, _, _)| r.path == path)
            .and_then(|(_, _, h)| *h)
    }

    /// The rows as built.
    pub fn rows(&self) -> impl Iterator<Item = &PropertyRow> {
        self.rows.iter().map(|(r, _, _)| r)
    }

    /// Turns one event into a change, if it belongs to this grid. Bad
    /// numbers return `Err` with the text.
    pub fn handle(&mut self, event: &UiEvent) -> Option<Result<PropertyChange, String>> {
        let parse = |text: &str| -> Result<f64, String> {
            text.trim()
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite())
                .ok_or_else(|| format!("'{text}' is not a number"))
        };
        match event {
            UiEvent::Submitted { id, text } => {
                for (row, editor, _) in &self.rows {
                    match (editor, &row.value) {
                        (Editor::Number(n), PropertyValue::Number { speed, integer, .. })
                            if n == id =>
                        {
                            return Some(parse(text).map(|v| PropertyChange {
                                path: row.path.clone(),
                                value: PropertyValue::Number {
                                    value: if *integer { v.round() } else { v },
                                    speed: *speed,
                                    integer: *integer,
                                },
                                commit: true,
                            }));
                        }
                        (Editor::Text(n), PropertyValue::Text(_)) if n == id => {
                            return Some(Ok(PropertyChange {
                                path: row.path.clone(),
                                value: PropertyValue::Text(text.clone()),
                                commit: true,
                            }));
                        }
                        (Editor::Text(n), PropertyValue::Asset(_)) if n == id => {
                            return Some(Ok(PropertyChange {
                                path: row.path.clone(),
                                value: PropertyValue::Asset(text.clone()),
                                commit: true,
                            }));
                        }
                        (
                            Editor::Numbers(ids),
                            PropertyValue::Numbers {
                                values,
                                speed,
                                color,
                            },
                        ) => {
                            if let Some(i) = ids.iter().position(|n| n == id) {
                                return Some(parse(text).map(|v| {
                                    let mut values = values.clone();
                                    values[i] = v;
                                    PropertyChange {
                                        path: row.path.clone(),
                                        value: PropertyValue::Numbers {
                                            values,
                                            speed: *speed,
                                            color: *color,
                                        },
                                        commit: true,
                                    }
                                }));
                            }
                        }
                        _ => {}
                    }
                }
                None
            }
            UiEvent::Changed { id, value } => {
                for (row, editor, _) in &self.rows {
                    match (editor, &row.value, value) {
                        (Editor::Bool(n), PropertyValue::Bool(_), UiValue::Bool(b)) if n == id => {
                            return Some(Ok(PropertyChange {
                                path: row.path.clone(),
                                value: PropertyValue::Bool(*b),
                                commit: true,
                            }));
                        }
                        (
                            Editor::Choice(n),
                            PropertyValue::Choice { options, .. },
                            UiValue::UInt(i),
                        ) if n == id => {
                            return Some(Ok(PropertyChange {
                                path: row.path.clone(),
                                value: PropertyValue::Choice {
                                    options: options.clone(),
                                    selected: *i as usize,
                                },
                                commit: true,
                            }));
                        }
                        _ => {}
                    }
                }
                None
            }
            UiEvent::PointerPressed { id, position, .. } => {
                let row = self.rows.iter().position(|(_, _, h)| *h == Some(*id))?;
                let start = match &self.rows[row].0.value {
                    PropertyValue::Number { value, .. } => *value,
                    PropertyValue::Numbers { values, .. } => values.first().copied().unwrap_or(0.0),
                    _ => return None,
                };
                let elem =
                    matches!(self.rows[row].0.value, PropertyValue::Numbers { .. }).then_some(0);
                self.dragging = Some((row, elem, start, position.x));
                None
            }
            UiEvent::Dragged { id, position, .. }
            | UiEvent::PointerReleased { id, position, .. } => {
                let (row, elem, start, x0) = self.dragging?;
                if self.rows[row].2 != Some(*id) {
                    return None;
                }
                let commit = matches!(event, UiEvent::PointerReleased { .. });
                if commit {
                    self.dragging = None;
                }
                let (r, _, _) = &self.rows[row];
                let dx = f64::from(position.x - x0);
                let value = match &r.value {
                    PropertyValue::Number { speed, integer, .. } => {
                        let v = start + dx * speed;
                        PropertyValue::Number {
                            value: if *integer { v.round() } else { v },
                            speed: *speed,
                            integer: *integer,
                        }
                    }
                    PropertyValue::Numbers {
                        values,
                        speed,
                        color,
                    } => {
                        let mut values = values.clone();
                        let i = elem.unwrap_or(0);
                        values[i] = start + dx * speed;
                        PropertyValue::Numbers {
                            values,
                            speed: *speed,
                            color: *color,
                        }
                    }
                    _ => return None,
                };
                if dx == 0.0 && commit {
                    return None;
                }
                Some(Ok(PropertyChange {
                    path: r.path.clone(),
                    value,
                    commit,
                }))
            }
            _ => None,
        }
    }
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
        let h = g.handle_node("range").unwrap();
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
}
