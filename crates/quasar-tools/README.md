# quasar-tools

Console, cvars and remote control for `quasar-runtime` apps.

* `cvars`: typed console variables with flags, defaults, command-line
  and environment overrides and change messages. MattMC's `MATTMC_*`
  switches and Black Ops' dvars map onto them (see `docs/tools.md`).
* `console`: a command registry and a console that executes lines
  (`set fov 90; step 10`) with built-in commands.
* `remote`: the remote-control API, line-delimited JSON over a local
  TCP socket or stdin. The editor, CLI scripts and AI agents all drive a
  game through it (`input` even plays it: keys, mouse, gamepad), which meets
  REQUIREMENTS.md items 5, 6 and 8.

Add `ToolsPlugin` to get all three (the socket is opt-in).

## Using it

```toml
[dependencies]
quasar-tools = { git = "https://github.com/HungLo2020/Quasar" }
```

Add `tag = "vX.Y.Z"` to pin a release. Through the `quasar` umbrella crate it is the `tools` feature (`quasar::tools`).

Guide: [Console, cvars and remote control](../../docs/tools.md). All crates: [docs/crates.md](../../docs/crates.md).
