//! Full pointer input (#60) and game-drawn custom nodes (#59).
use quasar_ui::{
    ButtonState, DoubleClick, Edges, Layer, LayoutItem, Length, Modifiers, MonospaceMeasure,
    NodeId, PaintCommand, PanelLayout, PointerButton, Rect, StackDirection, Theme, Ui, UiEvent,
    UiFrame, UiInput, UiText, Vec2, Widget,
};

const DT: f32 = 1.0 / 60.0;

fn update_dt(ui: &mut Ui, input: UiInput, dt: f32) -> UiFrame {
    ui.update(
        &input,
        Rect::new(0.0, 0.0, 400.0, 300.0),
        1.0,
        Edges::ZERO,
        &MonospaceMeasure,
        dt,
    )
}

fn update(ui: &mut Ui, input: UiInput) -> UiFrame {
    update_dt(ui, input, DT)
}

fn stack(scrollable: bool) -> Widget {
    Widget::Panel {
        layout: PanelLayout::Stack {
            direction: StackDirection::Vertical,
            gap: 0.0,
        },
        padding: Edges::ZERO,
        clip: true,
        scrollable,
    }
}

fn slot(focusable: bool) -> Widget {
    Widget::Custom {
        kind: 7,
        size: Vec2::new(40.0, 40.0),
        focusable,
    }
}

fn rect(ui: &Ui, id: NodeId) -> Rect {
    ui.layout_entries()
        .iter()
        .find(|entry| entry.id == id)
        .unwrap()
        .rect
}

fn at(x: f32, y: f32) -> UiInput {
    UiInput::default().with_pointer(x, y)
}

fn press(button: PointerButton, x: f32, y: f32) -> UiInput {
    at(x, y).with_button(button, ButtonState::PRESSED)
}

fn release(button: PointerButton, x: f32, y: f32) -> UiInput {
    at(x, y).with_button(button, ButtonState::RELEASED)
}

/// A root with two 40x40 custom slots stacked vertically at (0,0) and (0,40).
fn slots() -> (Ui, NodeId, NodeId) {
    let mut ui = Ui::new(Theme::retro());
    let root = ui.add_root(stack(false), LayoutItem::fill(), Layer::Normal, false);
    let a = ui.add_child(root, slot(true), LayoutItem::auto()).unwrap();
    let b = ui.add_child(root, slot(true), LayoutItem::auto()).unwrap();
    update(&mut ui, UiInput::default());
    (ui, a, b)
}

#[test]
fn every_button_reports_press_and_release_with_node_local_positions() {
    let (mut ui, _, b) = slots();
    for button in PointerButton::ALL {
        let frame = update(&mut ui, press(button, 10.0, 55.0));
        assert!(
            frame.events.iter().any(|event| matches!(
                event,
                UiEvent::PointerPressed { id, button: pressed, position, clicks: 1, .. }
                    if *id == b && *pressed == button && *position == Vec2::new(10.0, 15.0)
            )),
            "{button:?} press: {:?}",
            frame.events
        );
        assert!(frame.consumed_pointer);
        let frame = update(&mut ui, release(button, 12.0, 58.0));
        assert!(
            frame.events.iter().any(|event| matches!(
                event,
                UiEvent::PointerReleased { id, button: released, inside: true, position, .. }
                    if *id == b && *released == button && *position == Vec2::new(12.0, 18.0)
            )),
            "{button:?} release: {:?}",
            frame.events
        );
        // Wait out the double-click window between buttons.
        update_dt(&mut ui, at(12.0, 58.0), 1.0);
    }
}

#[test]
fn releasing_outside_and_dragging_are_reported_to_the_pressed_node() {
    let (mut ui, a, _) = slots();
    update(&mut ui, press(PointerButton::Secondary, 5.0, 5.0));
    let frame = update(
        &mut ui,
        at(9.0, 7.0).with_button(PointerButton::Secondary, ButtonState::HELD),
    );
    assert!(frame.events.iter().any(|event| matches!(
        event,
        UiEvent::Dragged { id, button: PointerButton::Secondary, delta, position, .. }
            if *id == a && *delta == Vec2::new(4.0, 2.0) && *position == Vec2::new(9.0, 7.0)
    )));
    let frame = update(&mut ui, release(PointerButton::Secondary, 300.0, 200.0));
    assert!(frame.events.iter().any(|event| matches!(
        event,
        UiEvent::PointerReleased { id, inside: false, .. } if *id == a
    )));
}

#[test]
fn modifiers_travel_with_pointer_events_and_frames() {
    let (mut ui, a, _) = slots();
    let mods = Modifiers::SHIFT | Modifiers::CONTROL;
    let frame = update(
        &mut ui,
        press(PointerButton::Primary, 5.0, 5.0).with_modifiers(mods),
    );
    assert_eq!(frame.modifiers, mods);
    assert!(frame.events.iter().any(|event| matches!(
        event,
        UiEvent::PointerPressed { id, modifiers, .. } if *id == a && *modifiers == mods
    )));
    // The legacy shift flag still counts as Shift.
    let input = UiInput {
        shift: true,
        ..UiInput::default()
    };
    assert_eq!(input.active_modifiers(), Modifiers::SHIFT);
}

#[test]
fn double_clicks_respect_interval_distance_node_and_button() {
    let (mut ui, a, b) = slots();
    ui.set_double_click(DoubleClick {
        interval: 0.3,
        distance: 4.0,
    });
    let clicks = |frame: &UiFrame| {
        frame.events.iter().find_map(|event| match event {
            UiEvent::PointerPressed { clicks, .. } => Some(*clicks),
            _ => None,
        })
    };
    let double = |frame: &UiFrame| {
        frame
            .events
            .iter()
            .any(|event| matches!(event, UiEvent::DoubleClicked { .. }))
    };
    let first = update(&mut ui, press(PointerButton::Primary, 10.0, 10.0));
    assert_eq!(clicks(&first), Some(1));
    update(&mut ui, release(PointerButton::Primary, 10.0, 10.0));
    let second = update_dt(&mut ui, press(PointerButton::Primary, 12.0, 11.0), 0.1);
    assert_eq!(clicks(&second), Some(2));
    assert!(double(&second));
    assert!(second.events.iter().any(|event| matches!(
        event,
        UiEvent::DoubleClicked { id, button: PointerButton::Primary, .. } if *id == a
    )));
    update(&mut ui, release(PointerButton::Primary, 12.0, 11.0));
    let third = update_dt(&mut ui, press(PointerButton::Primary, 12.0, 11.0), 0.1);
    assert_eq!(clicks(&third), Some(3), "triple clicks keep counting");
    update(&mut ui, release(PointerButton::Primary, 12.0, 11.0));

    // Too slow.
    let slow = update_dt(&mut ui, press(PointerButton::Primary, 12.0, 11.0), 0.5);
    assert_eq!(clicks(&slow), Some(1));
    update(&mut ui, release(PointerButton::Primary, 12.0, 11.0));
    // Too far.
    let far = update_dt(&mut ui, press(PointerButton::Primary, 30.0, 11.0), 0.05);
    assert_eq!(clicks(&far), Some(1));
    update(&mut ui, release(PointerButton::Primary, 30.0, 11.0));
    // Another node.
    let other = update_dt(&mut ui, press(PointerButton::Primary, 30.0, 50.0), 0.05);
    assert!(
        other.events.iter().any(
            |event| matches!(event, UiEvent::PointerPressed { id, clicks: 1, .. } if *id == b)
        )
    );
    update(&mut ui, release(PointerButton::Primary, 30.0, 50.0));
    // Another button.
    let right = update_dt(&mut ui, press(PointerButton::Secondary, 30.0, 50.0), 0.05);
    assert_eq!(clicks(&right), Some(1));
    assert!(!double(&right));
}

#[test]
fn hover_enter_leave_and_scroll_events_name_the_node() {
    let (mut ui, a, b) = slots();
    let frame = update(&mut ui, at(5.0, 5.0));
    assert_eq!(frame.events, vec![UiEvent::HoverEnter { id: a }]);
    assert!(ui.node(a).unwrap().state.hovered);
    let frame = update(&mut ui, at(5.0, 45.0));
    let hover: Vec<_> = frame
        .events
        .iter()
        .filter(|event| {
            matches!(
                event,
                UiEvent::HoverEnter { .. } | UiEvent::HoverLeave { .. }
            )
        })
        .cloned()
        .collect();
    assert_eq!(
        hover,
        vec![UiEvent::HoverLeave { id: a }, UiEvent::HoverEnter { id: b }]
    );
    let frame = update(
        &mut ui,
        UiInput {
            scroll: Vec2::new(0.0, -1.0),
            ..at(5.0, 45.0)
        },
    );
    assert!(frame.events.contains(&UiEvent::Scrolled {
        id: b,
        delta: Vec2::new(0.0, -1.0),
        position: Vec2::new(5.0, 5.0),
        modifiers: Modifiers::NONE,
    }));
    let frame = update(&mut ui, UiInput::default());
    assert!(frame.events.contains(&UiEvent::HoverLeave { id: b }));
}

#[test]
fn built_in_widgets_report_pointer_events_only_when_opted_in() {
    let mut ui = Ui::new(Theme::retro());
    let root = ui.add_root(stack(false), LayoutItem::fill(), Layer::Normal, false);
    let label = ui
        .add_child(
            root,
            Widget::label(UiText::literal("item"), quasar_ui::TextStyle::Body),
            LayoutItem::size(Length::fixed(100.0), Length::fixed(20.0)),
        )
        .unwrap();
    update(&mut ui, UiInput::default());
    let frame = update(&mut ui, press(PointerButton::Secondary, 5.0, 5.0));
    assert!(frame.events.is_empty(), "{:?}", frame.events);
    update(&mut ui, release(PointerButton::Secondary, 5.0, 5.0));
    ui.set_pointer_events(label, true).unwrap();
    update_dt(&mut ui, UiInput::default(), 1.0);
    let frame = update(&mut ui, press(PointerButton::Secondary, 5.0, 5.0));
    assert!(frame.events.iter().any(|event| matches!(
        event,
        UiEvent::PointerPressed { id, button: PointerButton::Secondary, .. } if *id == label
    )));
}

#[test]
fn list_double_clicks_open_entries() {
    let mut ui = Ui::new(Theme::retro());
    let root = ui.add_root(stack(false), LayoutItem::fill(), Layer::Normal, false);
    let list = ui
        .add_child(
            root,
            Widget::List {
                items: vec![UiText::literal("one"), UiText::literal("two")],
                selected: 0,
                scroll: 0,
                action: None,
            },
            LayoutItem::size(Length::fixed(200.0), Length::fixed(100.0)),
        )
        .unwrap();
    update(&mut ui, UiInput::default());
    update(&mut ui, at(10.0, 30.0).pressed());
    update(
        &mut ui,
        UiInput {
            primary_released: true,
            ..at(10.0, 30.0)
        },
    );
    let frame = update(&mut ui, at(10.0, 30.0).pressed());
    assert!(frame.events.iter().any(|event| matches!(
        event,
        UiEvent::DoubleClicked { id, button: PointerButton::Primary, .. } if *id == list
    )));
}

#[test]
fn custom_nodes_hit_test_focus_activate_and_paint_as_slots() {
    let mut ui = Ui::new(Theme::retro());
    let root = ui.add_root(stack(false), LayoutItem::fill(), Layer::Normal, false);
    let a = ui.add_child(root, slot(true), LayoutItem::auto()).unwrap();
    let passive = ui.add_child(root, slot(false), LayoutItem::auto()).unwrap();
    let c = ui.add_child(root, slot(true), LayoutItem::auto()).unwrap();
    update(&mut ui, UiInput::default());
    assert_eq!(rect(&ui, passive), Rect::new(0.0, 40.0, 40.0, 40.0));
    // Focus traversal skips the non-focusable slot.
    assert_eq!(ui.focus_order(), &[a, c]);
    assert_eq!(ui.focused(), Some(a));
    let frame = update(
        &mut ui,
        UiInput {
            next: true,
            ..UiInput::default()
        },
    );
    assert_eq!(frame.focus, Some(c));
    let frame = update(
        &mut ui,
        UiInput {
            activate: true,
            ..UiInput::default()
        },
    );
    assert!(frame.events.contains(&UiEvent::Activated { id: c }));
    // A non-focusable slot still reports pointer events.
    let frame = update(&mut ui, press(PointerButton::Primary, 20.0, 60.0));
    assert!(
        frame
            .events
            .iter()
            .any(|event| matches!(event, UiEvent::PointerPressed { id, .. } if *id == passive))
    );
    assert_eq!(ui.focused(), Some(c), "pressing a passive slot keeps focus");
    // Each slot is a paint-list slot the game fills.
    let paint = ui.paint_list(&MonospaceMeasure);
    let custom: Vec<(NodeId, u64, Rect)> = paint
        .iter()
        .filter_map(|command| match command {
            PaintCommand::Custom { id, kind, rect, .. } => Some((*id, *kind, *rect)),
            _ => None,
        })
        .collect();
    assert_eq!(
        custom,
        vec![
            (a, 7, Rect::new(0.0, 0.0, 40.0, 40.0)),
            (passive, 7, Rect::new(0.0, 40.0, 40.0, 40.0)),
            (c, 7, Rect::new(0.0, 80.0, 40.0, 40.0)),
        ]
    );
}

#[test]
fn custom_nodes_are_clipped_by_scroll_panels() {
    let mut ui = Ui::new(Theme::retro());
    let root = ui.add_root(
        stack(true),
        LayoutItem::size(Length::fixed(100.0), Length::fixed(60.0)),
        Layer::Normal,
        false,
    );
    let slots: Vec<NodeId> = (0..4)
        .map(|_| ui.add_child(root, slot(true), LayoutItem::auto()).unwrap())
        .collect();
    update(&mut ui, UiInput::default());
    // The second slot spans y 40..80 but the panel clips at 60.
    let entry = ui
        .layout_entries()
        .iter()
        .find(|entry| entry.id == slots[1])
        .unwrap()
        .clone();
    assert_eq!(entry.clip, Rect::new(0.0, 40.0, 40.0, 20.0));
    let frame = update(&mut ui, press(PointerButton::Primary, 20.0, 70.0));
    assert!(
        !frame
            .events
            .iter()
            .any(|event| matches!(event, UiEvent::PointerPressed { .. })),
        "the clipped part of a slot is not hit"
    );
    update(&mut ui, release(PointerButton::Primary, 20.0, 70.0));
    // Scroll the panel by two rows: the third slot moves to the top.
    update(
        &mut ui,
        UiInput {
            scroll: Vec2::new(0.0, -100.0),
            ..at(90.0, 10.0)
        },
    );
    let top = ui
        .layout_entries()
        .iter()
        .find(|entry| entry.clip.contains(Vec2::new(20.0, 5.0)) && slots.contains(&entry.id))
        .map(|entry| entry.id);
    assert!(
        top.is_some_and(|id| id != slots[0]),
        "scrolled content moved"
    );
    let paint = ui.paint_list(&MonospaceMeasure);
    // Every custom slot sits inside a clip push for its own node.
    let mut clip = None;
    for command in &paint {
        match command {
            PaintCommand::PushClip(rect) => clip = Some(*rect),
            PaintCommand::PopClip => clip = None,
            PaintCommand::Custom { id, .. } => {
                let entry = ui
                    .layout_entries()
                    .iter()
                    .find(|entry| entry.id == *id)
                    .unwrap();
                assert_eq!(clip, Some(entry.clip));
            }
            _ => {}
        }
    }
}

#[test]
fn the_wheel_leaves_lists_that_are_clipped_away_alone() {
    let mut ui = Ui::new(Theme::retro());
    let root = ui.add_root(stack(false), LayoutItem::fill(), Layer::Normal, false);
    let panel = LayoutItem::size(Length::Fill, Length::fixed(100.0));
    let panel = ui.add_child(root, stack(true), panel).unwrap();
    let above = LayoutItem::size(Length::Fill, Length::fixed(80.0));
    ui.add_child(panel, Widget::Spacer, above).unwrap();
    let list = Widget::List {
        items: (0..50).map(|i| UiText::literal(i.to_string())).collect(),
        selected: 0,
        scroll: 0,
        action: None,
    };
    let item = LayoutItem::size(Length::Fill, Length::fixed(100.0));
    let list = ui.add_child(panel, list, item).unwrap();
    update(&mut ui, UiInput::default());
    let turned = |y: f32| UiInput {
        scroll: Vec2::new(0.0, -3.0),
        ..at(50.0, y)
    };
    // The list reaches down to 180, but the panel ends at 100.
    let frame = update(&mut ui, turned(150.0));
    assert_eq!(ui.list_scroll(list), Some(0));
    assert!(!frame.consumed);
    update(&mut ui, turned(90.0));
    assert_eq!(ui.list_scroll(list), Some(3));
}
