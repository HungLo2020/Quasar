//! Panes with handles between them.
use quasar_ui::split::*;
use quasar_ui::*;

fn limits(size: PaneSize, min: f32, max: f32) -> PaneLimits {
    PaneLimits {
        size,
        min,
        max,
        folded: false,
    }
}

#[test]
fn sizes_fill_the_room_within_their_limits() {
    use PaneSize::{Fixed, Share};
    let any = f32::INFINITY;
    let (one, two) = (limits(Share(1.0), 0.0, any), limits(Share(2.0), 0.0, any));
    assert_eq!(pane_sizes(&[one, two], 300.0), [100.0, 200.0]);
    assert_eq!(pane_sizes(&[one, one, one], 100.0), [33.0, 34.0, 33.0]);
    let side = limits(Fixed(80.0), 50.0, any);
    assert_eq!(pane_sizes(&[side, one], 300.0), [80.0, 220.0]);
    // One share is held at a limit and the others share what that leaves.
    let least = limits(Share(1.0), 120.0, any);
    assert_eq!(pane_sizes(&[least, one, one], 300.0), [120.0, 90.0, 90.0]);
    let most = limits(Share(1.0), 0.0, 60.0);
    assert_eq!(pane_sizes(&[most, one, one], 300.0), [60.0, 120.0, 120.0]);
    // Too little room: fixed ones down to their least, then all of them.
    assert_eq!(pane_sizes(&[side, least], 180.0), [60.0, 120.0]);
    assert_eq!(pane_sizes(&[side, least], 85.0), [25.0, 60.0]);
    assert_eq!(pane_sizes(&[side, least], 0.0), [0.0, 0.0]);
    // Nobody shares: the last one fills the room.
    assert_eq!(pane_sizes(&[side, side], 300.0), [80.0, 220.0]);
    let folded = PaneLimits {
        folded: true,
        ..side
    };
    assert_eq!(pane_sizes(&[side, one, folded], 300.0), [80.0, 220.0, 0.0]);
    assert_eq!(pane_sizes(&[folded, folded], 300.0), [0.0, 0.0]);
    assert_eq!(pane_sizes(&[], 300.0), [0.0_f32; 0]);
    let broken = limits(Fixed(f32::NAN), 10.0, any);
    assert_eq!(pane_sizes(&[broken, one], 300.0), [10.0, 290.0]);
}

struct Page {
    ui: Ui,
    panes: SplitPanes,
    news: Vec<SplitEvent>,
    window: Rect,
    scale: f32,
}

/// A row of a list, a middle with two parts, and settings.
fn menu() -> Panes {
    Panes::row([
        Pane::fixed("parts", 200.0).at_least(100.0).foldable(),
        Pane::share("middle", 1.0)
            .at_least(150.0)
            .with(Panes::column([
                Pane::share("view", 3.0),
                Pane::share("stats", 1.0).at_least(50.0),
            ])),
        Pane::fixed("settings", 200.0)
            .at_least(120.0)
            .at_most(300.0),
    ])
}

impl Page {
    fn new(panes: Panes, window: Rect, scale: f32) -> Self {
        let mut ui = Ui::new(Theme::modern());
        let panel = Widget::Panel {
            layout: PanelLayout::default(),
            padding: Edges::ZERO,
            clip: true,
            scrollable: false,
        };
        let page = ui.add_root(panel, LayoutItem::fill(), Layer::Normal, false);
        let handles = HandleSize {
            gap: 10.0,
            ..HandleSize::default()
        };
        let mut panes = SplitPanes::new(panes).with_handles(handles);
        panes.attach(&mut ui, page, LayoutItem::fill()).unwrap();
        for (name, id) in [("in parts", "parts"), ("in stats", "stats")] {
            let button = Widget::Button {
                text: UiText::literal(name),
                action: None,
            };
            let node = panes.pane(id).unwrap();
            ui.add_child(node, button, LayoutItem::auto()).unwrap();
        }
        let mut page = Self {
            ui,
            panes,
            news: Vec::new(),
            window,
            scale,
        };
        page.frame(UiInput::default());
        page
    }

    fn frame(&mut self, input: UiInput) {
        let (window, scale) = (self.window, self.scale);
        let measure = &MonospaceMeasure;
        let frame = (self.ui).update(&input, window, scale, Edges::ZERO, measure, 0.016);
        for event in &frame.events {
            self.news.extend(self.panes.handle(&self.ui, event));
        }
        if self.panes.refresh(&mut self.ui).unwrap() {
            self.ui.layout(window, scale, Edges::ZERO, measure);
        }
        assert!(
            !self.panes.refresh(&mut self.ui).unwrap(),
            "it settles at once"
        );
    }

    fn rect(&self, name: &str) -> [f32; 4] {
        let rect = self.ui.rect(self.panes.pane(name).unwrap()).unwrap();
        [rect.x, rect.y, rect.width, rect.height]
    }

    fn widths(&self) -> [f32; 3] {
        ["parts", "middle", "settings"].map(|name| {
            let rect = self.panes.pane(name).and_then(|id| self.ui.rect(id));
            rect.map_or(0.0, |rect| rect.width)
        })
    }

    fn pointer(&mut self, x: f32, y: f32, down: bool, pressed: bool) {
        self.frame(UiInput {
            pointer: Some(Vec2::new(x, y)),
            primary_down: down,
            primary_pressed: pressed,
            primary_released: !down,
            ..UiInput::default()
        });
    }

    fn drag(&mut self, from: [f32; 2], to: [f32; 2]) {
        self.pointer(from[0], from[1], true, true);
        self.pointer(to[0], to[1], true, false);
        self.pointer(to[0], to[1], false, false);
        for _ in 0..40 {
            self.frame(UiInput::default());
        }
    }

    fn key(&mut self, set: impl FnOnce(&mut UiInput)) {
        let mut input = UiInput::default();
        set(&mut input);
        self.frame(input);
    }
}

const WINDOW: Rect = Rect::new(0.0, 0.0, 820.0, 410.0);

#[test]
fn three_panes_follow_the_window() {
    let mut page = Page::new(menu(), WINDOW, 1.0);
    assert_eq!(page.widths(), [200.0, 400.0, 200.0]);
    assert_eq!(page.rect("view"), [210.0, 0.0, 400.0, 300.0]);
    assert_eq!(page.rect("stats"), [210.0, 310.0, 400.0, 100.0]);
    page.window.width = 620.0;
    page.frame(UiInput::default());
    assert_eq!(page.widths(), [200.0, 200.0, 200.0]);
    // The middle is at its least size, so the sides give way.
    page.window.width = 500.0;
    page.frame(UiInput::default());
    assert_eq!(page.widths(), [161.0, 150.0, 169.0]);
    page.window = WINDOW;
    page.frame(UiInput::default());
    assert_eq!(page.widths(), [200.0, 400.0, 200.0]);
}

#[test]
fn handles_are_dragged_within_the_limits() {
    let mut page = Page::new(menu(), WINDOW, 1.0);
    page.pointer(205.0, 50.0, false, false);
    let cursor = |page: &Page| page.ui.cursor_at(page.ui.pointer());
    assert_eq!(cursor(&page), CursorHint::ResizeHorizontal);
    page.pointer(205.0, 50.0, true, true);
    page.pointer(255.0, 50.0, true, false);
    assert_eq!(page.widths(), [250.0, 350.0, 200.0], "under the pointer");
    // Too far at once: it stops, and the pointer still has it.
    page.pointer(700.0, 50.0, true, false);
    assert_eq!(page.widths(), [450.0, 150.0, 200.0]);
    assert_eq!(cursor(&page), CursorHint::ResizeHorizontal);
    page.pointer(305.0, 50.0, true, false);
    page.pointer(305.0, 50.0, false, false);
    assert_eq!(page.widths(), [300.0, 300.0, 200.0]);
    assert_eq!(page.news.last(), Some(&SplitEvent::Settled));
    assert_eq!(page.news.len(), 4);
    page.drag([615.0, 50.0], [100.0, 50.0]);
    assert_eq!(
        page.widths(),
        [300.0, 200.0, 300.0],
        "no larger than it may be"
    );
    // Up and down in the middle, and nothing else moves.
    page.drag([400.0, 305.0], [400.0, 395.0]);
    assert_eq!(page.rect("stats"), [310.0, 360.0, 200.0, 50.0]);
    assert_eq!(page.widths(), [300.0, 200.0, 300.0]);
    // The shares hold when the window changes.
    page.window.height = 210.0;
    page.frame(UiInput::default());
    assert_eq!(page.rect("stats")[3], 50.0);
}

#[test]
fn a_double_click_and_a_key_put_sizes_back() {
    let mut page = Page::new(menu(), WINDOW, 1.0);
    page.drag([205.0, 50.0], [255.0, 50.0]);
    page.drag([400.0, 305.0], [400.0, 205.0]);
    for down in [true, false, true, false] {
        page.pointer(255.0, 50.0, down, down);
    }
    assert_eq!(page.widths(), [200.0, 400.0, 200.0]);
    page.ui.focus(page.panes.handle_after("view"));
    page.key(|input| input.delete = true);
    assert_eq!(page.rect("view")[3], 300.0);
    page.key(|input| input.up = true);
    page.panes.set_folded("parts", true);
    page.panes.reset();
    assert!(!page.panes.is_folded("parts"));
    page.key(|_| {});
    assert_eq!(page.rect("view")[3], 300.0);
}

#[test]
fn keys_move_and_fold() {
    let mut page = Page::new(menu(), WINDOW, 1.0);
    let handle = page.panes.handle_after("parts");
    page.ui.focus(handle);
    page.key(|input| input.right = true);
    page.key(|input| (input.right, input.shift) = (true, true));
    assert_eq!(page.widths(), [260.0, 340.0, 200.0]);
    page.key(|input| input.home = true);
    assert_eq!(page.widths(), [100.0, 500.0, 200.0]);
    page.key(|input| input.end = true);
    assert_eq!(page.widths(), [450.0, 150.0, 200.0]);
    page.news.clear();
    page.key(|input| input.activate = true);
    assert_eq!(page.widths(), [0.0, 600.0, 200.0]);
    let folded = |folded| SplitEvent::Folded {
        pane: "parts".into(),
        folded,
    };
    assert_eq!(page.news, [folded(true), SplitEvent::Settled]);
    assert_eq!(page.ui.focused(), handle, "it can bring it back");
    // What is in it can't be reached.
    assert_eq!(page.ui.focus_order().len(), 4);
    page.key(|input| input.activate = true);
    assert_eq!(page.widths(), [450.0, 150.0, 200.0]);
    // Up and down are not this handle's: they move the focus on.
    page.key(|input| input.down = true);
    assert_ne!(page.ui.focused(), handle);
    // Settings can't be folded.
    page.ui.focus(page.panes.handle_after("middle"));
    page.news.clear();
    page.key(|input| input.activate = true);
    assert!(page.news.is_empty());
}

#[test]
fn a_pane_folds_when_it_is_dragged_away_and_comes_back() {
    let mut page = Page::new(menu(), WINDOW, 1.0);
    page.drag([205.0, 50.0], [80.0, 50.0]);
    assert_eq!(page.widths(), [100.0, 500.0, 200.0]);
    page.drag([105.0, 50.0], [20.0, 50.0]);
    assert!(page.panes.is_folded("parts"));
    assert_eq!(page.widths(), [0.0, 600.0, 200.0]);
    page.drag([5.0, 50.0], [165.0, 50.0]);
    assert_eq!(page.widths(), [160.0, 440.0, 200.0]);
}

#[test]
fn it_works_at_any_scale_and_keeps_its_state() {
    let window = Rect::new(0.0, 0.0, 1230.0, 615.0);
    let mut page = Page::new(menu(), window, 1.5);
    assert_eq!(page.widths(), [300.0, 600.0, 300.0]);
    page.drag([307.0, 50.0], [382.0, 50.0]);
    assert_eq!(page.widths(), [375.0, 525.0, 300.0]);
    page.panes.set_folded("settings", true);
    let state = page.panes.state();
    assert_eq!(state["parts"].size, PaneSize::Fixed(250.0));
    let mut other = Page::new(menu(), WINDOW, 1.0);
    other.panes.set_state(&state);
    let wrong = PaneState {
        size: PaneSize::Fixed(f32::NAN),
        folded: false,
    };
    other.panes.set_state(&SplitState::from([
        ("view".into(), wrong),
        ("gone".into(), wrong),
    ]));
    other.frame(UiInput::default());
    assert_eq!(other.widths(), [250.0, 550.0, 0.0]);
    assert_eq!(other.rect("view")[3], 300.0);
}

#[cfg(feature = "serde")]
#[test]
fn its_state_is_readable_text() {
    let mut page = Page::new(menu(), WINDOW, 1.0);
    page.panes.set_folded("parts", true);
    let text = serde_json::to_string(&page.panes.state()).unwrap();
    assert!(
        text.contains(r#""parts":{"size":{"fixed":200.0},"folded":true}"#),
        "{text}"
    );
    let state: SplitState = serde_json::from_str(&text).unwrap();
    assert_eq!(state, page.panes.state());
}

#[test]
fn a_screen_reader_moves_a_handle() {
    let mut page = Page::new(menu(), WINDOW, 1.0);
    let tree = page.ui.access_tree();
    let handle = tree.find("Between parts and middle").unwrap();
    assert_eq!(handle.role, AccessRole::Splitter);
    let range = handle.range.unwrap();
    assert_eq!((range.value, range.min, range.max), (200.0, 100.0, 450.0));
    let id = handle.id;
    page.key(|input| {
        input.access = vec![AccessRequest::SetValue(id, UiValue::Float(120.0))];
    });
    assert_eq!(page.widths()[0], 120.0);
    page.key(|input| input.access = vec![AccessRequest::Increment(id)]);
    assert_eq!(page.widths()[0], 130.0);
}
