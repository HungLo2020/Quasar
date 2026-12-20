# quasar-brush

Brush world backend for map-based games (Black Ops-shaped).

* `map`: convex brushes with content flags, convex cells joined by
  portals, static props, and a versioned JSON map format with
  validation.
* `tree`: the collision tree (axis-aligned splits over brush bounds).
* `trace`: box and ray traces with Quake/Call of Duty clip semantics
  (enter/leave fractions, surface epsilon, start-solid and all-solid).
* `vis`: portal visibility: cells and props seen from an eye.

Every query visits solids, cells and portals in index order, so results
are reproducible. Props group into `quasar-world` cells for region
streaming (`BrushMap::prop_regions`).

## Using it

```toml
[dependencies]
quasar-brush = { git = "https://github.com/HungLo2020/Quasar" }
```

Add `tag = "vX.Y.Z"` to pin a release. Through the `quasar` umbrella crate it is the `brush` feature (`quasar::brush`).

Guide: [Brush backend](../../docs/brush.md). All crates: [docs/crates.md](../../docs/crates.md).
