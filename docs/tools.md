# Tools for running games

While a game runs, you can change its variables, run commands in its console, stop and step
its clock, look at its entities and play it from a script. This works in a window and
without one. The code is in the `quasar-tools` crate.

```rust
app.add_plugins(ToolsPlugin);
app.add_cvar("r_fov", 70, CvarFlags::NONE, "Field of view");
app.add_console_command("spawn_bots", "spawn_bots <count>", |world, args| {
    let count: usize = args.first().ok_or("how many?")?.parse().map_err(|_| "not a number")?;
    for _ in 0..count {
        world.spawn(Transform::default());
    }
    Ok(format!("{count} bots"))
});
```

## Variables

A console variable (cvar) has a name, a default and a type taken from the default: a
boolean, an integer, a float or text. Systems read it from `Cvars` and can react to
changes:

```rust
use quasar::tools::CvarChanged;

fn apply_fov(
    cvars: Res<Cvars>,
    mut changes: MessageReader<CvarChanged>,
    mut cameras: Query<&mut Camera>,
) {
    if changes.read().any(|change| change.name == "r_fov") {
        for mut camera in &mut cameras {
            if let Projection::Perspective { fov_y, .. } = &mut camera.projection {
                *fov_y = cvars.float("r_fov").unwrap_or(70.0) as f32;
            }
        }
    }
}
app.add_systems(Frame, apply_fov);
```

The flags restrict who can change it:

| Flag | |
|---|---|
| `CvarFlags::NONE` | Anyone |
| `CvarFlags::CHEAT` | Only while the variable `sv_cheats` is on |
| `CvarFlags::READ_ONLY` | Only command-line arguments and environment variables |
| `CvarFlags::ARCHIVE` | Marks a setting to be saved. The game saves it: go through `Cvars::iter` and write those with `flags.archive`. |

Values can also come from the start of the program:

```rust
app.add_plugins(ToolsPlugin);
app.add_cvar("r_fov", 70, CvarFlags::NONE, "Field of view");

let args: Vec<String> = std::env::args().skip(1).collect();
let mut cvars = app.world_mut().resource_mut::<Cvars>();
let mut errors = cvars.apply_args(&args); // +set r_fov 90, or --cvar r_fov=90
errors.extend(cvars.apply_env("MYGAME_")); // MYGAME_R_FOV=90
for error in errors {
    eprintln!("{error}");
}
```

## Console

Lines reach the console through [remote control](#remote-control) or from a system. No
plugin shows it on the screen. To make an in-game console, take the text from a [text
box](game-ui.md), pass it to `Console::exec` and show `Console::log`. The [UI
library](ui.md#console) has an overlay with history and completion.

```rust
use quasar::tools::Console;

fn cheat(input: Res<Input>, mut console: ResMut<Console>) {
    if input.0.pressed(Key::F5) {
        console.exec("sv_cheats 1; spawn_bots 10");
    }
}
```

A line runs at the start of the next frame. `;` separates commands and quotes keep words
together. The name of a variable alone prints it, and `r_fov 90` sets it.
`ConsoleCommands::complete` suggests names for what was typed so far.

| Command | |
|---|---|
| `help`, `cvarlist [prefix]` | List commands and variables |
| `get NAME`, `set NAME VALUE`, `reset NAME` | Variables |
| `echo TEXT` | Prints the text |
| `freeze`, `unfreeze` | Stop and resume the simulation |
| `step [N]` | Run N ticks, usually while frozen |
| `sprint N` | Run N ticks as fast as possible |
| `speed N` | Run the game at N times its speed, such as `speed 0.5` for slow motion |
| `tick` | Print the current tick and time |
| `state [NAME]`, `state push NAME`, `state leave NAME` | Show or change the [game's state](whole-games.md) |
| `quit [CODE]` | Close the game |
| `scene [open NAME]`, `scene add NAME`, `scene close NAME` | With `ScenesPlugin` |
| `save [SLOT]`, `load SLOT` | With `SavesPlugin` |
| `multiplayer [host [PORT]]`, `multiplayer join ADDRESS`, `multiplayer leave`, `multiplayer kick N` | With `MultiplayerPlugin` |

## Remote control

`RemoteControlPlugin` lets another program control the game: a test script, an AI agent or
the editor. Games made from the template have it behind an option:

```sh
cargo run -- --headless --remote 127.0.0.1:7777
```

In your own `main`, add it before the other plugins. It replaces the queries that were
registered earlier, so a plugin added before it loses [its own](#queries):

```rust
app.add_plugins(RemoteControlPlugin {
    listen: Some("127.0.0.1:7777".into()),
    stdio: false,
});
app.add_plugins(ComponentsPlugin);
```

Use only `127.0.0.1` as the address. There is no password, so anyone who can connect
controls the game. `stdio: true` uses the standard input and output, with or without a
socket.

Each request is one line of JSON, and so is each answer. An `id` in the request comes back
in the answer:

```text
> {"id": 1, "cmd": "get", "name": "r_fov"}
< {"id": 1, "ok": true, "result": 70}
> {"id": 2, "cmd": "get", "name": "r_fog"}
< {"id": 2, "ok": false, "error": "..."}
```

A small client is included. It sends each argument as a request:

```sh
cargo run -p quasar-tools --example remote -- 127.0.0.1:7777 \
  '{"cmd":"freeze"}' '{"cmd":"step","ticks":20}' '{"cmd":"tick"}'
```

| `cmd` | Fields | |
|---|---|---|
| `ping` | | Answers `pong` |
| `exec` | `line` | Runs a console line and returns its output |
| `commands`, `cvars` | | Lists commands, or variables with their values |
| `get`, `set` | `name`, `value` | Variables |
| `tick` | | Tick, time and whether the clock is frozen |
| `freeze`, `unfreeze` | | Stops and resumes the simulation |
| `step` | `ticks` | Runs ticks and answers when they are done |
| `states` | | The game's states |
| `state` | `set`, `push` or `leave` | Changes the state, such as `{"cmd":"state","push":"Paused"}`. If several enums have the name, write `Screen::Paused` |
| `input` | `events` | [Plays the game](#playing-the-game) |
| `entities` | | How many entities there are |
| `query` | `name`, `args` | Runs a [query](#queries) |
| `quit` | `code` | Closes the game |

Requests run at the start of a frame, never during a tick. With `freeze` and `step`, a
script can play a game one tick at a time, at any speed, with the same result each time.

### Playing the game

`input` sends keys, mouse and gamepad events. The game sees them in its
[`Input`](input.md) like real ones:

```json
{ "cmd": "input", "events": ["press KeyD", "tap Space"] }
```

| Event | |
|---|---|
| `press KeyW`, `release KeyW` | Holds and releases a key. `W` works too. |
| `tap Space` | Presses a key for one tick |
| `repeat Backspace` | Auto-repeat of a held key |
| `mousedown Left`, `mouseup Left`, `click Left` | Mouse buttons |
| `cursor 400 300`, `cursorleave` | Moves the pointer to a pixel, or out of the window |
| `motion 12 -4`, `scroll 0 1` | Mouse movement and wheel |
| `text hello` | Types text |
| `padpress south`, `padrelease south`, `padaxis left_stick_x 0.5` | Gamepad |
| `hoverfile /a.txt`, `filesleave`, `dropfile /a.txt` | Drags a file onto the window |
| `releaseall` | Releases everything |

### Queries

Queries read and change the game's data, and return JSON. Add your own for what a script
should be able to ask:

```rust
use quasar::tools::json;

app.add_remote_query("bots", |world, _args| {
    let mut bots = world.query_filtered::<(), With<Character>>();
    Ok(json!({ "count": bots.iter(world).count() }))
});
```

`json!` is `quasar::tools::json!`, so a game needs no `serde_json` of its own for this.

A script asks for it with `{"cmd":"query","name":"bots"}`. Quasar's plugins add these:

| Query | Arguments | |
|---|---|---|
| `reflect.types` | | Registered components and resources |
| `reflect.entities` | `with` | Entities, all or those with a component |
| `reflect.entity` | `entity` | All registered components of an entity, also those that can only be read, such as `AgentState` |
| `reflect.get`, `reflect.set` | `entity`, `path`, `value` | A field, such as `Transform.translation`. Without `entity`, of a resource. `set` puts fields with `#[serde(skip)]` back to their default |
| `reflect.remove` | `entity`, `name` | Removes a component |
| `scene.capture` | `name` | The entities that came from scenes, as a scene |
| `scene.inspect` | `id` | The components of one of them, by its id in the scene, also those that can only be read |
| `scenes` | | Open scenes and loading progress |
| `behaviours` | `entity` or `measure` | [Behaviours](behaviours.md) and how long they take |
| `content` | `table`, `id` | [Content](content.md) packs and tables, or one record |
| `content.reload` | | Reads the content again |
| `saves` | | Saved games |
| `multiplayer` | | The session and its players |
| `voxel.inspect` | `cell`, or `origin` and `direction` | The block there, or the first one that a ray hits |

The `reflect` queries need `ReflectRemotePlugin` and the `scene.*` ones
`quasar::scene::remote::SceneRemotePlugin`. The others come with their plugins.

A game made from the template adds `RemoteControlPlugin` last, so with `--remote` it
answers only the `scene.*` queries. For the `reflect` ones, add `ReflectRemotePlugin` after
it in `game/src/main.rs`.

The editor has [queries of its own](editor-automation.md#remote-control).
