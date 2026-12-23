# quasar-test

Helpers for testing games made with [Quasar](../../README.md).

| Module | Use it to |
|---|---|
| `script` | Play a game with input from a text script |
| `gate` | Run an app until a condition is true, with a time limit |
| `image` | Compare a rendered image with a stored one, with a tolerance |
| `lockstep` | Run several apps, such as a server and its clients, tick by tick |
| `verify` | Run an old and a new implementation of one system and compare their results |
| `check` | Compare two versions of a whole game after every tick. Feature `check` |
| `conformance` | Test your own block storage and light. Feature `voxel` |

```rust
use quasar_runtime::App;
use quasar_test::{InputScript, ScriptedInputPlugin};

let script = InputScript::parse(
    "1 press W
     40 release W
     41 click Left",
)?;
let mut app = App::new();
app.add_plugins(ScriptedInputPlugin(script));
```

The number at the start of a line is the frame.

```toml
[dev-dependencies]
quasar-test = { git = "https://github.com/HungLo2020/Quasar" }
```

In the `quasar` crate, turn on the feature `test`, and `check` for comparing
games.

Guide: [Replacing engine parts](../../docs/exact-games.md)
