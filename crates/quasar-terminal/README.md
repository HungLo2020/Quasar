# quasar-terminal

A terminal without a window. It runs a shell or any program, understands what
the program draws (colours, wide characters, full-screen programs such as
`vim`), and keeps the screen and its
history. An application draws the cells; a script or an AI agent reads the
same terminal as text.

## Using it

```toml
[dependencies]
quasar-terminal = { git = "https://github.com/HungLo2020/Quasar" }
```

Add `tag = "vX.Y.Z"` to pin a release. Through the `quasar` umbrella crate it is
the `terminal` feature (`quasar::terminal`).

```rust,no_run
use quasar_terminal::{Key, Terminal, TerminalOptions};
use std::time::Duration;

# fn main() -> std::io::Result<()> {
// The user's shell, in the current folder.
let mut terminal = Terminal::start(TerminalOptions::default())?;
terminal.write("ls\r")?;
terminal.settle(Duration::from_millis(200), Duration::from_secs(10));
println!("{}", terminal.text(20));

terminal.key(&Key { name: "c", ctrl: true, ..Key::default() })?;
for line in &terminal.view().lines {
    for cell in line {
        // Draw `cell.c` with `cell.fg` on `cell.bg`.
    }
}
# Ok(())
# }
```

## Drawing

`TerminalOptions::wake` is called from another thread when something changed.
Wake the window there, and when `poll` returns true, draw `view()`: its lines
of cells, the cursor and how far it is scrolled back. Colours come from a
`Palette` (`dark`, `light` or your own), which `set_palette` can change at any
time. Tell the terminal about its size with `resize`, in columns and lines.

`title`, `cwd` (the folder the shell is in now), `bells`, `take_clipboard` and
`exit_code` tell the rest. The exit code appears once everything the program
wrote is on the screen.

## Input

- `key` sends a key press the way xterm does, and scrolls back down.
- `paste` drops control characters, so pasted text cannot press keys.
- `pointer` offers the mouse to the program. When it returns false, use the
  event yourself: `scroll`, or `select_start`, `select_to` and `select_end`,
  then `selected_text`. Holding Shift always selects.
- `write` sends bytes as they are.

None of these ever wait. A program that does not read its input can have 4 MiB
waiting; after that they return an error and send nothing.

## Safety

A program can put text on the clipboard (the application decides what to do
with it) but can never read the clipboard. Titles lose their control
characters. Dropping a `Terminal` tells everything in it that the terminal is
gone, and ends the program a second later if it is still there.

It runs on Linux, macOS and Windows 10 or later. Windows and macOS are only
checked to compile so far.

## Tests

```sh
cargo test -p quasar-terminal
```

All crates: [docs/crates.md](../../docs/crates.md).
