# Tools

Python scripts for checking, benchmarking and releasing Quasar. They need only
Python 3 and the Rust toolchain; run them from the repository root.

## Checks and releases

| Script | What it does |
|---|---|
| `full_checks.py` | The full check matrix (feature permutations, native X11, GPU, demos, docs). GitHub Actions runs it for every commit on main, in parallel parts; `--list` shows the steps, `-s SECTION` runs one section. See [docs/releasing.md](../docs/releasing.md). |
| `release.py` | Release automation used by the Full checks workflow: tags a green `Release Quasar X.Y.Z` commit and publishes its notes. |
| `changelog.py` | Checks the changelog, prepares a release section and prints release notes. |
| `check_budgets.py` | Checks example fixtures against their frame-time and memory budgets (`examples/*/budgets.json`). |
| `check_backend_features.py` | Checks that the render crates keep a consumer's GPU backend choice (`default-features = false` + one backend turns on only that wgpu backend). |
| `check_docs.py` | Checks the wiki's directory indexes and local links without building it. |
| `run_wiki.py` | Checks, builds, previews or sets up the wiki ([docs/wiki.md](../docs/wiki.md)). |

## Example verification

| Script | What it does |
|---|---|
| `verify_pong.py` | Exercises Pong's CLI recording, replay, pixels and malformed-input handling headlessly. |
| `verify_tilemap.py` | Checks tilemap CLI interoperability, deterministic replay and relocation. |
| `package_pong.py` | Builds an app-only Basalt v1 archive of Pong. |
| `x11_window_smoke.py` | Verifies native X11 window identity and opaque-region metadata. |
| `wayland_window_smoke.py` | Verifies Wayland application identity through KWin's scripting API. |

## Benchmarks

| Script | What it does |
|---|---|
| `benchmark_runs.py` | Runs any benchmark command repeatedly and collects `quasar-profile` artifacts; `test_benchmark_runs.py` tests it. |
| `benchmark_composition.py` | Alternates identical native cube/HUD workloads with wait and poll completion. |
| `benchmark_tilemap.py` | Compares indexed draw-list construction at a fixed visible area on growing maps. |
| `editor_relink.py` | Measures how long the editor takes to relink after a game change. |
| `ecs-bench/` | Standalone ECS benchmark crate ([docs/benchmarks/ecs.md](../docs/benchmarks/ecs.md)). |
