# quasar-render-standard

The standard renderer: `StandardRenderPlugin` draws a scene of components, 3D
and 2D, with shadows, animated models and the on-screen UI, and no game code.

* It extracts the components into a `StandardFrame`, and draws that through the
  frame composer of [`quasar-render-graph`](../quasar-render-graph/README.md).
  The drawing itself is done by `quasar-render-3d`, `quasar-render-2d` and
  `quasar-render-voxel`, which work without it.
* Each frame goes through the same named steps. Games add their own drawing to
  them with `StandardParts`, or replace any part of Quasar's
  (`examples/own_step.rs`).
* `screenshot` draws a game without a window.
* The features `terrain` (also plants), `sky` (also weather), `water`, `tilemap`,
  `liquid`, `particles`, `lights-2d` and `voxel` draw these too. `pictures` reads
  more than PNG, and `saves` gives each saved game a picture.

## Using it

```toml
[dependencies]
quasar-render-standard = { git = "https://github.com/HungLo2020/Quasar" }
```

Add `tag = "vX.Y.Z"` to pin a release. Through the `quasar` umbrella crate it is the `render` feature
(`quasar::render_standard`), which also opens the game's window.

Guide: [Standard renderer](../../docs/render-graph.md#standard-renderer).
All crates: [docs/crates.md](../../docs/crates.md).
