# quasar-config

Settings from defaults, files, environment variables and the command line, merged in that
order. It also parses the options that most games share, such as `--fullscreen`.

```rust
use quasar_config::{CommonArgs, Config};

let options = CommonArgs::parse_from(std::env::args().skip(1))?;
let mut config = Config::new();
config.set_default("server.port", 7777_u32)?;
config.load_file_if_exists("server.toml")?;
config.apply_env(&[("server.port", "MYGAME_PORT")])?;
options.apply_overrides(&mut config)?; // --set server.port=9000
println!("port {}", config.get_u64("server.port")?);
```

```toml
quasar-config = { git = "https://github.com/HungLo2020/Quasar" }
```

| Feature | |
|---|---|
| `toml`, `json` (default) | File formats |
| `storage` | Saving settings files |
| `content` | Checked tables of game data such as weapons and items, and packs of them |

Guides: [Settings](../../docs/configuration.md),
[Content in files](../../docs/content.md)
