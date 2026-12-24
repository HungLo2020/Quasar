//! Ordered input within a frame and text-field editing (#121).
use quasar_ui::{
    Edges, Layer, LayoutItem, Length, LineEditor, Modifiers, MonospaceMeasure, NodeId,
    PaintCommand, PointerButton, Rect, TextMeasure, Theme, Ui, UiEvent, UiInput, UiInputEvent,
    UiKey, UiText, Vec2, Widget, caret_blink_visible, filter_digits, next_word, previous_word,
    word_at,
};

const DT: f32 = 1.0 / 60.0;
const VIEW: Rect = Rect::new(0.0, 0.0, 400.0, 300.0);
const M: &MonospaceMeasure = &MonospaceMeasure;

fn key(key: UiKey) -> UiInputEvent {
    UiInputEvent::Key {
        key,
        modifiers: Modifiers::NONE,
    }
}

fn ctrl(key: UiKey) -> UiInputEvent {
    UiInputEvent::Key {
        key,
        modifiers: Modifiers {
            control: true,
            ..Modifiers::NONE
        },
    }
}

fn ctrl_shift(key: UiKey) -> UiInputEvent {
    UiInputEvent::Key {
        key,
        modifiers: Modifiers {
            control: true,
            shift: true,
            ..Modifiers::NONE
        },
    }
}

fn text(s: &str) -> UiInputEvent {
    UiInputEvent::Text(s.into())
}

fn field(initial: &str) -> (Ui, NodeId) {
    let mut ui = Ui::new(Theme::retro());
    let id = ui.add_root(
        Widget::TextInput {
            text: initial.into(),
            placeholder: UiText::literal(""),
            cursor: initial.chars().count(),
            anchor: initial.chars().count(),
            max_len: 64,
            password: false,
            action: None,
        },
        LayoutItem::size(Length::fixed(200.0), Length::fixed(24.0)),
        Layer::Normal,
        false,
    );
    ui.update(&UiInput::default(), VIEW, 1.0, Edges::ZERO, M, DT);
    ui.focus(Some(id));
    (ui, id)
}

fn state(ui: &Ui, id: NodeId) -> (String, usize, usize) {
    match &ui.node(id).unwrap().widget {
        Widget::TextInput {
            text,
            cursor,
            anchor,
            ..
        } => (text.clone(), *cursor, *anchor),
        _ => unreachable!(),
    }
}

fn apply(ui: &mut Ui, events: &[UiInputEvent]) -> quasar_ui::UiFrame {
    ui.apply_events(events, VIEW, 1.0, Edges::ZERO, M, DT)
}

#[test]
fn two_backspaces_in_one_frame_delete_two_characters() {
    let (mut ui, id) = field("hello");
    apply(&mut ui, &[key(UiKey::Backspace), key(UiKey::Backspace)]);
    assert_eq!(state(&ui, id).0, "hel");
    let mut line = LineEditor::new("hello");
    line.apply_events(&[key(UiKey::Backspace), key(UiKey::Backspace)], M);
    assert_eq!(line.text(), "hel");
}

#[test]
fn interleaved_text_and_arrows_match_one_event_at_a_time() {
    let events = [
        text("ab"),
        key(UiKey::Left),
        text("c"),
        key(UiKey::Home),
        text(">"),
        key(UiKey::End),
        key(UiKey::Backspace),
        text("!"),
    ];
    let (mut batched, id) = field("");
    apply(&mut batched, &events);
    let (mut stepped, sid) = field("");
    for event in &events {
        stepped.apply_events(std::slice::from_ref(event), VIEW, 1.0, Edges::ZERO, M, 0.0);
    }
    assert_eq!(state(&batched, id).0, ">ac!");
    assert_eq!(state(&batched, id), state(&stepped, sid));

    let mut line = LineEditor::new("");
    line.apply_events(&events, M);
    assert_eq!(line.text(), ">ac!");
}

#[test]
fn one_frame_of_events_reports_each_text_change() {
    let (mut ui, id) = field("");
    let frame = apply(&mut ui, &[text("a"), text("b"), key(UiKey::Left)]);
    let changes: Vec<_> = frame
        .events
        .iter()
        .filter_map(|event| match event {
            UiEvent::TextChanged { id: changed, text } if *changed == id => Some(text.clone()),
            _ => None,
        })
        .collect();
    // Cursor movement is not a text change.
    assert_eq!(changes, ["a", "ab"]);
    assert!(frame.consumed_text);
}

#[test]
fn word_movement_and_deletion() {
    assert_eq!(previous_word("one two  three", 14), 9);
    assert_eq!(previous_word("one two  three", 9), 4);
    assert_eq!(next_word("one two  three", 0), 4);
    assert_eq!(next_word("one two  three", 4), 9);
    assert_eq!(word_at("one two", 5), (4, 7));
    assert_eq!(word_at("one  two", 3), (3, 5));

    let mut line = LineEditor::new("one two three");
    line.apply_events(&[ctrl(UiKey::Left)], M);
    assert_eq!(line.cursor(), 8);
    line.apply_events(&[ctrl(UiKey::Left), ctrl(UiKey::Right)], M);
    assert_eq!(line.cursor(), 8);
    // Ctrl+Backspace deletes the word before the cursor.
    line.apply_events(&[ctrl(UiKey::Backspace)], M);
    assert_eq!(line.text(), "one three");
    // Ctrl+Delete deletes to the start of the next word.
    line.apply_events(&[key(UiKey::Home), ctrl(UiKey::Delete)], M);
    assert_eq!(line.text(), "three");
    // Ctrl+Shift+Right selects a word.
    let mut line = LineEditor::new("alpha beta");
    line.apply_events(&[key(UiKey::Home), ctrl_shift(UiKey::Right)], M);
    assert_eq!(line.selected_text(), "alpha ");

    // The same in a Ui text field.
    let (mut ui, id) = field("one two three");
    apply(&mut ui, &[ctrl(UiKey::Backspace), ctrl(UiKey::Backspace)]);
    assert_eq!(state(&ui, id).0, "one ");
}

#[test]
fn character_filters_reject_characters() {
    let mut line = LineEditor::new("").with_filter(filter_digits);
    line.apply_events(&[text("a1b2"), text("3")], M);
    assert_eq!(line.text(), "123");
    let mut line = LineEditor::new("").with_filter(|ch| ch != '#');
    line.apply_events(&[text("#cred\u{7}")], M);
    assert_eq!(
        line.text(),
        "cred",
        "filtered and control characters are dropped"
    );

    let (mut ui, id) = field("");
    ui.set_text_filter(id, Some(filter_digits)).unwrap();
    apply(&mut ui, &[text("4x2")]);
    assert_eq!(state(&ui, id).0, "42");
}

fn pointer_at(ui: &Ui, id: NodeId, x_offset: f32) -> Vec2 {
    let entry = ui
        .layout_entries()
        .iter()
        .find(|entry| entry.id == id)
        .unwrap();
    let padding = ui.theme().padding * ui.scale();
    Vec2::new(
        entry.rect.x + padding + x_offset,
        entry.rect.y + entry.rect.height * 0.5,
    )
}

fn click(position: Vec2) -> [UiInputEvent; 3] {
    [
        UiInputEvent::PointerMoved(position),
        UiInputEvent::Button {
            button: PointerButton::Primary,
            pressed: true,
        },
        UiInputEvent::Button {
            button: PointerButton::Primary,
            pressed: false,
        },
    ]
}

#[test]
fn mouse_places_extends_drags_and_double_click_selects_a_word() {
    let (mut ui, id) = field("hello brave world");
    let advance = M.measure("a", ui.theme().font_size * ui.scale()).x;
    // Click to place the cursor before "brave".
    let at = pointer_at(&ui, id, advance * 6.0);
    apply(&mut ui, &click(at));
    assert_eq!(state(&ui, id).1, 6);
    assert_eq!(state(&ui, id).2, 6);
    // Shift+click extends the selection.
    let mut shift_click = vec![UiInputEvent::Modifiers(Modifiers {
        shift: true,
        ..Modifiers::NONE
    })];
    shift_click.extend(click(pointer_at(&ui, id, advance * 11.0)));
    shift_click.push(UiInputEvent::Modifiers(Modifiers::NONE));
    ui.apply_events(&shift_click, VIEW, 1.0, Edges::ZERO, M, 1.0);
    assert_eq!((state(&ui, id).1, state(&ui, id).2), (11, 6));
    // Drag to select.
    let (start, end) = (pointer_at(&ui, id, 0.0), pointer_at(&ui, id, advance * 5.0));
    ui.apply_events(
        &[
            UiInputEvent::PointerMoved(start),
            UiInputEvent::Button {
                button: PointerButton::Primary,
                pressed: true,
            },
            UiInputEvent::PointerMoved(end),
            UiInputEvent::Button {
                button: PointerButton::Primary,
                pressed: false,
            },
        ],
        VIEW,
        1.0,
        Edges::ZERO,
        M,
        1.0,
    );
    assert_eq!((state(&ui, id).2, state(&ui, id).1), (0, 5));
    // Double-click selects the word under the pointer.
    let at = pointer_at(&ui, id, advance * 13.5);
    ui.apply_events(&click(at), VIEW, 1.0, Edges::ZERO, M, 1.0);
    ui.apply_events(&click(at), VIEW, 1.0, Edges::ZERO, M, 0.1);
    let (_, cursor, anchor) = state(&ui, id);
    assert_eq!((anchor, cursor), (12, 17), "double-click selects \"world\"");

    // LineEditor's own pointer handling.
    let mut line = LineEditor::new("hello brave world");
    line.press(8, false, 0.0);
    assert_eq!(line.cursor(), 8);
    line.press(2, true, 1.0);
    assert_eq!(line.selection(), (2, 8));
    line.press(0, false, 2.0);
    line.drag(5);
    assert_eq!(line.selected_text(), "hello");
    line.press(8, false, 3.0);
    line.press(8, false, 3.2);
    assert_eq!(line.selected_text(), "brave");
    // Too slow for a double-click.
    line.press(14, false, 4.0);
    line.press(14, false, 5.0);
    assert_eq!(line.selection(), (14, 14));
}

fn text_field_command(ui: &Ui) -> (Rect, f32, Rect, bool, f64) {
    ui.paint_list(M)
        .into_iter()
        .find_map(|command| match command {
            PaintCommand::TextField {
                inner,
                scroll,
                caret,
                caret_visible,
                caret_age,
                ..
            } => Some((inner, scroll, caret, caret_visible, caret_age)),
            _ => None,
        })
        .expect("text field paint command")
}

#[test]
fn caret_blink_and_scroll_reach_the_paint_output() {
    assert!(caret_blink_visible(0.0, 0.6));
    assert!(caret_blink_visible(0.29, 0.6));
    assert!(!caret_blink_visible(0.31, 0.6));
    assert!(caret_blink_visible(0.61, 0.6));

    let (mut ui, id) = field("");
    ui.set_caret_blink(Some(0.6));
    apply(&mut ui, &[text("x")]);
    let (_, _, _, visible, age) = text_field_command(&ui);
    assert!(visible, "caret shows right after an edit");
    assert!(age < 0.05);
    ui.update(&UiInput::default(), VIEW, 1.0, Edges::ZERO, M, 0.4);
    let (_, _, _, visible, age) = text_field_command(&ui);
    assert!(!visible, "caret hidden in the second half of the cycle");
    assert!((age - 0.4).abs() < 1e-3);
    assert_eq!(ui.caret_age(id).map(|a| (a * 100.0).round()), Some(40.0));
    // An edit restarts the blink.
    apply(&mut ui, &[key(UiKey::Left)]);
    assert!(text_field_command(&ui).3);

    // A long line scrolls so the caret stays visible, and the paint output
    // says by how much.
    let long: String = "w".repeat(60);
    apply(&mut ui, &[text(&long)]);
    let (inner, scroll, caret, _, _) = text_field_command(&ui);
    assert!(scroll > 0.0);
    assert!(caret.x >= inner.x - 0.01 && caret.x <= inner.x + inner.width + 0.01);
    let text_at = ui
        .paint_list(M)
        .into_iter()
        .find_map(|command| match command {
            PaintCommand::Text { text, position, .. } if text.starts_with('w') => Some(position),
            _ => None,
        })
        .unwrap();
    assert!(
        (text_at.x - (inner.x - scroll)).abs() < 1e-3,
        "text drawn scrolled"
    );

    let mut line = LineEditor::new(long.as_str());
    let scroll = line.scroll_to_caret(M, quasar_ui::TextStyle::Body, 10.0, 50.0);
    assert!(scroll > 0.0);
    assert_eq!(scroll, line.scroll());
    let revision = line.revision();
    line.apply_events(&[key(UiKey::Home)], M);
    assert!(line.revision() > revision);
    assert_eq!(
        line.scroll_to_caret(M, quasar_ui::TextStyle::Body, 10.0, 50.0),
        0.0
    );
}

#[test]
fn held_state_carries_between_frames() {
    // A press in one frame and a release in the next still click.
    let (mut ui, id) = field("abc");
    let at = pointer_at(&ui, id, 0.0);
    apply(
        &mut ui,
        &[
            UiInputEvent::PointerMoved(at),
            UiInputEvent::Button {
                button: PointerButton::Primary,
                pressed: true,
            },
        ],
    );
    assert_eq!(state(&ui, id).1, 0);
    apply(&mut ui, &[]);
    apply(
        &mut ui,
        &[UiInputEvent::Button {
            button: PointerButton::Primary,
            pressed: false,
        }],
    );
    apply(&mut ui, &[text("x")]);
    assert_eq!(state(&ui, id).0, "xabc");
}

#[test]
fn a_composition_stays_until_it_changes_or_ends() {
    let (mut ui, id) = field("ab");
    let composing = |ui: &Ui| {
        let node = ui.node(id).unwrap();
        (node.preedit.clone(), node.preedit_cursor)
    };
    let preedit = |text: &str, cursor| UiInputEvent::Preedit {
        text: text.into(),
        cursor,
    };
    apply(&mut ui, &[preedit("かな", 1)]);
    for _ in 0..2 {
        apply(&mut ui, &[]);
        assert_eq!(composing(&ui), ("かな".into(), 1), "nothing new");
    }
    apply(&mut ui, &[UiInputEvent::PointerMoved(Vec2::new(1.0, 1.0))]);
    assert_eq!(composing(&ui).0, "かな");
    apply(&mut ui, &[text("仮名")]);
    assert_eq!(composing(&ui).0, "", "a commit ends it");
    assert_eq!(state(&ui, id).0, "ab仮名");
    // Another field doesn't take it over.
    apply(&mut ui, &[preedit("か", 1)]);
    ui.focus(None);
    apply(&mut ui, &[]);
    ui.focus(Some(id));
    apply(&mut ui, &[]);
    assert_eq!(composing(&ui).0, "");
}

#[test]
fn typing_only_rejected_characters_keeps_the_selection() {
    let mut line = LineEditor::new("123").with_filter(filter_digits);
    line.select_all();
    let edit = line.apply_events(&[text("abc")], M);
    assert!(!edit.changed);
    assert_eq!(line.selected_text(), "123");
    line.apply_events(&[text("a7")], M);
    assert_eq!(line.text(), "7");
}

#[test]
fn arrows_go_to_the_ends_of_a_selection() {
    let select = || {
        let mut line = LineEditor::new("one two three");
        line.set_cursor(7);
        line.drag(4);
        line
    };
    for (arrow, cursor) in [(UiKey::Left, 4), (UiKey::Right, 7)] {
        let mut line = select();
        line.apply_events(&[key(arrow)], M);
        assert_eq!((line.cursor(), line.anchor()), (cursor, cursor));
    }
    // By word it goes on from the caret.
    let mut line = select();
    line.apply_events(&[ctrl(UiKey::Left)], M);
    assert_eq!((line.cursor(), line.anchor()), (0, 0));
}

#[test]
fn the_first_click_can_select_everything() {
    let (mut ui, id) = field("11");
    ui.focus(None);
    ui.set_select_on_focus(id, true).unwrap();
    let mut click = |typed: &str| {
        for down in [true, false] {
            let input = UiInput {
                pointer: Some(Vec2::new(5.0, 5.0)),
                primary_pressed: down,
                primary_down: down,
                primary_released: !down,
                ..UiInput::default()
            };
            // Too slow for a double-click.
            ui.update(&input, VIEW, 1.0, Edges::ZERO, M, 1.0);
        }
        apply(&mut ui, &[text(typed)]);
        state(&ui, id).0
    };
    assert_eq!(click("7"), "7");
    // It has the focus now: the next click only moves the caret.
    assert_eq!(click("3").len(), 2);
}
