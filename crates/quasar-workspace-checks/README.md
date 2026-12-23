# quasar-workspace-checks

Tests of the workspace itself. They check that crates which should work without the ECS or
a graphics library don't depend on one, that every crate is documented and covered by the
full checks, and that the game template matches the example it is made from.

```sh
cargo test -p quasar-workspace-checks
```

Nothing depends on this crate, and its library is empty.
