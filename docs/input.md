# Controller input, hotplugging and multiplayer mapping

Implements issue #7 in `quasar-input` without adding a mandatory native
dependency or changing the crate's independent, headless use.

## Audit and decisions

Before this change `quasar-input` had keyboard/mouse `Button` sources, named
actions, digital axes/chords and serde bindings. `quasar-window::input` fed winit
events into one `InputState`; there was no controller state, hotplug or player
routing. The existing action model already handles alternate sources and
press/release edges, so the controller layer extends it rather than introducing a
second action system.

Decisions:

- Keep the core pure Rust. `GamepadEvent`, `GamepadHub`, `GamepadSet`,
  `GamepadState`, `PlayerInput`, `GamepadConfig` and all bindings work with no
  native library.
- Add `gilrs` only behind the optional `gilrs` feature. `gilrs` covers Linux
  evdev, Windows Gaming Input/XInput and macOS Game Controller hotplug.
- One `PlayerInput` owns one `InputState`. This makes keyboard + gamepad actions
  compose, keeps multiplayer state isolated, and avoids global device state.
- `GamepadHub` allocates session ids and routes events to the assigned player.
  Player preferences use fingerprints (UUID, vendor/product, name), not session
  ids, so they survive reconnect and can be persisted.
- Analog axes are separate from digital `Button` values. Sticks are radial
  deadzoned; triggers have configurable rest/pressed ranges. Binding a
  `GamepadAxis` uses the processed value.

## Public API

| Type | Purpose |
|---|---|
| `GamepadButton` | Face/shoulder/trigger/stick/d-pad/menu buttons |
| `GamepadAxis` | Left/right stick X/Y and analog triggers |
| `Button::Gamepad` | Digital gamepad source usable by `Button`, `Axis`, `Chord` bindings |
| `Binding::gamepad_button` / `gamepad_axis` | Digital or analog named-action sources |
| `GamepadId` | Stable session identity; not reused for another device |
| `PlayerId` | Game-assigned local player slot |
| `GamepadFingerprint` | Persisted identity for reconnect matching |
| `GamepadConfig` | Stick/trigger deadzones, calibration, inversion, trigger threshold |
| `GamepadState` | Raw buttons/axes and processed stick/trigger values |
| `GamepadSet` | Connected-device registry and id allocation |
| `GamepadPreferences` | Serializable player-to-fingerprint preferences |
| `PlayerInput` | Player input state, assigned device and gamepad state |
| `GamepadHub` | Hotplug, assignment, reconnect and event routing |
| `GamepadEvent` | Backend-neutral connected/disconnected/button/axis event |
| `GilrsGamepads` | Optional native hotplug/event adapter, and vibration |
| `Vibration` | How strongly the heavy and the light motor run, and for how long |

`InputState::gamepad_button`, `gamepad_axis` and `gamepad_axes` provide the
per-player bridge. `release_gamepad` releases only controller-derived input;
`release_all` still handles focus loss. Existing `Bindings` JSON remains valid;
the new variant is additive.

## Lifecycle

1. Create a `GamepadHub`, add players, and install each player's `Bindings`.
   A game using `GameWindow` can either keep its existing keyboard-only input or
   route the same winit events into `player.input` with
   `quasar_window::input::process_window_event`; the latter makes the player's
   keyboard and gamepad sources share one action state.
2. Poll `GilrsGamepads::poll` once per frame (or feed `GamepadEvent` yourself).
3. Assign a device (`assign`) or set a preference (`prefer`); reconnects matching
   the fingerprint are assigned automatically.
4. Run the simulation from `hub.player(id).input`, then call `consume_edges`.
5. Persist `hub.preferences()` and reapply it on the next launch.

Disconnect clears the active assignment and releases controller input while
retaining the preference. Assigning a new device to a player releases the old
device's input first. Ids allocated by `GamepadSet` are monotonic and skipped if
already present; the gilrs adapter remembers its backend-to-Quasar map so a
reconnected controller keeps the same `GamepadId`.

## Vibration

```rust
use quasar_input::{GilrsGamepads, Vibration};

gamepads.vibrate(id, Vibration::new(0.7, Duration::from_millis(200)));
gamepads.vibrate(id, Vibration { strong: 0.0, weak: 0.3, duration: Duration::from_secs(2) });
gamepads.vibrate(id, Vibration::STOP);
```

`strong` is the heavy motor (a deep rumble) and `weak` the light one (a fine buzz),
from 0 to 1. Each controller plays one vibration at a time, and a new one replaces
it. It ends by itself, when the controller is unplugged, and when the
`GilrsGamepads` is dropped. It starts within about 50 ms, and times are rounded up
to 50 ms.

`can_vibrate(id)` tells whether the controller has motors that can be reached.
`vibrate` returns `false` and does nothing where it has none, so a game can ask
without checking.

| | |
|---|---|
| Linux | yes, with write access to `/dev/input/event*` |
| Windows | yes, through Windows Gaming Input, while the window has focus |
| macOS | no: `gilrs` cannot |

## In a game made of components

With the `gamepads` feature of `quasar`, a windowed game (`run_windowed`) connects
controllers by itself:

```toml
quasar = { version = "*", features = ["gamepads"] }
```

What their sticks and buttons do is in the `Input` resource, with the keyboard and
mouse, and in the actions of `ActionBindings`. They all play the same `Input`. A
game in which each player holds a controller of their own uses a `GamepadHub`
itself, as above.

The `Gamepads` resource shakes the one used last:

```rust
fn hurt(mut gamepads: ResMut<Gamepads>) {
    gamepads.vibrate(Vibration::new(0.6, Duration::from_millis(250)));
}
```

It stays still while the player uses the keyboard or mouse, or another window.
`Gamepads::can_vibrate` is for a settings screen. Every app has the resource, also
without a window or the feature, where it does nothing; a test reads what was asked
for with `take_vibration`. The game in the editor's own play mode does not get
controllers yet; start it on its own to use one.

The feature is off by default, also in `full`, because it needs `libudev-dev` to
build on Linux.

## Verification

```sh
cargo test -p quasar-input
cargo test -p quasar-input --features gilrs
cargo clippy -p quasar-input --all-targets -- -D warnings
cargo clippy -p quasar-input --all-targets --features gilrs -- -D warnings
cargo run -p quasar-input --example gamepad_probe --features gilrs
```

Headless tests cover combined keyboard/gamepad actions, alternate-source press
edges, deadzone/calibration/trigger math, per-player isolation, preferences
serialization, disconnect release, explicit and reconnecting ids, assignment
errors, invalid configuration and binding serialization.

`tests/vibration.rs` plays on a controller that it makes with Linux's uinput, so
events and vibration go through the kernel, udev and `gilrs`. It checks the strength
of each motor, the time it lasts, replacing and stopping, two controllers at once,
one without motors, and unplugging one while it shakes. It needs access to
`/dev/uinput` and `/dev/input`:

```sh
cargo test -p quasar-input --features gilrs --test vibration -- --ignored
```

It passed on Linux 6.8 on 2026-12-22. No real controller has been tried yet, on any
system. On Windows and macOS the code is only known to compile. To try one, run the
probe with more time: A is a long rumble, B a short buzz and X stops it.

```sh
QUASAR_GAMEPAD_SECONDS=60 cargo run -p quasar-input --example gamepad_probe --features gilrs
```

## Most recent device across input states

The window's keyboard/mouse state and each `GamepadHub` player keep separate
`InputState`s. Every state stamps its activity from one process-wide counter
(`InputState::last_activity`, `FrameInput::last_activity`,
`GamepadHub::last_activity`), so
`most_recent_device([frame.last_activity(), hub.last_activity()])` answers
which device was used last overall, for example to switch button prompts.
`GamepadHub::last_active_player` names the player who used it.
