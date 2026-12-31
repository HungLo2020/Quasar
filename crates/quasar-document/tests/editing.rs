//! Editing the way a person or an agent does, through commands.
use quasar_document::{
    Document, Edit, EditError, EditKind, FindState, Folds, Motion, Pos, Search, Selection,
    TextCommand, TextEditor,
};

fn editor(text: &str) -> TextEditor {
    let mut e = TextEditor::new(Document::new(text));
    e.options.line_comment = Some("//".into());
    e
}

fn click(e: &mut TextEditor, line: usize, col: usize) {
    e.run(TextCommand::Click {
        line,
        col,
        clicks: 1,
        extend: false,
        add: false,
    });
}

fn go(e: &mut TextEditor, motion: Motion, select: bool) {
    e.run(TextCommand::Move { motion, select });
}

fn write(e: &mut TextEditor, text: &str) {
    for c in text.chars() {
        e.run(if c == '\n' {
            TextCommand::Newline
        } else {
            TextCommand::Type { text: c.into() }
        });
    }
}

fn text(e: &TextEditor) -> String {
    e.document().text()
}

#[test]
fn typing_pairs_indents_and_undoes_in_steps() {
    let mut e = editor("");
    write(&mut e, "fn main() {\nlet x = (1, 2);");
    assert_eq!(text(&e), "fn main() {\n    let x = (1, 2);\n}");
    // Typing after stepping over `)` is a new undo step.
    e.run(TextCommand::Undo);
    assert_eq!(text(&e), "fn main() {\n    let x = (1, 2)\n}");
    e.run(TextCommand::Undo);
    assert_eq!(text(&e), "fn main() {\n    \n}");
    e.run(TextCommand::Redo);
    e.run(TextCommand::Redo);
    assert_eq!(text(&e), "fn main() {\n    let x = (1, 2);\n}");
    assert_eq!(e.cursor(), Pos::new(1, 19));

    let mut e = editor("fn f() {\n    x\n    ");
    click(&mut e, 2, 4);
    write(&mut e, "}");
    assert_eq!(text(&e), "fn f() {\n    x\n}", "a closing brace lines up");
}

#[test]
fn backspace_takes_pairs_indents_and_whole_emoji() {
    let mut e = editor("");
    write(&mut e, "(");
    e.run(TextCommand::Backspace);
    assert_eq!(text(&e), "");
    let mut e = editor("        x");
    click(&mut e, 0, 8);
    e.run(TextCommand::Backspace);
    assert_eq!(text(&e), "    x");
    let family = "👨‍👩‍👧";
    let mut e = editor(&format!("a{family}🇩🇪b"));
    go(&mut e, Motion::Right, false);
    go(&mut e, Motion::Right, false);
    assert_eq!(e.primary().head, 1 + family.len(), "one step");
    go(&mut e, Motion::Right, false);
    e.run(TextCommand::Backspace);
    assert_eq!(text(&e), format!("a{family}b"));
    e.run(TextCommand::Move {
        motion: Motion::DocStart,
        select: false,
    });
    e.run(TextCommand::Delete);
    e.run(TextCommand::Delete);
    assert_eq!(text(&e), "b");
}

#[test]
fn several_cursors_edit_together() {
    let mut e = editor("let a = 1;\nlet a2 = a;\nprint(a);");
    click(&mut e, 0, 4);
    for _ in 0..3 {
        e.run(TextCommand::AddNextOccurrence);
    }
    assert_eq!(e.selections().len(), 3);
    e.run(TextCommand::Type { text: "b".into() });
    e.run(TextCommand::Type { text: "c".into() });
    assert_eq!(text(&e), "let bc = 1;\nlet bc2 = bc;\nprint(a);");
    e.run(TextCommand::Undo);
    assert_eq!(text(&e), "let a = 1;\nlet a2 = a;\nprint(a);");
    assert_eq!(e.selections().len(), 3, "the cursors come back");

    let mut e = editor("a\nbb\nc");
    e.run(TextCommand::AddCursor { down: true });
    e.run(TextCommand::AddCursor { down: true });
    e.run(TextCommand::AddCursor { down: true });
    e.run(TextCommand::Type { text: "-".into() });
    assert_eq!(text(&e), "-a\n-bb\n-c");
    e.paste("1\n2\n3\n");
    assert_eq!(text(&e), "-1a\n-2bb\n-3c", "one line each");
    // Each cursor deletes its own word; the same word twice goes once.
    let mut e = editor("one two");
    e.set_selections(vec![Selection::caret(1), Selection::caret(3)]);
    e.run(TextCommand::DeleteWordLeft);
    assert_eq!(text(&e), " two");
    assert_eq!(e.selections().len(), 1);

    let mut e = editor("x y x\nX xx x");
    e.run(TextCommand::SelectAllOccurrences);
    assert_eq!(e.selections().len(), 5, "case counts, words do not");
    assert_eq!(e.primary(), Selection::of(0..1));
}

#[test]
fn clicks_and_rectangles() {
    let mut e = editor("foo.bar(baz)\nab\n\tlonger line");
    let mut hit = |line, col, clicks, extend, add| {
        e.run(TextCommand::Click {
            line,
            col,
            clicks,
            extend,
            add,
        });
        e.selections().to_vec()
    };
    assert_eq!(hit(0, 5, 2, false, false), [Selection::of(4..7)]);
    assert_eq!(hit(1, 0, 3, false, false), [Selection::of(13..16)]);
    assert_eq!(hit(0, 1, 1, false, false), [Selection::caret(1)]);
    assert_eq!(hit(0, 3, 1, true, false), [Selection::of(1..3)]);
    assert_eq!(hit(0, 1, 1, false, false).len(), 1);
    assert_eq!(hit(0, 5, 1, false, true).len(), 2);
    assert_eq!(hit(0, 5, 1, false, true).len(), 1, "again removes it");
    e.run(TextCommand::SelectRectangle {
        from: Pos::new(0, 1),
        to: Pos::new(2, 2),
    });
    let picked: Vec<_> = e
        .selections()
        .iter()
        .map(|s| e.document().slice(s.range()).into_owned())
        .collect();
    // The tab reaches column 4, so the last row covers it and an `l`.
    assert_eq!(picked, ["oo.b", "b", "\tl"]);
}

#[test]
fn whole_line_commands() {
    let mut e = editor("fn a() {\n    x();\n}");
    e.run(TextCommand::SelectAll);
    e.run(TextCommand::ToggleComment);
    assert_eq!(text(&e), "// fn a() {\n//     x();\n// }");
    e.run(TextCommand::ToggleComment);
    e.run(TextCommand::Indent);
    assert_eq!(text(&e), "    fn a() {\n        x();\n    }");
    assert_eq!(e.primary().range().start, 0, "the selection keeps the line");
    e.run(TextCommand::Outdent);
    assert_eq!(text(&e), "fn a() {\n    x();\n}");
    click(&mut e, 1, 2);
    e.run(TextCommand::DuplicateLines);
    assert_eq!(text(&e), "fn a() {\n    x();\n    x();\n}");
    assert_eq!(e.cursor(), Pos::new(2, 2));
    e.run(TextCommand::MoveLines { down: false });
    e.run(TextCommand::MoveLines { down: false });
    assert_eq!(text(&e), "    x();\nfn a() {\n    x();\n}");
    e.run(TextCommand::DeleteLines);
    assert_eq!(text(&e), "fn a() {\n    x();\n}");
    e.run(TextCommand::SelectLine);
    assert_eq!(e.selected_text(), "fn a() {\n");
    e.run(TextCommand::SelectLine);
    assert_eq!(e.selected_text(), "fn a() {\n    x();\n");
    click(&mut e, 2, 0);
    e.run(TextCommand::DeleteLines);
    assert_eq!(text(&e), "fn a() {\n    x();", "the last line");
    e.run(TextCommand::MoveLines { down: true });
    assert_eq!(e.document().line_count(), 2, "nowhere to go");
    assert_eq!(e.cut(), "    x();\n");
    assert_eq!(text(&e), "fn a() {");
}

#[test]
fn vertical_moves_keep_their_column() {
    let mut e = editor("abcdef\nab\n\tcdef\nabcdef");
    click(&mut e, 0, 5);
    go(&mut e, Motion::Down, false);
    assert_eq!(e.cursor(), Pos::new(1, 2));
    go(&mut e, Motion::Down, false);
    assert_eq!(e.cursor(), Pos::new(2, 2), "a tab is four columns");
    go(&mut e, Motion::Down, true);
    assert_eq!(e.cursor(), Pos::new(3, 5));
    go(&mut e, Motion::Left, false);
    assert_eq!(e.cursor(), Pos::new(2, 2), "the start of the selection");
    go(&mut e, Motion::Down, false);
    go(&mut e, Motion::Down, false);
    assert_eq!(e.primary().head, e.document().len(), "past the last line");
    go(&mut e, Motion::LineStart, false);
    assert_eq!(e.cursor(), Pos::new(3, 0));
}

#[test]
fn finding_and_replacing() {
    let mut e = editor("Spin spin SPIN spinner");
    let find = FindState {
        search: Search {
            whole_word: true,
            ..Search::new("spin")
        },
        replace: "turn".into(),
    };
    assert_eq!(e.find(&find.search, false), Some(0..4));
    assert_eq!(e.find(&find.search, false), Some(5..9));
    assert_eq!(e.find(&find.search, true), Some(0..4));
    assert!(e.replace_one(&find));
    assert_eq!(text(&e), "turn spin SPIN spinner");
    assert_eq!(e.selected_text(), "spin");
    assert_eq!(e.replace_all(&find), 2);
    assert_eq!(text(&e), "turn turn turn spinner");
    e.run(TextCommand::Undo);
    assert_eq!(text(&e), "turn spin SPIN spinner");
}

fn find_regex(pattern: &str, replace: &str) -> FindState {
    FindState {
        search: Search {
            regex: true,
            ..Search::new(pattern)
        },
        replace: replace.into(),
    }
}

#[test]
fn replacing_one_match_does_not_depend_on_how_many_there_are() {
    // All of them together would insert more than 16 MiB from 16,385 on.
    for (count, groups) in [(16_384, false), (16_385, false), (16_385, true)] {
        let source = "a ".repeat(count);
        let find = match groups {
            true => find_regex("(a)", &format!("${{1}}{}", "x".repeat(1023))),
            false => FindState {
                search: Search::new("a"),
                replace: "x".repeat(1024),
            },
        };
        let new = match groups {
            true => format!("a{}", "x".repeat(1023)),
            false => find.replace.clone(),
        };
        let mut e = editor(&source);
        e.find(&find.search, false);
        assert!(e.replace_one(&find));
        assert_eq!(text(&e), format!("{new}{}", &source[1..]));
        assert_eq!(e.primary().range(), 1025..1026);
        e.run(TextCommand::Undo);
        assert_eq!(text(&e), source);
        // Replacing all still has its limit, and changes nothing past it.
        let all = e.replace_all(&find);
        assert_eq!(all, if count == 16_384 { count } else { 0 });
        assert_eq!(text(&e) == source, count > 16_384);
    }
}

#[test]
fn only_a_selected_match_is_replaced() {
    let cases = [
        // pattern, replacement, text, selection, result
        (
            r"^(\w+) (\w+)$",
            "$2 $1",
            "one two\nthree four",
            8..18,
            "one two\nfour three",
        ),
        (r"\bcat\b", "dog", "concat cat", 3..6, "concat cat"),
        (r"\bcat\b", "dog", "concat cat", 7..10, "concat dog"),
        (r"é+", "e", "caféé", 3..7, "cafe"),
        (r"é+", "e", "caféé", 3..5, "caféé"),
        (r"a*", "b", "xaa", 0..0, "xaa"),
        (r"a*", "b", "xaa", 1..3, "xb"),
        (r"a(?-u:$)", "b", "a a", 0..1, "a a"),
    ];
    for (pattern, replace, before, range, after) in cases {
        let mut e = editor(before);
        e.set_selections(vec![Selection::of(range.clone())]);
        let replaced = e.replace_one(&find_regex(pattern, replace));
        assert_eq!(text(&e), after, "{pattern} at {range:?}");
        assert_eq!(replaced, before != after, "{pattern} at {range:?}");
    }
}

#[test]
fn a_match_that_cannot_be_replaced_stays_selected() {
    let mut e = editor("a a");
    let find = FindState {
        search: Search::new("a"),
        replace: "x".repeat(16 * 1024 * 1024 + 1),
    };
    e.find(&find.search, false);
    assert!(!e.replace_one(&find));
    assert_eq!((e.primary().range(), text(&e)), (0..1, "a a".to_owned()));
}

#[test]
fn commands_are_plain_json() {
    let json = r#"[{"op":"go_to_line","line":2},{"op":"type","text":"x"},
        {"op":"move","motion":"line_end"},{"op":"click","line":0,"col":1},
        {"op":"replace","edits":[{"start":{"line":0,"col":0},"end":{"line":0,"col":1},"text":"é"}]}]"#;
    let mut e = editor("a\nb");
    for command in serde_json::from_str::<Vec<TextCommand>>(json).unwrap() {
        e.run(command);
    }
    assert_eq!(text(&e), "é\nxb");
    assert_eq!(e.cursor(), Pos::new(0, 1));
}

#[test]
fn a_saved_document_is_unmodified_again_after_undo() {
    let mut e = editor("a\r\nb\r\n");
    assert!(!e.document().is_modified());
    write(&mut e, "x");
    e.document_mut().mark_saved();
    write(&mut e, "y");
    assert!(e.document().is_modified());
    e.run(TextCommand::Undo);
    assert_eq!(text(&e), "xa\nb\n");
    assert!(!e.document().is_modified());
    e.run(TextCommand::Undo);
    assert!(e.document().is_modified(), "older than the save");
    assert_eq!(e.document().to_bytes().unwrap(), b"a\r\nb\r\n");
}

#[test]
fn refused_edits_change_nothing() {
    let mut d = Document::new("héllo");
    let mut refuse = |edits: &[Edit]| {
        let e = d.apply(edits, &[], EditKind::Other).unwrap_err();
        assert_eq!((d.text().as_str(), d.version()), ("héllo", 0));
        e
    };
    assert_eq!(refuse(&[Edit::delete(0..99)]), EditError::BadRange);
    assert_eq!(refuse(&[Edit::insert(2, "x")]), EditError::BadRange);
    assert_eq!(
        refuse(&[Edit::delete(3..5), Edit::delete(0..4)]),
        EditError::Overlap
    );
}

#[test]
fn positions_in_every_way_of_counting() {
    let d = Document::new("a😀b\n\té");
    assert_eq!(d.pos(5), Pos::new(0, 2));
    assert_eq!(d.offset(Pos::new(0, 2)), 5);
    assert_eq!(d.offset(Pos::new(0, 99)), 6);
    assert_eq!(d.utf16_pos(5), (0, 3));
    assert_eq!(d.offset_of_utf16_pos(0, 3), 5);
    assert_eq!(d.offset_of_utf16_pos(9, 0), d.len());
    assert_eq!(d.utf16_len_to(7), 5);
    assert_eq!(d.offset_of_utf16(5), Some(7));
    assert_eq!(d.offset_of_utf16(99), None);
    assert_eq!(d.display_col(5, 4), 3, "an emoji takes two columns");
    assert_eq!(d.display_col(8, 4), 4);
    assert_eq!(d.offset_at_display_col(1, 5, 4), d.len());
    assert_eq!((d.line_len(0), d.line_len(1), d.line_len(7)), (3, 2, 0));
}

#[test]
fn followers_see_every_change_and_folds_stay() {
    let mut e = editor("a {\n  b\n  c\n}\nz\n");
    let mut folds = Folds::new(4);
    assert_eq!(folds.fold(e.document(), 2), Some(0), "the region around");
    assert_eq!(folds.hidden(), vec![1..=2]);
    assert_eq!(folds.shown_between(0, 6), 4);
    let mut mirror = text(&e);
    let mut seen = e.document().version();
    let mut follow = |e: &TextEditor| {
        for c in e.document().changes_since(seen).unwrap() {
            mirror.replace_range(c.range.clone(), &c.text);
        }
        seen = e.document().version();
        assert_eq!(mirror, text(e));
    };
    e.run(TextCommand::Insert {
        text: "one\ntwo\n".into(),
    });
    follow(&e);
    folds.update(e.document());
    assert_eq!(folds.hidden(), vec![3..=4], "moved with its line");
    assert!(folds.is_folded(e.document(), 2));
    assert_eq!((folds.shown_from(3), folds.shown_to(4)), (5, 2));
    e.set_selections(vec![Selection::caret(0), Selection::caret(4)]);
    e.run(TextCommand::Type { text: "x".into() });
    e.run(TextCommand::Undo);
    e.run(TextCommand::Redo);
    follow(&e);
    folds.reveal(e.document(), 3);
    assert!(folds.is_empty());
    folds.fold_all(e.document());
    assert_eq!(folds.hidden().len(), 1);
}

#[test]
fn set_text_touches_only_what_differs() {
    let mut e = editor("one\ntwo\nthree\nfour");
    e.set_selections(vec![Selection::caret(16)]);
    assert!(e.set_text("one\n2\nthree\r\nfour"));
    assert_eq!(e.primary().head, 14, "still before the `u`");
    assert_eq!(e.document().changes_since(0).unwrap().count(), 1);
    assert!(!e.set_text("one\n2\nthree\nfour"));
    e.document_mut().append_output("\nlog").unwrap();
    assert!(text(&e).ends_with("four\nlog"));
}

/// Random commands: undoing everything gives the first text back, redoing
/// everything the last, and every follower stays in step.
#[test]
fn random_editing_undoes_and_redoes_exactly() {
    let mut seed = 0x9e37_79b9_7f4a_7c15_u64;
    let mut next = |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % n as u64) as usize
    };
    let pieces = [
        "x", "(", ")", "\"", "猫", "e\u{301}", "\n", "ab\ncd", "👍🏽", " ", "\t", "}",
    ];
    let motions = [
        Motion::Left,
        Motion::Right,
        Motion::Up,
        Motion::Down,
        Motion::WordLeft,
        Motion::WordRight,
        Motion::LineStart,
        Motion::LineEnd,
        Motion::MatchingBracket,
    ];
    for _ in 0..40 {
        let first = "fn a(b) {\n    \"x\" // 猫\n}\n\n\tend";
        let mut e = editor(first);
        let mut mirror = first.to_owned();
        let mut seen = 0;
        for _ in 0..200 {
            let down = next(2) == 0;
            let command = match next(22) {
                0..=5 => TextCommand::Type {
                    text: pieces[next(pieces.len())].into(),
                },
                6 => TextCommand::Newline,
                7 | 8 => TextCommand::Backspace,
                9 => TextCommand::Delete,
                10 => TextCommand::DeleteWordLeft,
                11 => TextCommand::Indent,
                12 => TextCommand::Outdent,
                13 => TextCommand::ToggleComment,
                14 => TextCommand::DuplicateLines,
                15 => TextCommand::MoveLines { down },
                16 if next(4) == 0 => TextCommand::DeleteLines,
                17 => TextCommand::AddCursor { down },
                18 => TextCommand::AddNextOccurrence,
                19 => TextCommand::Collapse,
                _ => TextCommand::Move {
                    motion: motions[next(motions.len())],
                    select: next(3) == 0,
                },
            };
            let shown = format!("{command:?}");
            e.run(command);
            for c in e.document().changes_since(seen).unwrap() {
                mirror.replace_range(c.range.clone(), &c.text);
            }
            seen = e.document().version();
            assert_eq!(mirror, text(&e), "after {shown}");
            for s in e.selections() {
                assert!(e.document().is_boundary(s.head) && e.document().is_boundary(s.anchor));
            }
        }
        let last = text(&e);
        let steps =
            std::iter::from_fn(|| e.document().can_undo().then(|| e.run(TextCommand::Undo)));
        assert!(steps.count() > 0);
        assert_eq!(text(&e), first);
        while e.document().can_redo() {
            e.run(TextCommand::Redo);
        }
        assert_eq!(text(&e), last);
    }
}

/// A large file: typing, moving and undoing do not depend on its size.
#[test]
fn large_documents_stay_quick() {
    let line = "the quick brown fox jumps over the lazy dog, 猫 and all\n";
    let mut e = editor(&line.repeat(400_000));
    let started = std::time::Instant::now();
    e.run(TextCommand::GoToLine { line: 200_000 });
    for _ in 0..2_000 {
        e.run(TextCommand::Type { text: "x".into() });
        go(&mut e, Motion::Down, false);
    }
    for _ in 0..2_000 {
        e.run(TextCommand::Undo);
    }
    assert!(!e.document().is_modified());
    let took = started.elapsed();
    assert!(took.as_secs() < 5, "{took:?}");
    // Ten thousand cursors typing together (fewer without optimization).
    let cursors = if cfg!(debug_assertions) {
        2_000
    } else {
        10_000
    };
    e.set_selections(
        (0..cursors)
            .map(|i| Selection::caret(i * line.len()))
            .collect(),
    );
    let started = std::time::Instant::now();
    for _ in 0..5 {
        e.run(TextCommand::Type { text: "y".into() });
    }
    // One step, or several when a slow machine pauses between the keys.
    while e.document().is_modified() {
        assert!(e.document().can_undo());
        e.run(TextCommand::Undo);
    }
    let took = started.elapsed();
    assert!(took.as_secs() < 10, "{took:?}");
}
