//! Widgets common in settings pages, launchers and tools: shortened text,
//! reflowing grids, number boxes, multi-line text and sections.
use quasar_ui::{
    AccessRequest, AccessRole, Edges, LayoutItem, Length, MonospaceMeasure, NodeId, PaintCommand,
    PanelLayout, Rect, StackDirection, TextStyle, Theme, Ui, UiEvent, UiFrame, UiInput, UiText,
    UiValue, Vec2, Widget,
};

const VIEW: Rect = Rect {
    x: 0.0,
    y: 0.0,
    width: 400.0,
    height: 300.0,
};

fn stack() -> Widget {
    Widget::Panel {
        layout: PanelLayout::Stack {
            direction: StackDirection::Vertical,
            gap: 0.0,
        },
        padding: Edges::ZERO,
        clip: false,
        scrollable: false,
    }
}

fn step_for(ui: &mut Ui, input: UiInput, dt: f32) -> UiFrame {
    ui.update(&input, VIEW, 1.0, Edges::ZERO, &MonospaceMeasure, dt)
}

fn step(ui: &mut Ui, input: UiInput) -> UiFrame {
    step_for(ui, input, 1.0 / 60.0)
}

fn typed(text: &str) -> UiInput {
    UiInput {
        text: text.into(),
        ..UiInput::default()
    }
}

fn press_at(ui: &mut Ui, at: Vec2) -> UiFrame {
    let held = UiInput {
        pointer: Some(at),
        primary_down: true,
        primary_pressed: true,
        ..UiInput::default()
    };
    step(ui, held)
}

fn release_at(ui: &mut Ui, at: Vec2) -> UiFrame {
    let up = UiInput {
        pointer: Some(at),
        primary_released: true,
        ..UiInput::default()
    };
    step(ui, up)
}

fn click(ui: &mut Ui, at: Vec2) -> UiFrame {
    let mut frame = press_at(ui, at);
    frame.merge(release_at(ui, at));
    frame
}

fn rect(ui: &Ui, id: NodeId) -> Rect {
    let entry = ui.layout_entries().iter().find(|entry| entry.id == id);
    entry.expect("laid out").rect
}

fn texts(ui: &Ui) -> Vec<String> {
    ui.paint_list(&MonospaceMeasure)
        .into_iter()
        .filter_map(|command| match command {
            PaintCommand::Text { text, .. } => Some(text),
            _ => None,
        })
        .collect()
}

fn one(widget: Widget, item: LayoutItem) -> (Ui, NodeId) {
    let mut ui = Ui::new(Theme::modern());
    let root = ui.add_root(stack(), LayoutItem::fill(), Default::default(), false);
    let id = ui.add_child(root, widget, item).unwrap();
    step(&mut ui, UiInput::default());
    (ui, id)
}

fn numbers(frame: &UiFrame) -> Vec<f64> {
    let value = |event: &UiEvent| match event {
        UiEvent::Changed { value, .. } => value.as_f64(),
        _ => None,
    };
    frame.events.iter().filter_map(value).collect()
}

#[test]
fn labels_shorten_to_their_room_and_line_count() {
    let long = "a rather long name for a game";
    let label = |lines| Widget::shortened_label(UiText::literal(long), TextStyle::Body, lines);
    let item = LayoutItem::size(Length::Fixed(100.0), Length::Auto);
    let (ui, id) = one(label(1), item);
    let shown = texts(&ui);
    assert_eq!(shown.len(), 1);
    assert!(
        shown[0].ends_with('…') && shown[0].len() < long.len(),
        "{shown:?}"
    );
    let line = rect(&ui, id).height;

    let (ui, id) = one(label(2), item);
    let shown = texts(&ui);
    assert_eq!(shown.len(), 2);
    assert!(
        !shown[0].ends_with('…') && shown[1].ends_with('…'),
        "{shown:?}"
    );
    assert_eq!(rect(&ui, id).height, line * 2.0);

    let (ui, _) = one(label(1), LayoutItem::fill());
    assert_eq!(texts(&ui), [long]);
}

#[test]
fn an_auto_grid_reflows_with_its_width() {
    let mut ui = Ui::new(Theme::modern());
    let grid = Widget::Panel {
        layout: PanelLayout::AutoGrid {
            min_width: 90.0,
            gap: 10.0,
        },
        padding: Edges::ZERO,
        clip: false,
        scrollable: false,
    };
    let root = ui.add_root(grid, LayoutItem::fill(), Default::default(), false);
    let cards: Vec<NodeId> = (0..5)
        .map(|_| {
            let item = LayoutItem::size(Length::Fill, Length::Fixed(40.0));
            ui.add_child(root, Widget::Spacer, item).unwrap()
        })
        .collect();
    let mut columns = |width: f32| {
        let view = Rect::new(0.0, 0.0, width, 300.0);
        ui.layout(view, 1.0, Edges::ZERO, &MonospaceMeasure);
        let top = rect(&ui, cards[0]).y;
        let row = cards.iter().filter(|id| rect(&ui, **id).y == top).count();
        let last = rect(&ui, cards[row - 1]);
        assert!(
            (last.right() - width).abs() < 0.01,
            "columns fill the width"
        );
        assert!(row == 1 || last.width >= 90.0);
        row
    };
    assert_eq!(columns(390.0), 4);
    assert_eq!(columns(389.0), 3);
    assert_eq!(columns(190.0), 2);
    assert_eq!(columns(50.0), 1);
}

fn number_box(value: f64, step: f64, decimals: u8) -> Widget {
    Widget::NumberInput {
        label: UiText::literal("Memory"),
        value,
        min: 1.0,
        max: 64.0,
        step,
        decimals,
        action: None,
    }
}

fn wide() -> LayoutItem {
    LayoutItem::size(Length::Fill, Length::Fixed(30.0))
}

#[test]
fn a_number_box_takes_typed_numbers_within_its_limits() {
    let (mut ui, id) = one(number_box(4.0, 1.0, 0), wide());
    assert_eq!(ui.focused(), Some(id), "the first control has focus");
    // The number is selected, so typing replaces it, and nothing changes
    // until it is finished.
    assert!(numbers(&step(&mut ui, typed("1x2"))).is_empty());
    assert!(texts(&ui).contains(&"12".to_owned()));
    let enter = || UiInput {
        activate: true,
        ..UiInput::default()
    };
    assert_eq!(numbers(&step(&mut ui, enter())), [12.0]);
    assert_eq!(ui.number(id), Some(12.0));
    step(&mut ui, typed("900"));
    assert_eq!(
        numbers(&step(&mut ui, enter())),
        [64.0],
        "kept to the limit"
    );
    // Not a number: dropped.
    step(&mut ui, typed("-.-"));
    assert!(numbers(&step(&mut ui, enter())).is_empty());
    assert!(texts(&ui).contains(&"64".to_owned()));
    // Escape drops what is typed; losing focus keeps it.
    step(&mut ui, typed("7"));
    let escape = UiInput {
        cancel: true,
        ..UiInput::default()
    };
    assert!(numbers(&step(&mut ui, escape)).is_empty());
    assert_eq!(ui.number(id), Some(64.0));
    ui.focus(Some(id));
    step(&mut ui, UiInput::default());
    step(&mut ui, typed("7"));
    ui.focus(None);
    assert_eq!(numbers(&step(&mut ui, UiInput::default())), [7.0]);
}

#[test]
fn a_number_box_steps_with_keys_and_buttons() {
    let (mut ui, id) = one(number_box(4.0, 0.1, 1), wide());
    let up = || UiInput {
        up: true,
        ..UiInput::default()
    };
    assert_eq!(numbers(&step(&mut ui, up())), [4.1]);
    assert_eq!(numbers(&step(&mut ui, up())), [4.2], "no rounding drift");
    let page = UiInput {
        page_down: true,
        ..UiInput::default()
    };
    assert_eq!(numbers(&step(&mut ui, page)), [3.2]);
    let field = rect(&ui, id);
    let more = Vec2::new(field.right() - 5.0, field.y + 15.0);
    let less = Vec2::new(field.right() - 35.0, field.y + 15.0);
    assert_eq!(numbers(&click(&mut ui, more)), [3.3]);
    assert_eq!(numbers(&click(&mut ui, less)), [3.2]);
    // Held down, it repeats, and stops when let go.
    press_at(&mut ui, more);
    let held = || UiInput {
        pointer: Some(more),
        primary_down: true,
        ..UiInput::default()
    };
    assert!(numbers(&step_for(&mut ui, held(), 0.3)).is_empty());
    assert!(ui.next_change().is_some_and(|wait| wait <= 0.1));
    assert!(!numbers(&step_for(&mut ui, held(), 0.2)).is_empty());
    release_at(&mut ui, more);
    assert!(numbers(&step_for(&mut ui, UiInput::default(), 1.0)).is_empty());
    // A step at the limit changes nothing.
    ui.set_number(id, 64.0).unwrap();
    assert!(numbers(&step(&mut ui, up())).is_empty());
}

#[test]
fn double_clicks_in_a_number_box_follow_the_ui() {
    // The word under the pointer, or only the caret there.
    for (interval, selected) in [(0.05, false), (2.0, true)] {
        let mut unnamed = number_box(1234.0, 1.0, 0);
        if let Widget::NumberInput { label, .. } = &mut unnamed {
            *label = UiText::literal("");
        }
        let (mut ui, id) = one(unnamed, wide());
        ui.set_double_click(quasar_ui::DoubleClick {
            interval,
            ..Default::default()
        });
        ui.focus(Some(id));
        step(&mut ui, UiInput::default());
        let r = rect(&ui, id);
        let at = Vec2::new(r.x + ui.theme().padding + 20.0, r.center().y);
        click(&mut ui, at);
        step_for(&mut ui, UiInput::default(), 0.3);
        click(&mut ui, at);
        step(&mut ui, typed("5"));
        let enter = UiInput {
            activate: true,
            ..UiInput::default()
        };
        let now = numbers(&step(&mut ui, enter));
        assert_eq!(now == [5.0], selected, "{now:?}");
    }
}

#[test]
fn a_number_box_keeps_digits_it_does_not_show() {
    let (mut ui, id) = one(number_box(4.4, 1.0, 0), wide());
    assert!(texts(&ui).contains(&"4".to_owned()));
    ui.focus(None);
    assert!(numbers(&step(&mut ui, UiInput::default())).is_empty());
    assert_eq!(ui.number(id), Some(4.4), "only looking changes nothing");
    assert!(ui.set_number(id, f64::NAN).is_err());
}

fn note(text: &str, rows: u32) -> Widget {
    Widget::TextArea {
        text: text.into(),
        placeholder: UiText::literal("Notes"),
        cursor: 0,
        anchor: 0,
        max_len: usize::MAX,
        rows,
        action: None,
    }
}

fn area(ui: &Ui, id: NodeId) -> (String, usize, usize) {
    match &ui.node(id).unwrap().widget {
        Widget::TextArea {
            text,
            cursor,
            anchor,
            ..
        } => (text.clone(), *cursor, *anchor),
        _ => unreachable!(),
    }
}

fn key(set: impl FnOnce(&mut UiInput)) -> UiInput {
    let mut input = UiInput::default();
    set(&mut input);
    input
}

#[test]
fn a_text_area_edits_several_lines() {
    let (mut ui, id) = one(note("", 4), LayoutItem::size(Length::Fill, Length::Auto));
    assert!(texts(&ui).contains(&"Notes".to_owned()));
    step(&mut ui, typed("first"));
    step(&mut ui, key(|i| i.activate = true));
    let frame = step(&mut ui, typed("second"));
    assert!(
        matches!(&frame.events[..], [UiEvent::TextChanged { text, .. }] if text == "first\nsecond")
    );
    assert_eq!(texts(&ui), ["first", "second"]);
    // Up keeps the column, Down returns to it.
    step(&mut ui, key(|i| i.up = true));
    assert_eq!(area(&ui, id).1, 5, "the first line is shorter");
    step(&mut ui, key(|i| i.down = true));
    assert_eq!(area(&ui, id).1, 12, "back at the column it came from");
    step(&mut ui, key(|i| i.home = true));
    assert_eq!(area(&ui, id).1, 6);
    step(
        &mut ui,
        key(|i| {
            i.home = true;
            i.modifiers.control = true;
        }),
    );
    assert_eq!(area(&ui, id).1, 0);
    step(
        &mut ui,
        key(|i| {
            i.down = true;
            i.shift = true;
        }),
    );
    step(&mut ui, typed("Third "));
    assert_eq!(area(&ui, id).0, "Third second");
    // Pasted lines stay lines.
    ui.set_clipboard(Box::new(quasar_ui::MemoryClipboard::default()));
    step(&mut ui, key(|i| i.select_all = true));
    step(&mut ui, key(|i| i.cut = true));
    assert_eq!(area(&ui, id).0, "");
    step(&mut ui, typed("a\r\nb"));
    step(&mut ui, key(|i| i.select_all = true));
    step(&mut ui, key(|i| i.copy = true));
    step(&mut ui, key(|i| i.paste = true));
    assert_eq!(area(&ui, id).0, "a\nb");
    let frame = step(
        &mut ui,
        key(|i| {
            i.activate = true;
            i.modifiers.control = true;
        }),
    );
    assert!(matches!(&frame.events[..], [UiEvent::Submitted { text, .. }] if text == "a\nb"));
}

#[test]
fn a_text_area_scrolls_and_places_the_caret() {
    let lines: Vec<String> = (0..50).map(|n| format!("line {n}")).collect();
    let (mut ui, id) = one(
        note(&lines.join("\n"), 4),
        LayoutItem::size(Length::Fill, Length::Auto),
    );
    let shown = texts(&ui);
    assert!(shown.len() <= 6, "only lines in view are drawn: {shown:?}");
    let place = rect(&ui, id);
    // The wheel scrolls it.
    let wheel = UiInput {
        pointer: Some(place.center()),
        scroll: Vec2::new(0.0, -5.0),
        ..UiInput::default()
    };
    assert!(step(&mut ui, wheel).consumed_pointer);
    assert!(!texts(&ui).contains(&"line 0".to_owned()));
    // A click puts the caret on the line it hits, and typing scrolls to it.
    step(
        &mut ui,
        key(|i| {
            i.end = true;
            i.modifiers.control = true;
        }),
    );
    assert!(texts(&ui).contains(&"line 49".to_owned()));
    click(
        &mut ui,
        Vec2::new(place.right() - 2.0, place.bottom() - 8.0),
    );
    assert_eq!(area(&ui, id).1, lines.join("\n").chars().count());
    click(&mut ui, Vec2::new(place.x + 1.0, place.bottom() - 8.0));
    step(&mut ui, typed(">"));
    assert!(area(&ui, id).0.ends_with("\n>line 49"));
}

#[test]
fn a_section_hides_its_body() {
    let mut ui = Ui::new(Theme::modern());
    let root = ui.add_root(stack(), LayoutItem::fill(), Default::default(), false);
    let title = UiText::literal("Advanced");
    let auto = LayoutItem::size(Length::Fill, Length::Auto);
    let (heading, body) = ui.add_section(root, title, false, stack(), auto).unwrap();
    let inside = ui
        .add_child(
            body,
            Widget::Button {
                text: UiText::literal("Reset"),
                action: None,
            },
            auto,
        )
        .unwrap();
    step(&mut ui, UiInput::default());
    assert_eq!(texts(&ui), ["Advanced"]);
    let changed = |frame: &UiFrame| {
        frame.events.iter().find_map(|event| match event {
            UiEvent::Changed { value, .. } => value.as_bool(),
            _ => None,
        })
    };
    let at = rect(&ui, heading).center();
    assert_eq!(changed(&click(&mut ui, at)), Some(true));
    step(&mut ui, UiInput::default());
    assert_eq!(texts(&ui), ["Advanced", "Reset"]);
    assert_eq!(changed(&step(&mut ui, key(|i| i.right = true))), None);
    assert_eq!(changed(&step(&mut ui, key(|i| i.left = true))), Some(false));
    assert_eq!(
        changed(&step(&mut ui, key(|i| i.activate = true))),
        Some(true)
    );
    // Closing it from code does not strand the keyboard inside.
    ui.focus(Some(inside));
    ui.set_section_open(heading, false).unwrap();
    assert_eq!(ui.focused(), Some(heading));
    assert_eq!(ui.section_open(heading), Some(false));
}

#[test]
fn screen_readers_see_and_change_them() {
    let mut ui = Ui::new(Theme::modern());
    let root = ui.add_root(stack(), LayoutItem::fill(), Default::default(), false);
    let number = ui.add_child(root, number_box(4.0, 1.0, 0), wide()).unwrap();
    let text = ui
        .add_child(root, note("hi", 2), LayoutItem::auto())
        .unwrap();
    let (heading, _) = ui
        .add_section(root, UiText::literal("More"), false, stack(), wide())
        .unwrap();
    step(&mut ui, UiInput::default());
    let tree = ui.access_tree();
    assert_eq!(tree.get(number).unwrap().role, AccessRole::SpinButton);
    assert_eq!(tree.get(text).unwrap().role, AccessRole::TextArea);
    assert_eq!(tree.get(heading).unwrap().expanded, Some(false));
    assert!(
        tree.outline().contains("button \"More\" [closed]"),
        "{}",
        tree.outline()
    );
    let ask = UiInput {
        access: vec![
            AccessRequest::Increment(number),
            AccessRequest::SetValue(text, UiValue::Text("one\ntwo".into())),
            AccessRequest::Click(heading),
        ],
        ..UiInput::default()
    };
    assert_eq!(numbers(&step(&mut ui, ask)), [5.0]);
    assert_eq!(area(&ui, text).0, "one\ntwo");
    assert_eq!(ui.section_open(heading), Some(true));
}

#[test]
fn a_rebuilt_ui_keeps_what_is_being_typed() {
    let build = || {
        let mut ui = Ui::new(Theme::modern());
        let root = ui.add_root(stack(), LayoutItem::fill(), Default::default(), false);
        let number = ui.add_child(root, number_box(4.0, 1.0, 0), wide()).unwrap();
        let text = ui.add_child(root, note("", 2), LayoutItem::auto()).unwrap();
        step(&mut ui, UiInput::default());
        (ui, number, text)
    };
    let (mut old, _, _) = build();
    step(&mut old, typed("1"));
    let (mut new, number, _) = build();
    new.carry_from(&old);
    step(&mut new, typed("6"));
    new.focus(None);
    assert_eq!(numbers(&step(&mut new, UiInput::default())), [16.0]);
    assert_eq!(new.number(number), Some(16.0));

    let (mut old, _, text) = build();
    old.focus(Some(text));
    step(&mut old, typed("draft"));
    let (mut new, _, text) = build();
    new.carry_from(&old);
    step(&mut new, typed("!"));
    assert_eq!(area(&new, text).0, "draft!");
}

#[test]
fn a_still_ui_asks_for_no_more_frames() {
    let (mut ui, _) = one(note("", 2), LayoutItem::auto());
    for _ in 0..120 {
        step(&mut ui, UiInput::default());
    }
    assert_eq!(ui.next_change(), None);
    ui.set_caret_blink(Some(1.0));
    assert!(
        ui.next_change()
            .is_some_and(|wait| wait > 0.0 && wait <= 0.5)
    );
    ui.set_caret_blink(None);
    // Hovering fades in, then it is still again.
    let hover = || UiInput {
        pointer: Some(Vec2::new(5.0, 5.0)),
        ..UiInput::default()
    };
    step(&mut ui, hover());
    assert_eq!(ui.next_change(), Some(0.0));
    for _ in 0..120 {
        step(&mut ui, hover());
    }
    assert_eq!(ui.next_change(), None);
}
