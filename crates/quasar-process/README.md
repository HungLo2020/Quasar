# quasar-process

Running other programs safely.

- `Run` runs a program to its end: input, output line by line as it comes, a time
  limit, and a way to cancel.
- `prepare` readies a `std::process::Command`: it gets a clean environment and a
  process group of its own.
- `stop` ends it together with everything it started. It is asked first, then
  made to.
- `has_ended` tells whether it has ended, and leaves it so that `stop` still
  reaches what it started. After `wait`, or a `try_wait` that found its end,
  `stop` does nothing.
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
use quasar_process::Run;
use std::{process::Command, time::Duration};

let done = Run::new(Command::new("make"))
    .on_line(|_stream, line| println!("{line}"))
    .time_limit(Duration::from_secs(60))
    .run()?;
println!("make {done}"); // "make ended with exit status: 0"

// Or by hand, for a program that keeps running:
let mut child = quasar_process::prepare(&mut Command::new("server")).spawn()?;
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
