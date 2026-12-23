# quasar-ecs-macros

The derive macros of [`quasar-ecs`](../quasar-ecs/README.md): `Component`,
`Resource`, `States` and the others. They work like Bevy's, but the generated
code refers to `quasar_ecs` or `quasar`, so games don't need `bevy_ecs` in their
`Cargo.toml`.

Don't depend on this crate directly. The macros are in `quasar_ecs::prelude` and
`quasar::prelude`.
