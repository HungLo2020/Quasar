# quasar-process

Running other programs safely.

- `prepare` readies a `std::process::Command`: it gets a clean environment and a
  process group of its own.
- `stop` ends it together with everything it started. It is asked first, then
  made to.
- `find_program` finds a program on the search path. Relative folders on the path
  are skipped, so opening a stranger's project never runs a program from it.

## Using it

```toml
[dependencies]
quasar-process = { git = "https://github.com/HungLo2020/Quasar" }
```

Add `tag = "vX.Y.Z"` to pin a release. Through the `quasar` umbrella crate it is
the `process` feature (`quasar::process`).

```rust,no_run
use std::{process::Command, time::Duration};

let mut child = quasar_process::prepare(&mut Command::new("make")).spawn()?;
quasar_process::stop(&mut child, Duration::from_secs(1));
# Ok::<(), std::io::Error>(())
```

On Windows a program cannot be asked to end, so it is ended at once. That part has
been compiled but not run.

## Tests

```sh
cargo test -p quasar-process
```

All crates: [docs/crates.md](../../docs/crates.md).
