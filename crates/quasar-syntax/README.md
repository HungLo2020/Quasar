# quasar-syntax

Syntax colours for a text editor, without a window. It says what each piece of a
line is (a keyword, a string, a comment); the application picks the colours.

- `Highlights` keeps the colours of a
  [`quasar-document`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-document)
  text while it is edited. Give it the lines on screen each frame. Only what
  changed is read again.
- With a `HighlightWorker` the work happens on a thread, so opening the end of a
  huge file never stops the window. Old colours stay until new ones arrive.
- `Highlighter` colours a text once, for a preview or a command-line tool.
- `Language` finds the language of a file, how its comments start and how it is
  indented.

Rust, TOML, JSON, WGSL and Markdown are built in. Feature `grammars` adds about
200 more (syntect with the grammars of `bat`); `grammar_notices()` has their
licences, for a program that ships them. Lines longer than 64 KiB stay plain.

## Using it

```toml
[dependencies]
quasar-syntax = { git = "https://github.com/HungLo2020/Quasar", features = ["grammars"] }
```

Add `tag = "vX.Y.Z"` to pin a release. Through the `quasar` umbrella crate it is
the `syntax` feature (`quasar::syntax`), and `syntax-grammars` for the other
languages.

```rust
use quasar_document::Document;
use quasar_syntax::{Highlights, Language, Token};

let document = Document::new("// hello\nlet x = 1;");
let mut colours = Highlights::new(Language::for_path("a.rs".as_ref()));
let on_screen = 0..document.line_count();
colours.update(&document, std::slice::from_ref(&on_screen));
assert_eq!(colours.token_at(1, 0), Token::Keyword);
for span in colours.line(1).unwrap().iter() {
    println!("{}..{} {:?}", span.start, span.end, span.token);
}
```

## Tests

```sh
cargo test -p quasar-syntax --all-features
```

All crates: [docs/crates.md](../../docs/crates.md).
