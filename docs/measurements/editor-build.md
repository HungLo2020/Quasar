# Editor build-time measurement (phase E0, #125)

Measured 2026-12-19 on the project template's example, `examples/editor-hello`
(game package `editor-hello`, editor package `editor-hello-editor`), in a cloud
container: Intel Xeon @ 2.10 GHz, 4 cores, Linux x86_64, rustc 1.97 dev
profile with incremental builds (the linker is rustc's default lld). Each
number is wall time for one `cargo build` into an empty target folder unless
noted. Matt's desktop should be faster.

| Step | Time |
| --- | --- |
| Clean build of the editor (everything) | 53.4 s |
| Then build the game binary | 3.8 s (5 crates rebuilt: `quasar-ui`, `quasar-frame`, `quasar-render-2d`, `quasar`, `editor-hello`) |
| One-line change in the game library, rebuild the editor (3 runs) | 1.37 s, 1.39 s, 1.37 s |
| Release build of the game | 73.7 s; `quasar-editor` not compiled, no `quasar_editor` symbol in the 3.2 MB binary |

Gate: **met.** The editor relinks in about 1.4 s after a game change (target
under 10 s), and Quasar is compiled once for both binaries except for the
handful of crates whose features the editor widens.

## A new project's first build

Measured 2026-12-22 on a project from `templates/game`, 4 cores, everything
from nothing, with the editor's window and rust-analyzer's check left out:

| Setup | First build | `target/` | Build after a one-line change |
| --- | --- | --- | --- |
| Before: every dependency at `opt-level = 3` with debug information | about 9.5 min | 5.2 GB | 2 s |
| Dependencies at `opt-level = 1` without debug information | 5.6 min | 2.8 GB | 2 s |
| The same, with physics, `glam` and PNG at 3 (what the template has) | about 6 min (estimated) | 2.8 GB | 2 s |
| A second project, with the shared `build-dir` | 4.5 s | 78 MB | 2 s |

The estimate adds the extra compile time of those crates to the row above it:
the full run took 7.1 min with other builds running beside it.

At level 1 the editor's own work is slower but far inside its budgets (one
action 0.4 ms instead of 0.3 ms in a 10,000-node scene). The first `cargo
check` of rust-analyzer takes another minute, once for all projects.

## Feature unification matters

The first run used a headless game (`components`, `math`, `scene`, `tools`
only). Building the game after the editor then recompiled 35 crates (serde,
syn, bevy_ecs, every Quasar crate) in 19.7 s, because the editor's window and
GPU stack switch on extra features in shared dependencies. A real game has the
same desktop and rendering features as the editor, so the template's game
enables `desktop`, `render-2d` and `ui`; with that, only the five crates above
differ. Games that are truly headless pay the one-time 20 s and keep both
builds cached.

## Reproduce

```sh
export CARGO_TARGET_DIR=/tmp/measure-target CARGO_INCREMENTAL=1
cargo build -p editor-hello-editor          # clean editor
cargo build -p editor-hello                 # game after editor
echo '// x' >> examples/editor-hello/game/src/lib.rs
cargo build -p editor-hello-editor          # relink after a game change
cargo build --release -p editor-hello       # shipped game
```
