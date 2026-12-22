# quasar-storage

Folders of a portable game, the standard per-user folders of a desktop
program, atomic JSON persistence, and safe saving of the user's files.

- `GamePaths`: the folders of a portable game, beside its executable. A launcher
  can choose others with `GAME_DIR`, `GAME_APP_DIR`, `GAME_SAVE_DIR`,
  `GAME_CONFIG_DIR`, `GAME_SHARED_CONFIG_DIR` and `GAME_CACHE_DIR`.
- `ProgramPaths::discover("notes")`: where an installed desktop program keeps
  its settings (`config`), files (`data`), remembered state (`state`) and
  `cache`: the XDG folders on Linux, `Library` on macOS, `AppData` on Windows.
- `slots`: save slots, folders in a place of your choice. They keep the last few copies of a saved game
  and never half of one, or one save that is updated in place. `quasar-systems` saves whole games in them.
- `read_json` and `write_json` for either.
- `save_file` saves a document that belongs to the user. A failed save leaves the
  old contents, permissions and links stay, and a change by another program is
  refused instead of overwritten. `FileWatch` also notices such changes.

## Using it

```toml
[dependencies]
quasar-storage = { git = "https://github.com/HungLo2020/Quasar" }
```

Add `tag = "vX.Y.Z"` to pin a release. Through the `quasar` umbrella crate it is the `storage` feature (`quasar::storage`).

All crates: [docs/crates.md](../../docs/crates.md).
