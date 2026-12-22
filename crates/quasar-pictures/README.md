# quasar-pictures

Many pictures from files, loaded and shrunk in the background: covers in a
launcher, thumbnails in a file list, screenshots in a save menu.

- `PictureLoader::want(name, size, fit)` answers at once: ready, loading or
  failed. Ask for what you show, every frame, between `begin_frame` and
  `end_frame`.
- What is no longer asked for is not loaded. Recent pictures are kept within a
  memory limit.
- A broken file fails by itself, once, and `failures()` says why.
- `on_ready` wakes a window that sleeps. `with_reader` reads from somewhere other
  than files.
- `decode` and `shrink` do the work for one picture: a file to straight-alpha
  RGBA, averaged down so that fine lines do not flicker.
- PNG and JPEG always work. The features `webp`, `gif` and `bmp` add those formats;
  of an animation, the first picture is read. `size` reads only the width and
  height.

It needs no window and no GPU. Feature `pictures` of `quasar-ui` shows these
pictures on `Image` widgets:
[docs/desktop-programs.md](../../docs/desktop-programs.md#pictures-from-files).

## Using it

```toml
[dependencies]
quasar-pictures = { git = "https://github.com/HungLo2020/Quasar" }
```

Add `tag = "vX.Y.Z"` to pin a release. Through the `quasar` umbrella crate it is the `pictures` feature (`quasar::pictures`).

## Tests

```sh
cargo test -p quasar-pictures
```

With `workers: 0` nothing loads until `run()` is called, so a test decides when.

All crates: [docs/crates.md](../../docs/crates.md).
