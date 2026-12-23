# quasar-lsp

A client for language servers such as rust-analyzer, clangd and pyright, for editors
and tools made with [Quasar](../../README.md): completion, diagnostics, hover, go to
definition, references, rename, formatting, symbols and code actions.

```rust,no_run
use quasar_document::Document;
use quasar_lsp::{Answer, Client, ClientOptions, LanguageTools};
use std::{path::Path, time::Duration};

fn main() -> Result<(), Box<dyn std::error::Error>> {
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
    Ok(())
}
```

`wait` blocks. In a window, call `poll` each frame instead.

```toml
quasar-lsp = { git = "https://github.com/HungLo2020/Quasar" }
```

`LanguageTools` knows the servers and formatters of about 20 languages, and you can
add your own. In the `quasar` crate, use the `lsp` feature.

Guide: [Text editors and terminals](../../docs/text-editors.md#language-servers)
