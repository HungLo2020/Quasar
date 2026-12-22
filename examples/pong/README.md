# Pong

Quasar's first consumer and the workspace's default package: a 2D game on
`quasar-app`, `quasar-render-2d` draw lists, `quasar-input` rebindable
controls and portable storage, with a headless CLI, input recording and
replay, and packaging.

```sh
cargo run -p pong
cargo run -p pong -- --help
python3 tools/verify_pong.py   # CLI, replay, pixels and malformed input, headless
```

The game's simulation and software renderer live in the library (`src/lib.rs`)
and need no window or GPU; `src/desktop.rs` is the windowed front end.

The native exercise changes size, enters and leaves fullscreen, changes
sampling, and checks that a zero-sized surface defers rendering and then
recovers:

```sh
cargo run -p pong -- --autoplay --no-save --smoke-frames 30 --exercise-window
```

## Headless execution and replay

No window or GPU is initialized by `--headless`. For a build that also excludes
windowing/Vulkan dependencies, disable the example's default features:

```sh
cargo run -p pong --no-default-features -- --headless --autoplay --ticks 12000 \
  --record /tmp/pong-inputs.json --state /tmp/pong-state.json --screenshot /tmp/pong.png
cargo run -p pong --no-default-features -- --headless \
  --replay /tmp/pong-inputs.json --state /tmp/pong-replayed.json
cmp /tmp/pong-state.json /tmp/pong-replayed.json
```

`--record` also records real keyboard play. Replays contain per-tick game inputs,
mode, version, and simulation rate. Native and headless playback use the same
simulation. Determinism is checked within this implementation; replay compatibility
across future gameplay changes or all floating-point architectures is not promised.
Native screenshots use GPU readback at the logical game resolution. Headless
screenshots use the renderer's CPU reference path with the same draw list.
`cargo run -p pong -- --help` lists all options.

## Packaging and storage

```sh
python3 tools/package_pong.py
# Or package an already-built desktop executable during development:
python3 tools/package_pong.py --binary target/debug/pong
```

The ZIP contains only `app/bin/pong`, box art, and runtime notes. Normal play
writes `data/config/display.json`, `data/config/shared/controls.json`, and
`data/save/records.json`, relative to the
installation, and honors the `GAME_*_DIR` folders a launcher sets. Checkout runs use this
repository's `data/` directory. Missing data initializes automatically; corrupt
or unsupported files are preserved. `--no-save` skips these settings and records;
headless execution never loads or writes them. Explicit CLI output paths are
always honored.

[packaging/Pong.json](../../packaging/Pong.json) is a proposed Linux x64 Basalt catalog
entry. The package command does not publish a release or install the catalog
entry. Packages use the build host's libc baseline; a portable Linux baseline
and other platforms' runtime bundling still need release validation.
