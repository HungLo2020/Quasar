# Text editors and terminals

Quasar has the parts to build a code editor, a notes program, an in-game script
editor or a terminal into your program. The [Quasar editor's](editor.md) own code
panel is made of them.

| For | Crate and feature of `quasar` |
|---|---|
| Text with undo, several cursors, search and folding | `quasar-document`, `document` |
| Showing and editing that text in a window | `quasar-text-view`, `text-view` |
| Syntax highlighting | `quasar-syntax`, `syntax` |
| Completion, errors and go to definition from language servers | `quasar-lsp`, `lsp` |
| A shell or another terminal program | `quasar-terminal`, `terminal` |

Only `quasar-text-view` draws anything, so you can also use the others in
command-line programs and tests. Terminals and language servers are tested on Linux;
on Windows and macOS the code compiles but has not been run.

For a plain text box in a form, use the `TextField` or `TextArea` of
[`quasar-ui`](ui.md) instead.

## Editing text

A `TextEditor` is a `Document` with cursors. Keyboard shortcuts, menus and scripts
all send it `TextCommand`s, which can also be read from JSON:

```rust
use quasar_document::{Document, TextCommand, TextEditor};

let bytes = std::fs::read("notes.txt")?;
let (document, warning) = Document::from_bytes(bytes)?;
let mut editor = TextEditor::new(document);

editor.run(TextCommand::Type { text: "Hello".into() });
let command: TextCommand = serde_json::from_str(r#"{"op": "duplicate_lines"}"#)?;
editor.run(command);

std::fs::write("notes.txt", editor.document().to_bytes()?)?;
editor.document_mut().mark_saved();
```

`from_bytes` detects the encoding, and `to_bytes` writes the same encoding, byte
order mark and line endings back. `warning` is a message for the user, for example
about mixed line endings. To save without overwriting another program's changes, see
[Saving documents](desktop-programs.md#saving-documents).

Positions are byte offsets. `Document::pos` and `Document::offset` convert between
those and lines and columns, which count from 0.

To keep something in step with the text, remember `Document::version()`.
`changes_since(version)` returns the edits made after it, and `map_since(version)`
moves an old position, such as a bookmark, to where it is now.

`Search` finds and replaces plain text, whole words and regular expressions.
`TextEditor::replace_one` replaces the selected match, and `replace_all` all of them in
one undo step, unless that would insert more than 16 MiB.
`expand_snippet` expands snippets such as `for ${1:x} in $2`.

## Showing the text

`TextView` lays out the visible part of a text with your fonts. It handles any
script, emoji, word wrap, folding, line numbers and smooth scrolling, and stays fast
with files of 100 MB.

<!-- sample:
use quasar_document::{TextCommand, TextEditor};
let mut editor: TextEditor = todo!(); let command: TextCommand = todo!(); let point = [0.0f32; 2]; let (clicks, shift, alt) = (1u32, false, false);
let (x, y, width, height, dt) = (0.0f32, 0.0f32, 0.0f32, 0.0f32, 0.0f32); -->
```rust
use quasar_text::{FontStack, TextStyle};
use quasar_text_view::{Decorations, TextView, ViewColors, ViewOptions};
use std::sync::{Arc, Mutex};

let mut stack = FontStack::new();
stack.add_bytes("My Mono", std::fs::read("assets/mono.ttf")?);
let fonts = Arc::new(Mutex::new(stack.build("en-US")?));

let mut view = TextView::new(fonts, TextStyle::new(14.0).with_family("My Mono"))?;
view.set_options(ViewOptions { wrap: true, ..Default::default() });

// Keys. Go through the view, so that Down follows wrapped lines:
view.run(&mut editor, command);

// The mouse, in pixels from the view's corner:
view.press(&mut editor, point, clicks, shift, alt);
view.drag(&mut editor, point);
view.release();
view.glide_by([0.0, 60.0]); // the wheel

// Each frame:
view.set_size([width, height]);
let scrolling = view.update(&editor, dt); // true: draw another frame
let paint = view.paint(&editor, [x, y], &ViewColors::DARK, &Decorations::default());
```

`paint` returns a list of rectangles and glyphs. The `render-2d` feature has a
`TextViewPainter` that draws it on a `quasar-render-2d` canvas; clip the canvas to
the view first. `Decorations` adds syntax colors, search results, underlines for
errors and marks beside the line numbers.

Use one `TextView` for each document. Lines longer than 10,000 bytes
(`ViewOptions::long_line`) are laid out on a fixed grid, left to right, which keeps
minified files usable.

**In a `quasar-ui` interface**, draw the view in a `Widget::Custom`. With the `ui`
feature, pass `view.access_text(..)` to `Ui::set_access_text` for screen readers, and
use `view.select_places` for what they select.

**For Chinese, Japanese, Korean and other input methods**, call
`GameWindow::set_ime_area` every frame with `view.ime_area(&editor)`, moved to the
view's place in the window. Pass the text being composed (`UiInput::preedit`) to
`view.set_preedit`.

## Syntax highlighting

`Highlights` says what each piece of a line is, such as a keyword, string or comment.
You choose the colors with a function of your own, `color` here, which returns RGBA:

<!-- sample:
let path = std::path::Path::new("a.rs"); let editor: quasar_document::TextEditor = todo!(); let view: quasar_text_view::TextView = todo!();
fn color(t: quasar_syntax::Token) -> [u8; 4] { todo!() } -->
```rust
use quasar_syntax::{Highlights, Language, Span};
use quasar_text_view::Decorations;

let mut highlights = Highlights::new(Language::for_path(path));

// Each frame:
let document = editor.document();
highlights.update(document, &view.shown_ranges(document));
let of_line = |line| {
    let spans = highlights.line(line).unwrap_or_default();
    let colored = |s: &Span| (s.start as usize..s.end as usize, color(s.token));
    spans.iter().map(colored).collect()
};
let decorations = Decorations { text: Some(&of_line), ..Default::default() };
```

Rust, TOML, JSON, WGSL and Markdown are built in. The `grammars` feature
(`syntax-grammars` in `quasar`) adds about 200 languages.

For files of many megabytes, create one `HighlightWorker` for the program and use
`Highlights::with_worker`, which moves the work to a thread.

`Language::editor_options()` gives a `TextEditor` the comment style and usual
indentation of a language.

## Language servers

`LanguageTools` lists the servers and formatters of about 20 languages and finds the
installed ones. `Client` talks to one server:

<!-- sample:
use quasar_lsp::{Completions, Diagnostic}; fn show(c: Completions) {} fn show_problems(d: &[Diagnostic]) {}
let path = std::path::Path::new("a.rs"); let project = path; let editor: quasar_document::TextEditor = todo!(); -->
```rust
use quasar_lsp::{Answer, Client, ClientOptions, Event, LanguageTools};

let tools = LanguageTools::builtin();
let rust = LanguageTools::find(&tools, path, "Rust").unwrap();
let mut client = Client::start(&rust.server()?, project, ClientOptions::default())?;
client.open(path, &rust.id(), editor.document());

// After each edit:
client.sync(path, editor.document());
let asked = client.complete(path, editor.document(), editor.primary().head)?;

// Each frame:
for event in client.poll() {
    match event {
        Event::Answer(id, Ok(Answer::Completions(list))) if id == asked => show(list),
        Event::Diagnostics(path) => show_problems(client.diagnostics(&path)),
        _ => {}
    }
}
```

If no server is installed, the error of `server()` says how to get one. Requests
don't block; set `ClientOptions::wake` to wake a sleeping window when an answer
arrives. A command-line tool can block on `client.wait(asked, timeout)`.

`Client` also has hover, definitions, references, rename, formatting, symbols and
code actions.

## Terminals

`Terminal` runs a shell, or any other program, in a pseudo-terminal and keeps its
screen and history:

<!-- sample:
let project = std::path::Path::new("."); use std::time::Duration; -->
```rust
use quasar_terminal::{Terminal, TerminalOptions};

let mut terminal = Terminal::start(TerminalOptions { cwd: project.into(), ..Default::default() })?;
terminal.write("cargo test\r")?;

// To draw it, each frame:
if terminal.poll() {
    let view = terminal.view(); // lines of cells with colors, and the cursor
}

// To read it from a script or a test:
terminal.settle(Duration::from_millis(500), Duration::from_secs(60));
let output = terminal.text(40); // the last 40 lines
```

`settle` waits until the program has been quiet for the first duration, at most for
the second.

**Drawing.** `TerminalOptions::wake` is called when something changed. Call `resize`
with the number of columns and lines that fit your view. `Palette` sets the colors.

**Input.** `key` sends a key press, and `paste` sends text without control
characters, so that pasted text can't press keys. `pointer` offers a mouse event to
the program. If it returns false, use the event yourself to scroll or to select, with
`select_start`, `select_to` and `select_end`. Shift always selects.

**Clipboard and state.** The program can ask to change the clipboard, which you
apply, or not, after `take_clipboard`. It can never read it. `title`, `cwd`, `bells`
and `exit_code` return the rest. Dropping the `Terminal` ends the program.
