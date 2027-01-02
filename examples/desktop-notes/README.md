# Desktop Notes

A small notes program: what a desktop tool, rather than a game, looks like on
Quasar.

![The program: a menu, buttons with icons, a list of notes, settings and the open note](../../docs/assets/desktop-notes.png)

```sh
cargo run --release -p desktop-notes
cargo run --release -p desktop-notes -- README.md
cargo run -p desktop-notes -- --headless --folder /tmp/notes --do "new" --do "write Milk\nBread" --do save
cargo run -p desktop-notes -- --folder /tmp/notes --screenshot /tmp/notes.png --size 1800x1200 --scale 2
```

`--help` lists the options. Every menu item and button is a command, and `--do`
gives the same commands from the command line. `--folder` keeps everything in
one folder; without it notes and settings go in the usual per-user folders.

With `--headless`, a command that doesn't do its work, such as a save without permission, is
named on standard error, and the program ends with status 1. You can use it while the window is
open: both check each file before they write it. The window shows new notes after its next start.

## What it demonstrates

- An event-driven window: it waits for input, OS events and scheduled changes
  such as a blinking caret (`AppConfig::for_program`, `Ui::next_change`).
  It requests redraw when the picture differs or the window needs drawing.
- The desktop's dark or light look, accent colour and fonts, followed while it
  runs, or a look chosen by the person.
- The desktop's file pickers, answered in advance in the tests.
- Files dropped on the window become notes, and the notes' folder opens in the file manager.
- Saving that loses nothing: a new note never takes a name that exists by now, and when
  another program changed a file, the person chooses between the two texts. Quitting with a
  note that can't be saved asks first.
- One window: starting it again with a file opens the file in the window that is
  already there and brings it forward.
- Icons on buttons, menu items and labels, and a window icon from an SVG.
- Menus whose shortcuts work (`Commands`), and undo from the menu and the keyboard.
- A note in a window of its own, which asks whether to save when it is closed. "Save all"
  saves it too.
- A list with shortened titles, a multi-line text box, a number box, a
  section that opens and closes, and a start page whose cards reflow.
- Standard folders and a remembered window size.

`src/notes.rs` keeps the files, `src/app.rs` is the whole program without a
window, `src/apart.rs` a note in its own window, and `src/window.rs` is everything that needs one. The guide is
[docs/desktop-programs.md](../../docs/desktop-programs.md).

## Controls

| Input | Action |
|---|---|
| `Ctrl+N`, `Ctrl+O`, `Ctrl+S`, `Ctrl+Q` | New, open a file, save all, save and quit |
| `Ctrl+Z`, `Ctrl+Shift+Z` or `Ctrl+Y` | Undo, redo |
| `Ctrl+Shift+W` | Open the note in its own window; there `Ctrl+S` saves and `Ctrl+W` closes |
| `Tab`, arrows, `Enter` | Move between buttons and press them |

## Tests and measurements

```sh
cargo test -p desktop-notes --no-default-features   # without a window
python3 tools/check_budgets.py --only desktop-notes # start-up, idle cost, size
```

`budgets.json` holds the limits. `--measure SECONDS` prints the numbers for your
computer.
