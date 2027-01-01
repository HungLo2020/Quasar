//! The option list of a [`Widget::Select`] while it is open.
use crate::math::{Rect, Vec2};
use crate::paint::{PaintCommand, line_top};
use crate::theme::{Color, TextStyle};
use crate::ui::list_visible_rows;
use crate::widget::*;
use crate::{TextMeasure, Ui};

/// The open option list of a [`Widget::Select`], in physical pixels.
pub(crate) struct Dropdown {
    pub id: NodeId,
    pub rect: Rect,
    /// The height of an option.
    pub row: f32,
    /// Where the first option shown begins.
    top: f32,
    /// The options that fit in the window.
    pub shown: std::ops::Range<usize>,
}

impl Dropdown {
    pub fn option_rect(&self, index: usize) -> Option<Rect> {
        let place = index.checked_sub(self.shown.start)?;
        let y = self.top + place as f32 * self.row;
        (index < self.shown.end).then(|| Rect::new(self.rect.x, y, self.rect.width, self.row))
    }

    fn option_at(&self, point: Vec2) -> Option<usize> {
        let mut shown = self.shown.clone();
        shown.find(|index| {
            self.option_rect(*index)
                .is_some_and(|option| option.contains(point))
        })
    }
}

impl Ui {
    /// The [`Widget::Select`] whose option list is open, if any.
    pub fn open_select(&self) -> Option<NodeId> {
        self.select_open
    }

    /// Opens a [`Widget::Select`]'s option list, or closes it with `None`.
    /// Games that rebuild their UI carry it over with
    /// [`open_select`](Self::open_select) and this.
    pub fn set_open_select(&mut self, id: Option<NodeId>) {
        let before = self.select_open;
        self.select_open = id.filter(|id| {
            matches!(
                self.nodes.get(id).map(|node| &node.widget),
                Some(Widget::Select { options, .. }) if !options.is_empty()
            )
        });
        if self.select_open != before {
            self.select_scroll = 0;
            self.show_selected_option();
        }
    }

    /// Scrolls the open option list as little as it takes to show the
    /// selected option.
    fn show_selected_option(&mut self) {
        let node = self.select_open.and_then(|id| self.nodes.get(&id));
        let Some(Widget::Select { selected, .. }) = node.map(|node| &node.widget) else {
            return;
        };
        // Before the first layout nothing says how many it will show.
        let shown = self.select_dropdown().map_or(1..2, |list| list.shown);
        let least = (selected + 1).saturating_sub(shown.len());
        self.select_scroll = shown.start.clamp(least, *selected);
    }

    pub(crate) fn select_dropdown(&self) -> Option<Dropdown> {
        let id = self.select_open?;
        let node = self.nodes.get(&id)?;
        let Widget::Select { options, .. } = &node.widget else {
            return None;
        };
        let entry = self.layout.iter().find(|entry| entry.id == id)?;
        let row = self.theme.row_height * self.scale;
        let pad = 4.0 * self.scale;
        let view = self.viewport;
        let count = list_visible_rows(view.height - pad * 2.0, row).min(options.len());
        let first = self.select_scroll.min(options.len() - count);
        let width = entry.rect.width.max(120.0 * self.scale);
        let height = count as f32 * row + pad * 2.0;
        let below = entry.rect.y + entry.rect.height;
        let y = if below + height <= view.y + view.height || entry.rect.y - height < view.y {
            below.min((view.y + view.height - height).max(view.y))
        } else {
            entry.rect.y - height
        };
        let x = entry.rect.x.min(view.x + view.width - width).max(view.x);
        Some(Dropdown {
            id,
            rect: Rect::new(x, y, width, height),
            row,
            top: y + pad,
            shown: first..first + count,
        })
    }

    /// Where option `index` of the open option list is (physical pixels).
    /// `None` for an option that is scrolled out of view.
    pub fn select_option_rect(&self, id: NodeId, index: usize) -> Option<Rect> {
        let list = self.select_dropdown().filter(|list| list.id == id)?;
        list.option_rect(index)
    }

    /// Input while a Select's option list is open. `true` when the list
    /// took the input (nothing else sees it this frame).
    pub(crate) fn select_dropdown_input(&mut self, input: &UiInput, frame: &mut UiFrame) -> bool {
        let Some(list) = self.select_dropdown() else {
            self.select_open = None;
            return false;
        };
        let (id, rect) = (list.id, list.rect);
        let visible = self
            .nodes
            .get(&id)
            .is_some_and(|node| node.visible && node.enabled);
        if !visible {
            self.select_open = None;
            return false;
        }
        if input.pointer.is_some() {
            self.last_pointer = input.pointer;
        }
        let any_button = crate::PointerButton::ALL
            .iter()
            .any(|button| input.button(*button).pressed);
        if !input.access.is_empty() {
            for request in &input.access {
                let closes = matches!(request, crate::AccessRequest::Click(_))
                    && self.select_open == Some(request.target());
                if closes || request.target() != id {
                    self.select_open = None;
                }
                if !closes {
                    self.access_request(request, frame);
                }
            }
            self.show_selected_option();
        } else if input.cancel || input.activate {
            self.select_open = None;
        } else if any_button {
            self.select_open = None;
            if input.primary_pressed
                && let Some(pointer) = input.pointer
                && rect.contains(pointer)
                && let Some(index) = list.option_at(pointer)
            {
                self.choose(id, index, frame);
            }
        } else if input.up || input.down {
            self.adjust_selection(id, if input.down { 1 } else { -1 }, frame);
            self.show_selected_option();
        } else {
            // The wheel scrolls and pointer moves repaint the hover highlight;
            // the rest waits.
            frame.consumed_pointer = input.pointer.is_some_and(|p| rect.contains(p));
            if frame.consumed_pointer {
                let lines = self.scroll_lines(input).y;
                let first = list.shown.start as i64 + self.wheel_rows(id, lines);
                self.select_scroll = first.max(0) as usize;
            }
            frame.consumed = frame.consumed_pointer;
            return true;
        }
        frame.consumed = true;
        frame.consumed_pointer = true;
        frame.consumed_keyboard = true;
        true
    }

    /// The open [`Widget::Select`] option list, over everything else.
    pub(crate) fn paint_select_dropdown(
        &self,
        measure: &dyn TextMeasure,
        out: &mut Vec<PaintCommand>,
    ) {
        let Some(list) = self.select_dropdown() else {
            return;
        };
        let rect = list.rect;
        let Some(node) = self.nodes.get(&list.id) else {
            return;
        };
        let Widget::Select {
            options, selected, ..
        } = &node.widget
        else {
            return;
        };
        let theme = &self.theme;
        let scale = self.scale;
        let font = self.text_size(node, TextStyle::Body) * scale;
        let padding = theme.padding * scale;
        let pad = 4.0 * scale;
        out.push(PaintCommand::PushClip(self.viewport));
        // A soft shadow, the list, its border.
        out.push(PaintCommand::Rect {
            rect: Rect::new(
                rect.x + 2.0 * scale,
                rect.y + 3.0 * scale,
                rect.width,
                rect.height,
            ),
            color: Color::rgba(0, 0, 0, 70),
        });
        out.push(PaintCommand::Rect {
            rect,
            color: theme.panel_alt,
        });
        out.push(PaintCommand::Border {
            rect,
            width: theme.border_width.max(1.0) * scale,
            color: theme.button_hover,
        });
        let hover = self.last_pointer.filter(|p| rect.contains(*p));
        let paint = Paint::new(theme, None, None, true);
        for index in list.shown.clone() {
            let (Some(option), Some(at)) = (options.get(index), list.option_rect(index)) else {
                continue;
            };
            let row_rect = Rect::new(at.x + pad, at.y, at.width - pad * 2.0, at.height);
            let hovered = hover.is_some_and(|p| at.contains(p));
            if hovered || index == *selected {
                out.push(PaintCommand::Rect {
                    rect: row_rect,
                    color: if hovered {
                        theme.selection
                    } else {
                        theme.button_hover
                    },
                });
            }
            self.text(
                out,
                row_rect.x + padding,
                line_top(measure, row_rect, TextStyle::Body, font),
                self.resolve_text(option),
                font,
                TextStyle::Body,
                if index == *selected {
                    paint.accent
                } else {
                    paint.text
                },
            );
        }
        if list.shown.len() < options.len() {
            // How far it is scrolled.
            let part = |rows: usize| (rect.height - pad * 2.0) * rows as f32 / options.len() as f32;
            let width = 2.0 * scale;
            out.push(PaintCommand::Rect {
                rect: Rect::new(
                    rect.right() - (pad + width) * 0.5,
                    rect.y + pad + part(list.shown.start),
                    width,
                    part(list.shown.len()),
                ),
                color: theme.dim_text,
            });
        }
        out.push(PaintCommand::PopClip);
    }
}
