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
  links, and notice when another program changed the file.

Guides: [Settings](../../docs/configuration.md),
[Whole games](../../docs/whole-games.md) for saved games,
[Desktop programs](../../docs/desktop-programs.md) for documents
