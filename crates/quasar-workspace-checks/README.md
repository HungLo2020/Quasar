# quasar-workspace-checks

Workspace-wide architecture checks, run by `cargo test`.

The checks live in `tests/` and read the workspace `Cargo.lock` and
sources; this library is intentionally empty.

A test-only crate: run it with `cargo test -p quasar-workspace-checks`. Nothing depends on it.

All crates: [docs/crates.md](../../docs/crates.md).
