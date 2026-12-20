# Engine Hello

The smallest game on Quasar's integrated engine layer: only the `quasar`
umbrella crate in Cargo.toml, ECS derives through it, an ordered 20 Hz
tick, a cvar and the remote-control API.

```sh
cargo run -p engine-hello                     # 100 headless ticks
cargo run -p engine-hello -- --remote 127.0.0.1:7777 +set gravity 2
```

Guide: [Engine layer](../../docs/engine-layer.md). All examples: [docs/examples.md](../../docs/examples.md).
