# Pathfinding

An entity with an `Agent` component walks to its target by itself. It goes
around walls, up steps and slopes, and past other agents. There is no navigation
mesh to bake: agents plan with the colliders that are in the scene now.

![A guard comes in through an open gate. Yellow dots show the path, across the yard and up the stairs](assets/agent-path.jpg)

For your own grids and graphs, flow fields or navigation meshes, use the
`quasar-nav` library in the [second half](#without-components) of this page.

## Agents

Turn on the feature `navigation` and either `physics-3d` or `physics-2d`, and
add the plugin after physics:

```rust
app.add_plugins((ComponentsPlugin, PhysicsPlugin::three_d(), NavigationPlugin));
```

This guard follows the entity named `player`:

```json
{
  "id": "guard",
  "components": {
    "Transform": { "translation": [4, 0.9, 0] },
    "Agent": { "speed": 3, "target": { "kind": "entity", "name": "player" } },
    "Character": {},
    "Collider": { "shape": { "kind": "capsule" } }
  }
}
```

`name` is the target's `name`, not its `id`. From code, use `go_to`, `follow` and `stop`. `AgentState` reports the progress. This
guard walks back and forth between two places:

```rust
fn patrol(mut guards: Query<(&mut Agent, &AgentState, &Transform)>) {
    for (mut guard, state, at) in &mut guards {
        if matches!(state.status, AgentStatus::Idle | AgentStatus::Arrived) {
            let x = if at.translation.x > 0.0 { -8.0 } else { 8.0 };
            guard.go_to(Vec3::new(x, 0.0, 0.0));
        }
    }
}
```

| `AgentStatus` | |
|---|---|
| `Idle` | No target, or no entity has the target's name |
| `Searching` | The first search for this target is still running |
| `Moving`, `Arrived` | On its way, or within `stop_distance` of the target |
| `Unreachable` | There is no path. The agent goes as near as it can |

`AgentState` also has the remaining corners of the `path` and the `velocity`
the agent wants to move at.

An agent with a `Character` moves by setting `Character::walk`, and one with a
dynamic `Body` by setting its `Velocity`. Don't set those yourself while it has
a target. Any other agent moves its `Transform` directly.

With [`RootMotion`](animation.md#clips-that-walk) the clips do the walking, and
the agent only says where to: turn the figure towards `AgentState::velocity` and
give the length of it to the `Animator`. The guard in the example
[Courtyard](https://github.com/HungLo2020/Quasar/tree/main/examples/courtyard)
does that.

### Size and abilities

| Field | Default | |
|---|---|---|
| `speed` | 3 | Units per second |
| `radius`, `height` | 0.4, 1.8 | The room it needs. Match them to the collider |
| `step_height` | 0.3 | Highest step it walks up |
| `max_slope` | 45 | Steepest slope, in degrees (3D) |
| `max_depth` | 1 | Deepest water it walks into (3D) |
| `stop_distance` | 0.5 | Distance at which it has arrived |
| `avoid` | true | Steer around [other agents](#many-agents) |
| `priority` | 1 | Those with more give way less, from 0.01 to 100 |
| `links` | none | Kinds of [links](#ledges-ladders-doors-and-portals) it can take, besides those for everyone |
| `jump`, `climb` | 0, 0 | Take-off and climbing speed, 2D side view only |
| `max_drop` | 10 | Deepest fall it accepts, 2D side view only |

### Seeing where an agent can walk

Select a node with an `Agent` in the [editor](editor.md) and press **Show
walkable** in the inspector, or **Walkable** in the toolbar. The viewport shows
everywhere that agent can be, for its size and abilities, and follows every edit.
Click a place to see the path there. This is the scene before the game runs, so
what your code builds is missing.

![The editor with the walkable ground of a yard in blue and a path up the stairs in yellow](assets/editor-walkable.jpg)

`navigation.path` does the same from the command line or for an AI agent: it
returns the corners, the length and whether the agent arrives.

### 2D games

In a top-down game (`with_gravity(Vec3::ZERO)`) agents move freely in X and Y.
With gravity and a `Character`, the game is a side view: agents walk, fall, jump
and climb ladders, and only plan jumps they can make. See [tile
worlds](tile-worlds.md) for an example.

### Many agents

Agents walk around each other. In a crowd they keep to a queue, and where two
crowds meet in a door, one lets the other through. Nothing has to be set up.

![Two groups of visitors pass each other in an open gate](assets/nav-crowd.jpg)

- `priority` says who gives way. An agent with 4 gives way a quarter as much as
  others do, for a guard, a cart or a boss.
- Give the player an `Agent` without a target, and others walk around them too. It
  doesn't move them.
- One that has arrived steps aside for others and goes back.
- Leave at least their width between the targets of a group, or some can't get
  through to theirs. Those with the same target stop around it, but only those
  within `stop_distance` are `Arrived`.
- Where it gets very tight they press on, and those without a `Character` or
  `Body` can overlap by a quarter of their width for a moment.
- With `avoid` off, an agent goes straight on and leaves it to the others.
- They don't steer around each other in a 2D side view.

To steer 400 agents who all meet takes 1.3 ms a tick, 3 µs for each. In a door 1.4 m
wide, 50 agents get through in 24 seconds, and 25 from each side in 38. `cargo run
--release -p quasar-nav --features crowd3d --example crowd_meetings` measures these
and more.

### Changing levels

When a collider or a solid tile appears or disappears, agents replan within a
few ticks. That covers doors, buildings, digging, and parts of a level that load
while the game runs. Moving bodies don't block the path until they come to rest.

![A guard walks around crates that dropped in the way](assets/nav-crates.jpg)

- Only agents replan whose path the change touches, or who could get a shorter
  one through it. With 300 agents in a town of 400 by 400 m and something built
  in a corner twice a second, a tick takes 0.5 ms, and 0.2 ms when nothing changes.
- An agent that can't reach its goal looks again at once after a change nearby.
  After one far away it looks at most every 60 checks, which is 5 seconds with 60
  ticks a second.
- Until the new path is there, usually for one or two ticks, an agent follows the
  old one. Physics stops a `Character` at what was just built.
- Look less often with `every_ticks` if a level changes all the time.

### Ledges, ladders, doors and portals

A `NavLink` is a way agents would not find by themselves: over a gap, down from a
ledge, up a ladder, through a door or a portal. It starts at the entity and leads
to `to`, seen from there. Agents take it when it is part of the shortest way, also
between places that nothing else connects.

![Two links in the editor as yellow arches: one steps off a terrace, one leads through a gate](assets/editor-links.jpg)

```json
{
  "id": "ledge",
  "components": {
    "Transform": { "translation": [4.4, 0.75, -3.4] },
    "NavLink": { "to": [-1.1, -0.75, 0], "both_ways": false }
  }
}
```

| `NavLink` | Default | |
|---|---|---|
| `to` | 2, 0, 0 | The other end. It moves and turns with the entity |
| `both_ways` | true | Whether it also leads back |
| `cost` | 1 | How many times its length it counts as. A high one is a last resort, 0 suits a portal |
| `kind` | "" | Only agents with this in their `links` take it, such as `"jump"`. Empty is for all |
| `waits` | false | Agents stop at the start until the game brings them on |
| `enabled` | true | Off for a locked door |

An agent walks straight to the other end. That is enough to step off a ledge. For
everything else, set `waits`: the agent stops at the start, the event
`LinkReached` tells you, and your game does the rest. Either move the agent to
the other end yourself, with a jump, a climb or all at once:

```rust
// Agents that step into a portal are at its other end.
fn step_through(on: On<LinkReached>, mut places: Query<&mut Transform>) {
    if let Ok(mut place) = places.get_mut(on.agent) {
        place.translation += on.to - on.from;
    }
}
```

Or open the door and let it walk on with `Navigation::cross(agent)`. The guard in
[Courtyard](https://github.com/HungLo2020/Quasar/tree/main/examples/courtyard)
does that at the gate. `AgentState::crossing` says which link an agent is on, and
`LinkLeft` comes when it is off it, with `crossed` if it got to the other end.

- Both ends have to be on the ground, with room for the agent. Those in the
  event are on the ground too, so move the agent by the difference.
- `step_through` is for every link with `waits`. Look at `on.link` if you have more
  than portals.
- A `Character` falls into a gap and doesn't get up a ladder by walking. Set
  `waits` for both.
- If a link is switched off, agents on their way to it look for another way. Those
  already on it go on.
- A game can have 32 kinds of links.
- Links cost no time worth measuring, also with 100 in a level. Portals (a `cost`
  well below 1) do when there are many: with 100 in a town of 400 by 400 m a search
  takes about 30 ms, three times as long as with 10. After a change more agents
  replan, since a portal can bring it closer to them.
- [Navigation meshes](#navigation-meshes) don't contain links.

In the editor, add a **Way across** and press **Set the end** in the inspector,
then click where it leads.

### Landscapes

With the features `terrain` and `physics-3d`, agents walk across a
[`Terrain`](outdoor-worlds.md) of any size. They go around steep slopes, holes,
trunks and what you build on the land, and replan after digging and felling. No
setup is needed.

- A target place needs its real height. Ask `TerrainLand::height` for it.
- `max_slope` decides what is too steep. Give a `Character` a `max_slope` a few
  degrees above it.
- Only plants with a `trunk` block the way.
- Without `Terrain::solid`, agents don't see the ground. Without
  `Foliage::solid`, they don't see the trunks.

### Water

With the features `water` and `physics-3d`, agents wade through
[`Water`](outdoor-worlds.md) up to their `max_depth` and go around what is
deeper, for example over a ford or a bridge. If the target is out in deep water,
the agent is `Unreachable` and waits at the shore. One that fell into deep water walks
out of it.

- Set `max_depth` to about half the height of a small animal, or to 0 for one
  that never gets its feet wet. A large number makes water no obstacle.
- Waves don't count. When the water rises or sinks, agents replan.
- `Water::depth` is where the water ends, so a cave below it stays dry.

### Very large levels

A long path is first planned over squares of 16 by 16 cells and then cell by
cell inside the squares it crosses. In a town of 1 by 1 km with 16,000 houses, a
path from corner to corner takes 40 ms, and 120 ms the first time, on a
background thread. It is about as long as the shortest one.

- What was seen of the level is remembered, up to about 40 MB for each size of
  agent. After that it is forgotten where nobody went for the longest time.
- After a change, only the squares it touched are looked at again.
- Agents of the same `radius`, `height`, `step_height`, `max_slope`, `max_depth`
  and collision layers share what they know. Many different sizes cost memory
  and time.
- If `search_limit` is reached, the agent sets off with the first part of the
  path and finds the next while it walks. It can be led into a deep dead end that
  way. In open country that happens beyond some kilometres.

### Navigation meshes

Agents don't need a navigation mesh, but a program without the physics world may,
such as a server or a tool. `Navigation::mesh` makes one of everywhere an agent
can be:

<!-- sample:
use quasar::systems::navigation::Navigation;
let app = App::new();
let navigation = Navigation::default(); -->
```rust
use quasar::systems::navigation::SearchOptions;

let guard = Agent { radius: 0.5, ..Default::default() };
// All of the level. Two corners of a box make a part of it.
let mesh = navigation.mesh(&guard, None, Vec3::NEG_INFINITY, Vec3::INFINITY);
if let Some(mesh) = mesh {
    let file = serde_json::to_string(&mesh)?;
    let path = mesh.find_path([0.0; 3], [8.0, 0.0, 3.0], SearchOptions::default());
}
```

In the editor, **Save as mesh...** in the inspector writes the same file, and so
does the action `navigation.mesh`. For a scene that isn't running, `Navigation::look_at`
finds out what is in it.

- The mesh stays away from walls by the agent's radius, so its paths need no
  extra room. Agents of other sizes need their own mesh.
- It is right to within half a cell sideways and half a step in height.
- It doesn't change with the level. Make it again, which takes 0.3 seconds for a
  town of 100 by 100 m and 5 seconds for one of 400 by 400 m.
- Blocks of a voxel world are only in it while the game runs, and only near what
  moves.
- There are none in 2D.

### Settings

`Navigation::find_path` answers immediately, for example to check whether a place
can be reached. It takes the `Agent` to plan for and, if there is one, the entity whose
`Collider` says what it can pass through. It returns the corners and whether
the path gets all the way there.

The `NavigationSettings` resource controls accuracy and cost:

| Field | Default | |
|---|---|---|
| `cell_size` | 0 | Precision. 0 is half the agent's radius. Smaller finds narrower gaps and is slower |
| `every_ticks` | 5 | Ticks between checks for changes, and between searches of one agent |
| `search_limit` | 200000 | How much one search may look at before it settles for the nearest place it found |
| `fixed_delay` | 0 | Use a path exactly this many ticks after its search started |

Searches run on background threads, so the tick in which a path is ready can
vary. If every run must be identical, as in replays and lockstep multiplayer,
set `fixed_delay` to a few ticks.

## Without components

`quasar-nav` has no dependency on the ECS. The simplest tool in it is A* on a
grid:

```rust
use quasar_nav::{Grid, GridCell, SearchOptions};

let mut grid = Grid::<2>::new([64, 64])?;
grid.set_blocked(GridCell::new2(10, 12), true)?;
grid.set_cost(GridCell::new2(11, 12), 3.0)?; // mud: three times as expensive

let from = GridCell::new2(0, 0);
let to = GridCell::new2(20, 20);
if let Some(path) = grid.find_smoothed_path(from, to, SearchOptions::default()).path() {
    println!("{} corners, cost {}", path.nodes.len(), path.cost);
}
```

`Grid<3>` does the same in three dimensions. By default diagonal steps are
enabled and corner cutting is disabled; change those rules with
`set_diagonal` and `set_corner_cutting`. `find_path` returns every cell,
`find_smoothed_path` only the corners. Cells cost 1 unless set. The graph charges the destination
cell's cost; a diagonal across any number of axes costs √2 times
that cost. Straight-line smoothing considers the distance and terrain cost
along the line, but the returned cost remains that of the original route.

Without corner cutting, a diagonal step needs every cell between its two ends to
be open: two for a step along two axes, six for one along three. So what is
allowed one way is allowed back. A grid path is still a path for a point. It
doesn't check whether something wide fits.

`Grid::version` changes with every change to the grid, so agents can replan only
when it differs from the last time. A grid can have up to 16,777,216 cells
and 6 dimensions (`MAX_GRID_DIMENSIONS`). With each one a cell has
three times as many neighbours, so more than three get slow.

`SearchOptions` limits the visited cells and the total cost, and takes a flag
that cancels a search from another thread. `SearchOutcome` says whether the
goal was not found, the search was cancelled or a limit was reached. The same
input always gives the same path.

### Your own graph

Implement `Graph` to search anything else, such as waypoints or rooms with
doors, and pass it to `astar` or `dijkstra`:

```rust
use quasar_nav::{Graph, Neighbor, SearchOptions, astar};

struct Rooms { doors: Vec<Vec<(usize, f32)>> }

impl Graph for Rooms {
    type Node = usize;
    fn neighbors(&self, room: usize, output: &mut Vec<Neighbor<usize>>) {
        output.extend(self.doors[room].iter().map(|&(to, cost)| Neighbor::new(to, cost)));
    }
}

let rooms = Rooms { doors: vec![vec![(1, 4.0)], vec![(0, 4.0), (2, 2.0)], vec![]] };
let path = astar(&rooms, 0, 2, |_room| 0.0, SearchOptions::default()).path();
```

The closure estimates the remaining cost. For an optimal path, use a consistent
heuristic: the estimate at the goal is zero, and the estimate at any node is no
greater than the cost of an outgoing edge plus the estimate at its destination.
Just never overestimating the remaining cost is not enough, because the search
does not reopen closed nodes. If you aren't sure, use 0 or `dijkstra`, especially
with low-cost links such as portals. Negative or non-finite edges are ignored;
zero-cost edges are valid. Invalid (negative or non-finite) estimates are
treated as zero.

`astar_toward` uses the same search and returns a path to the nearest reachable
node by its heuristic when there is none to the goal.

### Many agents with one goal

A `DistanceField` (also called a flow field) stores the distance to the goal
for every cell, so one search serves a whole horde:

<!-- sample:
use quasar_nav::{Grid, GridCell};
let mut grid = Grid::<2>::new([64, 64])?;
let (player, zombie) = (GridCell::new2(5, 5), GridCell::new2(50, 40)); -->
```rust
use quasar_nav::{FieldOptions, Steer, Steering};

let mut field = grid.distance_field(&[player], &FieldOptions::default())?;

// Each tick, or whenever the player enters another cell:
field.set_goals(&grid, &[player])?;
match Steering::default().steer_on_grid(&field, &grid, zombie, player) {
    Steer::Goal => {}         // the player is in sight: walk straight there
    Steer::Toward(_cell) => {} // walk to this cell
    Steer::Arrived | Steer::Stuck => {}
}
```

After changing cells, call `update_region` with every changed cell (blocking
or cost) from the same grid. It repairs the affected paths. If the grid is
replaced or its movement rules change, use `set_goals` instead: it rebuilds
a stale field. Check `is_stale` before using a field with a grid that may
have changed; path and gradient queries do not themselves repair it.
`Steering::steer` takes your own line-of-sight tests, such as a physics raycast.

### Agents in a physics world

`crowd::Crowd` (feature `crowd3d` or `crowd2d`) is what the `Agent` component
uses. Each tick it takes the position, goal and `Abilities` of every agent and
returns the velocity it should move at:

<!-- sample:
use quasar_nav::crowd::Agent as CrowdAgent;
use quasar_physics::dim3::PhysicsWorld;
let world = PhysicsWorld::default();
let dt = 1.0 / 60.0;
let mut guard: CrowdAgent<u32> = CrowdAgent { id: 1, at: Vec3::ZERO, goal: None, can: Default::default(), falls: None }; -->
```rust
use quasar_jobs::JobPool;
use quasar_nav::crowd::{Crowd, CrowdSettings, Thing};

let jobs = JobPool::manual();
let settings = CrowdSettings { step: dt, ..Default::default() };
let mut crowd = Crowd::<u32>::default();

// Each tick:
if crowd.is_due(&settings) {
    // The closure says what a collider is, from its user_data.
    crowd.look_3d(&world, &|_user_data| Thing::Ground);
}
for order in crowd.update(&[guard], &settings, &jobs, dt) {
    // Use it as a character's walk velocity, or move the agent directly:
    guard.at = crowd.place_after(&guard, order.velocity, dt);
}
```

For a 2D side view, set `Agent::falls`.

With the feature `terrain`, `Crowd::put_land` gives the crowd a
[`Land` and its `Plants`](outdoor-worlds.md#terrain-and-plants-without-components),
so they need no colliders. Put it again after a change, with the areas that
changed. If the land has colliders too, answer `Thing::Land` for them in the
closure.

With the feature `water`, `Crowd::set_waters` tells the crowd about the
`WaterSurface`s of `quasar-outdoors`. Call it with all of them before each
`look_3d`.

`Crowd::set_links` does the same for the [`Link`s](#ledges-ladders-doors-and-portals).
`crossing` in the order says when an agent is on one, and `Crowd::cross` lets it
walk on.

### Grids from other data

| Feature | |
|---|---|
| `tilemap` | `grid_from_tilemap` turns a layer of a [tile map](tile-worlds.md) into a grid. The map needs an end |
| `voxel` | `voxel::walkable_grid` finds the cells of a [voxel](voxel.md) volume an agent can stand on, and `sync_changes` updates them after edits. The `_with_up` versions support other directions for up, including round planets |
| `spatial` | `Grid::set_aabb_blocked` blocks the cells under a box |
| `physics3d` | `physics3d::CollisionGrid3` bakes a flat grid from a `CollisionWorld`, testing every cell and connection with the agent's capsule. Up to 262,144 cells; bake it again when the level changes |
| `navmesh` | `navmesh_support::NavMesh` finds straight paths over walkable triangles, from any program or from [`Crowd::mesh`](#navigation-meshes). Y is up |
| `serde` | Writes and reads a `NavMesh` |
| `jobs` | `spawn_grid_path` runs a grid search on a [job pool](jobs.md) |

In the `quasar` crate the features `physics-2d` and `physics-3d` turn on the
crowd, and with `physics-3d`, `terrain` adds landscapes to it and `water` seas, lakes
and rivers. For the others, depend on `quasar-nav` directly.

## Limits

A `Grid` is held in memory as a whole and searched cell by cell. For very large
worlds use agents, which only look at the part of the level their path crosses
and [plan long paths in two steps](#very-large-levels).
