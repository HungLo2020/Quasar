//! Lists whose rows have an indent, a fold arrow, icons, a colour and more
//! than one selection: trees, layers, files.
use crate::math::{Rect, Vec2};
use crate::paint::{PaintCommand, line_top};
use crate::theme::{Color, TextStyle};
use crate::tree::TreeDrop;
use crate::widget::{NodeId, Widget};
use crate::{Icon, TextMeasure, Ui, UiError, UiNode, UiResult};

/// The width and height of a fold arrow, in logical units.
const ARROW: f32 = 14.0;
/// Space between the parts of a row, in logical units.
const GAP: f32 = 4.0;

/// How a row of a [`Widget::List`] looks ([`Ui::set_list_rows`]).
#[derive(Clone, Debug, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ListRow {
    /// How far in the row starts, in logical units.
    pub indent: f32,
    /// An arrow before it: `true` for an open row, `false` for a folded one.
    pub open: Option<bool>,
    pub icon: Option<Icon>,
    /// Selected besides the list's own selection.
    pub selected: bool,
    /// The colour of its text and icon; `None` is the list's.
    pub color: Option<Color>,
    /// Icons at its right end.
    pub end: Vec<Icon>,
}

/// A part of a row under a point ([`Ui::list_row_at`]).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ListRowPart {
    Arrow,
    Label,
    /// One of [`ListRow::end`].
    End(usize),
}

/// The looks of a list's rows, and where something dragged would land.
#[derive(Clone, Debug, Default, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub(crate) struct ListRows {
    pub(crate) rows: Vec<ListRow>,
    #[cfg_attr(feature = "serde", serde(skip))]
    drop: Option<(usize, TreeDrop)>,
}

impl ListRow {
    /// The name and size of each icon it shows.
    pub(crate) fn icons(&self) -> impl Iterator<Item = (&str, f32)> {
        let arrow = self.open.map(|open| (arrow(open), ARROW));
        let own = self.icon.iter().chain(&self.end);
        let own = own.map(|icon| (icon.name.as_str(), icon.size));
        arrow
            .into_iter()
            .chain(own)
            .filter(|(_, size)| size.is_finite() && *size > 0.0)
    }
}

fn arrow(open: bool) -> &'static str {
    if open {
        "chevron-down"
    } else {
        "chevron-right"
    }
}

impl Ui {
    /// Gives the rows of a [`Widget::List`] looks, one for each item; rows
    /// without one are plain. An empty list takes the looks away. The icons
    /// need feature `icons`, like those of [`Ui::set_icon`].
    pub fn set_list_rows(&mut self, id: NodeId, rows: Vec<ListRow>) -> UiResult<()> {
        let node = self.node_mut(id)?;
        if !matches!(node.widget, Widget::List { .. }) {
            return Err(UiError::InvalidValue);
        }
        node.rows = (!rows.is_empty()).then_some(ListRows { rows, drop: None });
        Ok(())
    }

    /// Shows where something dragged over the list would land: beside or in
    /// a row.
    pub fn set_list_drop(&mut self, id: NodeId, drop: Option<(usize, TreeDrop)>) -> UiResult<()> {
        let rows = self.node_mut(id)?.rows.as_mut();
        rows.ok_or(UiError::InvalidValue)?.drop = drop;
        Ok(())
    }

    /// The row of a [`Widget::List`] under a point in physical units, and
    /// which part of it.
    pub fn list_row_at(&self, id: NodeId, point: Vec2) -> Option<(usize, ListRowPart)> {
        let rect = self.layout_entries().iter().find(|e| e.id == id)?.rect;
        if !rect.contains(point) {
            return None;
        }
        let index = self.list_index_at(id, point)?;
        let node = self.node(id)?;
        let Some(row) = node.rows.as_ref().and_then(|r| r.rows.get(index)) else {
            return Some((index, ListRowPart::Label));
        };
        let scale = self.scale();
        let start = rect.x + (self.theme().padding + row.indent) * scale;
        let arrow = start - GAP * scale..start + (ARROW + GAP / 2.0) * scale;
        if row.open.is_some() && arrow.contains(&point.x) {
            return Some((index, ListRowPart::Arrow));
        }
        let mut right = rect.x + rect.width - self.theme().padding * scale;
        for (i, icon) in row.end.iter().enumerate().rev() {
            let left = right - (icon.size + GAP) * scale;
            if (left..right + GAP * scale / 2.0).contains(&point.x) {
                return Some((index, ListRowPart::End(i)));
            }
            right = left;
        }
        Some((index, ListRowPart::Label))
    }

    /// Paints a row at `rect` that has looks.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn paint_list_row(
        &self,
        out: &mut Vec<PaintCommand>,
        node: &UiNode,
        rect: Rect,
        index: usize,
        text: &str,
        selected: bool,
        font: f32,
        measure: &dyn TextMeasure,
        color: Color,
    ) -> bool {
        let Some(row) = node.rows.as_ref().and_then(|r| r.rows.get(index)) else {
            return false;
        };
        let (theme, scale) = (self.theme(), self.scale());
        if row.selected && !selected {
            out.push(PaintCommand::Rect {
                rect,
                color: theme.selection,
            });
        }
        let color = row.color.filter(|_| node.enabled).unwrap_or(color);
        let mut x = rect.x + (theme.padding + row.indent) * scale;
        if let Some(open) = row.open {
            self.paint_icon(out, &Icon::new(arrow(open)).sized(ARROW), rect, x, color);
        }
        x += (ARROW + GAP) * scale;
        if let Some(icon) = &row.icon {
            self.paint_icon(out, icon, rect, x, color);
            x += (icon.size + GAP * 1.5) * scale;
        }
        let mut right = rect.x + rect.width - theme.padding * scale;
        for icon in row.end.iter().rev() {
            right -= icon.size * scale;
            self.paint_icon(out, icon, rect, right, color);
            right -= GAP * scale;
        }
        let room = (right - x).max(0.0);
        let shown = crate::shorten_text(measure, text, TextStyle::Body, font, room);
        self.text(
            out,
            x,
            line_top(measure, rect, TextStyle::Body, font),
            &shown,
            font,
            TextStyle::Body,
            color,
        );
        true
    }

    /// Paints where something dragged would land, over the rows.
    pub(crate) fn paint_list_drop(
        &self,
        out: &mut Vec<PaintCommand>,
        node: &UiNode,
        rect: Rect,
        scroll: usize,
    ) {
        let Some(rows) = &node.rows else { return };
        let Some((index, place)) = rows.drop.filter(|(i, _)| *i >= scroll) else {
            return;
        };
        let (theme, scale) = (self.theme(), self.scale());
        let height = theme.row_height * scale;
        let top = rect.y + (index - scroll) as f32 * height;
        if top + height > rect.y + rect.height + 1.0 {
            return;
        }
        let indent = rows.rows.get(index).map_or(0.0, |r| r.indent);
        let x = rect.x + (theme.padding + indent) * scale;
        let width = (rect.x + rect.width - x).max(0.0);
        let line = 2.0 * scale;
        match place {
            TreeDrop::Into => out.push(PaintCommand::Border {
                rect: Rect::new(rect.x, top, rect.width, height),
                width: line,
                color: theme.accent,
            }),
            TreeDrop::Before | TreeDrop::After => {
                let y = if place == TreeDrop::Before {
                    top
                } else {
                    top + height
                };
                out.push(PaintCommand::Rect {
                    rect: Rect::new(x, y - line / 2.0, width, line),
                    color: theme.accent,
                });
            }
        }
    }
}
