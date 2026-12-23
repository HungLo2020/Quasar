use crate::*;
use quasar_document::{Document, Motion, Selection, TextCommand, TextEditor};
use quasar_text::{FontStack, TextStyle};
use std::sync::{Arc, Mutex};

const MONO: &[u8] = include_bytes!("../../quasar-editor/assets/fonts/DejaVuSansMono.ttf");
const SANS: &[u8] = include_bytes!("../../quasar-text/tests/fonts/DejaVuSans.ttf");
const DEVANAGARI: &[u8] =
    include_bytes!("../../quasar-text/tests/fonts/NotoSansDevanagari-Regular.ttf");

fn fonts() -> SharedFonts {
    let mut stack = FontStack::new();
    stack.add_bytes("sans", SANS.to_vec());
    stack.add_bytes("mono", MONO.to_vec());
    stack.add_bytes("devanagari", DEVANAGARI.to_vec());
    stack.with_default_family("DejaVu Sans");
    Arc::new(Mutex::new(stack.build("en").unwrap()))
}

fn view(options: ViewOptions, size: [f32; 2]) -> TextView {
    let style = TextStyle::new(14.0).with_line_height(20.0);
    let mut v = TextView::new(fonts(), style).unwrap();
    v.set_options(options);
    v.set_size(size);
    v
}

fn mono(options: ViewOptions, size: [f32; 2]) -> TextView {
    let mut v = view(options, size);
    let style = TextStyle::new(13.0)
        .with_family("DejaVu Sans Mono")
        .with_line_height(20.0)
        .with_cell(Some(8.0));
    v.set_style(style).unwrap();
    v
}

fn plain() -> ViewOptions {
    ViewOptions {
        line_numbers: false,
        fold_marks: false,
        scroll_bar: false,
        ..ViewOptions::default()
    }
}

fn wrapped() -> ViewOptions {
    ViewOptions {
        wrap: true,
        ..plain()
    }
}

fn editor(text: &str) -> TextEditor {
    TextEditor::new(Document::new(text))
}

fn mv(motion: Motion) -> TextCommand {
    TextCommand::Move {
        motion,
        select: false,
    }
}

fn caret(e: &mut TextEditor, at: usize) {
    e.set_selections(vec![Selection::caret(at)]);
}

/// Every place in the text can be clicked where its cursor is drawn.
#[test]
fn clicking_a_cursor_finds_its_place_in_any_script() {
    let texts = [
        "Hello, wörld fi ffl",
        "שלום עולם",
        "abc שלום def",
        "नमस्ते दुनिया",
        "e\u{301}a\u{300}o\u{308}",
        "a\tb\t\tc",
        "Ελληνικά и русский",
        "",
    ];
    for options in [plain(), wrapped()] {
        for text in texts {
            let mut v = view(options, [400.0, 200.0]);
            let mut e = editor(text);
            v.sync(&e);
            let mut at = 0;
            loop {
                caret(&mut e, at);
                let [x, y, w, h] = v.caret_rect(&e, at).unwrap();
                let hit = v.hit(&e, [x + w / 2.0, y + h / 2.0]);
                // Where directions meet, two places share an x.
                let again = v.caret_rect(&e, hit.offset).unwrap();
                assert!((again[0] - x).abs() <= 1.0, "{text:?} at {at}: {hit:?}");
                if at == text.len() {
                    break;
                }
                at = e.document().next_grapheme(at);
            }
        }
    }
}

#[test]
fn right_to_left_text_goes_right_to_left() {
    let v = view(plain(), [400.0, 200.0]);
    let e = editor("שלום");
    let x = |at| v.caret_rect(&e, at).unwrap()[0];
    assert!(x(0) > x(2) && x(2) > x(4) && x(4) > x(8));
    // In a line that starts left to right, only the Hebrew turns round.
    let v = view(plain(), [400.0, 200.0]);
    let e = editor("ab שלום");
    let x = |at| v.caret_rect(&e, at).unwrap()[0];
    assert!(x(0) < x(1) && x(5) > x(7));
}

#[test]
fn tabs_reach_the_editors_stops() {
    let mut v = mono(plain(), [400.0, 200.0]);
    let mut e = editor("\ta\nab\tc\nabcd\te\nabcdefgh");
    e.options.tab_width = 4;
    v.sync(&e);
    let x = |at: usize| v.caret_rect(&e, at).unwrap()[0] + 1.0;
    let line = |l| e.document().line_start(l);
    assert_eq!(x(1), 32.0);
    assert_eq!(x(line(1) + 3), 32.0);
    assert_eq!(x(line(2) + 5), 64.0);
    assert_eq!(x(line(3) + 8), 64.0);
}

#[test]
fn up_and_down_go_by_wrapped_rows_and_keep_their_place() {
    let mut v = mono(wrapped(), [82.0, 400.0]);
    // Ten cells to a row.
    let mut e = editor("aaaa bbbb cccc dddd eeee\nxy\nlast line here");
    caret(&mut e, 7);
    v.run(&mut e, mv(Motion::Down));
    assert_eq!(e.primary().head, 17, "the next row of the same line");
    v.run(&mut e, mv(Motion::Down));
    assert_eq!(e.primary().head, 24, "a short last row");
    v.run(&mut e, mv(Motion::Down));
    assert_eq!(e.document().pos(e.primary().head).line, 1);
    v.run(&mut e, mv(Motion::Down));
    let at = e.document().pos(e.primary().head);
    assert_eq!((at.line, at.col), (2, 7), "back where it was going");
    for _ in 0..4 {
        v.run(&mut e, mv(Motion::Up));
    }
    assert_eq!(e.primary().head, 7);
    // Home and End: the row, then the line.
    caret(&mut e, 12);
    v.run(&mut e, mv(Motion::LineStart));
    assert_eq!(e.primary().head, 10);
    v.run(&mut e, mv(Motion::LineStart));
    assert_eq!(e.primary().head, 0);
    caret(&mut e, 12);
    v.run(&mut e, mv(Motion::LineEnd));
    assert_eq!(e.primary().head, 19);
    v.run(&mut e, mv(Motion::LineEnd));
    assert_eq!(e.primary().head, 24);
    // The ends of the document.
    v.run(&mut e, mv(Motion::DocStart));
    v.run(&mut e, mv(Motion::Up));
    assert_eq!(e.primary().head, 0);
    v.run(&mut e, mv(Motion::DocEnd));
    v.run(&mut e, mv(Motion::Down));
    assert_eq!(e.primary().head, e.document().len());
}

#[test]
fn several_cursors_each_keep_their_own_place() {
    let mut v = mono(plain(), [400.0, 400.0]);
    let mut e = editor("abcdefgh\nab\nabcdefgh");
    e.set_selections(vec![Selection::caret(3), Selection::caret(7)]);
    v.run(&mut e, mv(Motion::Down));
    v.run(&mut e, TextCommand::AddCursor { down: true });
    assert!(e.selections().len() >= 2);
    let mut v = mono(plain(), [400.0, 400.0]);
    let mut e = editor("abcdefgh\nabcdefgh\nab\nabcdefgh\nabcdefgh");
    e.set_selections(vec![Selection::caret(3), Selection::caret(9 + 7)]);
    for _ in 0..3 {
        v.run(&mut e, mv(Motion::Down));
    }
    let cols: Vec<usize> = e
        .selections()
        .iter()
        .map(|s| e.document().pos(s.head).col)
        .collect();
    assert_eq!(cols, [3, 7]);
}

#[test]
fn folded_lines_are_skipped_and_open_for_the_cursor() {
    let mut v = mono(ViewOptions::default(), [400.0, 400.0]);
    let mut e = editor("fn a\n    one\n    two\nend");
    caret(&mut e, 10);
    v.toggle_fold(&mut e, 0);
    assert_eq!(e.primary().head, 4, "the cursor left the fold");
    assert_eq!(v.shown_lines(e.document()).len(), 2);
    v.run(&mut e, mv(Motion::Down));
    assert_eq!(e.document().pos(e.primary().head).line, 3);
    v.run(&mut e, mv(Motion::Left));
    v.run(&mut e, TextCommand::GoToLine { line: 3 });
    assert!(v.folds().is_empty(), "going into it opens it");
    // The mark in the gutter does the same.
    let mark = [v.gutter_width() - 3.0, 10.0];
    assert_eq!(v.hit(&e, mark).area, Area::FoldMark);
    v.press(&mut e, mark, 1, false, false);
    assert!(!v.folds().is_empty());
    v.press(&mut e, mark, 1, false, false);
    assert!(v.folds().is_empty());
}

#[test]
fn the_cursor_stays_in_view_and_the_view_in_the_document() {
    let text: String = (0..1000).map(|i| format!("line {i}\n")).collect();
    let mut v = mono(ViewOptions::default(), [300.0, 205.0]);
    let mut e = editor(&text);
    for motion in [Motion::DocEnd, Motion::PageUp, Motion::Up, Motion::DocStart] {
        for _ in 0..13 {
            v.run(&mut e, mv(motion));
            let rect = v.caret_rect(&e, e.primary().head).expect("on screen");
            assert!(
                rect[1] >= 0.0 && rect[1] + rect[3] <= 205.0,
                "{motion:?} {rect:?}"
            );
        }
    }
    v.scroll_by(&e, [0.0, 1e9]);
    assert_eq!(v.scroll_position().0, 1000.0, "the last line at the top");
    v.scroll_by(&e, [0.0, -1e9]);
    assert_eq!(v.scroll_position().0, 0.0);
    v.scroll_by(&e, [0.0, 30.0]);
    assert_eq!(v.scroll_position().0, 1.5);
    // Scrolling in two parts is scrolling once.
    let far = 20.0 * 700.0;
    v.scroll_by(&e, [0.0, far]);
    assert_eq!(v.scroll_position().0, 701.5);
    // The scroll bar.
    let (top, tall) = v.scroll_handle(e.document()).unwrap();
    assert!(top > 100.0 && top + tall <= 205.0);
    v.press(&mut e, [295.0, top + 2.0], 1, false, false);
    v.drag(&mut e, [295.0, 0.0]);
    v.release();
    assert_eq!(v.scroll_position().0, 0.0);
}

#[test]
fn smooth_scrolling_arrives_exactly() {
    let text = "x\n".repeat(500);
    let mut v = mono(plain(), [300.0, 200.0]);
    let e = editor(&text);
    v.glide_by([0.0, 60.0]);
    v.glide_by([0.0, 60.0]);
    let mut frames = 0;
    let mut last = 0.0;
    while v.update(&e, 1.0 / 60.0) {
        frames += 1;
        let at = v.scroll_position().0;
        assert!(at >= last, "it only goes forward");
        last = at;
        assert!(frames < 120, "it ends");
    }
    assert!(frames > 5, "it takes some frames: {frames}");
    assert!((v.scroll_position().0 - 6.0).abs() < 0.001);
    assert!(!v.update(&e, 1.0 / 60.0));
}

#[test]
fn edits_above_leave_the_view_where_it_is() {
    let text: String = (0..100).map(|i| format!("line {i}\n")).collect();
    let mut v = mono(plain(), [300.0, 200.0]);
    let mut e = editor(&text);
    v.scroll_to_line(&e, 50);
    let edit = quasar_document::Edit::insert(0, "new\nlines\n");
    let kind = quasar_document::EditKind::Other;
    e.document_mut().apply(&[edit], &[], kind).unwrap();
    v.sync(&e);
    assert_eq!(v.scroll_position().0, 52.0);
}

#[test]
fn an_edit_lays_out_only_the_lines_it_touches() {
    let text = "some words in a line\n".repeat(2000);
    let mut v = mono(ViewOptions::default(), [300.0, 400.0]);
    let mut e = editor(&text);
    v.scroll_to_line(&e, 1000);
    caret(&mut e, text.len() / 2 + 60);
    v.reveal(&e);
    let paint = |v: &TextView, e: &TextEditor| {
        v.paint(e, [0.0; 2], &ViewColors::DARK, &Decorations::default())
    };
    paint(&v, &e);
    let before = v.lines_laid_out();
    v.run(&mut e, TextCommand::Type { text: "a".into() });
    paint(&v, &e);
    assert_eq!(v.lines_laid_out(), before + 1);
    v.run(&mut e, TextCommand::Newline);
    paint(&v, &e);
    assert!(v.lines_laid_out() <= before + 3);
}

/// Very long lines go on a grid; it agrees with shaping where both can
/// draw the text.
#[test]
fn long_lines_match_short_ones() {
    let text = "let a\t= b(cde, 'fg');  // 猫 é\u{301} ".repeat(20);
    let place = |long_line: usize, wrap: bool| {
        let options = ViewOptions {
            long_line,
            wrap,
            ..plain()
        };
        let mut v = mono(options, [403.0, 4000.0]);
        let mut e = editor(&text);
        v.sync(&e);
        let mut at = 0;
        let mut out = Vec::new();
        while at < text.len() {
            caret(&mut e, at);
            let r = v.caret_rect(&e, at).unwrap();
            assert_eq!(v.hit(&e, [r[0] + 1.0, r[1] + 5.0]).offset, at);
            out.push((r[0], r[1]));
            at = e.document().next_grapheme(at);
        }
        out
    };
    assert!(place(10, false) == place(10_000, false));
    // Wrapped rows may break a little differently at blanks.
    assert_eq!(place(10, true).len(), place(10_000, true).len());
}

#[test]
fn a_line_of_many_megabytes_scrolls_and_edits() {
    let text = "0123456789abcdef".repeat(1 << 18);
    let mut v = mono(plain(), [400.0, 200.0]);
    let mut e = editor(&text);
    v.run(&mut e, mv(Motion::DocEnd));
    let rect = v.caret_rect(&e, text.len()).unwrap();
    assert!(rect[0] > 0.0 && rect[0] < 400.0, "{rect:?}");
    v.run(&mut e, TextCommand::Type { text: "!".into() });
    let glyphs = v
        .paint(&e, [0.0; 2], &ViewColors::DARK, &Decorations::default())
        .into_iter()
        .filter(|p| matches!(p, Paint::Glyph { .. }))
        .count();
    assert!((40..400).contains(&glyphs), "only what shows: {glyphs}");
    v.set_options(wrapped());
    v.run(&mut e, mv(Motion::DocStart));
    v.run(&mut e, mv(Motion::Down));
    assert_eq!(e.primary().head, 49);
}

#[test]
fn composing_text_shows_without_changing_the_document() {
    let mut v = mono(plain(), [400.0, 200.0]);
    let mut e = editor("ab cd");
    caret(&mut e, 2);
    let x = |v: &TextView, e: &TextEditor, at| v.caret_rect(e, at).unwrap()[0];
    let (before, end) = (x(&v, &e, 2), x(&v, &e, 5));
    v.set_preedit(&mut e, "かな", 1);
    assert_eq!(e.document().text(), "ab cd");
    assert!(x(&v, &e, 2) > before && x(&v, &e, 5) > end + 16.0);
    assert_eq!(v.ime_area(&e)[0], x(&v, &e, 2));
    // Clicking after it finds the text after it.
    let p = [x(&v, &e, 5), 5.0];
    assert_eq!(v.hit(&e, p).offset, 5);
    v.set_preedit(&mut e, "", 0);
    v.run(
        &mut e,
        TextCommand::Type {
            text: "仮名".into(),
        },
    );
    assert_eq!(e.document().text(), "ab仮名 cd");
    // Over a selection it takes its place.
    e.set_selections(vec![Selection::of(0..2)]);
    v.set_preedit(&mut e, "x", 1);
    assert_eq!(e.document().text(), "仮名 cd");
}

#[test]
fn painting_draws_what_shows() {
    let mut v = mono(ViewOptions::default(), [300.0, 100.0]);
    let text: String = (0..50).map(|i| format!("word{i}\n")).collect();
    let mut e = editor(&text);
    e.set_selections(vec![Selection::of(2..12)]);
    v.sync(&e);
    let red = [255, 0, 0, 255];
    let colors = |_: usize| vec![(0..4, red)];
    let with = Decorations {
        text: Some(&colors),
        underlines: vec![(0..5, red)],
        marks: vec![(1, red)],
        ..Decorations::default()
    };
    let c = ViewColors::DARK;
    let paint = v.paint(&e, [10.0, 20.0], &c, &with);
    let fills = |color| {
        let of = move |p: &&Paint| matches!(p, Paint::Fill { color: x, .. } if *x == color);
        paint.iter().filter(of).count()
    };
    assert_eq!(fills(c.cursor), 1);
    // Two rows of selected text, each with its line's end.
    assert_eq!(fills(c.selection), 4);
    assert_eq!(fills(red), 2);
    let reds = paint
        .iter()
        .filter(|p| matches!(p, Paint::Glyph { color, .. } if *color == red))
        .count();
    assert_eq!(reds, 20, "four letters on each of five rows");
    for p in &paint {
        if let Paint::Glyph { glyph, .. } = p {
            assert!(glyph.baseline > 20.0 && glyph.baseline < 125.0);
        }
    }
}

#[test]
fn odd_characters_do_not_break_a_line_up() {
    let v = mono(plain(), [400.0, 200.0]);
    let e = editor("a\u{0}b\u{85}c\u{2028}d\u{1c}e\rf");
    let end = e.document().line_range(0).end;
    assert!(v.caret_rect(&e, end).unwrap()[0] > 40.0);
}

#[cfg(feature = "ui")]
#[test]
fn a_screen_reader_gets_the_rows_and_moves_the_cursor() {
    let mut v = mono(ViewOptions::default(), [300.0, 100.0]);
    let text: String = (0..50).map(|i| format!("one two{i}\n")).collect();
    let mut e = editor(&text);
    caret(&mut e, 4);
    v.sync(&e);
    let area = v.access_text(&e, [10.0, 20.0]);
    assert_eq!(area.text(), text[..5 * 9]);
    let run = &area.runs[1];
    assert_eq!(run.text, "one two1\n");
    assert_eq!(run.words, [0, 4]);
    assert_eq!(run.lengths, [1; 9]);
    assert_eq!(run.positions[..3], [0.0, 8.0, 16.0]);
    assert_eq!(run.bounds.y, 40.0);
    let (_, at) = area.selection.unwrap();
    assert_eq!((at.run, at.character), (0, 4));
    // Where the reader puts the cursor.
    let to = quasar_ui::AccessTextPlace {
        run: 2,
        character: 7,
    };
    v.select_places(&mut e, at, to);
    assert_eq!(
        e.primary(),
        Selection {
            anchor: 4,
            head: 25
        }
    );
    // Scrolled away, the cursor's row is still there to read.
    v.scroll_to_line(&e, 30);
    let area = v.access_text(&e, [0.0; 2]);
    assert_eq!(area.runs[0].text, "one two2\n");
    assert_eq!(area.selection.unwrap().1.run, 0);
    assert_eq!(area.runs[1].text, "one two30\n");
    // The end of the text, and an empty one.
    v.run(&mut e, mv(Motion::DocEnd));
    let at = v.access_text(&e, [0.0; 2]).selection.unwrap().1;
    assert_eq!(at.character, 0);
    let (v, e) = (mono(plain(), [300.0, 100.0]), editor(""));
    let area = v.access_text(&e, [0.0; 2]);
    assert_eq!((area.runs.len(), area.text().as_str()), (1, ""));
}

#[test]
fn a_screen_of_long_lines_is_laid_out_once() {
    let text = format!("{}\n", "word ".repeat(80)).repeat(200);
    let e = editor(&text);
    let mut v = view(plain(), [400.0, 400.0]);
    let frame = |v: &mut TextView| {
        v.update(&e, 1.0 / 60.0);
        v.paint(&e, [0.0; 2], &ViewColors::DARK, &Decorations::default());
        v.lines_laid_out()
    };
    let first = frame(&mut v);
    assert!((20..30).contains(&first), "{first}");
    assert_eq!(frame(&mut v), first);
    // Lines out of view don't stay for ever.
    for _ in 0..8 {
        v.scroll_by(&e, [0.0, 400.0]);
        frame(&mut v);
    }
    let before = frame(&mut v);
    v.scroll_by(&e, [0.0, -100_000.0]);
    assert!(frame(&mut v) > before);
}
