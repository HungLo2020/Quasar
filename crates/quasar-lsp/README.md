# quasar-lsp

A client for language servers (rust-analyzer, clangd, pyright and others),
without a window: completion, problems, hover, go to definition, references,
rename, formatting, symbols and code actions.

- `LanguageTools` knows the servers and formatters of about 20 languages, finds
  the installed ones, and says what to install otherwise. Add your own from a
  settings file.
- `Client` starts a server and talks to it. Only what changed in a file is sent,
  and the problems it reported move along with the text.
- Nothing waits for the server: `poll` returns what came, and `ClientOptions::wake`
  wakes a sleeping window. A script or an AI agent calls `wait` instead.
- A server that hangs, floods or crashes does not take the program with it.
- `Connection` speaks the same framing for other tools, such as debuggers.

Texts are [`quasar-document`](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-document)
documents. Much of this comes from the Slate text editor.

## Using it

```toml
[dependencies]
quasar-lsp = { git = "https://github.com/HungLo2020/Quasar" }
```

Add `tag = "vX.Y.Z"` to pin a release. Through the `quasar` umbrella crate it is
the `lsp` feature (`quasar::lsp`).

```rust,no_run
use quasar_document::Document;
use quasar_lsp::{Answer, Client, ClientOptions, LanguageTools};
use std::{path::Path, time::Duration};

let path = Path::new("/project/src/main.rs");
let tools = LanguageTools::builtin();
let rust = LanguageTools::find(&tools, path, "Rust").unwrap();
let mut client = Client::start(&rust.server()?, Path::new("/project"), ClientOptions::default())?;

let document = Document::new(&std::fs::read_to_string(path)?);
client.open(path, &rust.id(), &document);
let question = client.hover(path, &document, 3)?;
if let Answer::Hover(text) = client.wait(question, Duration::from_secs(20))? {
    println!("{text}");
}
# Ok::<(), Box<dyn std::error::Error>>(())
```

## Tests

```sh
cargo test -p quasar-lsp
cargo test -p quasar-lsp -- --ignored   # with the real rust-analyzer
```

All crates: [docs/crates.md](../../docs/crates.md).
