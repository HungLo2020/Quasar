# quasar-document

The text part of a text editor, with no window: the text itself, undo, several
cursors, editing commands, search, folding, line wrapping, encodings and
snippets.

- `Document` is the text. Files of many megabytes stay quick to edit. Every edit
  is one undo step, and typing a word is one step too. It keeps a list of what
  changed, so other parts (colours, a language server, bookmarks) can follow along
  with `changes_since` and `map_since`.
- `TextEditor` is a document with cursors. `run(TextCommand)` does everything a
  key or a mouse click does. Commands are plain JSON (`{"op":"type","text":"x"}`),
  so a script, a test or an AI agent edits exactly as a person does.
- `Search` finds and replaces: plain text, whole words or regular expressions.
- `Folds` hides indented regions, `WrapCache` wraps long lines to a width.
- `decode` and `encode` keep a file's encoding, byte order mark and line endings.
- `expand_snippet` turns `for ${1:x} in $2` into text and tab stops.

It draws nothing, reads no files and starts no threads. Much of it comes from the
Slate text editor.

## Using it

```toml
[dependencies]
quasar-document = { git = "https://github.com/HungLo2020/Quasar" }
```

Add `tag = "vX.Y.Z"` to pin a release. Through the `quasar` umbrella crate it is
the `document` feature (`quasar::document`).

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

## Positions

Places in the text are byte offsets (`usize`). `Pos` is a line and a column in
characters, both from 0, for people and agents. `utf16_pos` gives what language
servers use, and `display_col` where a character is on screen (tabs, wide
characters).

## Tests

```sh
cargo test -p quasar-document
```

All crates: [docs/crates.md](../../docs/crates.md).
