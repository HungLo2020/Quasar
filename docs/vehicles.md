# Vehicles

Cars, rovers and trucks with springs, engines and brakes; seats to get into;
and a camera that keeps up. They come with 3D physics (the `physics-3d`
feature of `quasar` and `PhysicsPlugin::three_d()`), and drive on bodies,
[landscapes](outdoor-worlds.md) and [blocks](block-worlds.md) alike.

To try one, press G beside the rover in
[Terra Nova](https://github.com/HungLo2020/Quasar/tree/main/examples/terra-nova):

```sh
cargo run --release -p terra-nova
```

## A rover in a scene

A `Vehicle` is a body with a collider, and its wheels are nodes below it.
Forward is -Z.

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
{ "id": "eye", "parent": "rover", "components": { "ChaseCamera": {}, "Camera": {} } }
```

Add the other three wheels the same way. Put each wheel where it is when the
vehicle just stands there: the springs are set so that it does, whatever it
weighs. A wheel's own `Mesh`, or one below it, turns and steers along. It needs
no collider.

## Driving

The game says what the driver does, and the rest follows:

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

They stay as they are until changed, so an enemy or a script drives the same
way. Leave `brake` at 1 when nobody is in it, or it rolls down the hill.

| To make it | Change |
|---|---|
| faster, or quicker to get there | `top_speed`, `acceleration` of the `Vehicle` |
| stop sooner | `braking` |
| slide, or stick to the road | `grip` of each `Wheel`: 0.3 is ice, 1 a road, 2 a race car |
| softer or harder | `spring`, `damping` and `travel` of each `Wheel` |
| front-, rear- or all-wheel drive | `drives` of each `Wheel` |
| turn more sharply | `steers`, in degrees; negative at the back turns it in less room |
| roll over as in life | `tipping`: 1. The default, 0.4, keeps it up in bends and rights it when it has tipped over |

At speed it steers less far than asked, no further than the wheels can hold.

`VehicleState` tells its `speed` and how many wheels are `on_ground`.
`WheelState` tells what a wheel stands on, where, how fast it turns and how much
it slides (`slip`), which is what sounds, dust and tracks need.

## Getting in and out

Insert `Sitting(seat)` on a character to get in, and remove it to get out:

```rust
commands.entity(player).insert(Sitting(seat));
commands.entity(player).remove::<Sitting>();
```

Who sits is carried along, doesn't walk and is in nobody's way. They get out at
the seat's `exit`, on the other side when something is in the way there, or on
top. A `Seat` works on anything: a boat, a chair, a turret.

## The camera

A `Camera` with a `ChaseCamera` below a vehicle, or anything else that moves,
stays behind it, looks at it and keeps out of walls and the ground. `distance`,
`height`, `look_up` and `speed` say how. For a view from inside, put a plain
`Camera` below the vehicle. Set `active` of the cameras to switch.

## Many of them

Parked vehicles fall asleep and cost next to nothing; one that drives costs
about a hundredth of a millisecond in a tick.

## Good to know

- In [games with friends](multiplayer.md) the host moves vehicles. Send it
  how a friend steers with `add_player_input`, and set the `Vehicle` from that.
- Saves keep where a vehicle with `Persistent` is. Who sat in it stands there
  after loading.
- There are no gears, tank tracks or aircraft. Boats are bodies that
  [float](outdoor-worlds.md#water), and can have seats and a `ChaseCamera`.
