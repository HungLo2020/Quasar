# quasar-input

Keyboard, mouse and gamepad state, and named actions with bindings that players can
change. It has no window of its own: [`quasar-window`](../quasar-window/README.md) feeds it,
or you call it from tests and scripts.

```rust
use quasar_input::{Binding, Bindings, InputState, Key};

let mut bindings = Bindings::default();
bindings.bind("move_x", Binding::axis(Key::KeyA, Key::KeyD));
bindings.bind("jump", Binding::key(Key::Space));

let mut input = InputState::default();
input.set_bindings(bindings)?;
input.key(Key::Space, true);
assert!(input.action("jump").pressed);
```

```toml
quasar-input = { git = "https://github.com/HungLo2020/Quasar" }
```

| Feature | |
|---|---|
| `gilrs` | Reads real gamepads. Needs `libudev-dev` to build on Linux. |
| `diagnostics` | Logs gamepads that come and go |

`cargo run -p quasar-input --example gamepad_probe --features gilrs` prints what a
controller sends.

Guide: [Input](../../docs/input.md)
