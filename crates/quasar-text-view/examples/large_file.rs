//! How long a view of a very large file takes for a frame of scrolling, a
//! typed letter, a jump and more. Fails over the limits with `--check`.
//!
//! ```sh
//! cargo run --release -p quasar-text-view --example large_file -- --check
//! ```
use quasar_document::{Document, Motion, Selection, TextCommand, TextEditor};
use quasar_text::{FontStack, TextStyle};
use quasar_text_view::{Decorations, TextView, ViewColors, ViewOptions};
use std::{
    hint::black_box,
    sync::{Arc, Mutex},
    time::Instant,
};

const MONO: &[u8] = include_bytes!("../../quasar-editor/assets/fonts/DejaVuSansMono.ttf");
const SANS: &[u8] = include_bytes!("../../quasar-text/tests/fonts/DejaVuSans.ttf");

/// Milliseconds the slow frames (the 95th in a hundred) may take, with room
/// for a slow computer. A frame at 60 a second has 16.7 in all.
const LIMITS: [(&str, f64); 10] = [
    ("open", 1500.0),
    ("wheel", 6.0),
    ("wheel wrapped", 6.0),
    ("type", 6.0),
    ("type wrapped", 6.0),
    ("type at 100 cursors", 45.0),
    ("jump", 8.0),
    ("scroll bar", 35.0),
    ("type among lines of 9 KB", 60.0),
    ("type in a line of 20 MB", 30.0),
];

struct Page {
    view: TextView,
    editor: TextEditor,
}

impl Page {
    fn new(text: &str, wrap: bool, family: &str) -> Self {
        let mut stack = FontStack::new();
        stack.add_bytes("mono", MONO.to_vec());
        stack.add_bytes("sans", SANS.to_vec());
        let fonts = stack.build("en-US").expect("the fonts load");
        let style = TextStyle::new(13.0)
            .with_family(family)
            .with_line_height(17.0);
        let mut view = TextView::new(Arc::new(Mutex::new(fonts)), style).expect("a sound style");
        view.set_options(ViewOptions {
            wrap,
            ..ViewOptions::default()
        });
        view.set_size([1600.0, 1200.0]);
        Self {
            view,
            editor: TextEditor::new(Document::new(text)),
        }
    }

    /// All of a frame but the graphics card's part.
    fn frame(&mut self) {
        self.view.update(&self.editor, 1.0 / 60.0);
        let with = Decorations::default();
        black_box(
            self.view
                .paint(&self.editor, [0.0; 2], &ViewColors::DARK, &with),
        );
    }

    /// The 95th in a hundred of `frames` times, in milliseconds.
    fn time(&mut self, frames: usize, mut act: impl FnMut(&mut Self, usize)) -> f64 {
        self.frame();
        let mut times: Vec<f64> = (0..frames)
            .map(|i| {
                let start = Instant::now();
                act(self, i);
                self.frame();
                start.elapsed().as_secs_f64() * 1000.0
            })
            .collect();
        times.sort_by(f64::total_cmp);
        times[(times.len() * 95 / 100).min(times.len() - 1)]
    }

    fn cursor(&mut self, at: usize) {
        let at = self.editor.document().floor(at);
        self.editor.set_selections(vec![Selection::caret(at)]);
        self.view.reveal(&self.editor);
    }
}

fn letter(page: &mut Page, i: usize) {
    let text = char::from(b'a' + (i % 26) as u8).to_string();
    page.view.run(&mut page.editor, TextCommand::Type { text });
}

fn main() {
    let check = std::env::args().any(|a| a == "--check");
    let mut text = String::new();
    let mut line = 0;
    while text.len() < 100_000_000 {
        text.push_str(&format!(
            "{}fn step_{line}(state: &mut State, by: f32) -> bool {{ state.x += by * {line}.0; true }} // naïve → {}\n",
            "    ".repeat(line % 4),
            "words about it ".repeat(line % 9),
        ));
        line += 1;
    }
    let middle = text.len() / 2;
    let mut results: Vec<(&str, f64)> = Vec::new();

    let start = Instant::now();
    let mut page = Page::new(&text, false, "DejaVu Sans Mono");
    page.frame();
    results.push(("open", start.elapsed().as_secs_f64() * 1000.0));
    println!("{} MB, {line} lines", text.len() / 1_000_000);

    let wheel = |page: &mut Page, _| page.view.glide_by([0.0, 51.0]);
    page.cursor(middle);
    results.push(("wheel", page.time(600, wheel)));
    page.cursor(middle);
    results.push(("type", page.time(300, letter)));
    results.push((
        "jump",
        page.time(100, |page, i| {
            let motion = [Motion::DocEnd, Motion::DocStart][i % 2];
            let select = false;
            let command = TextCommand::Move { motion, select };
            page.view.run(&mut page.editor, command);
        }),
    ));
    results.push((
        "scroll bar",
        page.time(200, |page, i| {
            page.view.drag_handle(&page.editor, i as f32 * 5.0);
        }),
    ));
    page.cursor(middle);
    for _ in 0..99 {
        let down = TextCommand::AddCursor { down: true };
        page.view.run(&mut page.editor, down);
    }
    results.push(("type at 100 cursors", page.time(100, letter)));

    let mut page = Page::new(&text, true, "DejaVu Sans");
    page.view.set_size([700.0, 1200.0]);
    page.cursor(middle);
    results.push(("wheel wrapped", page.time(600, wheel)));
    page.cursor(middle);
    results.push(("type wrapped", page.time(300, letter)));

    let records = "words about it ".repeat(600);
    let records = format!("{records}\n").repeat(1000);
    let mut page = Page::new(&records, false, "DejaVu Sans Mono");
    results.push(("type among lines of 9 KB", page.time(100, letter)));
    drop(page);

    let long = "{\"key\":[1,2,3],\"name\":\"some value\"},".repeat(20_000_000 / 37);
    let mut page = Page::new(&long, true, "DejaVu Sans Mono");
    page.cursor(long.len() / 2);
    let wrapped = page.time(100, letter);
    let mut page = Page::new(&long, false, "DejaVu Sans Mono");
    page.cursor(long.len() / 2);
    let endless = page.time(100, letter);
    results.push(("type in a line of 20 MB", wrapped.max(endless)));

    let mut failed = false;
    for (name, limit) in LIMITS {
        let found = results.iter().find(|(n, _)| *n == name);
        let took = found.expect("every limit is measured").1;
        let over = took > limit;
        failed |= over;
        let note = if over { "  OVER" } else { "" };
        println!("{name:<26} {took:>9.2} ms   limit {limit:>7.1}{note}");
    }
    if check && failed {
        std::process::exit(1);
    }
}
