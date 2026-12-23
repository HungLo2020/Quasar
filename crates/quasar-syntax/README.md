# quasar-syntax

Syntax highlighting for text editors made with [Quasar](../../README.md). It
classifies each piece of a line as a keyword, string, comment and so on, and updates
only what an edit changed. You choose the colors.

```rust
use quasar_document::Document;
use quasar_syntax::{Highlights, Language, Token};

let document = Document::new("// hello\nlet x = 1;");
let mut highlights = Highlights::new(Language::for_path("a.rs".as_ref()));
let visible = 0..document.line_count();
highlights.update(&document, std::slice::from_ref(&visible));
assert_eq!(highlights.token_at(1, 0), Token::Keyword);
for span in highlights.line(1).unwrap().iter() {
    println!("{}..{} {:?}", span.start, span.end, span.token);
}
```

```toml
quasar-syntax = { git = "https://github.com/HungLo2020/Quasar" }
```

Rust, TOML, JSON, WGSL and Markdown are built in. The `grammars` feature adds about
200 languages; programs that ship it should show the licenses from
`grammar_notices()`. Lines longer than 64 KiB are not highlighted. In the `quasar`
crate, use the features `syntax` and `syntax-grammars`.

For very large files, `Highlights::with_worker` highlights on a thread. To highlight a
text once, use `Highlighter`.

Guide: [Text editors and terminals](../../docs/text-editors.md#syntax-highlighting)
