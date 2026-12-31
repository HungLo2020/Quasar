//! Undo and redo in text fields.
use quasar_ui::{
    AccessRequest, Edges, HistoryLimits, Layer, LayoutItem, Length, LineEditor, MemoryClipboard,
    MonospaceMeasure, NodeId, Rect, Theme, Ui, UiEvent, UiFrame, UiInput, UiInputEvent, UiKey,
    UiText, UiValue, Widget,
};

const VIEW: Rect = Rect::new(0.0, 0.0, 400.0, 300.0);
const M: &MonospaceMeasure = &MonospaceMeasure;

fn press(key: UiKey) -> UiInputEvent {
    UiInputEvent::Key {
        key,
        modifiers: Default::default(),
    }
}

/// Types `text` letter by letter.
fn letters(text: &str) -> Vec<UiInputEvent> {
    let letters = text.chars();
    letters.map(|c| UiInputEvent::Text(c.into())).collect()
}

fn input(edit: impl FnOnce(&mut UiInput)) -> UiInput {
    let mut input = UiInput::default();
    edit(&mut input);
    input
}

fn widget(text: &str, area: bool, password: bool) -> Widget {
    let end = text.chars().count();
    match area {
        true => Widget::TextArea {
            text: text.into(),
            placeholder: UiText::literal(""),
            cursor: end,
            anchor: end,
            max_len: 1000,
            rows: 4,
            action: None,
        },
        false => Widget::TextInput {
            text: text.into(),
            placeholder: UiText::literal(""),
            cursor: end,
            anchor: end,
            max_len: 1000,
            password,
            action: None,
        },
    }
}

fn add(ui: &mut Ui, widget: Widget) -> NodeId {
    let item = LayoutItem::size(Length::fixed(200.0), Length::fixed(80.0));
    let id = ui.add_root(widget, item, Layer::Normal, false);
    ui.set_key(id, Some("field".into())).unwrap();
    id
}

fn field(widget: Widget) -> (Ui, NodeId) {
    let mut ui = Ui::new(Theme::retro());
    let id = add(&mut ui, widget);
    ui.focus(Some(id));
    apply(&mut ui, &[]);
    (ui, id)
}

fn apply(ui: &mut Ui, events: &[UiInputEvent]) -> UiFrame {
    ui.apply_events(events, VIEW, 1.0, Edges::ZERO, M, 0.01)
}

fn text(ui: &Ui, id: NodeId) -> (String, usize, usize) {
    match &ui.node(id).unwrap().widget {
        Widget::TextInput {
            text,
            cursor,
            anchor,
            ..
        }
        | Widget::TextArea {
            text,
            cursor,
            anchor,
            ..
        } => (text.clone(), *cursor, *anchor),
        _ => unreachable!(),
    }
}

#[test]
fn typing_is_undone_word_by_word_and_erasing_in_one_go() {
    let mut line = LineEditor::new("");
    line.apply_events(&letters("one two"), M);
    assert!(line.undo());
    assert_eq!((line.text(), line.cursor()), ("one ", 4));
    assert!(line.undo());
    assert_eq!(line.text(), "");
    assert!(!line.undo() && !line.can_undo());
    assert!(line.redo() && line.redo() && !line.redo());
    assert_eq!((line.text(), line.cursor()), ("one two", 7));

    line.apply_events(&[press(UiKey::Backspace), press(UiKey::Backspace)], M);
    line.apply(&input(|i| i.home = true), M);
    line.apply_events(&[press(UiKey::Delete), press(UiKey::Delete)], M);
    assert_eq!(line.text(), "e t");
    line.undo();
    assert_eq!((line.text(), line.cursor()), ("one t", 0));
    line.undo();
    assert_eq!((line.text(), line.cursor()), ("one two", 7));
}

#[test]
fn a_new_edit_forgets_what_was_undone() {
    let mut line = LineEditor::new("a");
    line.apply_events(&letters("b"), M);
    line.undo();
    assert!(line.can_redo());
    line.apply_events(&letters("c"), M);
    assert!(!line.can_redo() && !line.redo());
    // Not joined with what was typed before the undo.
    line.undo();
    assert_eq!(line.text(), "a");
}

#[test]
fn moving_the_caret_or_submitting_starts_a_new_step() {
    let mut line = LineEditor::new("");
    line.apply_events(&letters("ab"), M);
    line.apply_events(&[press(UiKey::Left)], M);
    line.apply_events(&letters("c"), M);
    line.undo();
    assert_eq!((line.text(), line.cursor()), ("ab", 1));
    let mut line = LineEditor::new("");
    line.apply_events(&letters("a"), M);
    line.apply(&input(|i| i.activate = true), M);
    line.apply_events(&letters("b"), M);
    line.undo();
    assert_eq!(line.text(), "a");
}

#[test]
fn replaced_selections_cut_and_paste_come_back_selected() {
    let mut clipboard = MemoryClipboard::default();
    let mut line = LineEditor::new("one two");
    let shift_word = input(|i| {
        i.left = true;
        i.modifiers.control = true;
        i.modifiers.shift = true;
    });
    line.apply(&shift_word, M);
    line.apply_with_clipboard(&input(|i| i.cut = true), M, &mut clipboard);
    assert_eq!(line.text(), "one ");
    line.apply_with_clipboard(&input(|i| i.paste = true), M, &mut clipboard);
    line.apply_with_clipboard(&input(|i| i.paste = true), M, &mut clipboard);
    assert_eq!(line.text(), "one twotwo");
    line.undo();
    line.undo();
    assert_eq!(line.text(), "one ");
    line.undo();
    assert_eq!((line.text(), line.selected_text()), ("one two", "two"));
    line.apply_events(&letters("xy"), M);
    assert_eq!(line.text(), "one xy");
    line.undo();
    assert_eq!(line.selected_text(), "two");
}

#[test]
fn composed_text_and_emoji_come_back_whole() {
    let family = "👩‍👩‍👧";
    let mut line = LineEditor::new("é");
    line.apply(&input(|i| i.text = family.into()), M);
    line.apply(&input(|i| i.text = "日本語".into()), M);
    line.apply(&input(|i| i.select_all = true), M);
    line.apply(&input(|i| i.delete = true), M);
    line.undo();
    assert_eq!(line.text(), format!("é{family}日本語"));
    line.undo();
    assert_eq!(line.text(), "é");
}

#[test]
fn the_oldest_steps_go_at_the_limits() {
    let limits = HistoryLimits { steps: 2, bytes: 8 };
    let mut line = LineEditor::new("").with_history(limits);
    line.apply_events(&letters("a b c d"), M);
    assert!(line.undo() && line.undo() && !line.undo());
    assert_eq!(line.text(), "a b ");
    // Larger than the limit: nothing before it can be undone either.
    line.apply(&input(|i| i.text = "0123456789".into()), M);
    assert!(!line.can_undo() && !line.can_redo());
    let mut line = LineEditor::new("").with_history(HistoryLimits::NONE);
    line.apply_events(&letters("secret"), M);
    assert!(!line.undo());
}

#[test]
fn text_set_by_the_program_cannot_be_undone() {
    let mut line = LineEditor::new("");
    line.apply_events(&letters("ab"), M);
    line.set_text("ab");
    assert!(line.can_undo(), "the same text changes nothing");
    line.set_text("other");
    assert!(!line.can_undo());
    line.apply_events(&letters("!"), M);
    line.take();
    assert!(!line.can_undo());

    let (mut ui, id) = field(widget("", false, false));
    apply(&mut ui, &letters("ab"));
    assert!(ui.can_undo_text(id));
    ui.set_field_text(id, "xy").unwrap();
    assert!(!ui.can_undo_text(id) && !ui.undo_text(id));
}

#[test]
fn fields_undo_with_the_keyboard_and_say_so() {
    for area in [false, true] {
        let (mut ui, id) = field(widget("start", area, false));
        apply(&mut ui, &letters(" more"));
        let frame = apply(&mut ui, &[press(UiKey::Undo)]);
        assert_eq!(text(&ui, id), ("start ".into(), 6, 6), "area: {area}");
        let changed = UiEvent::TextChanged {
            id,
            text: "start ".into(),
        };
        assert_eq!(frame.events, [changed]);
        assert!(frame.consumed_keyboard && frame.consumed_text);
        apply(&mut ui, &[press(UiKey::Redo)]);
        assert_eq!(text(&ui, id).0, "start more");
        for _ in 0..5 {
            apply(&mut ui, &[press(UiKey::Undo)]);
        }
        assert_eq!(text(&ui, id).0, "start");
        // Nothing left: no event, but the key is still the field's.
        let frame = apply(&mut ui, &[press(UiKey::Undo)]);
        assert!(frame.events.is_empty() && frame.consumed_keyboard);
        // Without the focus the key belongs to the program.
        ui.focus(None);
        let frame = apply(&mut ui, &[press(UiKey::Redo)]);
        assert!(frame.events.is_empty() && !frame.consumed_keyboard);
        assert_eq!(text(&ui, id).0, "start");
        assert!(ui.redo_text(id));
        assert_eq!(text(&ui, id).0, "start ");
    }
}

#[test]
fn line_breaks_are_steps_of_their_own() {
    let (mut ui, id) = field(widget("", true, false));
    apply(&mut ui, &letters("ab"));
    apply(&mut ui, &[press(UiKey::Activate)]);
    apply(&mut ui, &letters("cd"));
    assert_eq!(text(&ui, id).0, "ab\ncd");
    assert!(ui.undo_text(id));
    assert_eq!(text(&ui, id).0, "ab\n");
    assert!(ui.undo_text(id));
    assert_eq!(text(&ui, id).0, "ab");
}

#[test]
fn passwords_are_never_remembered() {
    let (mut ui, id) = field(widget("", false, true));
    apply(&mut ui, &letters("secret"));
    apply(&mut ui, &[press(UiKey::Undo)]);
    assert_eq!(text(&ui, id).0, "secret");
    // Shown for a moment, typed into, and hidden again.
    let mut shown = Ui::new(Theme::retro());
    let id = add(&mut shown, widget("secret", false, false));
    shown.carry_from(&ui);
    apply(&mut shown, &letters("s"));
    assert!(shown.can_undo_text(id));
    let mut hidden = Ui::new(Theme::retro());
    let id = add(&mut hidden, widget("secrets", false, true));
    hidden.carry_from(&shown);
    assert!(!hidden.can_undo_text(id));
}

#[test]
fn a_rebuilt_field_keeps_its_steps_unless_its_text_is_new() {
    for (new, kept) in [("ab", true), ("other", false)] {
        let (mut ui, id) = field(widget("", false, false));
        apply(&mut ui, &letters("ab"));
        ui.set_edited(id, false);
        let mut next = Ui::new(Theme::retro());
        let id = add(&mut next, widget(new, false, false));
        next.carry_from(&ui);
        assert_eq!(next.can_undo_text(id), kept, "{new}");
        assert_eq!(next.undo_text(id), kept);
    }
}

#[test]
fn text_from_a_screen_reader_can_be_undone() {
    let (mut ui, id) = field(widget("ab", false, false));
    let request = AccessRequest::SetValue(id, UiValue::Text("dictated".into()));
    let input = input(|i| i.access = vec![request]);
    ui.update(&input, VIEW, 1.0, Edges::ZERO, M, 0.01);
    assert_eq!(text(&ui, id).0, "dictated");
    assert!(ui.undo_text(id));
    assert_eq!(text(&ui, id).0, "ab");
}

#[test]
fn a_number_being_typed_can_be_undone() {
    let (mut ui, id) = field(Widget::NumberInput {
        label: UiText::literal(""),
        value: 5.0,
        min: 0.0,
        max: 100.0,
        step: 1.0,
        decimals: 0,
        action: None,
    });
    apply(&mut ui, &letters("42"));
    assert!(ui.can_undo_text(id));
    apply(&mut ui, &[press(UiKey::Undo), press(UiKey::Activate)]);
    assert_eq!(ui.number(id), Some(5.0));
}

/// Any edits, undone to the start and done again to the end.
#[test]
fn random_edits_go_back_and_forth() {
    let mut seed = 7u64;
    let mut random = |below: u64| {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (seed >> 33) % below
    };
    let words = ["a", "ß", " ", "日本", "👩‍👧", "e\u{301}", "\n", "x y"];
    for _ in 0..200 {
        let limits = HistoryLimits {
            steps: 1000,
            bytes: 100_000,
        };
        let mut line = LineEditor::new("stärt 日").with_history(limits);
        let mut clipboard = MemoryClipboard::default();
        let start = line.text().to_owned();
        for _ in 0..40 {
            let edit = input(|i| {
                i.modifiers.shift = random(3) == 0;
                i.modifiers.control = random(4) == 0;
                match random(12) {
                    0 | 1 => i.left = true,
                    2 => i.right = true,
                    3 => i.home = true,
                    4 => i.backspace = true,
                    5 => i.delete = true,
                    6 => i.cut = true,
                    7 => i.paste = true,
                    8 => i.undo = true,
                    9 => i.redo = true,
                    _ => i.text = words[random(8) as usize].into(),
                }
            });
            line.apply_with_clipboard(&edit, M, &mut clipboard);
        }
        while line.redo() {}
        let end = line.text().to_owned();
        while line.undo() {
            assert!(line.cursor() <= line.text().chars().count());
        }
        assert_eq!(line.text(), start);
        while line.redo() {}
        assert_eq!(line.text(), end);
    }
}
