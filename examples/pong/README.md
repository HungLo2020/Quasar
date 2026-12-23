# Pong

The classic, for one or two players. It is the smallest whole game here that
doesn't use the ECS, only a few of Quasar's crates.

```sh
cargo run -p pong
cargo run -p pong -- --two-player
```

W and S move the left paddle, the up and down arrows the right one. Space serves,
P or Escape pauses, R starts again and Q quits. F11 is fullscreen, F2 changes how
pixels are scaled, and F3 keeps them whole. `--write-default-bindings` writes the
controls to a file, and `--bindings` plays with a changed one.

| File | What is in it |
|---|---|
| [src/lib.rs](src/lib.rs) | the rules |
| [src/render.rs](src/render.rs) | the picture, as a list of 2D shapes that a GPU or the CPU can draw |
| [src/controls.rs](src/controls.rs) | keys that can be changed |
| [src/desktop.rs](src/desktop.rs) | the window |
| [src/cli.rs](src/cli.rs) | the command line |

## Record and replay

A game can be recorded and played back, with or without a window, and ends the
same way:

```sh
cargo run -p pong --no-default-features -- --headless --autoplay --ticks 12000 \
  --record /tmp/inputs.json --state /tmp/state.json --screenshot /tmp/pong.png
cargo run -p pong --no-default-features -- --headless \
  --replay /tmp/inputs.json --state /tmp/replayed.json
cmp /tmp/state.json /tmp/replayed.json
```

`--no-default-features` builds it without any window or graphics crate. Recordings
belong to one version of the game.

## Files it keeps

Controls, window settings and records go to `data/` in the current folder, or to
the folders a launcher sets in `GAME_*_DIR`. A broken file is kept and not
overwritten. `--no-save` leaves them alone, and so does `--headless`.

```sh
cargo test -p pong
# Resizes the window, goes to fullscreen and back, and hides it, then quits
cargo run -p pong -- --autoplay --no-save --smoke-frames 30 --exercise-window
```

Guide: [App runner](../../docs/app-runner.md). All examples:
[docs/examples.md](../../docs/examples.md).
