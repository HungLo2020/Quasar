//! Real programs in a terminal, without a window.
#![cfg(unix)]
use quasar_terminal::{
    CursorShape, INPUT_LIMIT, Key, Palette, Pointer, PointerKind, Terminal, TerminalOptions,
};
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

const LONG: Duration = Duration::from_secs(20);

/// Runs a shell script in a terminal of 40 by 10.
fn run(script: &str) -> Terminal {
    Terminal::start(TerminalOptions {
        command: ["sh", "-c", script].map(String::from).to_vec(),
        cols: 40,
        lines: 10,
        scrollback: 1000,
        ..Default::default()
    })
    .unwrap()
}

#[track_caller]
fn until(t: &mut Terminal, what: &str, check: impl Fn(&mut Terminal) -> bool) {
    let end = Instant::now() + LONG;
    while !check(t) {
        assert!(Instant::now() < end, "{what}: {:?}", t.text(100));
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn pointer(kind: PointerKind) -> Pointer {
    Pointer {
        kind,
        button: 0,
        line: 1,
        col: 2,
        ctrl: false,
        shift: false,
        alt: false,
    }
}

#[test]
fn a_shell_runs_commands_and_ends() {
    let woken = Arc::new(AtomicUsize::new(0));
    let count = woken.clone();
    let dir = tempfile::tempdir().unwrap();
    let mut t = Terminal::start(TerminalOptions {
        cwd: dir.path().to_owned(),
        command: vec!["sh".into()],
        env: vec![("QUASAR_TRIAL".into(), "yes".into())],
        wake: Some(Arc::new(move || {
            count.fetch_add(1, Ordering::SeqCst);
        })),
        ..Default::default()
    })
    .unwrap();
    assert_eq!(t.title(), "sh");
    t.write("echo quasar-$((40+2)) $QUASAR_TRIAL $TERM\r")
        .unwrap();
    until(&mut t, "the answer", |t| {
        t.text(50).contains("quasar-42 yes xterm-256color")
    });
    assert!(woken.load(Ordering::SeqCst) > 0);
    assert!(t.poll() && !t.poll());
    // Its folder follows `cd`.
    t.write("mkdir inner; cd inner; stty size\r").unwrap();
    until(&mut t, "the size", |t| t.text(9).contains("24 80"));
    if cfg!(target_os = "linux") {
        assert_eq!(t.cwd().file_name().unwrap(), "inner");
    }
    t.resize(100, 30);
    assert_eq!(t.size(), (100, 30));
    t.write("stty size\r").unwrap();
    until(&mut t, "the new size", |t| t.text(9).contains("30 100"));
    assert_eq!(t.view().lines.len(), 30);
    t.settle(Duration::from_millis(50), LONG);
    t.write("exit 3\r").unwrap();
    until(&mut t, "the end", |t| t.exit_code() == Some(3));
    assert!(t.view().cursor.is_none());
    assert!(t.write("x").is_err());
}

#[test]
fn everything_a_program_wrote_is_there_when_it_has_ended() {
    let mut t = run("seq 1 500; printf 'last'");
    until(&mut t, "the end", |t| t.exit_code() == Some(0));
    let lines: Vec<String> = (1..=500)
        .map(|i| i.to_string())
        .chain(["last".into()])
        .collect();
    assert_eq!(t.text(usize::MAX), lines.join("\n"));
    assert_eq!(t.text(2), "500\nlast");
    // History is looked at by scrolling, and stays where it is.
    assert_eq!(t.view().scrolled, 0);
    t.scroll(5);
    let view = t.view();
    assert_eq!((view.scrolled, view.history), (5, 491));
    let first: String = view.lines[0].iter().map(|c| c.c).collect();
    assert_eq!(first.trim(), "487");
    t.clear_history();
    assert_eq!(t.view().history, 0);
    // A program left behind in the background does not keep it open.
    let mut t = run("sleep 30 & echo done");
    until(&mut t, "the end", |t| t.exit_code() == Some(0));
    assert_eq!(t.text(9), "done");
}

#[test]
fn cells_have_colours_and_shapes() {
    let mut t = run(
        "printf '\\033[31mr\\033[1mb\\033[0m\\033[7mi\\033[0m\\033[3;4;9mu\\033[0m\\033[38;5;196mx\\033[38;2;1;2;3;48;2;4;5;6mt\\033[0m猫e\\314\\201.\\033[5 q'; cat",
    );
    until(&mut t, "the text", |t| t.text(1).ends_with('.'));
    let palette = Palette::dark();
    let view = t.view();
    let cells = &view.lines[0];
    assert_eq!((cells[0].c, cells[0].fg), ('r', palette.ansi[1]));
    assert_eq!((cells[1].bold, cells[1].fg), (true, palette.ansi[9]));
    assert_eq!(
        (cells[2].fg, cells[2].bg),
        (palette.background, palette.foreground)
    );
    assert!(cells[3].italic && cells[3].underline && cells[3].strikeout);
    assert_eq!(cells[4].fg, [255, 0, 0]);
    assert_eq!((cells[5].fg, cells[5].bg), ([1, 2, 3], [4, 5, 6]));
    assert!(cells[6].c == '猫' && cells[6].wide && cells[7].continuation);
    assert_eq!((cells[8].c, &cells[8].marks[..]), ('e', &['\u{301}'][..]));
    assert_eq!(t.text(1), "rbiuxt猫e\u{301}.");
    assert_eq!(view.cursor, Some((0, 10)));
    until(&mut t, "the cursor", |t| {
        t.view().cursor_shape == CursorShape::Beam
    });
    assert!(view.lines.iter().all(|l| l.len() == 40));
    // Another theme, at once.
    t.set_palette(Palette::light());
    assert_eq!(t.view().lines[0][0].fg, Palette::light().ansi[1]);
}

#[test]
fn a_program_can_set_the_title_copy_and_ask() {
    // It asks where the cursor is and for the background colour, and shows
    // the answers it reads.
    let mut t = run(
        "printf '\\033]0;my \\001title\\007\\033]52;c;aGVsbG8=\\007\\007\\033]7;file:///usr\\007';\
         stty raw -echo; printf 'ab\\033[6n'; dd bs=1 count=6 2>/dev/null | od -An -c;\
         printf '\\033]52;c;?\\007\\033]11;?\\007'; dd bs=1 count=9 2>/dev/null | od -An -c; sleep 60",
    );
    until(&mut t, "the answers", |t| {
        let text = t.text(20).replace([' ', '\n'], "");
        text.contains("[1;3R") && text.contains("]11;rgb")
    });
    assert_eq!(t.title(), "my title");
    assert_eq!(t.take_clipboard().as_deref(), Some("hello"));
    assert_eq!(t.take_clipboard(), None);
    assert_eq!(t.bells(), 1);
}

#[test]
fn keys_mouse_and_paste_reach_the_program() {
    let show =
        "stty raw -echo; printf 'go'; while :; do dd bs=100 count=1 2>/dev/null | od -An -c; done";
    let mut t = run(&format!(
        "printf '\\033[?1000h\\033[?1006h\\033[?2004h'; {show}"
    ));
    until(&mut t, "the start", |t| t.text(9).contains("go"));
    let sent = |t: &mut Terminal, what: &str| {
        until(t, what, |t| {
            t.text(20).replace([' ', '\n'], "").contains(what)
        });
    };
    assert!(t.wants_mouse());
    let key = |name| Key {
        name,
        ctrl: true,
        ..Key::default()
    };
    assert!(t.key(&key("right")).unwrap());
    sent(&mut t, "033[1;5C");
    assert!(!t.key(&key("capslock")).unwrap());
    assert!(t.pointer(pointer(PointerKind::Press)).unwrap());
    sent(&mut t, "033[<0;3;2M");
    let held = Pointer {
        shift: true,
        ..pointer(PointerKind::Press)
    };
    assert!(!t.pointer(held).unwrap(), "Shift selects");
    t.paste("x\ny").unwrap();
    sent(&mut t, "[200~x\\ry033[201~");

    // Without the mouse the wheel scrolls, or moves in a full screen.
    let mut t = run(show);
    until(&mut t, "the start", |t| t.text(9).contains("go"));
    assert!(!t.pointer(pointer(PointerKind::WheelUp)).unwrap());
    let mut t = run(&format!("printf '\\033[?1049h'; {show}"));
    until(&mut t, "the start", |t| t.text(9).contains("go"));
    assert!(t.pointer(pointer(PointerKind::WheelUp)).unwrap());
    sent(&mut t, "033[A033[A033[A");
}

#[test]
fn selecting_text() {
    let mut t = run("printf 'one two-three\\nfour'; cat");
    until(&mut t, "the text", |t| t.text(2).ends_with("four"));
    let select = |t: &mut Terminal, from: (usize, f32), to: (usize, f32), clicks| {
        t.select_start(from.0, from.1, clicks);
        t.select_to(to.0, to.1);
        t.select_end();
        t.selected_text()
    };
    assert_eq!(
        select(&mut t, (0, 0.1), (0, 2.9), 1).as_deref(),
        Some("one")
    );
    assert_eq!(
        select(&mut t, (0, 2.9), (0, 0.1), 1).as_deref(),
        Some("one")
    );
    assert_eq!(
        select(&mut t, (0, 4.0), (1, 1.0), 1).as_deref(),
        Some("two-three\nf")
    );
    assert_eq!(select(&mut t, (0, 1.0), (0, 1.0), 1), None, "a click");
    assert_eq!(
        select(&mut t, (0, 1.0), (0, 1.0), 2).as_deref(),
        Some("one")
    );
    assert_eq!(
        select(&mut t, (1, 1.0), (1, 1.0), 3).as_deref(),
        Some("four\n")
    );
    assert!(t.view().lines[1][0].selected);
    t.clear_selection();
    assert_eq!(t.selected_text(), None);
    // Out of the grid is the nearest place in it.
    let all = select(&mut t, (0, -5.0), (99, 999.0), 1).unwrap();
    assert!(all.starts_with("one") && all.trim_end().ends_with("four"));
}

#[test]
fn a_program_that_does_not_read_or_floods_stops_nothing() {
    let mut t = run("stty raw -echo; echo go; sleep 60");
    until(&mut t, "the start", |t| t.text(9).contains("go"));
    let started = Instant::now();
    t.write(vec![b'x'; INPUT_LIMIT]).unwrap();
    let refused = t.write("more").unwrap_err();
    assert_eq!(refused.kind(), std::io::ErrorKind::WouldBlock);
    drop(t);
    let mut t = run("yes 'a line that goes on forever'");
    until(&mut t, "a full history", |t| t.view().history == 1000);
    assert!(started.elapsed() < LONG);
    // Drawing held back and never let go still shows.
    let mut t = run("printf '\\033[?2026hheld'; sleep 60");
    until(&mut t, "held text", |t| t.text(1) == "held");
}

#[cfg(target_os = "linux")]
#[test]
fn closing_a_terminal_ends_what_runs_in_it() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("pid");
    // One that ignores being hung up is ended too.
    let mut t = run(&format!(
        "trap '' HUP; echo $$ > {}; while :; do sleep 1; done",
        file.display()
    ));
    let read = || std::fs::read_to_string(&file).unwrap_or_default();
    until(&mut t, "its number", |_| read().ends_with('\n'));
    let id = read().trim().to_owned();
    let started = Instant::now();
    drop(t);
    assert!(started.elapsed() < Duration::from_millis(500), "no waiting");
    let end = Instant::now() + LONG;
    while std::path::Path::new(&format!("/proc/{id}")).exists() {
        assert!(Instant::now() < end, "it still runs");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_missing_program_is_said_by_name() {
    let options = TerminalOptions {
        command: vec!["no-such-program".into()],
        ..Default::default()
    };
    let error = Terminal::start(options).unwrap_err().to_string();
    assert!(error.contains("no-such-program"), "{error}");
}
