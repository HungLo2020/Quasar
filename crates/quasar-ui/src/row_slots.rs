//! Rows made of widgets in a [`Widget::VirtualList`]: the part of
//! [`DataList`](crate::data_list::DataList) that [`Ui`] lays out, paints and
//! gives keys to.
use crate::math::{Rect, Vec2};
use crate::paint::PaintCommand;
use crate::paint_widgets::Painted;
use crate::selection::RowMove;
use crate::tree::TreeDrop;
use crate::widget::*;
use crate::{ScrollBarPlace, Ui, UiNode};

/// Room for the fold arrow of a row, in logical units.
pub(crate) const FOLD: f32 = 16.0;

/// A key for a list with rows of widgets ([`UiEvent::RowKey`]), which
/// [`DataList::handle`](crate::data_list::DataList::handle) acts on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RowKey {
    /// The arrows, Page Up and Down, Home and End.
    Move(RowMove),
    /// Ctrl+A.
    SelectAll,
    /// The space bar.
    Toggle,
    /// Enter, or the button of a controller that activates.
    Open,
    /// Right (`true`) and Left in a tree.
    Fold(bool),
    /// A screen reader clicks this row.
    Click(usize),
}

/// A row that has a node.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct RowSlot {
    pub node: NodeId,
    pub row: usize,
    /// Its place in the whole list and its height, in logical units.
    pub top: f64,
    pub height: f32,
    pub indent: f32,
    /// The arrow before it.
    pub open: Option<bool>,
    /// How deep it is in a tree.
    pub level: Option<usize>,
    pub selected: bool,
    pub cursor: bool,
}

impl RowSlot {
    /// Whether laying out again would put it elsewhere.
    pub fn moved_from(&self, old: &Self) -> bool {
        (self.node, self.row, self.top, self.height, self.indent)
            != (old.node, old.row, old.top, old.height, old.indent)
    }
}

/// Where dragged rows would land, in logical units from the top.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct DropMark {
    pub top: f64,
    pub height: f32,
    pub indent: f32,
    pub place: TreeDrop,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct RowSlots {
    pub slots: Vec<RowSlot>,
    /// The height of all rows, in logical units.
    pub height: f64,
    /// Left and Right fold rows.
    pub folds: bool,
    pub drop: Option<DropMark>,
}

impl Ui {
    /// The height of everything in a virtual list, in physical units.
    pub(crate) fn virtual_height(&self, node: &UiNode) -> f32 {
        match (&node.slots, &node.widget) {
            (Some(slots), _) => (slots.height * f64::from(self.scale)) as f32,
            (
                None,
                Widget::VirtualList {
                    rows, row_height, ..
                },
            ) => *rows as f32 * row_height * self.scale,
            _ => 0.0,
        }
    }

    /// Each row of widgets with the rectangle it gets in the list's `rect`.
    pub(crate) fn placed_rows<'a>(
        &self,
        node: &'a UiNode,
        rect: Rect,
    ) -> impl Iterator<Item = (&'a RowSlot, Rect)> + use<'a> {
        let scale = f64::from(self.scale);
        let scroll = f64::from(node.scroll.y);
        let slots = node.slots.iter().flat_map(|slots| &slots.slots);
        slots.map(move |slot| {
            let y = rect.y + (slot.top * scale - scroll) as f32;
            let height = slot.height * scale as f32;
            (slot, Rect::new(rect.x, y, rect.width, height))
        })
    }

    /// The width that the list's scroll bar takes from its rows.
    pub(crate) fn row_bar_width(&self, node: &UiNode, rect: Rect) -> f32 {
        if self.virtual_height(node) <= rect.height + 0.5 {
            return 0.0;
        }
        match node.scroll_bar {
            Some(bar) => match bar.place {
                ScrollBarPlace::Right(gap) => (bar.width + gap).max(0.0) * self.scale,
                ScrollBarPlace::Middle(_) => 0.0,
            },
            None => self.theme.scroll_bar * self.scale,
        }
    }

    /// The list whose row `id` is in, `id` itself being one that does
    /// nothing with a press, such as a label with a tooltip.
    pub(crate) fn pressed_through(&self, id: NodeId) -> NodeId {
        let mut at = id;
        while let Some(node) = self.nodes.get(&at) {
            if node.slots.is_some() {
                return at;
            }
            if node.widget.focusable()
                || node.pointer_events
                || node.drag_source.is_some()
                || matches!(node.widget, Widget::Custom { .. })
            {
                break;
            }
            let Some(parent) = node.parent else { break };
            at = parent;
        }
        id
    }

    /// The list and the row that `id` is the node of.
    pub(crate) fn slot_of(&self, id: NodeId) -> Option<(NodeId, &RowSlot)> {
        let list = self.nodes.get(&id)?.parent?;
        let slots = self.nodes.get(&list)?.slots.as_ref()?;
        let slot = slots.slots.iter().find(|slot| slot.node == id)?;
        Some((list, slot))
    }

    /// Gives the keys to a focused list with rows of widgets. Returns what
    /// is left of the input when it took some.
    pub(crate) fn row_keys(&mut self, input: &UiInput, frame: &mut UiFrame) -> Option<UiInput> {
        let id = self.focus?;
        let slots = self.nodes.get(&id)?.slots.as_ref()?;
        let folds = slots.folds;
        let keys = [
            (input.up, RowKey::Move(RowMove::By(-1))),
            (input.down, RowKey::Move(RowMove::By(1))),
            (input.page_up, RowKey::Move(RowMove::Page(-1))),
            (input.page_down, RowKey::Move(RowMove::Page(1))),
            (input.home, RowKey::Move(RowMove::First)),
            (input.end, RowKey::Move(RowMove::Last)),
            (input.left && folds, RowKey::Fold(false)),
            (input.right && folds, RowKey::Fold(true)),
            (input.select_all, RowKey::SelectAll),
            (input.text == " ", RowKey::Toggle),
            (input.activate, RowKey::Open),
        ];
        let modifiers = input.active_modifiers();
        let before = frame.events.len();
        let pressed = keys.into_iter().filter(|(pressed, _)| *pressed);
        let events = pressed.map(|(_, key)| UiEvent::RowKey { id, key, modifiers });
        frame.events.extend(events);
        if frame.events.len() == before {
            return None;
        }
        frame.consumed = true;
        frame.consumed_keyboard = true;
        Some(UiInput {
            up: false,
            down: false,
            page_up: false,
            page_down: false,
            home: false,
            end: false,
            left: input.left && !folds,
            right: input.right && !folds,
            select_all: false,
            text: String::new(),
            activate: false,
            ..input.clone()
        })
    }

    /// Paints what is behind the rows: which are selected, under the pointer
    /// or where the keys are, and the arrows.
    pub(crate) fn paint_row_slots(&self, at: &Painted, out: &mut Vec<PaintCommand>) {
        let &Painted {
            node, entry, paint, ..
        } = at;
        let Some(slots) = &node.slots else { return };
        let (theme, scale, rect) = (&self.theme, self.scale, entry.rect);
        let over = node.state.hovered || self.pointer_hover == Some(node.id);
        let pointer = self.last_pointer.filter(|_| over);
        let focused = node.state.focus_t > 0.5;
        let mut shown = false;
        for (slot, row) in self.placed_rows(node, rect) {
            if row.bottom() <= rect.y || row.y >= rect.bottom() {
                continue;
            }
            if slot.selected {
                out.push(PaintCommand::Rect {
                    rect: row,
                    color: theme.selection,
                });
            } else if pointer.is_some_and(|p| row.contains(p)) {
                out.push(PaintCommand::Rect {
                    rect: row,
                    color: paint.button_hover.with_alpha(90),
                });
            }
            if slot.cursor && focused {
                shown = true;
                out.push(PaintCommand::Border {
                    rect: row,
                    width: scale.max(1.0),
                    color: theme.focus,
                });
            }
            if let Some(open) = slot.open {
                let x = row.x + (slot.indent - FOLD * 0.5) * scale;
                let center = Vec2::new(x, row.center().y);
                crate::paint_widgets::arrow(out, center, open, scale, paint.dim_text);
            }
        }
        if node.state.focus_t > 0.01 && !shown {
            self.paint_outline(rect, theme.focus, out);
        }
        let Some(mark) = slots.drop else { return };
        let scroll = f64::from(node.scroll.y);
        let top = rect.y + (mark.top * f64::from(scale) - scroll) as f32;
        let height = mark.height * scale;
        let line = 2.0 * scale;
        match mark.place {
            TreeDrop::Into => out.push(PaintCommand::Border {
                rect: Rect::new(rect.x, top, rect.width, height),
                width: line,
                color: theme.accent,
            }),
            place => {
                let after = if place == TreeDrop::After {
                    height
                } else {
                    0.0
                };
                let x = rect.x + mark.indent * scale;
                let y = (top + after - line * 0.5).clamp(rect.y, rect.bottom() - line);
                out.push(PaintCommand::Rect {
                    rect: Rect::new(x, y, (rect.right() - x).max(0.0), line),
                    color: theme.accent,
                });
            }
        }
    }
}
