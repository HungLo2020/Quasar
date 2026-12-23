# Maps

The maps of Nightwatch: convex brushes for collision, convex cells joined by
portals for visibility, and props that stand still. This is code of the game and
not of the engine; for a game with such maps, copy [src/brush](src/brush/mod.rs).
[src/brush_tool.rs](src/brush_tool.rs) edits them in Quasar's editor and shows how
a game adds a tool of its own.

## The file

A map is JSON (`MapFile`, format 1):

* **brushes**: `{"shape": {"box": {min, max}}}` or `{"shape": {"planes":
  [...]}}` (the space behind every plane), with `contents` flags
  (`contents::SOLID`, `WINDOW`, `WATER`, `PLAYER_CLIP`, `MONSTER_CLIP`,
  `PROP`; masks `MASK_PLAYER`, `MASK_SHOT`);
* **cells**: named convex volumes (rooms, areas);
* **portals**: convex polygons joining two cells by name;
* **props**: model name, position, rotation, scale, model-space bounds and
  whether they are solid (solid props collide as their world bounds).

`BrushMap::build` (or `from_json`) validates everything (unit normals,
bounded non-empty solids, known and distinct cells, planar portals with at
least three points) and builds the collision tree.

## Traces

`trace(start, end, extents, mask)` sweeps a box (a ray with zero extents)
using Quake's `CM_ClipBoxToBrush`, which Call of Duty keeps: planes pushed
out by the box's support, enter and leave fractions, the 0.125 surface
epsilon (`BrushMap::epsilon`), `start_solid` and `all_solid`. Candidate
brushes come from an axis-aligned split tree and are tested in index order,
so ties go to the lowest brush. `point_contents` unions the contents of the
brushes containing a point.

## Visibility

`visible_cells(eye, view)` starts in the eye's cell and flows through
portals: each portal polygon is clipped to the current view volume (a
`frustum(...)` or everything), and the view narrows to the planes through
the eye and the clipped polygon's edges plus the portal plane. Slivers
(zero-area clips) do not count. `visible_props` returns the props in the
visible cells. Results are sorted.

## Streaming

`prop_regions(size)` groups props into `quasar_world` volume cells by their
bounds' center, ready for a `quasar_world::Streamer`.

## The map of the game

[src/map.rs](src/map.rs) builds the compound (the courtyard, a
two-room bunker and a shed) and `assets/maps/compound.json` stores it;
`cargo test -p nightwatch --no-default-features --test map` loads it and
checks traces and visibility.
