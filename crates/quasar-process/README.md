# quasar-process

Runs other programs from [Quasar](../../README.md) tools: output line by line, input, a
time limit, and cancelling that also stops everything the program started.

```rust,no_run
use quasar_process::Run;
use std::{process::Command, time::Duration};

fn main() -> std::io::Result<()> {
    let done = Run::new(Command::new("make"))
        .on_line(|_stream, line| println!("{line}"))
        .time_limit(Duration::from_secs(60))
        .run()?; // `start()` doesn't block
    println!("make {done}"); // "make ended with exit status: 0"

    // For a program that keeps running:
    let mut server = quasar_process::prepare(&mut Command::new("server")).spawn()?;
    quasar_process::stop(&mut server, Duration::from_secs(1));
    Ok(())
}
```

`stop` asks the program to end and kills it after the given time. `find_program` looks a
program up in `PATH` and skips relative entries, so that opening an untrusted folder
can't run a program from it.

```toml
quasar-process = { git = "https://github.com/HungLo2020/Quasar" }
```

On Windows a program is killed at once, because it can't be asked to end. That code
compiles but has not been run. In the `quasar` crate, use the `process` feature.

Guide: [Desktop programs](../../docs/desktop-programs.md#running-other-programs)
