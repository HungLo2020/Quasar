# quasar-document

The text model of an editor, for [Quasar](../../README.md) and other programs: a text
buffer with undo, several cursors, editing commands, search, folding, line wrapping,
snippets and file encodings. It has no window; `quasar-text-view` draws it.

```rust
use quasar_document::{Document, Motion, TextCommand, TextEditor};

let mut editor = TextEditor::new(Document::new("let a = 1;\nlet b = 2;"));
editor.run(TextCommand::AddCursor { down: true });
editor.run(TextCommand::Move { motion: Motion::LineEnd, select: false });
editor.run(TextCommand::Type { text: " //".into() });
assert_eq!(editor.document().text(), "let a = 1; //\nlet b = 2; //");
editor.run(TextCommand::Undo);
assert_eq!(editor.document().text(), "let a = 1;\nlet b = 2;");
```

Commands can be read from JSON (`{"op": "type", "text": "x"}`). Positions are byte
offsets, and `Pos` is a line and a column in characters, both from 0.

```toml
quasar-document = { git = "https://github.com/HungLo2020/Quasar" }
```

In the `quasar` crate, use the `document` feature.

Guide: [Text editors and terminals](../../docs/text-editors.md#editing-text)
