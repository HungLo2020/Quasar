# Console, cvars and remote control

`quasar-tools` gives every `quasar-runtime` game a console, typed cvars and
a remote-control API. Tracking issue: #77.

```rust
use quasar_runtime::prelude::*;
use quasar_tools::*;

let mut app = App::new();
app.add_plugins(RemoteControlPlugin { listen: Some("127.0.0.1:7777".into()), stdio: false })
    .add_cvar("r_fov", 70, CvarFlags::ARCHIVE, "Field of view")
    .add_console_command("spawn_bot", "Spawn a bot", |world, args| Ok(format!("{args:?}")));
let errors = app.world_mut().resource_mut::<Cvars>().apply_args(&std::env::args().collect::<Vec<_>>());
```

## Cvars

Types: bool, int, float, string. Flags: `archive` (saved by the game),
`cheat` (needs `sv_cheats 1`), `read_only` (only startup overrides). Values
change through `set` and `reset`, the console (`r_fov 90`), the remote API or startup
overrides: `+set r_fov 90` and `--cvar r_fov=90` arguments, and
environment variables with a game prefix (`Cvars::apply_env("MYGAME_")`
reads `MYGAME_R_FOV`). `apply_args` returns what was wrong, such as a name
without a value. Each change sends a `CvarChanged` message.

### Mapping the big games

| Game | Today | On Quasar |
|---|---|---|
| MattMC | `MATTMC_*` environment switches read at startup | Cvars registered by MattMC, with `apply_env("MATTMC_")` so the same variables keep working; samplers and debug commands become console commands |
| Black Ops | dvars with flags (archive, cheat, read-only, ...) and `+set` on the command line | Cvars with the matching flags; `apply_args` accepts the same `+set name value` syntax |

## Console

`Console::exec(line)` queues a line for the start of the next frame.
Statements split on `;`, words on whitespace, `"quoted strings"` keep
spaces. Built-in commands: `help`, `echo`, `set`, `get`, `reset`,
`cvarlist`, `freeze`, `unfreeze`, `step`, `sprint`, `tick`, `quit`.
`ConsoleCommands::complete` returns command and cvar names for a prefix.

## Remote control

Line-delimited JSON over a local TCP socket and optionally stdin/stdout.
The command table is in the `quasar_tools::remote` module documentation.
Requests run at the start of a frame, never mid-tick; `step` answers after
the ticks ran, so a client can freeze the clock and drive the simulation
tick by tick. Games add their own queries with `add_remote_query`. The
socket has no authentication: bind to `127.0.0.1`. A connection that sends
anything but JSON objects, such as a web page, is closed. `states` tells what
[states](whole-games.md#states) the game is in, and `state` changes them:
`{"cmd":"state","push":"Paused"}`, or `set` or `leave`. The console has `state`
for both.

```sh
cargo run -p quasar-tools --example remote -- 127.0.0.1:7777 \
  '{"cmd":"freeze"}' '{"cmd":"step","ticks":20}' '{"cmd":"get","name":"r_fov"}'
```

### Playing the game

`{"cmd":"input","events":[...]}` plays the game without a keyboard, windowed
or headless. Each event is a line of `quasar_input::InputCommand`, also the
language of `quasar-test` input scripts:

| Line | |
|---|---|
| `press KeyW`, `release KeyW`, `tap Space` | keys (`W` works too); a tap is seen by exactly one tick |
| `mousedown Left`, `mouseup Left`, `click Left` | mouse buttons |
| `cursor 400 300`, `cursorleave`, `motion 12 -4`, `scroll 0 1` | pointer position, raw motion, wheel |
| `text hello` | typed text |
| `hoverfile /a.txt`, `filesleave`, `dropfile /a.txt` | files dragged onto the window |
| `padpress south`, `padrelease south`, `padaxis left_stick_x 0.5` | gamepad |
| `releaseall` | lets everything go |

The game reads it in the `Input` resource like real input; both can be used
at once.

The editor (#105), CLI scripts and AI agents are all clients of this API.
