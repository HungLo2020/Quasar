# Vehicles

Vehicles have wheels with springs, an engine, brakes and steering, or run on
tracks. They drive on colliders, [terrain](outdoor-worlds.md) and
[blocks](block-worlds.md). This page also covers a camera that follows a vehicle.

Turn on the feature `vehicles` in `quasar`, which includes 3D physics, and add
`PhysicsPlugin::three_d()`. To try a finished rover, run
[Terra Nova](https://github.com/HungLo2020/Quasar/tree/main/examples/terra-nova)
and press G next to it:

```sh
cargo run --release -p terra-nova
```

## Building one

A `Vehicle` is an entity with a dynamic body and a collider. Its wheels are
child entities. Forward is -Z.

```json
{ "id": "rover", "components": {
    "Transform": { "translation": [0, 1, 0] },
    "Vehicle": { "acceleration": 7, "top_speed": 24 },
    "Body": { "mass": 1400 },
    "Collider": { "shape": { "kind": "box", "size": [1.7, 0.7, 3.8] } } } },
{ "id": "front_left", "parent": "rover", "components": {
    "Transform": { "translation": [-1.05, -0.35, -1.45] },
    "Wheel": { "radius": 0.5, "travel": 0.35, "steers": 30 } } },
{ "id": "driver", "parent": "rover", "components": {
    "Transform": { "translation": [0, 0.6, 0] }, "Seat": { "exit": [-2, 0, 0] } } },
{ "id": "view", "parent": "rover", "components": { "ChaseCamera": {}, "Camera": {} } }
```

Add the other three wheels the same way. Place each wheel where it should be
when the vehicle stands still; the springs adjust to its weight. A `Mesh` on the
wheel entity, or on a child of it, turns and steers with the wheel. Don't give
wheels a collider.

## Driving

Set `throttle` and `steer` (-1 to 1) and `brake` (0 to 1) on the `Vehicle`:

```rust
fn drive(input: Res<Input>, mut rovers: Query<&mut Vehicle>) {
    let held = |key| f32::from(input.0.held(key));
    for mut rover in &mut rovers {
        rover.throttle = held(Key::KeyW) - held(Key::KeyS);
        rover.steer = held(Key::KeyD) - held(Key::KeyA);
        rover.brake = held(Key::Space);
    }
}
```

The values stay until you change them. Set `brake` to 1 when the driver gets
out, or the vehicle rolls downhill. Throttle against the direction of travel
brakes first. At high speed the wheels steer less than you ask, so that they
keep their grip.

## Tuning

| Goal | Change |
|---|---|
| Faster | `Vehicle::top_speed`, `acceleration` and `reverse_speed` |
| Shorter stopping distance | `Vehicle::braking` |
| More or less sliding | `Wheel::grip`: 0.3 is ice, 1 a road, 2 a race car (default 1.2) |
| Slippery ground | `Collider::friction` of the ground, or the [`friction`](block-worlds.md#the-block-file) of a block. A wheel holds in proportion to it: at 0.5, the default, with all its `grip`, and at 0.05 with a tenth |
| Tyres that give, for softer handling | `Wheel::slip_angle`: how many degrees a wheel rolls askew before all its grip holds it sideways. Real tyres need 3 to 10. The default, 0, holds at once |
| Three or more rows of wheels turn too little | `Wheel::slip_angle` of about 3 on all wheels, or the rows hold each other back |
| Loading the front or the back changes the turns too much | `Vehicle::load_grip` below 1: the load on a wheel then counts less for its grip. The default, 1, is in proportion, and at 0 all wheels hold the same. For three rows of wheels try 0.3 |
| Full drive in a turn with three or more rows of wheels | `Vehicle::shared_grip` = 0. Some of their wheels always slide sideways in a turn. The default, 1, is as in life: a wheel that slides sideways has little grip left for driving and braking |
| Softer suspension | Lower `Wheel::spring` and `damping`, raise `travel` |
| Front-, rear- or all-wheel drive | `Wheel::drives` |
| Tighter turns | `Wheel::steers` in degrees. Negative values on the rear wheels steer them the other way |
| Wheels that weigh something | `Wheel::mass`. It counts where the wheel is, so heavy wheels far out make a vehicle slower to turn. The default is 0. If `Body::mass` is set, that stays the weight of the whole vehicle and the wheels get their share of it |
| Less or more leaning in turns | `Vehicle::tipping`, 0.4 by default. 1 is as in life. Less also moves less load between the wheels as the vehicle brakes and speeds up |
| Free tumbling in the air, or a vehicle that stays on its side | `Vehicle::righting` = 0. The default, 0.6, turns a vehicle that leans far over back up, also in the air. Short tracked vehicles need it to climb steps as high as their wheels, so for those set it to 0 only while `VehicleState::on_ground` is 0. A vehicle on its side then stays there if none of its wheels touches anything |
| Realistic rollovers | `Vehicle::tipping` = 1 and `righting` = 0 |

Wheels stand where you placed them at any gravity, because their springs are
set for the pull on the vehicle.

`VehicleState` has the `speed` and the number of wheels `on_ground`. For engine
sounds, dust and skid marks, `WheelState` has the entity the wheel stands on, the
contact point, how fast it turns and how much it slips.

## Steps and stairs

A wheel rolls over steps up to about its radius, at full speed. The vehicle
loses only the speed that lifting its weight costs, as on a slope of the same
height. Its nose goes up about as steeply as its wheels stand on the step.

Wheels feel an edge one tick ahead and lift the vehicle over it in time. The springs
take as much of an edge as there is room below the collider. The rest lifts the body
together with the wheel, without throwing it, so that its front clears the next stair.
That takes only a tick or two, so for a softer ride over high edges leave more room, or
let the camera follow smoothly.

A car without a throttle rolls down stairs as it does down a slope: each edge pushes
its wheels away from it. Small steps cost it little speed. On large ones it falls from
edge to edge and gets less fast, and it can stand still where all its wheels are on flat
ground. Brakes hold it, as on a slope. Tracks lie over the edges and stay where they are.

If a vehicle still stops dead at a step, its collider hit it,
because it is lower than the step or reaches further ahead than the wheels. Leave
room below the collider, or put the wheels closer to the ends.

## Loads and trailers

A vehicle carries and pulls whatever is tied to it with a
[joint](physics.md#joints), and what is tied to that in turn. The springs hold
the extra weight up, and the engine and the brakes move it, as if it were part
of the vehicle. So it accelerates the same and climbs the same steps with a
load. A load high above the wheels can still tip it over in a bend.

A joint passes on only what it holds. A trailer on a `Ball` joint is pulled, but
turns by itself; give it wheels of its own. A slider or a hinge passes on the
load where a motor or a limit holds it. Ropes and springs just pull, and their
weight isn't added.

## Tracks

With `"tracks": true` the vehicle steers like a tank: all wheels on one side
turn together, and it can turn on the spot. Place a row of wheels along each
side. `throttle` and `steer` work as before; `drives`, `steers` and `brakes` of
the wheels have no effect.

Tracks climb steps as high as their wheels, from standing or at speed. The belt
runs straight from wheel to wheel, so an edge between two wheels lifts the
vehicle too. Ahead of the first wheel and behind the last it feels a step from
as far away as the step is high, which also lifts the front of a vehicle that
stands that close to one. Leave at least a fifth of a wheel's height below the
collider. `track_climb` sets how high they climb, in heights of the wheels: 1 by
default, 0 to climb like wheels.

If it turns too slowly, lower `track_side_grip`, raise `acceleration`, or make
the vehicle shorter and wider.

## Seats

To let a player drive, give the vehicle a [`Seat`](physics.md#seats), as in the
example above. The player's character gets in and out through the vehicle's
sides, and lands next to it.

## Chase camera

A `Camera` with a `ChaseCamera` stays behind its parent vehicle, looks at it and
keeps out of walls and the ground. `distance`, `height`, `look_up` and `speed`
adjust it. To let the player turn the view, see [third-person
cameras](rendering-3d.md#third-person-camera). For a view from the driver's seat, make a plain `Camera` a child of
the vehicle. Switch between cameras with `Camera::active`.

`ChaseCamera` follows anything that moves, such as a ship or a boat, and doesn't
need the feature `vehicles`, only `physics-3d`.

## In a physics world of your own

Without components, `quasar_physics::vehicle3` (feature `vehicles`) drives a
Rapier body in your own `PhysicsWorld`:

```rust
use quasar_physics::dim3::PhysicsWorld;
use quasar_physics::rapier3d::prelude::*;
use quasar_physics::vehicle3::{Controls, Setup, Vehicle, Wheel};

let mut world = PhysicsWorld::default();
world.insert_collider(ColliderBuilder::cuboid(100.0, 0.5, 100.0), None);
let truck = world.insert_body(RigidBodyBuilder::dynamic().translation(Vector::new(0.0, 1.5, 0.0)));
world.insert_collider(ColliderBuilder::cuboid(0.9, 0.35, 1.9).mass(1400.0), Some(truck));

let wheels = [(-1.0, -1.4), (1.0, -1.4), (-1.0, 1.4), (1.0, 1.4)].map(|(x, z)| Wheel {
    at: Vector::new(x, -0.4, z),
    steers: if z < 0.0 { 30.0 } else { 0.0 },
    ..Wheel::default()
});
let mut vehicle = Vehicle::new(Setup::default(), wheels.to_vec());

// Each tick, before stepping the world:
let controls = Controls::wheels(1.0, 0.0, 0.0); // throttle, steer, brake
let dt = world.config().step.fixed_dt;
vehicle.drive(&mut world, truck, controls, QueryFilter::default(), dt);
world.step_fixed();
```

- `Controls::tracks(left, right, brake)` drives each side separately.
- `Wheel::pose` returns where to draw a wheel, and `Wheel::state` its contact,
  speed and slip.
- Wheels with a `mass` weigh something once you give `Vehicle::weight` to the body with
  `set_additional_mass_properties`.
- The `QueryFilter` limits what wheels can stand on. They never stand on their
  own body.
- To save a vehicle, save the body, `Vehicle::state` and the state of each wheel.

## Multiplayer and saves

In [multiplayer](multiplayer.md) the host simulates vehicles. Send a player's
controls to it with `add_player_input` and set the `Vehicle` from them. Put
[`LeastDelay`](multiplayer.md#vehicles-without-delay) on the one that the player drives.

[Saves](whole-games.md) keep vehicles that have `Persistent`. A character that
was seated stands next to the vehicle after loading.

There are no gears and no aircraft. For a boat, use a body that
[floats](outdoor-worlds.md#water); it can have seats and a chase camera.
