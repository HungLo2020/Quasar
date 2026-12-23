# quasar-config

Reusable typed settings and common CLI arguments for Quasar games and ordinary
Rust applications. There is no global configuration; loading never writes files.

```toml
quasar-config = { path = "../Quasar/crates/quasar-config", features = ["toml", "json"] }
```

TOML is the recommended default for human-edited files; JSON remains supported
for compatibility and machine-generated data. Format is selected by extension
(`.toml` or `.json`), never guessed and never rewritten.

```rust
use quasar_config::{CommonArgs, Config};

let mut common = CommonArgs::from_env("MYGAME")?;
common.parse_into(std::env::args().skip(1))?;
if common.help {
    print!("{}", common.help("mygame", "Game options:\n  --difficulty EASY|HARD"));
    return Ok(());
}
let mut config = Config::new();
config.set_default("window.width", 1280_u32)?;
config.set_default("window.height", 720_u32)?;
config.load_file("game.toml")?; // or game.json; extension selects parser
common.apply_overrides(&mut config)?;
let width = config.get_u64("window.width")?;
# Ok::<(), Box<dyn std::error::Error>>(())
```

## Precedence

`default < file < environment < CLI < programmatic`

`Config` records provenance per key. Lower-precedence assignments do not
overwrite higher ones. CLI `--set KEY=VALUE` is applied last.

## Features

- `toml` (default): comments, nested tables and typed Serde loading.
- `json` (default): flattened JSON object files and JSON compatibility. Arrays
  are retained as serialized text; unknown keys are preserved.
- `storage`: loads a configuration shared by several games through `GamePaths`.
- `content`: validated content tables (`content::ContentTable`) and the
  reload-safe `content::ContentRegistry`; see docs/configuration.md. `packs`:
  folders of such tables on top of each other, where a record can be `like` another;
  see docs/content-packs.md.
- `load_file`/`load_file_typed`/`TypedConfig` select format by file extension.
- No Clap dependency. `CommonArgs` is a small, composable parser; game-defined
  flags remain in `remaining`.
- Core modeling, env mapping, CLI parsing and migration work with
  `--no-default-features`.

## Common options

`--headless`, `--fullscreen`, `--windowed`, `--resolution WxH`, `--no-audio`,
`--audio-device`, `--benchmark`, `--benchmark-file`, `--log-level`, `--config`,
`--set`, `--help`, `--version`. Those without a value also take
`=true` or `=false`.

Environment equivalents use a caller prefix, for example `MYGAME_HEADLESS`,
`MYGAME_RESOLUTION`, `MYGAME_CONFIG`. Game-defined mappings are explicit key →
variable pairs, avoiding accidental global env reads.

## Typed Serde APIs

`load_file_typed::<T>` parses a `.toml` or `.json` file directly with Serde.
`TypedConfig::<T>::load_file` loads through `Config` and deserializes the
precedence-resolved scalar map. `Config::deserialize::<T>()` is available with
JSON serde support; use typed direct file loading for arrays/tables when needed.

## Failure behavior

`load_file_if_exists` accepts a missing file, `load_file` doesn't. Files that
can't be read or parsed, invalid values, malformed options and newer schemas
return structured errors. `--set` accepts any key. Parsing never
writes or deletes a user config. `migrate` runs consecutive version steps and
preserves unknown fields; a newer schema is rejected rather than downgraded.

## Verification

```sh
cargo test -p quasar-config
cargo test -p quasar-config --no-default-features
cargo test -p quasar-config --features storage
cargo run -p quasar-config --example desktop -- --help
cargo run -p quasar-config --example server -- --help
cargo clippy -p quasar-config --all-targets -- -D warnings
```

## Limitations

- TOML and JSON are the built-in persisted formats; other formats can use
  `Config::set_*` or game-defined adapters.
- The map-based `Config` stores arrays as serialized text; use the typed file
  APIs for complex nested arrays/tables.
- The common parser is intentionally small, not a general subcommand framework.
- Environment and `--set` values are text until a getter reads them as
  something else, which rejects incompatible values. `deserialize` guesses
  their types.
- Unknown keys are retained in memory but not automatically written back.

## Explicit atomic saves

With `storage` and the relevant format feature enabled, `save_file_typed(path,
&settings)` serializes a caller-owned `Serialize` value as TOML or JSON based
on the extension, then atomically replaces the destination. For example:

```sh
cargo run -p quasar-config --example desktop --features storage -- --save-settings /tmp/desktop.toml
```

Saving is explicit and does not persist the merged precedence map automatically.
Serialization replaces the whole document and does not preserve comments, unknown
fields or formatting. The caller must decide whether an existing invalid or newer
file may be replaced. The temporary file is synced, but the parent directory is
not synced; destination metadata is not retained and concurrent writers are not
coordinated. Atomic replacement depends on the filesystem and platform.
