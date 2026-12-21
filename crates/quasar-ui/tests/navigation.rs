//! Directional focus (#144), hover policy (#145), half-open hit tests
//! (#146) and `Ui: Sync` (#147).

use quasar_ui::{
    ActionId, Edges, FocusNavigation, HoverPolicy, Layer, LayoutItem, Length, MonospaceMeasure,
    NodeId, PanelLayout, Rect, StackDirection, Theme, Ui, UiFrame, UiInput, UiText, Vec2, Widget,
};

fn update(ui: &mut Ui, input: UiInput) -> UiFrame {
    ui.update(
        &input,
        Rect::new(0.0, 0.0, 400.0, 300.0),
        1.0,
        Edges::ZERO,
        &MonospaceMeasure,
        1.0 / 60.0,
    )
}

fn button(n: u32) -> Widget {
    Widget::Button {
        text: UiText::literal(format!("B{n}")),
        action: Some(ActionId(u64::from(n))),
    }
}

/// A two-column grid of 2x3 buttons, 100x30 each, 10 apart:
/// ```text
/// 0 1
/// 2 3
/// 4 5
/// ```
fn grid() -> (Ui, Vec<NodeId>) {
    let mut ui = Ui::new(Theme::retro());
    let root = ui.add_root(
        Widget::Panel {
            layout: PanelLayout::Grid {
                columns: 2,
                gap: 10.0,
            },
            padding: Edges::ZERO,
            clip: true,
            scrollable: false,
        },
        LayoutItem::size(Length::fixed(210.0), Length::fixed(110.0)),
        Layer::Normal,
        false,
    );
    let ids = (0..6)
        .map(|n| {
            ui.add_child(
                root,
                button(n),
                LayoutItem::size(Length::fixed(100.0), Length::fixed(30.0)),
            )
            .unwrap()
        })
        .collect();
    update(&mut ui, UiInput::default());
    (ui, ids)
}

fn rect(ui: &Ui, id: NodeId) -> Rect {
    ui.layout_entries()
        .iter()
        .find(|entry| entry.id == id)
        .unwrap()
        .rect
}

fn key(ui: &mut Ui, set: impl Fn(&mut UiInput)) {
    let mut input = UiInput::default();
    set(&mut input);
    update(ui, input);
}

#[test]
fn tree_order_is_the_default_and_left_right_do_not_move_focus() {
    let (mut ui, ids) = grid();
    assert_eq!(ui.focus_navigation(), FocusNavigation::TreeOrder);
    ui.focus(Some(ids[0]));
    key(&mut ui, |i| i.right = true);
    assert_eq!(ui.focused(), Some(ids[0]));
    key(&mut ui, |i| i.down = true);
    assert_eq!(ui.focused(), Some(ids[1]), "down is next in tree order");
}

#[test]
fn directional_arrows_move_across_a_grid() {
    let (mut ui, ids) = grid();
    ui.set_focus_navigation(FocusNavigation::Directional);
    // Nothing focused: Down starts from the top edge, Left from the right.
    ui.focus(None);
    key(&mut ui, |i| i.down = true);
    assert_eq!(ui.focused(), Some(ids[0]));
    key(&mut ui, |i| i.right = true);
    assert_eq!(ui.focused(), Some(ids[1]));
    key(&mut ui, |i| i.down = true);
    assert_eq!(ui.focused(), Some(ids[3]));
    key(&mut ui, |i| i.down = true);
    assert_eq!(ui.focused(), Some(ids[5]));
    key(&mut ui, |i| i.down = true);
    assert_eq!(ui.focused(), Some(ids[5]), "nothing below: focus stays");
    key(&mut ui, |i| i.left = true);
    assert_eq!(ui.focused(), Some(ids[4]));
    key(&mut ui, |i| i.up = true);
    assert_eq!(ui.focused(), Some(ids[2]));
    key(&mut ui, |i| i.right = true);
    assert_eq!(ui.focused(), Some(ids[3]));
    ui.focus(None);
    key(&mut ui, |i| i.left = true);
    assert_eq!(
        ui.focused(),
        Some(ids[1]),
        "left with nothing focused: right edge, top first"
    );
}

#[test]
fn directional_prefers_overlap_then_nearest_edge() {
    // A wide toolbar button above two list buttons: Up from either list
    // button reaches the toolbar; Down from the toolbar picks the one whose
    // centre is closest.
    let mut ui = Ui::new(Theme::retro());
    let root = ui.add_root(
        Widget::Panel {
            layout: PanelLayout::Absolute,
            padding: Edges::ZERO,
            clip: false,
            scrollable: false,
        },
        LayoutItem::fill(),
        Layer::Normal,
        false,
    );
    let at = |ui: &mut Ui, n, x, y, w| {
        ui.add_child(
            root,
            button(n),
            LayoutItem::size(Length::fixed(w), Length::fixed(20.0)).with_offset(Vec2::new(x, y)),
        )
        .unwrap()
    };
    let toolbar = at(&mut ui, 0, 0.0, 0.0, 300.0);
    let left = at(&mut ui, 1, 0.0, 100.0, 100.0);
    let right = at(&mut ui, 2, 200.0, 100.0, 100.0);
    // Far right and above-ish, not overlapping horizontally with `left`.
    let side = at(&mut ui, 3, 350.0, 60.0, 40.0);
    update(&mut ui, UiInput::default());
    ui.set_focus_navigation(FocusNavigation::Directional);
    ui.focus(Some(left));
    key(&mut ui, |i| i.up = true);
    assert_eq!(
        ui.focused(),
        Some(toolbar),
        "overlapping beats nearer `side`"
    );
    key(&mut ui, |i| i.down = true);
    assert_eq!(
        ui.focused(),
        Some(left),
        "tie on gap: smaller centre offset"
    );
    key(&mut ui, |i| i.right = true);
    assert_eq!(ui.focused(), Some(right));
    key(&mut ui, |i| i.right = true);
    assert_eq!(ui.focused(), Some(side), "no overlap: nearest edge");
}

#[test]
fn focus_follows_hover_by_default_and_independent_keeps_them_apart() {
    let (mut ui, ids) = grid();
    let over = |ui: &Ui, id| rect(ui, id).center();
    ui.focus(Some(ids[0]));
    let p = over(&ui, ids[3]);
    update(&mut ui, UiInput::default().with_pointer(p.x, p.y));
    assert_eq!(ui.focused(), Some(ids[3]), "hover focuses by default");

    let (mut ui, ids) = grid();
    ui.set_hover_policy(HoverPolicy::Independent);
    ui.focus(Some(ids[0]));
    let p = over(&ui, ids[3]);
    update(&mut ui, UiInput::default().with_pointer(p.x, p.y));
    assert_eq!(ui.focused(), Some(ids[0]), "hover never focuses");
    assert!(ui.node(ids[3]).unwrap().state.hovered);
    // Keyboard navigation keeps the hover highlight where the pointer is.
    let mut input = UiInput::default().with_pointer(p.x, p.y);
    input.next = true;
    update(&mut ui, input);
    assert_eq!(ui.focused(), Some(ids[1]));
    assert!(ui.node(ids[3]).unwrap().state.hovered);
    assert_eq!(ui.node(ids[1]).unwrap().state.focus_t, 1.0);
    // A click still focuses.
    update(&mut ui, UiInput::default().with_pointer(p.x, p.y).pressed());
    assert_eq!(ui.focused(), Some(ids[3]));
}

#[test]
fn hit_testing_is_half_open() {
    let r = Rect::new(10.0, 20.0, 30.0, 40.0);
    assert!(r.contains(Vec2::new(10.0, 20.0)));
    assert!(!r.contains(Vec2::new(40.0, 30.0)), "right edge is outside");
    assert!(!r.contains(Vec2::new(20.0, 60.0)), "bottom edge is outside");
    assert!(r.contains_inclusive(Vec2::new(40.0, 60.0)));

    // Two buttons sharing an edge: a pointer on it hovers only the second.
    let mut ui = Ui::new(Theme::retro());
    ui.set_hover_policy(HoverPolicy::Independent);
    let root = ui.add_root(
        Widget::Panel {
            layout: PanelLayout::Stack {
                direction: StackDirection::Horizontal,
                gap: 0.0,
            },
            padding: Edges::ZERO,
            clip: false,
            scrollable: false,
        },
        LayoutItem::fill(),
        Layer::Normal,
        false,
    );
    let a = ui
        .add_child(
            root,
            button(1),
            LayoutItem::size(Length::fixed(50.0), Length::fixed(20.0)),
        )
        .unwrap();
    let b = ui
        .add_child(
            root,
            button(2),
            LayoutItem::size(Length::fixed(50.0), Length::fixed(20.0)),
        )
        .unwrap();
    update(&mut ui, UiInput::default());
    let edge = rect(&ui, a).right();
    assert_eq!(edge, rect(&ui, b).x);
    update(&mut ui, UiInput::default().with_pointer(edge, 10.0));
    assert!(!ui.node(a).unwrap().state.hovered);
    assert!(ui.node(b).unwrap().state.hovered);
    let far = rect(&ui, b).right();
    update(&mut ui, UiInput::default().with_pointer(far, 10.0));
    assert!(!ui.node(b).unwrap().state.hovered, "the far edge misses");
}

#[test]
fn ui_is_send_and_sync() {
    fn shared<T: Send + Sync>() {}
    shared::<Ui>();
}

/// Wraps around a grid of `columns` in tree order, and records what it saw.
struct Wrapping {
    columns: usize,
    seen: std::sync::Mutex<Vec<Vec<NodeId>>>,
}

impl quasar_ui::FocusNavigator for Wrapping {
    fn next(
        &self,
        from: Option<(NodeId, Rect)>,
        candidates: &[(NodeId, Rect)],
        direction: quasar_ui::FocusDirection,
        _viewport: Rect,
    ) -> Option<NodeId> {
        use quasar_ui::FocusDirection;
        self.seen
            .lock()
            .unwrap()
            .push(candidates.iter().map(|(id, _)| *id).collect());
        let (from, _) = from?;
        // Every focusable node, in tree order, with the focused one put back.
        let mut all: Vec<NodeId> = candidates.iter().map(|(id, _)| *id).collect();
        all.push(from);
        all.sort();
        let at = all.iter().position(|id| *id == from)? as i64;
        let step = match direction {
            FocusDirection::Right => 1,
            FocusDirection::Left => -1,
            FocusDirection::Down => self.columns as i64,
            FocusDirection::Up => -(self.columns as i64),
        };
        Some(all[(at + step).rem_euclid(all.len() as i64) as usize])
    }
}

#[test]
fn a_game_navigator_picks_the_arrow_target() {
    let (mut ui, ids) = grid();
    let navigator = std::sync::Arc::new(Wrapping {
        columns: 2,
        seen: Default::default(),
    });
    ui.set_focus_navigator(Some(navigator.clone()));
    ui.set_enabled(ids[3], false).unwrap();
    update(&mut ui, UiInput::default());
    ui.focus(Some(ids[1]));
    key(&mut ui, |i| i.right = true);
    assert_eq!(ui.focused(), Some(ids[2]), "wraps to the next row");
    key(&mut ui, |i| i.up = true);
    assert_eq!(ui.focused(), Some(ids[0]));
    key(&mut ui, |i| i.up = true);
    assert_eq!(ui.focused(), Some(ids[4]), "wraps to the bottom");
    for seen in navigator.seen.lock().unwrap().iter() {
        assert!(!seen.contains(&ids[3]), "disabled nodes are not candidates");
    }
    // Back to the built-in rule.
    ui.set_focus_navigator(None);
    ui.set_focus_navigation(FocusNavigation::Directional);
    key(&mut ui, |i| i.up = true);
    assert_eq!(ui.focused(), Some(ids[2]));
}

/// Adds the grid of [`grid`] to `ui` again, keyed `b0`..`b5`.
fn rebuild(ui: &mut Ui) -> Vec<NodeId> {
    let root = ui.add_root(
        Widget::Panel {
            layout: PanelLayout::Grid {
                columns: 2,
                gap: 10.0,
            },
            padding: Edges::ZERO,
            clip: true,
            scrollable: false,
        },
        LayoutItem::size(Length::fixed(210.0), Length::fixed(110.0)),
        Layer::Normal,
        false,
    );
    (0..6)
        .map(|n| {
            let id = ui
                .add_child(
                    root,
                    button(n),
                    LayoutItem::size(Length::fixed(100.0), Length::fixed(30.0)),
                )
                .unwrap();
            ui.set_key(id, Some(format!("b{n}"))).unwrap();
            id
        })
        .collect()
}

#[test]
fn removing_the_focused_node_leaves_a_focus_anchor() {
    // Directional: arrows move from the removed node's rectangle.
    for (arrow, expected) in [(0, 2), (1, 5), (2, 1)] {
        let (mut ui, ids) = grid();
        ui.set_focus_navigation(FocusNavigation::Directional);
        ui.focus(Some(ids[3]));
        let was = rect(&ui, ids[3]);
        ui.remove(ids[3]).unwrap();
        update(&mut ui, UiInput::default());
        assert_eq!(ui.focused(), None);
        let anchor = ui.focus_anchor().unwrap();
        assert_eq!((anchor.rect, anchor.order), (was, Some(3)));
        assert!(ui.node(ids[3]).is_none());
        key(&mut ui, |i| match arrow {
            0 => i.left = true,
            1 => i.down = true,
            _ => i.up = true,
        });
        assert_eq!(ui.focused(), Some(ids[expected]), "arrow {arrow}");
        assert!(ui.focus_anchor().is_none(), "cleared once focus lands");
    }
    // Tree order: next is the node now in its place, previous the one
    // before it.
    for (next, expected) in [(true, 4), (false, 2)] {
        let (mut ui, ids) = grid();
        ui.focus(Some(ids[3]));
        ui.remove(ids[3]).unwrap();
        update(&mut ui, UiInput::default());
        key(&mut ui, |i| {
            i.next = next;
            i.previous = !next;
        });
        assert_eq!(ui.focused(), Some(ids[expected]));
    }
    // Pointer input clears the anchor; then arrows start as from nothing.
    let (mut ui, ids) = grid();
    ui.focus(Some(ids[3]));
    ui.remove(ids[3]).unwrap();
    update(
        &mut ui,
        UiInput {
            pointer: Some(Vec2::new(390.0, 290.0)),
            ..UiInput::default()
        },
    );
    assert!(ui.focus_anchor().is_none());
}

#[test]
fn a_rebuilt_node_with_the_same_key_takes_focus() {
    let mut ui = Ui::new(Theme::retro());
    let ids = rebuild(&mut ui);
    update(&mut ui, UiInput::default());
    ui.focus(Some(ids[4]));
    // Rebuild in place: everything goes, then comes back with new ids.
    ui.clear();
    assert!(ui.roots().is_empty() && ui.focused().is_none());
    assert_eq!(ui.focus_anchor().unwrap().key.as_deref(), Some("b4"));
    let again = rebuild(&mut ui);
    assert_ne!(again[4], ids[4]);
    update(&mut ui, UiInput::default());
    assert_eq!(ui.focused(), Some(again[4]), "restored with no input");
    assert!(ui.focus_anchor().is_none());
    assert_eq!(ui.node_with_key("b4"), Some(again[4]));
    assert_eq!(ui.key(again[4]), Some("b4"));
    // A rebuild without that key keeps the anchor for the arrows.
    ui.clear();
    let mut partial = rebuild(&mut ui);
    ui.remove(partial.remove(4)).unwrap();
    update(&mut ui, UiInput::default());
    assert_eq!(ui.focused(), None);
    assert!(ui.focus_anchor().is_some());
    // A fresh Ui takes the old one's memory.
    let memory = {
        ui.focus(Some(partial[1]));
        ui.focus_memory().unwrap()
    };
    let mut fresh = Ui::new(Theme::retro());
    fresh.set_focus_anchor(Some(memory));
    let built = rebuild(&mut fresh);
    update(&mut fresh, UiInput::default());
    assert_eq!(fresh.focused(), Some(built[1]));
}

#[test]
fn a_game_navigator_sees_the_anchor_as_a_detached_node() {
    let (mut ui, ids) = grid();
    #[derive(Default)]
    struct From(std::sync::Mutex<Vec<Option<(NodeId, Rect)>>>);
    impl quasar_ui::FocusNavigator for From {
        fn next(
            &self,
            from: Option<(NodeId, Rect)>,
            candidates: &[(NodeId, Rect)],
            direction: quasar_ui::FocusDirection,
            viewport: Rect,
        ) -> Option<NodeId> {
            self.0.lock().unwrap().push(from);
            quasar_ui::DirectionalNavigator.next(from, candidates, direction, viewport)
        }
    }
    let from = std::sync::Arc::new(From::default());
    ui.set_focus_navigator(Some(from.clone()));
    ui.focus(Some(ids[0]));
    let was = rect(&ui, ids[0]);
    ui.remove(ids[0]).unwrap();
    update(&mut ui, UiInput::default());
    key(&mut ui, |i| i.right = true);
    // The grid reflowed: node 2 now sits right of where node 0 was.
    assert_eq!(ui.focused(), Some(ids[2]));
    assert_eq!(
        from.0.lock().unwrap().as_slice(),
        &[Some((NodeId::DETACHED, was))]
    );
}
