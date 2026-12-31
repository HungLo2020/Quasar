# Settings

Quasar can save a player's preferences, parse command-line options and merge settings
from files, environment variables and the command line. `quasar-storage` finds folders and
saves files, and `quasar-config` does the rest. In `quasar` they are the features `storage`
and `config`. For saved games, see [Scenes, levels and saves](whole-games.md).

## Saving settings

Describe the settings as a struct with serde and keep it in a resource. `GamePaths` says
where the file goes:

```rust
use quasar::storage::{GamePaths, read_json, write_json};
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Resource, Clone, Serialize, Deserialize)]
#[serde(default)]
struct Settings {
    music: f32,
    fullscreen: bool,
}
impl Default for Settings {
    fn default() -> Self {
        Self { music: 0.8, fullscreen: false }
    }
}

// The project's folder during development, the game's own folder in a release build.
let project = cfg!(debug_assertions).then_some(Path::new(env!("CARGO_MANIFEST_DIR")));
let paths = GamePaths::discover(project)?;
let file = paths.config.join("settings.json");
let settings: Settings = match read_json(&file) {
    Ok(saved) => saved.unwrap_or_default(),
    Err(error) => {
        eprintln!("{}: {error}, using the defaults", file.display());
        Settings::default()
    }
};
app.insert_resource(settings.clone());

// When the player changes something:
write_json(&file, &settings)?;
```

`#[serde(default)]` lets files from an older version load when you add a setting.
`read_json` returns `None` if there is no file yet, and an error if it can't be read. Don't
overwrite a file you couldn't read before the player changes something: they may have
edited it by hand and made a typo. `write_json` writes a new file and then swaps it in, so
a crash never leaves half a file.

`Bindings` for the [controls](input.md#changing-and-saving-controls) are saved the same
way.

## Where files go

`GamePaths` is for games that keep everything in their own folder:

| Field | Folder | For |
|---|---|---|
| `app` | `app` | The game's own files |
| `config` | `data/config` | Settings |
| `save` | `data/save` | Saved games |
| `cache` | `data/cache` | Files the game can make again |
| `shared_config` | `data/config/shared` | Settings that a launcher shares between games |

They are inside the game's folder, which `discover` finds like this:

1. The folder in the environment variable `GAME_DIR`, which a launcher can set.
2. If the program is in `app/bin`, the folder that contains `app`.
3. The folder you pass. Pass one only during development: a path from
   `CARGO_MANIFEST_DIR` doesn't exist on the player's computer.
4. The program's own folder, for example that of a [finished
   build](editor.md#building-the-finished-game).

`GAME_APP_DIR`, `GAME_CONFIG_DIR`, `GAME_SAVE_DIR`, `GAME_CACHE_DIR` and
`GAME_SHARED_CONFIG_DIR` move single folders.

`ProgramPaths::discover("my-game")` returns the user's standard folders instead: the XDG
folders on Linux, `Library` on macOS and `AppData` on Windows. Use it for a program that is
installed, because its own folder may not be writable. It has `config`, `data`, `state` and
`cache`.

For documents that belong to the user, use `save_file` instead of `write_json`. It keeps
permissions and links, and notices when another program changed the file. See
[desktop programs](desktop-programs.md). `FileSaver` saves [in the
background](saves.md#files-of-your-own).

## Command-line options

`CommonArgs` parses the options that most games have, and leaves the rest to you:

```rust
use quasar::config::{CommonArgs, next_parsed};

let mut options = CommonArgs::from_env("MYGAME")?;
options.parse_into(std::env::args().skip(1))?;
if options.help {
    print!("{}", options.help("mygame", "Game options:\n  --seed N   World seed\n"));
    return Ok(());
}

let mut seed = 0_u64;
let mut rest = options.remaining.clone().into_iter();
while let Some(flag) = rest.next() {
    match flag.as_str() {
        "--seed" => seed = next_parsed(&mut rest, "--seed")?,
        _ => return Err(format!("unknown option {flag}").into()),
    }
}
println!("seed {seed}, fullscreen: {:?}", options.fullscreen);
```

It knows `--headless`, `--fullscreen`, `--windowed`, `--resolution 1280x720`,
`--no-audio`, `--audio-device NAME`, `--benchmark`, `--benchmark-file FILE`,
`--log-level LEVEL`, `--config FILE`, `--set KEY=VALUE`, `--help` and `--version`. It only
parses them. Acting on them is up to the game.

`from_env("MYGAME")` reads the same options from variables such as `MYGAME_HEADLESS` and
`MYGAME_RESOLUTION`. Options on the command line win.

## Settings from several places

A server or a tool often has a settings file, but should also accept environment variables
and options. `Config` merges them:

```rust
use quasar::config::{CommonArgs, Config};

let options = CommonArgs::parse_from(std::env::args().skip(1))?;
let mut config = Config::new();
config.set_default("server.port", 7777_u32)?;
config.set_default("server.name", "Quasar")?;
config.load_file_if_exists("server.toml")?;
config.apply_env(&[("server.port", "MYGAME_PORT")])?;
options.apply_overrides(&mut config)?; // --set server.port=9000

config.validate_u64_range("server.port", 1, 65535)?;
let port = config.get_u64("server.port")?;
println!("port {port}, from the {:?}", config.provenance("server.port"));
```

The order of the calls doesn't matter. The command line wins over the environment, the
environment over the file, and the file over the defaults. Values set with
`set_programmatic` win over all of them. `provenance` says where a value came from.

- Files are TOML or JSON, chosen by their ending. A table `[server]` with `port = 7777`
  becomes the key `server.port`. `load_file` fails if the file is missing, and
  `load_file_if_exists` doesn't. A file with a mistake in it changes no setting.
- `config.deserialize::<T>()` fills a struct. Lists are kept as text in a `Config`; for a
  file with lists or nested records, read it directly with `load_file_typed::<T>(path)`.
- With the `storage` feature of `quasar-config`, `save_file_typed(path, &value)` writes a
  TOML or JSON file. Comments in the old file are lost.
- `migrate(3, &migrations)` updates settings from older versions, using the number in the
  key `version`. It refuses files from a newer one.

For values that you change while the game runs, such as debugging switches, use
[console variables](tools.md#variables).

## Content tables

Lists of weapons, enemies or items are content rather than settings. Component games load
them with `ContentPlugin`, described in [content in files](content.md). It is built on
`quasar_config::content`, which also works alone and checks a whole set of tables before
the game uses it:

```rust
use quasar::config::content::{ContentFormat, ContentRecord, ContentRegistry, Validator};
use serde::Deserialize;

#[derive(Deserialize)]
struct Weapon {
    id: String,
    damage: i32,
}
impl ContentRecord for Weapon {
    fn id(&self) -> &str {
        &self.id
    }
    fn validate(&self, check: &mut Validator) {
        check.range("damage", self.damage, 1, 100);
    }
}

let mut registry = ContentRegistry::new();
registry.register::<Weapon>("weapons");
registry.load_all(&[("weapons", "[[weapons]]\nid = \"laser\"\ndamage = 3", ContentFormat::Toml)])?;

let content = registry.snapshot();
let laser = content.table::<Weapon>("weapons").and_then(|weapons| weapons.get("laser"));
```

`load_files` reads the tables from disk. An error lists every problem, such as
`weapons[laser].damage: ...`, including references to records that don't exist
(`check.reference("ammo", "ammo_types", &self.ammo)`). `reload_str` and `reload_paths` replace
tables while the game runs. If the new data has a mistake, the old data stays. A snapshot
doesn't change, so take a new one to see a reload.
