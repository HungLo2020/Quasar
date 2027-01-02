# quasar-desktop

Desktop integration for programs made with [Quasar](../../README.md): the user's
theme settings, native file dialogs, opening files and links in other programs, and a single
running instance.

```rust
use quasar_desktop::{Appearance, Claim, Launch, Opener, PickKind, PickRequest, Picker, SingleInstance};

// Dark or light, and the accent color.
let dark = Appearance::read().dark_or(true);

// A file dialog that doesn't block the window.
let request = PickRequest::new(PickKind::OpenFile).filter("Notes", &["txt", "md"]);
let mut pick = Picker::system().ask(request, || { /* wake the window */ });
if let Some(answer) = pick.take() {
    println!("{answer:?}");
}

// A link in the browser, or a folder in the file manager.
Opener::system().open_link("https://example.org")?;

// A second launch hands its files to the first and ends.
match SingleInstance::claim("org.example.notes", &Launch::current())? {
    Claim::First(instance) => println!("{:?}", instance.launches()),
    Claim::HandedOver => return Ok(()),
}
```

```toml
quasar-desktop = { git = "https://github.com/HungLo2020/Quasar" }
```

On Linux the theme settings and file dialogs come from the desktop portal
(`xdg-desktop-portal`) over D-Bus. On Windows and macOS there are file dialogs but no
theme settings; that code has only been compiled, not run. In the `quasar` crate, use
the `desktop-services` feature.

Guide: [Desktop programs](../../docs/desktop-programs.md)
