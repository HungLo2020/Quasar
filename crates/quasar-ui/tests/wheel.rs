//! Mouse wheels count in lines, touchpads in pixels.
#![cfg(feature = "input")]
use quasar_input::InputState;
use quasar_ui::viewport::{ViewportEvent, viewport_events, viewport_widget};
use quasar_ui::*;

const VIEW: Rect = Rect {
    x: 0.0,
    y: 0.0,
    width: 200.0,
    height: 280.0,
};

/// Lines and pixels.
type Turn = ((f64, f64), (f64, f64));

/// A window with one widget that fills it, and the pointer over it.
struct Page {
    ui: Ui,
    id: NodeId,
    scale: f32,
    /// Whole frames instead of events in their order.
    snapshot: bool,
}

impl Page {
    fn new(scale: f32, snapshot: bool, widget: Widget) -> Self {
        let theme = Theme {
            row_height: 28.0,
            ..Theme::modern()
        };
        let mut ui = Ui::new(theme);
        let id = ui.add_root(widget, LayoutItem::fill(), Layer::Normal, false);
        let mut page = Self {
            ui,
            id,
            scale,
            snapshot,
        };
        page.turn(&[]);
        page
    }

    /// One frame with these turns of a wheel, in lines and in pixels.
    fn turn(&mut self, turns: &[Turn]) -> UiFrame {
        let mut input = InputState::default();
        input.cursor_moved(50.0, 50.0);
        for (lines, pixels) in turns {
            input.scroll(*lines, *pixels);
        }
        let (frame, bindings) = (input.frame(1), UiBindings::default());
        let (scale, measure) = (self.scale, &MonospaceMeasure);
        if self.snapshot {
            let input = from_frame_input(&frame, &bindings);
            (self.ui).update(&input, VIEW, scale, Edges::ZERO, measure, 0.016)
        } else {
            let events = events_from_frame_input(&frame, &bindings);
            (self.ui).apply_events(&events, VIEW, scale, Edges::ZERO, measure, 0.016)
        }
    }

    fn pixels(&mut self, x: f64, y: f64) -> UiFrame {
        self.turn(&[((0.0, 0.0), (x, y))])
    }

    fn lines(&mut self, y: f64) -> UiFrame {
        self.turn(&[((0.0, y), (0.0, 0.0))])
    }

    fn row(&self) -> usize {
        match &self.ui.node(self.id).unwrap().widget {
            Widget::List { scroll, .. } => *scroll,
            _ => unreachable!(),
        }
    }

    fn at(&self) -> Vec2 {
        self.ui.node(self.id).unwrap().scroll
    }
}

fn panel(scrollable: bool) -> Widget {
    Widget::Panel {
        layout: PanelLayout::Absolute,
        padding: Edges::ZERO,
        clip: true,
        scrollable,
    }
}

fn list() -> Widget {
    Widget::List {
        items: (0..100).map(|i| UiText::literal(i.to_string())).collect(),
        selected: 0,
        scroll: 0,
        action: None,
    }
}

#[test]
fn a_touchpad_scrolls_a_list_row_by_row() {
    for (scale, snapshot) in [(1.0, false), (1.0, true), (2.0, false), (2.0, true)] {
        let row = 28.0 * f64::from(scale);
        let mut page = Page::new(scale, snapshot, list());
        // Small steps add up, and none of them is a row by itself.
        for _ in 0..3 {
            for tenth in 1..=10 {
                let before = page.row();
                let frame = page.pixels(0.0, -row / 10.0);
                assert!(frame.consumed && frame.consumed_pointer);
                assert_eq!(page.row(), before + usize::from(tenth == 10));
            }
        }
        // A wheel turns whole rows, and a touchpad can too.
        page.lines(-2.0);
        page.pixels(0.0, -4.0 * row);
        assert_eq!(page.row(), 9);
        // Lines and pixels of one turn both count, once.
        page.turn(&[((0.0, -1.0), (0.0, -row))]);
        assert_eq!(page.row(), 11);
        // The other way starts anew.
        page.pixels(0.0, -row * 0.9);
        page.pixels(0.0, row * 0.9);
        assert_eq!(page.row(), 11);
        page.pixels(0.0, row * 0.1);
        assert_eq!(page.row(), 10);
        page.pixels(0.0, -row * 0.9);
        page.lines(1.0);
        assert_eq!(page.row(), 9);
        // Sideways does nothing to a list, and neither does going on at its
        // end, which the game may use.
        assert!(!page.pixels(-50.0, 0.0).consumed);
        page.pixels(0.0, 100.0 * row);
        assert_eq!(page.row(), 0);
        assert!(!page.pixels(0.0, 3.0).consumed);
        assert!(!page.lines(1.0).consumed);
    }
}

#[test]
fn events_keep_their_order() {
    let mut page = Page::new(1.0, false, list());
    // Up does nothing at the top, and then it goes down.
    let (up, down) = (((0.0, 0.0), (0.0, 84.0)), ((0.0, 0.0), (0.0, -84.0)));
    page.turn(&[up, down]);
    assert_eq!(page.row(), 3);
    page.turn(&[down, up]);
    assert_eq!(page.row(), 3);
}

#[test]
fn a_panel_follows_the_fingers() {
    for (scale, snapshot) in [(1.0, false), (2.0, true)] {
        let mut page = Page::new(scale, snapshot, panel(true));
        let inside = LayoutItem::size(Length::Fixed(900.0), Length::Fixed(900.0));
        page.ui.add_child(page.id, panel(false), inside).unwrap();
        page.turn(&[]);
        let close = |at: Vec2, x: f32, y: f32| {
            assert!((at.x - x).abs() < 0.01 && (at.y - y).abs() < 0.01, "{at:?}");
        };
        page.pixels(-7.0, -3.5);
        close(page.at(), 7.0, 3.5);
        page.pixels(4.0, 1.0);
        close(page.at(), 3.0, 2.5);
        page.turn(&[((0.0, -1.0), (0.0, -10.0))]);
        close(page.at(), 3.0, 12.5 + 28.0 * scale);
        page.pixels(f64::NAN, -5.0);
        close(page.at(), 3.0, 12.5 + 28.0 * scale);
    }
}

#[test]
fn custom_widgets_get_parts_of_lines() {
    let widget = viewport_widget(1, Vec2::new(200.0, 280.0));
    let mut page = Page::new(2.0, false, widget);
    page.ui.set_pointer_events(page.id, true).unwrap();
    let frame = page.turn(&[((0.0, 1.0), (0.0, 0.0)), ((0.0, 0.0), (14.0, -28.0))]);
    let deltas: Vec<Vec2> = viewport_events(&frame.events, page.id)
        .into_iter()
        .filter_map(|event| match event {
            ViewportEvent::Scrolled { delta, .. } => Some(delta),
            _ => None,
        })
        .collect();
    assert_eq!(deltas, [Vec2::new(0.0, 1.0), Vec2::new(0.25, -0.5)]);
}
