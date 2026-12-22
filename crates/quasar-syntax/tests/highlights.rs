#![allow(clippy::single_range_in_vec_init)]
use quasar_document::{Document, Motion, Pos, TextCommand, TextEditor};
use quasar_syntax::{HighlightWorker, Highlighter, Highlights, Language, LineSpans, Token};
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

const LONG: Duration = Duration::from_secs(30);

fn fresh(language: Language, document: &Document) -> Vec<LineSpans> {
    Highlighter::new(language).spans(document.rope(), 0..document.line_count())
}

fn seen(highlights: &Highlights, document: &Document) -> Vec<LineSpans> {
    (0..document.line_count())
        .map(|i| highlights.line(i).expect("coloured"))
        .collect()
}

#[test]
fn an_edit_colours_what_follows_it() {
    let mut e = TextEditor::new(Document::new("a\n/* b\nc */\nd"));
    let mut h = Highlights::new(Language::RUST);
    assert!(h.update(e.document(), &[0..4]));
    assert_eq!(h.token_at(2, 0), Token::Comment);
    assert_eq!(h.token_at(3, 0), Token::Plain);
    assert!(!h.update(e.document(), &[0..4]), "nothing new");
    // Only the lines on screen are worked out.
    e.run(TextCommand::Click {
        line: 1,
        col: 0,
        clicks: 1,
        extend: false,
        add: false,
    });
    e.run(TextCommand::Delete);
    assert!(h.update(e.document(), &[0..2]));
    assert!(!h.is_current(&[2..3]));
    assert!(h.update(e.document(), &[0..4]));
    assert_eq!(h.token_at(2, 0), Token::Plain);
    e.run(TextCommand::Undo);
    h.update(e.document(), &[0..4]);
    assert_eq!(h.token_at(2, 0), Token::Comment);
}

/// After any edits, the colours are those of the text read from the top.
#[test]
fn random_edits_match_a_fresh_start() {
    let worker = HighlightWorker::new(|| {}).unwrap();
    let pieces = [
        "/*", "*/", "\"", "r#\"", "\"#", "\n", "fn x", " 猫 ", "// y\n", "1.5",
    ];
    let mut e = TextEditor::new(Document::new(&"let a = 1; // one\n".repeat(200)));
    let mut here = Highlights::new(Language::RUST);
    let mut there = Highlights::with_worker(Language::RUST, &worker);
    let mut seed = 0x9e37_79b9_7f4a_7c15u64;
    let mut next = |n: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        (seed % n as u64) as usize
    };
    for round in 0..400 {
        // Many cursors at once now and then, past what is followed singly.
        let cursors = if round % 40 == 39 { 90 } else { 1 + next(3) };
        for i in 0..cursors {
            let line = next(e.document().line_count());
            let col = next(20);
            e.run(TextCommand::Click {
                line,
                col,
                clicks: 1,
                extend: false,
                add: i > 0,
            });
        }
        match next(5) {
            0 => {
                e.run(TextCommand::Move {
                    motion: Motion::Down,
                    select: true,
                });
                e.run(TextCommand::Backspace);
            }
            1 => {
                e.run(TextCommand::Undo);
            }
            _ => {
                let text = pieces[next(pieces.len())].to_owned();
                e.run(TextCommand::Insert { text });
            }
        }
        let d = e.document();
        let top = next(d.line_count());
        there.update(d, &[top..top + 30]);
        if round % 10 == 9 {
            let all = [0..d.line_count()];
            here.update(d, &all);
            assert!(there.wait(d, &all, LONG));
            let expected = fresh(Language::RUST, d);
            assert_eq!(seen(&here, d), expected, "round {round}");
            assert_eq!(seen(&there, d), expected, "round {round}, on the thread");
        }
    }
}

#[test]
fn the_thread_says_when_colours_arrive_and_ends() {
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let worker = HighlightWorker::new(move || {
        count.fetch_add(1, Ordering::SeqCst);
    })
    .unwrap();
    let text = "fn main() {}\n".repeat(50_000);
    let d = Document::new(&text);
    let mut many: Vec<_> = (0..5)
        .map(|_| Highlights::with_worker(Language::RUST, &worker))
        .collect();
    // A view that moves on is not made to wait for where it was.
    for h in &mut many {
        h.update(&d, &[49_000..49_050]);
        h.update(&d, &[10..20, 15..60]);
    }
    for h in &mut many {
        assert!(h.wait(&d, &[10..60], LONG));
        assert_eq!(h.token_at(10, 0), Token::Keyword);
    }
    many[0].set_language(Language::PLAIN);
    assert!(many[0].wait(&d, &[10..60], LONG));
    assert_eq!(many[0].token_at(10, 0), Token::Plain);
    assert!(calls.load(Ordering::SeqCst) > 0);
    drop(many);
    drop(worker);
    let until = std::time::Instant::now() + LONG;
    while Arc::strong_count(&calls) > 1 {
        assert!(std::time::Instant::now() < until, "the thread did not end");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn languages_by_file_and_name() {
    for (name, language) in [
        ("main.rs", Language::RUST),
        ("Cargo.lock", Language::TOML),
        ("a/b/scene.JSON", Language::JSON),
        ("README.md", Language::MARKDOWN),
        ("shader.wgsl", Language::WGSL),
        ("notes", Language::PLAIN),
    ] {
        assert_eq!(Language::for_path(Path::new(name)), language, "{name}");
    }
    assert_eq!(serde_json::to_string(&Language::RUST).unwrap(), "\"Rust\"");
    assert_eq!(
        serde_json::from_str::<Language>("\"toml\"").unwrap(),
        Language::TOML
    );
    assert!(serde_json::from_str::<Language>("\"Klingon\"").is_err());
    let rust = Language::RUST.editor_options();
    assert_eq!(rust.line_comment.as_deref(), Some("//"));
    // Every token has its place in the list.
    for (i, token) in Token::ALL.iter().enumerate() {
        assert_eq!(*token as usize, i);
    }
}

/// Brackets in strings and comments do not count when finding a partner.
#[test]
fn colours_tell_which_brackets_are_text() {
    let mut e = TextEditor::new(Document::new("f(\"猫)\", x) // )"));
    let mut h = Highlights::new(Language::RUST);
    h.update(e.document(), &[0..1]);
    e.set_selections(vec![quasar_document::Selection::caret(1)]);
    let motion = Motion::MatchingBracket;
    let d = e.document().clone();
    e.run_with(
        TextCommand::Move {
            motion,
            select: false,
        },
        &|at| {
            let line = d.line_of(at);
            h.token_at(line, at - d.line_start(line)).is_quoted()
        },
    );
    assert_eq!(e.cursor(), Pos::new(0, 9));
}

#[cfg(feature = "grammars")]
mod grammars {
    use super::*;

    fn tokens(name: &str, text: &str) -> Vec<(String, Token)> {
        let d = Document::new(text);
        let language = Language::detect(Some(Path::new(name)), d.rope());
        fresh(language, &d)
            .iter()
            .enumerate()
            .flat_map(|(i, spans)| {
                let line = d.line(i).into_owned();
                spans
                    .iter()
                    .map(|s| (line[s.start as usize..s.end as usize].to_owned(), s.token))
                    .collect::<Vec<_>>()
            })
            .collect()
    }

    #[test]
    fn common_languages_have_colours() {
        for (name, text, wanted) in [
            (
                "a.py",
                "# hi\ndef f(x):\n    return \"s\\n\" + 1",
                &[
                    ("# hi", Token::Comment),
                    ("def", Token::Keyword),
                    ("f", Token::Function),
                    ("\\n", Token::Escape),
                    ("1", Token::Number),
                ][..],
            ),
            (
                "a.ts",
                "const x: number = 1; // n",
                &[
                    ("const", Token::Keyword),
                    ("number", Token::Type),
                    ("// n", Token::Comment),
                ],
            ),
            (
                "a.c",
                "/** d */\nint main(void) { return 0; }",
                &[
                    ("int", Token::Type),
                    ("main", Token::Function),
                    ("return", Token::Keyword),
                ],
            ),
            (
                "a.html",
                "<p class=\"x\">hi</p>",
                &[
                    ("p", Token::Tag),
                    ("class", Token::Attribute),
                    ("\"x\"", Token::String),
                ],
            ),
            (
                "a.css",
                "p { color: red; }",
                &[("p", Token::Tag), ("color", Token::Property)],
            ),
            ("a.yaml", "key: value", &[("key", Token::Property)]),
            (
                "a.diff",
                "--- a\n+++ b\n@@ -1 +1 @@\n-x\n+y",
                &[("-x", Token::Deleted), ("+y", Token::Inserted)],
            ),
            ("Makefile", "all: x\n\techo hi", &[("all", Token::Function)]),
            (
                "script",
                "#!/bin/sh\nif true; then echo 'x'; fi",
                &[("if", Token::Keyword), ("'x'", Token::String)],
            ),
        ] {
            let found = tokens(name, text);
            for (part, token) in wanted {
                assert!(
                    found.iter().any(|(s, t)| s == part && t == token),
                    "{name}: {part} is not {token:?} in {found:?}"
                );
            }
        }
    }

    #[test]
    fn there_are_many_languages() {
        let all = Language::all();
        assert!(all.len() > 150, "{}", all.len());
        for language in &all {
            assert_eq!(Language::by_name(language.name()), Some(*language));
        }
        assert_eq!(all.iter().filter(|l| l.name() == "Rust").count(), 1);
        assert!(quasar_syntax::grammar_notices().contains("Copyright"));
        let python = Language::by_name("python").unwrap();
        assert!(python.editor_options().indent_after_colon);
        assert_eq!(python.line_comment(), Some("#"));
        assert_eq!(serde_json::to_string(&python).unwrap(), "\"Python\"");
    }

    #[test]
    fn a_jump_down_reads_on_from_where_it_was() {
        let text = "x = '''\n".to_owned() + &"y = 1\n".repeat(200) + "'''\nz = 2\n";
        let d = Document::new(&text);
        let python = Language::for_path(Path::new("a.py"));
        let all = fresh(python, &d);
        let mut h = Highlighter::new(python);
        assert_eq!(h.spans(d.rope(), 150..160), all[150..160]);
        assert_eq!(h.spans(d.rope(), 195..203), all[195..203]);
        assert_eq!(all[150][0].token, Token::String);
        assert!(all[202].iter().all(|s| s.token != Token::String));
        // Stopped, it says so.
        assert!(
            Highlighter::new(python)
                .spans_while(d.rope(), 0..9, || false)
                .is_none()
        );
    }
}
