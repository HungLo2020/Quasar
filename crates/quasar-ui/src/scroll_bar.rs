//! Scroll bars: where they are, their looks, and dragging them.
//!
//! A bar lies over the right edge of a scrollable panel, list or virtual list
//! that holds more than fits, when [`Theme::scroll_bar`](crate::Theme) is
//! above 0. [`Ui::set_scroll_bar`] gives one a bar of its own.
use crate::paint::fill_rounded;
use crate::ui::list_visible_rows;
use crate::{
    Color, LayoutEntry, NodeId, PaintCommand, Rect, SpriteSlice, SpriteStyle, Ui, UiError, UiFrame,
    UiInput, UiResult, Vec2, Widget,
};

/// Where a [`ScrollBar`] is, from left to right, in logical units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ScrollBarPlace {
    /// Its right edge is this far from the right edge of the widget.
    Right(f32),
    /// Its left edge is this far to the right of the widget's middle: beside
    /// rows that are in a column in the middle.
    Middle(f32),
}

/// The scroll bar of one panel, list or virtual list
/// ([`Ui::set_scroll_bar`]). All lengths are in logical units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollBar {
    pub width: f32,
    pub place: ScrollBarPlace,
    /// The picture behind the thumb.
    pub track: Option<SpriteSlice>,
    /// The pictures of the thumb, over the whole width. Without any it is
    /// drawn in the theme's colours.
    pub thumb: SpriteStyle,
    /// The least length of the thumb.
    pub shortest: f32,
    /// The thumb is always this much shorter than the track.
    pub spare: f32,
    /// Whether a press beside the thumb brings it there. Otherwise it only
    /// takes hold of it.
    pub jumps: bool,
}

impl ScrollBar {
    /// One like those of [`Theme::scroll_bar`](crate::Theme::scroll_bar): at
    /// the right edge, in the theme's colours.
    pub const fn new(width: f32) -> Self {
        Self {
            width,
            place: ScrollBarPlace::Right(0.0),
            track: None,
            thumb: SpriteStyle {
                normal: None,
                hovered: None,
                pressed: None,
                disabled: None,
                focused: None,
            },
            shortest: width * 3.0,
            spare: 0.0,
            jumps: true,
        }
    }

    fn is_valid(&self) -> bool {
        let (ScrollBarPlace::Right(at) | ScrollBarPlace::Middle(at)) = self.place;
        let lengths = [self.width, self.shortest, self.spare];
        at.is_finite() && lengths.iter().all(|l| l.is_finite() && *l >= 0.0)
    }
}

/// A bar in window coordinates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Bar {
    pub(crate) node: NodeId,
    track: Rect,
    thumb: Rect,
    /// The scroll offset at the end: pixels, or rows in a list.
    end: f32,
    clip: Rect,
    look: ScrollBar,
}

/// A scroll bar that shows, for a game that paints its nodes itself
/// ([`Ui::shown_scroll_bars`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ShownScrollBar {
    /// What it scrolls.
    pub node: NodeId,
    /// It is painted right after this one of the
    /// [painted nodes](Ui::painted_nodes), the last that it lies over.
    pub after: NodeId,
    pub track: Rect,
    pub thumb: Rect,
    /// The pointer is on it or drags it.
    pub is_active: bool,
}

/// The bar that is being dragged, and where on it the pointer took it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Held {
    pub(crate) node: NodeId,
    grip: f32,
}

impl Ui {
    /// Gives a panel, list or virtual list a scroll bar of its own, instead
    /// of that of the theme. A width of 0 is none at all, and `None` the
    /// theme's again.
    pub fn set_scroll_bar(&mut self, id: NodeId, bar: Option<ScrollBar>) -> UiResult<()> {
        let node = self.node_mut(id)?;
        let scrolls = matches!(
            node.widget,
            Widget::Panel { .. } | Widget::List { .. } | Widget::VirtualList { .. }
        );
        if !scrolls || bar.is_some_and(|bar| !bar.is_valid()) {
            return Err(UiError::InvalidValue);
        }
        node.scroll_bar = bar;
        self.own_scroll_bars |= bar.is_some();
        Ok(())
    }

    fn has_scroll_bars(&self) -> bool {
        self.own_scroll_bars || self.theme().scroll_bar > 0.0
    }

    /// The panel or list whose scroll bar is at `point`.
    pub fn scroll_bar_at(&self, point: Vec2) -> Option<NodeId> {
        self.bar_at(point).map(|bar| bar.node)
    }

    fn bar_at(&self, point: Vec2) -> Option<Bar> {
        if !self.has_scroll_bars() {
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
        let node = self.node(entry.id)?;
        let of_theme = || ScrollBar::new(self.theme().scroll_bar);
        let look = node.scroll_bar.unwrap_or_else(of_theme);
        let width = look.width * scale;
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
        let x = match look.place {
            ScrollBarPlace::Right(gap) => rect.x + rect.width - gap * scale - width,
            ScrollBarPlace::Middle(aside) => rect.x + rect.width * 0.5 + aside * scale,
        };
        let track = Rect::new(x, rect.y, width, rect.height);
        let height = (rect.height * seen / all)
            .max(look.shortest * scale)
            .min(rect.height - look.spare * scale)
            .max(0.0);
        let y = rect.y + (rect.height - height) * (at / end).clamp(0.0, 1.0);
        Some(Bar {
            node: entry.id,
            track,
            thumb: Rect::new(track.x, y, width, height),
            end,
            clip: entry.clip,
            look,
        })
    }

    /// The bars, each with the place in the layout of the last node that it
    /// lies over.
    pub(crate) fn scroll_bars(&self) -> Vec<(usize, Bar)> {
        if !self.has_scroll_bars() {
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
                .last();
            out.push((index + last.map_or(0, |(i, _)| i), bar));
        }
        out
    }

    /// The scroll bars that show, in window coordinates.
    pub fn shown_scroll_bars(&self) -> Vec<ShownScrollBar> {
        let bars = self.scroll_bars();
        if bars.is_empty() {
            return Vec::new();
        }
        // What is scrolled out of view isn't painted, so nothing can be
        // painted after it.
        let painted: Vec<NodeId> = self.painted_nodes().map(|p| p.node.id).collect();
        let bars = bars.into_iter().filter_map(|(_, bar)| {
            let from = painted.iter().position(|id| *id == bar.node)?;
            let inside = painted[from..].iter();
            let after = inside
                .take_while(|id| self.is_descendant_or_self(**id, bar.node))
                .last()?;
            Some(ShownScrollBar {
                node: bar.node,
                after: *after,
                track: bar.track,
                thumb: bar.thumb,
                is_active: self.is_held(&bar) || self.is_near(&bar),
            })
        });
        bars.collect()
    }

    fn is_held(&self, bar: &Bar) -> bool {
        self.scroll_held.is_some_and(|h| h.node == bar.node)
    }

    fn is_near(&self, bar: &Bar) -> bool {
        self.last_pointer.is_some_and(|p| bar.track.contains(p))
    }

    pub(crate) fn paint_scroll_bar(&self, bar: &Bar, out: &mut Vec<PaintCommand>) {
        let (held, near) = (self.is_held(bar), self.is_near(bar));
        out.push(PaintCommand::PushClip(bar.clip));
        if let Some(track) = bar.look.track {
            out.push(PaintCommand::slice(bar.track, track, self.scale()));
        }
        if let Some(thumb) = bar.look.thumb.for_state(true, held, near, false) {
            out.push(PaintCommand::slice(bar.thumb, thumb, self.scale()));
            out.push(PaintCommand::PopClip);
            return;
        }
        let Color { r, g, b, .. } = self.theme().dim_text;
        let color = Color::rgba(r, g, b, if held || near { 190 } else { 95 });
        let gap = (bar.thumb.width * 0.2).floor();
        let thumb = Rect::new(
            bar.thumb.x + gap,
            bar.thumb.y + gap,
            bar.thumb.width - gap * 2.0,
            bar.thumb.height - gap * 2.0,
        );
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
            let grip = if bar.thumb.contains(point) || !bar.look.jumps {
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
        assert_eq!(ui.scroll_bars(), [(3, ui.scroll_bars()[0].1)]);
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
    fn a_game_places_and_dresses_a_bar() {
        let (mut ui, list) = ui(Widget::VirtualList {
            rows: 50,
            row_height: 20.0,
            selected: None,
            action: None,
        });
        ui.set_theme(Theme::modern());
        let start = |ui: &Ui| ui.node(list).unwrap().scroll.y;
        frame(&mut ui, (155.0, 50.0), false, false);
        assert!(ui.scroll_bars().is_empty());
        let slice = |image| SpriteSlice::whole(image);
        let look = ScrollBar {
            place: ScrollBarPlace::Middle(50.0),
            track: Some(slice(1)),
            thumb: SpriteStyle::uniform(slice(2)).with_pressed(slice(3)),
            shortest: 32.0,
            jumps: false,
            ..ScrollBar::new(6.0)
        };
        ui.set_scroll_bar(list, Some(look)).unwrap();
        assert_eq!(ui.scroll_bar_at(Vec2::new(149.0, 50.0)), None);
        assert_eq!(ui.scroll_bar_at(Vec2::new(151.0, 50.0)), Some(list));
        assert_eq!(ui.scroll_bar_at(Vec2::new(197.0, 50.0)), None);
        let pictures = |ui: &Ui| {
            let paint = ui.paint_list(&MonospaceMeasure);
            let slices = paint.into_iter().filter_map(|c| match c {
                PaintCommand::Sprite { rect, image, .. } => Some((image, rect)),
                _ => None,
            });
            slices.collect::<Vec<_>>()
        };
        let track = Rect::new(150.0, 0.0, 6.0, 100.0);
        let thumb = Rect::new(150.0, 0.0, 6.0, 32.0);
        assert_eq!(pictures(&ui), [(1, track), (2, thumb)]);

        // A press below the thumb moves nothing, and a drag goes on from there.
        frame(&mut ui, (153.0, 60.0), true, true);
        assert_eq!(start(&ui), 0.0);
        assert_eq!(pictures(&ui)[1].0, 3);
        frame(&mut ui, (153.0, 77.0), true, false);
        assert!((start(&ui) - 900.0 / 4.0).abs() < 0.01, "{}", start(&ui));
        frame(&mut ui, (153.0, 77.0), false, false);

        // The thumb leaves some of the track free, however little is hidden.
        let few = ScrollBar {
            shortest: 200.0,
            spare: 8.0,
            place: ScrollBarPlace::Right(4.0),
            ..look
        };
        ui.set_scroll_bar(list, Some(few)).unwrap();
        let [(_, track), (_, thumb)] = pictures(&ui)[..] else {
            panic!("a track and a thumb");
        };
        assert_eq!((track.x, thumb.height), (190.0, 92.0));

        let bad = ScrollBar::new(f32::NAN);
        assert!(ui.set_scroll_bar(list, Some(bad)).is_err());
        ui.set_scroll_bar(list, None).unwrap();
        assert!(ui.scroll_bars().is_empty());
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
