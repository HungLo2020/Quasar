# quasar-ecs-macros

Derive macros for `quasar-ecs`.

These produce the same trait implementations as Bevy's own derives, but
the generated code names `quasar_ecs` (or the umbrella `quasar` crate)
instead of `bevy_ecs`, so games never need `bevy_ecs` in their
`Cargo.toml`. Use them through `quasar_ecs::prelude` or `quasar::prelude`.

All crates: [docs/crates.md](../../docs/crates.md).
