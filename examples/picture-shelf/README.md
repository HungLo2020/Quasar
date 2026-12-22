# Picture Shelf

A thousand covers to scroll through, and a long job with a progress bar.

![The program: six covers in a row, one of them a placeholder, and a progress bar above](../../docs/assets/picture-shelf.png)

```sh
cargo run --release -p picture-shelf
cargo run -p picture-shelf -- --headless --folder /tmp/shelf --do "make 50"
cargo run --release -p picture-shelf -- --folder /tmp/shelf --do make --screenshot /tmp/shelf.png
```

Press "Make 1000 covers" first; the program draws them itself. They go in your
cache folder, or in the one given with `--folder`. `--help` lists the options.

## What it demonstrates

- Covers loaded and shrunk in the background while you scroll, within 32 MB
  (`Ui::set_picture`, `PictureLoader`). Cover 7 is broken on purpose and keeps its
  placeholder.
- A job that reports its progress to a bar and can be cancelled. The new covers
  replace the old ones at the very end, in a stretch that cannot be cancelled, so
  cancelling loses nothing.
- A step whose total is unknown: looking for the covers in the folder.
- A window that sleeps and is woken by pictures and jobs.

`src/covers.rs` is the long work, `src/app.rs` the whole program without a window,
and `src/window.rs` everything that needs one. Guides:
[Pictures from files](../../docs/desktop-programs.md#pictures-from-files) and
[Progress](../../docs/jobs.md#progress).

## Controls

| Input | Action |
|---|---|
| Mouse wheel | Scroll |
| `Tab`, arrows, `Enter` | Move between buttons and press them |

## Tests and measurements

```sh
cargo test -p picture-shelf --no-default-features   # without a window
python3 tools/check_budgets.py --only picture-shelf # frame times and memory while scrolling
```

`budgets.json` holds the limits. `--scroll FRAMES` prints the numbers for your
computer.
