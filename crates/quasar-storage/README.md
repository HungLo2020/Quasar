# quasar-storage

Finds the folders where a program should keep its files, and saves files without ever
leaving half of one.

```rust
use quasar_storage::{ProgramPaths, read_json, write_json};

let paths = ProgramPaths::discover("my-game")?;
let file = paths.config.join("settings.json");
let volume: f32 = read_json(&file)?.unwrap_or(0.8);
write_json(&file, &volume)?;
```

```toml
quasar-storage = { git = "https://github.com/HungLo2020/Quasar" }
```

- `ProgramPaths` has the user's standard folders for an installed program, and `GamePaths`
  the folders of a game that keeps everything in its own directory.
- `slots` keeps saved games in slots, with older copies in case the newest is damaged.
- `save_file` and `FileWatch` save the user's own documents. They keep permissions and
  links, and notice when another program changed the file. Two programs on one computer that
  save with them at the same time don't overwrite each other, where the disk has file locks.
- `FileSaver` does the same on a thread of its own, so that no frame waits for the disk.
- `NewFile` is for a file that arrives in pieces: it appears once it is complete.
  `finish_with` can refuse to replace another file, and make sure that the name survives
  a power cut.
- `free_space` returns how much room is left on a disk, and `remove_unfinished_saves`
  deletes what a killed program left half written.

Guides: [Settings](../../docs/configuration.md),
[Saved games](../../docs/saves.md),
[Desktop programs](../../docs/desktop-programs.md) for documents
