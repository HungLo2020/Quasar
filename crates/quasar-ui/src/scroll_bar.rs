//! Scroll bars: where they are, their looks, and dragging them.
//!
//! A bar lies over the right edge of a scrollable panel, list or virtual list
//! that holds more than fits, when [`Theme::scroll_bar`](crate::Theme) is
//! above 0.
use crate::paint::fill_rounded;
use crate::ui::list_visible_rows;
use crate::{Color, LayoutEntry, NodeId, PaintCommand, Rect, Ui, UiFrame, UiInput, Vec2, Widget};

/// A bar in window coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Bar {
    node: NodeId,
    track: Rect,
    thumb: Rect,
    /// The scroll offset at the end: pixels, or rows in a list.
    end: f32,
    clip: Rect,
}

/// The bar that is being dragged, and where on it the pointer took it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Held {
    pub(crate) node: NodeId,
    grip: f32,
}

impl Ui {
    /// The panel or list whose scroll bar is at `point`.
    pub fn scroll_bar_at(&self, point: Vec2) -> Option<NodeId> {
        self.bar_at(point).map(|bar| bar.node)
    }

    fn bar_at(&self, point: Vec2) -> Option<Bar> {
        if self.theme().scroll_bar <= 0.0 {
            return None;
        }
        let on_top = self.layout_entries().iter().rev().find(|e| {
            e.clip.contains(point)
                && e.rect.contains(point)
                && self.node(e.id).is_some_and(|n| n.visible)
        })?;
        let id = self.scrollable_at(point)?;
        let entry = self.layout_entries().iter().find(|e| e.id == id)?;
        self.bar_of(entry)
            .filter(|bar| bar.track.contains(point) && bar.clip.contains(point))
            .filter(|_| self.is_descendant_or_self(on_top.id, id))
    }

    fn bar_of(&self, entry: &LayoutEntry) -> Option<Bar> {
        let scale = self.scale();
        let width = self.theme().scroll_bar * scale;
        let node = self.node(entry.id)?;
        let rect = entry.rect;
        // How much there is, how much is seen, and where that starts.
        let (all, seen, at) = match &node.widget {
            Widget::Panel {
                scrollable: true, ..
            } => (
                self.content_sizes.get(&entry.id)?.y,
                rect.height,
                node.scroll.y,
            ),
            Widget::List { items, scroll, .. } => {
                let rows = list_visible_rows(rect.height, self.theme().row_height * scale);
                (items.len() as f32, rows as f32, *scroll as f32)
            }
            Widget::VirtualList {
                rows, row_height, ..
            } => (
                *rows as f32 * row_height * scale,
                rect.height,
                node.scroll.y,
            ),
            _ => return None,
        };
        let end = all - seen;
        if width <= 0.0 || end < 1.0 {
            return None;
        }
        let track = Rect::new(rect.x + rect.width - width, rect.y, width, rect.height);
        let height = (rect.height * seen / all).max(width * 3.0).min(rect.height);
        let y = rect.y + (rect.height - height) * (at / end).clamp(0.0, 1.0);
        Some(Bar {
            node: entry.id,
            track,
            thumb: Rect::new(track.x, y, width, height),
            end,
            clip: entry.clip,
        })
    }

    /// The bars, each with the place in the layout of the last node in view
    /// that it lies over.
    pub(crate) fn scroll_bars(&self) -> Vec<(usize, Bar)> {
        if self.theme().scroll_bar <= 0.0 {
            return Vec::new();
        }
        let entries = self.layout_entries();
        let mut out = Vec::new();
        for (index, entry) in entries.iter().enumerate().filter(|(_, e)| e.in_view()) {
            if !self.node(entry.id).is_some_and(|n| n.visible) {
                continue;
            }
            let Some(bar) = self.bar_of(entry) else {
                continue;
            };
            let inside = entries[index..].iter().enumerate();
            let last = inside
                .take_while(|(_, e)| self.is_descendant_or_self(e.id, entry.id))
                .filter(|(_, e)| e.in_view() && self.node(e.id).is_some_and(|n| n.visible))
                .last();
            out.push((index + last.map_or(0, |(i, _)| i), bar));
        }
        out
    }

    pub(crate) fn paint_scroll_bar(&self, bar: &Bar, out: &mut Vec<PaintCommand>) {
        let held = self.scroll_held.is_some_and(|h| h.node == bar.node);
        let near = self.last_pointer.is_some_and(|p| bar.track.contains(p));
        let Color { r, g, b, .. } = self.theme().dim_text;
        let color = Color::rgba(r, g, b, if held || near { 190 } else { 95 });
        let gap = (bar.thumb.width * 0.2).floor();
        let thumb = Rect::new(
            bar.thumb.x + gap,
            bar.thumb.y + gap,
            bar.thumb.width - gap * 2.0,
            bar.thumb.height - gap * 2.0,
        );
        out.push(PaintCommand::PushClip(bar.clip));
        fill_rounded(out, thumb, color, thumb.width * 0.5);
        out.push(PaintCommand::PopClip);
    }

    /// Takes a press on a bar and what follows it. Returns whether the
    /// pointer was busy with one, and whether it scrolled.
    pub(crate) fn drag_scroll_bar(&mut self, input: &UiInput, frame: &mut UiFrame) -> Option<bool> {
        if input.primary_pressed
            && let Some(point) = input.pointer
            && let Some(bar) = self.bar_at(point)
        {
            // Beside the thumb, its middle comes to the pointer.
            let grip = if bar.thumb.contains(point) {
                point.y - bar.thumb.y
            } else {
                bar.thumb.height / 2.0
            };
            let node = bar.node;
            self.scroll_held = Some(Held { node, grip });
        }
        let held = self.scroll_held?;
        if !input.primary_down {
            self.scroll_held = None;
            if !input.primary_released {
                return None;
            }
        }
        frame.consumed = true;
        frame.consumed_pointer = true;
        let entry = self.layout_entries().iter().find(|e| e.id == held.node);
        let bar = entry.and_then(|entry| self.bar_of(entry));
        let (Some(bar), Some(point)) = (bar, input.pointer) else {
            return Some(false);
        };
        let room = bar.track.height - bar.thumb.height;
        if room <= 0.0 {
            return Some(false);
        }
        let part = ((point.y - held.grip - bar.track.y) / room).clamp(0.0, 1.0);
        let at = part * bar.end;
        let node = self.nodes.get_mut(&held.node)?;
        Some(match &mut node.widget {
            Widget::List { scroll, .. } => {
                *scroll = at.round() as usize;
                false
            }
            _ => {
                let moved = node.scroll.y != at;
                node.scroll.y = at;
                moved
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::*;

    const WINDOW: Rect = Rect {
        x: 0.0,
        y: 0.0,
        width: 200.0,
        height: 100.0,
    };

    fn ui(widget: Widget) -> (Ui, NodeId) {
        let mut theme = Theme::modern();
        theme.scroll_bar = 10.0;
        theme.row_height = 20.0;
        let mut ui = Ui::new(theme);
        let node = ui.add_root(widget, LayoutItem::fill(), Layer::Hud, false);
        (ui, node)
    }

    fn frame(ui: &mut Ui, at: (f32, f32), down: bool, pressed: bool) -> UiFrame {
        let input = UiInput {
            pointer: Some(Vec2::new(at.0, at.1)),
            primary_down: down,
            primary_pressed: pressed,
            ..UiInput::default()
        };
        ui.update(&input, WINDOW, 1.0, Edges::ZERO, &MonospaceMeasure, 0.016)
    }

    fn button(text: &str) -> Widget {
        Widget::Button {
            text: UiText::literal(text),
            action: Some(ActionId::new(1)),
        }
    }

    #[test]
    fn a_bar_scrolls_a_panel_and_covers_what_is_below() {
        let (mut ui, panel) = ui(Widget::Panel {
            layout: PanelLayout::Stack {
                direction: StackDirection::Vertical,
                gap: 0.0,
            },
            padding: Edges::ZERO,
            clip: true,
            scrollable: true,
        });
        let tall = LayoutItem::size(Length::Fill, Length::Fixed(100.0));
        for i in 0..3 {
            ui.add_child(panel, button(&i.to_string()), tall).unwrap();
        }
        frame(&mut ui, (195.0, 5.0), false, false);
        assert_eq!(ui.scroll_bar_at(Vec2::new(195.0, 5.0)), Some(panel));
        assert_eq!(ui.scroll_bar_at(Vec2::new(150.0, 5.0)), None);
        // Drawn last, over the buttons.
        let paint = ui.paint_list(&MonospaceMeasure);
        assert_eq!(ui.scroll_bars(), [(1, ui.scroll_bars()[0].1)]);
        let is_bar =
            |c: &PaintCommand| matches!(c, PaintCommand::Rect { rect, .. } if rect.x > 190.0);
        assert!(paint[paint.len() - 4..].iter().any(is_bar));

        // The thumb is a third: two thirds of the way for 200 of content.
        frame(&mut ui, (195.0, 5.0), true, true);
        frame(&mut ui, (195.0, 5.0 + 100.0 / 3.0), true, false);
        let scroll = ui.node(panel).unwrap().scroll.y;
        assert!((scroll - 100.0).abs() < 0.01, "{scroll}");
        // It stays in hand beside the bar, and stops at the end.
        frame(&mut ui, (20.0, 500.0), true, false);
        assert_eq!(ui.node(panel).unwrap().scroll.y, 200.0);
        let input = UiInput {
            pointer: Some(Vec2::new(195.0, 90.0)),
            primary_released: true,
            ..UiInput::default()
        };
        let done = ui.update(&input, WINDOW, 1.0, Edges::ZERO, &MonospaceMeasure, 0.016);
        assert!(done.events.is_empty() && done.consumed_pointer);
        frame(&mut ui, (195.0, 5.0), false, false);
        let scroll = ui.node(panel).unwrap().scroll.y;
        assert!(scroll > 170.0, "{scroll}");

        // A click beside the thumb brings it there.
        frame(&mut ui, (195.0, 2.0), true, true);
        assert_eq!(ui.node(panel).unwrap().scroll.y, 0.0);
    }

    #[test]
    fn a_list_has_a_bar_when_rows_are_left_out() {
        let list = |rows: usize| Widget::List {
            items: (0..rows).map(|i| UiText::literal(i.to_string())).collect(),
            selected: 0,
            scroll: 0,
            action: None,
        };
        let (mut short, node) = ui(list(5));
        frame(&mut short, (195.0, 5.0), false, false);
        assert!(short.scroll_bars().is_empty());
        let (mut long, _) = ui(list(50));
        frame(&mut long, (195.0, 99.0), true, true);
        assert_eq!(long.list_scroll(node), Some(45));
    }

    #[test]
    fn a_popup_covers_a_bar() {
        let (mut ui, _) = ui(Widget::VirtualList {
            rows: 100,
            row_height: 20.0,
            selected: None,
            action: None,
        });
        frame(&mut ui, (195.0, 5.0), false, false);
        assert!(ui.scroll_bar_at(Vec2::new(195.0, 5.0)).is_some());
        ui.add_root(button("over"), LayoutItem::fill(), Layer::Overlay, false);
        frame(&mut ui, (195.0, 5.0), false, false);
        assert!(ui.scroll_bar_at(Vec2::new(195.0, 5.0)).is_none());
    }
}
