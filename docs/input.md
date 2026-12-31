# Input

Quasar reads keyboard, mouse and gamepads into one snapshot per frame. A game made
of components finds it in the `Input` resource. You can ask for keys directly, or
name actions such as `jump` and bind keys and buttons to them, which players can
then change. The code is in the `quasar-input` crate and works [without
components](#without-components) too.

## Reading keys

`Key` and the other input types need the `input` feature of `quasar`. `Input` wraps a
`FrameInput`, so the methods are on `input.0`:

```rust
fn walk(input: Res<Input>, mut characters: Query<&mut Character>) {
    let right = f32::from(input.0.held(Key::KeyD)) - f32::from(input.0.held(Key::KeyA));
    for mut character in &mut characters {
        character.walk.x = 5.0 * right;
        if input.0.pressed(Key::Space) {
            character.jump = 6.0;
        }
    }
}
app.add_systems(FixedTick, walk);
```

| | Keyboard | Mouse | Any `Button` |
|---|---|---|---|
| Down now | `held` | `mouse_held` | `button_held` |
| Went down | `pressed` | `mouse_pressed` | `button_pressed` |
| Went up | `released` | `mouse_released` | `button_released` |

`pressed` works in both kinds of system. A `Frame` system sees it for one frame, and
a `FixedTick` system for exactly one tick, so a quick tap is never missed or counted
twice.

A `Key` is a position on the keyboard, named after the US layout: `Key::KeyW` is the
same place on every keyboard, whatever is printed on it. To show the player the right
letter, use [`display_name_for_layout`](#showing-the-right-button).

Other things on the snapshot:

- `cursor_physical()`: the pointer in physical pixels from the top left of the window, or
  `None` outside it.
- `relative_motion()`: how far the mouse moved, for mouse look. [Capture the
  cursor](windows.md#capturing-the-cursor) first.
- `scroll_lines()` and `scroll_pixels()`: mouse wheels report lines, touchpads
  pixels.
- `gamepad_axis(GamepadAxis::LeftStickX)`: sticks from -1 to 1 (up and right are
  positive), triggers from 0 to 1.
- `modifiers()`: Shift, Ctrl, Alt and the Windows/Command key.
- `hovered_files()` and `take_dropped_files()`: [files dragged onto the
  window](desktop-programs.md).

Clicks on [game UI](game-ui.md) and keys typed into a text box don't reach your tick
systems, because the UI removes what it uses. Your own code can do the same with
`consume_button`, `consume_action`, `consume_pointer`, `consume_all` and similar
methods on `ResMut<Input>`.

## Actions

Name what the player can do and bind any number of sources to it. Insert the bindings
before you start the app:

```rust
use quasar::input::{Binding, Bindings};

let mut bindings = Bindings::default();
bindings
    .bind("move_x", Binding::axis(Key::KeyA, Key::KeyD))
    .bind("move_x", Binding::gamepad_axis(GamepadAxis::LeftStickX))
    .bind("jump", Binding::key(Key::Space))
    .bind("jump", Binding::gamepad_button(GamepadButton::South))
    .bind("fullscreen", Binding::chord([Key::AltLeft, Key::Enter]));
app.insert_resource(ActionBindings::new(bindings));

fn control(input: Res<Input>, mut players: Query<(&mut Character, &CharacterState)>) {
    for (mut character, state) in &mut players {
        character.walk.x = 5.0 * input.0.action("move_x").value;
        if input.0.action("jump").pressed && state.on_ground {
            character.jump = 6.0;
        }
    }
}
```

`action` returns a `value` from -1 to 1, `pressed` and `released`, and `held()`. The
sources are added together and clamped. An action that isn't bound returns zero, so
check the spelling if one does nothing.

| Binding | Value |
|---|---|
| `Binding::key`, `gamepad_button` | 1 while held |
| `Binding::axis`, `gamepad_button_axis` | -1 or 1 for two opposing buttons |
| `Binding::chord` | 1 while all keys are held |
| `Binding::gamepad_axis`, `gamepad_axis_scaled` | The stick or trigger; scale by -1 to invert |

For a mouse button, write `Binding::Button { button: Button::Mouse(MouseButton::Left) }`.
Mouse movement and the wheel can't be bound to actions.

For the shortcuts of a program's menus, such as Ctrl+Shift+S, use
[`Commands`](ui.md#keyboard-shortcuts): an action also fires while more keys are held
than it names, a shortcut doesn't.

## Changing and saving controls

`Bindings` serializes with serde. In JSON, one action looks like this:

```json
{
  "actions": {
    "jump": [
      { "type": "button", "button": { "Key": "Space" } },
      { "type": "button", "button": { "Gamepad": "south" } }
    ]
  }
}
```

For a controls screen, wait for a button and replace the binding. Run a system like this
one only while the screen is waiting, or every button that the player presses ends up on
`jump`. `ActionBindings::set` takes effect from the next frame:

```rust
use quasar::input::Binding;

fn rebind_jump(input: Res<Input>, mut actions: ResMut<ActionBindings>) {
    let Some(&button) = input.0.pressed_buttons().first() else {
        return;
    };
    let mut bindings = actions.get().clone();
    // Replaces the first keyboard or the first gamepad binding, whichever was pressed.
    bindings.rebind("jump", button.device(), 0, Binding::Button { button });
    for clash in bindings.conflicts_among(&["jump", "fire", "use"]) {
        println!("{:?} is used by {:?}", clash.button, clash.actions);
    }
    actions.set(bindings);
}
```

When you load saved bindings, call `saved.merged_with_defaults(&defaults)`. Actions
that a game update added then get their default keys, and removed ones disappear.
[Settings](configuration.md#saving-settings) shows where to put the file.

### Showing the right button

`last_active_device()` says whether the player last used the keyboard and mouse or a
gamepad, and `format_prompt` fills in the binding for it:

```rust
use quasar::input::{DeviceFamily, InputDevice};

#[derive(Component)]
struct JumpPrompt;

fn show_prompt(
    input: Res<Input>,
    actions: Res<ActionBindings>,
    mut prompts: Query<&mut UiLabel, With<JumpPrompt>>,
) {
    let family = match input.0.last_active_device() {
        Some(InputDevice::Gamepad) => DeviceFamily::Xbox,
        _ => DeviceFamily::KeyboardMouse,
    };
    // "Press Space to jump" or "Press A to jump"
    let text = actions.get().format_prompt("Press {jump} to jump", family);
    for mut label in &mut prompts {
        if label.text != text {
            label.text = text.clone();
        }
    }
}
```

`Key::display_name_for_layout(layout)` gives the letter that a key types on the
player's own keyboard, for example `Z` for `Key::KeyY` on a German one. For a controls
screen, the layout is in the resource `KeyboardLayout`:

```rust
/// A label that names a key.
#[derive(Component)]
struct KeyName(Key);

fn show_keys(layout: Res<KeyboardLayout>, mut labels: Query<(&KeyName, &mut UiLabel)>) {
    if layout.is_changed() {
        for (key, mut label) in &mut labels {
            label.text = key.0.display_name_for_layout(&layout.0).into_owned();
        }
    }
}
```

On X11 the names are known from the start. Elsewhere Quasar learns each one when the
player first presses that key, and until then you get the name on a US keyboard. Games
[without components](#without-components) find the layout in the window's input state
(`key_layout()`).

## Gamepads

Turn on the `gamepads` feature of `quasar`. It is not part of `full`, because it needs
`libudev-dev` to build on Linux.

```toml
quasar = { git = "https://github.com/HungLo2020/Quasar", features = ["gamepads"] }
```

Controllers then work as soon as they are plugged in. They all feed the same `Input`,
together with the keyboard and mouse. If one is unplugged, its buttons are released.
Buttons are named by position: `South` is A on an Xbox controller and Cross on a
PlayStation one. Sticks have a dead zone of 0.15.

`Gamepads` makes the controller that was used last vibrate:

```rust
use std::time::Duration;

fn hurt(mut gamepads: ResMut<Gamepads>) {
    gamepads.vibrate(Vibration::new(0.6, Duration::from_millis(250)));
}
```

The strength is from 0 to 1. `Vibration` has separate `strong` (deep rumble) and
`weak` (fine buzz) motors, and `Vibration::STOP` ends it, also when the player has
picked up another controller since. A new vibration replaces the current one. Nothing
happens while the player uses the keyboard or another window, so you don't have to
check. Use `can_vibrate` to decide whether to show the setting.

Vibration works on Linux and Windows. macOS doesn't support it. The editor's play mode
doesn't read controllers; run the game itself to test them.

### Several players on one machine

The `Input` resource combines all controllers. When each player has their own, use a
`GamepadHub` instead, as described [below](#players-and-controllers).

## Typing text

Read `text()` for what the player typed, not key presses. It follows the keyboard
layout and includes text from input methods (IME). For single-line text boxes in a
game, use [`UiTextBox`](game-ui.md), which does all of this.

For your own text field:

- `repeated(key)` and `pressed_or_repeated(key)` report auto-repeat, for Backspace and
  the arrow keys. `pressed` and actions ignore it.
- `preedit()` is what the player is composing in an input method. Set
  `WindowRequests::ime_allowed` while the field has focus.
- `events()` lists every key, text and pointer event of the frame in order.

## Input from scripts

Tests, remote control and the editor play a game with one-line commands such as
`press KeyW`, `tap Space`, `click Left` and `padaxis left_stick_x 0.5`. [Playing the
game](tools.md#playing-the-game) lists them all. From code, give them to the
`VirtualInput` resource:

```rust
app.init_resource::<VirtualInput>();
let command = "tap Space".parse()?;
app.world_mut().resource_mut::<VirtualInput>().apply(&command);
```

## Common problems

- **An action does nothing.** Check that `ActionBindings` was inserted before
  `run_windowed`, and the action's name.
- **A held key stops working after switching windows.** Everything is released when the
  window loses focus, so the player has to press it again. To pause the game there, watch
  `WindowState::focused`.
- **Mouse look stops after switching windows.** The cursor is released on focus loss.
  [Capture it again](windows.md#capturing-the-cursor).
- **No controllers on Linux.** The user needs read access to `/dev/input/event*`, and
  write access for vibration. Desktops normally give both to the person logged in. In
  a container or over SSH they may be missing.

## Without components

`InputState` holds the devices of one player. A window feeds it, or you call its
methods yourself:

```rust
use quasar_input::{Binding, Bindings, InputState, Key};

let mut bindings = Bindings::default();
bindings.bind("move", Binding::axis(Key::KeyW, Key::KeyS));
let mut input = InputState::default();
input.set_bindings(bindings)?;

input.key(Key::KeyW, true);
assert_eq!(input.action("move").value, -1.0);

// After each tick:
input.consume_edges();
```

- `GameWindow` has one as `window.input` and fills it from its events. In a winit loop
  without `GameWindow`, call `quasar_window::input::process_window_event`.
- Presses collect until `consume_edges`, so call it once after every tick.
- `take_pressed("menu")` takes one action's press and leaves the rest.
- Call `release_all` when the window loses focus. `GameWindow` does it for you.

With the [app runner](app-runner.md#input) you get a `FrameInput` in
`context.input` and don't manage any of this. Code that takes `impl InputRead` works
with both types.

### Players and controllers

`GamepadHub` gives each player their own `InputState` and assigns controllers to them.
The `gilrs` feature of `quasar-input` adds `GilrsGamepads`, which reads the real
devices:

<!-- sample: skip, needs the gilrs feature -->
```rust
use quasar_input::{Binding, Bindings, GamepadButton, GamepadHub, GilrsGamepads, PlayerId};

let mut bindings = Bindings::default();
bindings.bind("fire", Binding::gamepad_button(GamepadButton::South));

let mut hub = GamepadHub::new();
let (one, two) = (PlayerId::new(0), PlayerId::new(1));
for player in [one, two] {
    hub.add_player(player)?;
    hub.player_mut(player).unwrap().input.set_bindings(bindings.clone())?;
}
let mut gamepads = GilrsGamepads::new()?;

// Each frame:
gamepads.poll(&mut hub)?;
// When a player presses a button on the join screen:
if let Some(info) = hub.devices().iter().next() {
    hub.assign(one, info.id)?;
}
// Each tick:
if hub.player(one).unwrap().input.action("fire").pressed { /* ... */ }
for player in hub.players_mut() {
    player.input.consume_edges();
}
```

- An unassigned controller is listed in `hub.devices()`, but its input goes nowhere.
- When a controller is unplugged and comes back, it returns to its player.
  `hub.preferences()` can be saved, so this also works the next time the game starts.
- `PlayerInput::set_config` takes a `GamepadConfig` with dead zones, calibration,
  inverted axes and the point at which a trigger counts as pressed (0.5).
- To let the keyboard belong to one of the players, pass the window's events to
  `process_window_event(&mut player.input, event)`.
- `gamepads.vibrate(id, vibration)` shakes one controller.
- `info.fingerprint.family()` tells Xbox, PlayStation and Nintendo controllers apart,
  for prompts.

To see what a controller sends, run
`cargo run -p quasar-input --example gamepad_probe --features gilrs`.
