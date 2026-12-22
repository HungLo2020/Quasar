# quasar-storage

Basalt v1 portable data locations, the standard per-user folders of a desktop
program, and atomic JSON persistence.

- `BasaltPaths`: portable game folders, resolved from the launcher's
  environment or the executable.
- `ProgramPaths::discover("notes")`: where an installed desktop program keeps
  its settings (`config`), files (`data`), remembered state (`state`) and
  `cache`: the XDG folders on Linux, `Library` on macOS, `AppData` on Windows.
- `slots`: save slots, folders that keep the last few copies of a saved game
  each and never half of one. `quasar-systems` saves whole games in them.
- `read_json` and `write_json` for either.

## Using it

```toml
[dependencies]
quasar-storage = { git = "https://github.com/HungLo2020/Quasar" }
```

Add `tag = "vX.Y.Z"` to pin a release. Through the `quasar` umbrella crate it is the `storage` feature (`quasar::storage`).

All crates: [docs/crates.md](../../docs/crates.md).
