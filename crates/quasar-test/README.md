# quasar-test

Quasar's parity harness.

MattMC proves every change against a reference build with scripted bot
sessions, saved-state diffs and image comparisons. This crate makes those
tools engine features for any `quasar-runtime` game:

* `script`: scripted input, applied by frame number, headless or
  windowed.
* `lockstep`: advance several apps (a server and bots) tick by tick in a
  fixed order, exchanging data between ticks.
* `gate`: capture gates that wait until the world has settled.
* `image`: golden-image comparison with tolerances and diff images.
* `state`: saved-state diffs (byte buffers, keyed dumps, tick journals).
* `verify`: verify mode, which runs an old and a new implementation of
  a step on the same state, compares their results and applies one.

## Using it

```toml
[dependencies]
quasar-test = { git = "https://github.com/HungLo2020/Quasar" }
```

Add `tag = "vX.Y.Z"` to pin a release. Through the `quasar` umbrella crate it is the `test` feature (`quasar::test`).

Guide: [Engine fixtures](../../docs/engine-fixtures.md). All crates: [docs/crates.md](../../docs/crates.md).
