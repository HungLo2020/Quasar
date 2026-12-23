# quasar-tools

A console, variables that can change while the game runs, and remote control over a local
socket, for games built on [`quasar-runtime`](../quasar-runtime/README.md).

```rust
use quasar_runtime::prelude::*;
use quasar_tools::{ConsoleExt, CvarFlags, RemoteControlPlugin};

let mut app = App::new();
app.add_plugins(RemoteControlPlugin {
    listen: Some("127.0.0.1:7777".into()),
    stdio: false,
});
app.add_cvar("r_fov", 70, CvarFlags::NONE, "Field of view");
```

```sh
cargo run -p quasar-tools --example remote -- 127.0.0.1:7777 '{"cmd":"set","name":"r_fov","value":90}'
```

```toml
quasar-tools = { git = "https://github.com/HungLo2020/Quasar" }
```

The socket has no password, so listen on `127.0.0.1` only.

Guide: [Tools for running games](../../docs/tools.md)
