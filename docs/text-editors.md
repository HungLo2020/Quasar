# Text editors and terminals

A code editor, a notes program, an in-game console or a tool with a script box
needs the same parts: text that can be edited, colours, help from a language
server, a terminal. Quasar has each as its own crate. None of them needs a
window, so they also work in a test, and all but the view in a command-line
program. A script or an AI agent can do everything a person can. The
[Quasar editor](editor.md#writing-the-games-code) is built from them.

| You want | Use |
|---|---|
| Text with undo, several cursors, search and folding | [`quasar-document`](#editing-text) |
| To show that text and edit it by mouse and keyboard | [`quasar-text-view`](#showing-the-text) |
| Syntax colours | [`quasar-syntax`](#colours) |
| Completion, errors, go to definition | [`quasar-lsp`](#language-servers) |
| A shell or another program in a terminal | [`quasar-terminal`](#terminals) |
| To start other programs safely | [`quasar-process`](#other-programs) |

For a plain text box in a form, a [`TextField` or `TextArea`](ui.md#widgets) is
enough.

## Editing text

`TextEditor` is a text with cursors. Keys, menus, scripts and agents all send it
the same commands, which are also plain JSON:

```rust
use quasar_document::{Document, TextCommand, TextEditor};

let bytes = std::fs::read("notes.txt")?;
let (document, notice) = Document::from_bytes(bytes)?; // finds the encoding
let mut editor = TextEditor::new(document);

editor.run(TextCommand::Type { text: "Hello".into() });
let command: TextCommand = serde_json::from_str(r#"{"op": "duplicate_lines"}"#)?;
editor.run(command);

std::fs::write("notes.txt", editor.document().to_bytes()?)?;
editor.document_mut().mark_saved();
```

`notice` is something to tell the person, such as mixed line endings. Saving
keeps the file's encoding, byte order mark and line endings.

Other parts follow the text by its `version()`: `changes_since(version)` lists the
edits after it, and `map_since(version)` moves a remembered place, such as a
bookmark, along with them. `Folds` and `WrapCache` do this for folded regions and
wrapped lines.

## Showing the text

`TextView` lays out the part of the text that is on screen, in any font and
script, and says what to draw. Files of 100 MB scroll and take typing without a
hitch.

```rust
use quasar_text::{FontStack, TextStyle};
use quasar_text_view::{Decorations, TextView, ViewColors, ViewOptions};

let mut stack = FontStack::new();
stack.add_bytes("My Mono", std::fs::read("assets/mono.ttf")?);
let fonts = Arc::new(Mutex::new(stack.build("en-US")?));

let mut view = TextView::new(fonts.clone(), TextStyle::new(14.0).with_family("My Mono"))?;
view.set_options(ViewOptions { wrap: true, ..Default::default() });

// Commands go through the view, so that Down goes a row down on screen:
view.run(&mut editor, command);

// The pointer, in pixels from the view's corner:
view.press(&mut editor, point, clicks, shift, alt);
view.drag(&mut editor, point);
view.release();
view.glide_by([0.0, 60.0]); // the wheel, smoothly

// Each frame:
view.set_size([width, height]);
let scrolling = view.update(&editor, dt); // true: draw another frame
let paint = view.paint(&editor, [x, y], &ViewColors::DARK, &Decorations::default());
```

`paint` is a list of rectangles and glyphs. With feature `render-2d`,
`TextViewPainter` draws it on a `quasar-render-2d` canvas; clip the canvas to the
view first.

`Decorations` adds syntax colours, search results, underlines and marks beside the
line numbers. Folding is on the view: people click the marks, and code calls
`toggle_fold`, `fold_all` and `unfold_all`.

For Chinese, Japanese, Korean and other input methods, call
`GameWindow::set_ime_area` each frame with `view.ime_area(&editor)` (moved to
where the view is in the window), and `view.set_preedit` with the text being
composed (`UiInput::preedit`). For the text fields of `quasar-ui`, `Ui::focused_text`
gives the area.

In a `quasar-ui` interface, draw the view in a `Widget::Custom` cell. With feature
`ui`, `view.access_text` gives `Ui::set_access_text` what a screen reader should
read, and `view.select_places` follows what the person selects there.

Lines of more than 10,000 bytes are laid out on a grid of equal cells, left to
right.

## Colours

```rust
use quasar_syntax::{Highlights, Language};

let mut colours = Highlights::new(Language::for_path(path));

// Each frame, with the lines on screen:
colours.update(editor.document(), &[first..last]);
let of_line = |line| {
    let spans = colours.line(line).unwrap_or_default();
    let coloured = |s: &Span| (s.start as usize..s.end as usize, theme(s.token));
    spans.iter().map(coloured).collect()
};
let decorations = Decorations { text: Some(&of_line), ..Default::default() };
```

`theme` is your own: a colour for each `Token`. `view.shown_ranges(document)` gives
the lines on screen for `update`.

For files of many megabytes, share one `HighlightWorker` between all texts and
use `Highlights::with_worker`. The work then happens on its thread, which wakes the
window when colours are ready. Feature `grammars` adds about 200 languages.

`Language::editor_options()` gives a `TextEditor` the language's comments and
usual indentation.

## Language servers

`LanguageTools` knows which server and formatter each language has and whether
they are installed. `Client` talks to one server:

```rust
use quasar_lsp::{Answer, Client, ClientOptions, Event, LanguageTools};

let tools = LanguageTools::builtin();
let rust = LanguageTools::find(&tools, path, "Rust").unwrap();
let mut client = Client::start(&rust.server()?, project, ClientOptions::default())?;
client.open(path, &rust.id(), editor.document());

// After each edit; only what changed is sent:
client.sync(path, editor.document());
let asked = client.complete(path, editor.document(), editor.primary().head)?;

// Each frame, or when woken:
for event in client.poll() {
    match event {
        Event::Answer(id, Ok(Answer::Completions(list))) if id == asked => show(list),
        Event::Diagnostics(path) => show_problems(client.diagnostics(&path)),
        _ => {}
    }
}
```

`server()` says what to install when there is none. A command-line tool or an
agent can call `client.wait(asked, timeout)` instead of polling.

## Terminals

```rust
use quasar_terminal::{Terminal, TerminalOptions};

let mut terminal = Terminal::start(TerminalOptions { cwd: project.into(), ..Default::default() })?;
terminal.write("cargo test\r")?;

// To draw it:
if terminal.poll() {
    let view = terminal.view(); // lines of cells with colours, and the cursor
}

// Or to read it:
terminal.settle(Duration::from_millis(500), Duration::from_secs(60));
let output = terminal.text(40);
```

`key`, `paste` and `pointer` send what the person does the way terminal programs
expect it. The [crate's page](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-terminal)
has the rest.

## Other programs

```rust
use quasar_process::Run;
use std::process::Command;

let mut rustfmt = Command::new("rustfmt");
rustfmt.args(["--emit", "stdout"]);
let done = Run::new(rustfmt)
    .input(document.text())
    .time_limit(Duration::from_secs(10))
    .run()?;
```

Live output, cancelling and the rest are in
[Running other programs](desktop-programs.md#running-other-programs), and
[Saving the person's files](desktop-programs.md#saving-the-persons-files) is
about writing the text back.

All of this runs on Linux, and compiles for Windows and macOS, where it has not
been run yet.
