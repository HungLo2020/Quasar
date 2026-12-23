# quasar-terminal

A terminal emulator without a window, for programs made with
[Quasar](../../README.md). It runs a shell or any other program in a pseudo-terminal
and keeps the screen and the history. Draw its cells in your own interface, or read it
as text from a script or a test.

```rust,no_run
use quasar_terminal::{Key, Terminal, TerminalOptions};
use std::time::Duration;

fn main() -> std::io::Result<()> {
    // The user's shell, in the current folder.
    let mut terminal = Terminal::start(TerminalOptions::default())?;
    terminal.write("ls\r")?;
    terminal.settle(Duration::from_millis(200), Duration::from_secs(10));
    println!("{}", terminal.text(20)); // the last 20 lines

    terminal.key(&Key { name: "c", ctrl: true, ..Key::default() })?;
    for line in &terminal.view().lines {
        for cell in line {
            // Draw `cell.c` with `cell.fg` on `cell.bg`.
        }
    }
    Ok(())
}
```

```toml
quasar-terminal = { git = "https://github.com/HungLo2020/Quasar" }
```

Sending input never blocks. If a program doesn't read its input, sending fails once 4
MiB are waiting. The code for macOS and Windows 10 or later compiles but has not been
run. In the `quasar` crate, use the `terminal` feature.

Guide: [Text editors and terminals](../../docs/text-editors.md#terminals)
