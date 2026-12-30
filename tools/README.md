# Tools

Python scripts that check, measure and release Quasar. Run them from the
repository root. Some checks also require the system libraries, display or GPU
setup described in [Checks and releases](../docs/releasing.md); use the
[full-workspace Rust toolchain](../docs/getting-started.md#platforms-and-toolchains)
for workspace checks.

## Checks and releases

| Script | What it does |
|---|---|
| `full_checks.py` | The full check matrix (feature permutations, native X11, GPU, demos, docs). GitHub Actions runs it for every commit on main, in parallel parts; `--list` shows the steps, `-s SECTION` runs one section. See [docs/releasing.md](../docs/releasing.md). |
| `release.py` | Release automation used by the Full checks workflow: tags a green `Release Quasar X.Y.Z` commit and publishes its notes. |
| `changelog.py` | Checks the changelog, prepares a release section and prints release notes. |
| `check_budgets.py` | Checks example fixtures against their frame-time and memory budgets (`examples/*/budgets.json`). |
| `check_backend_features.py` | Checks that the render crates keep a consumer's GPU backend choice (`default-features = false` + one backend turns on only that wgpu backend). |
| `check_docs.py` | Checks the wiki's directory indexes and local links without building it. |
| `check_doc_samples.py` | Compiles every Rust sample in the wiki and the READMEs. |
| `run_wiki.py` | Checks, builds, previews or sets up the wiki ([docs/wiki.md](../docs/wiki.md)). |

## Windows on a real desktop

| Script | What it does |
|---|---|
| `x11_window_smoke.py` | Verifies native X11 window identity and opaque-region metadata. |
| `wayland_window_smoke.py` | Verifies Wayland application identity through KWin's scripting API. |

## Benchmarks

| Script | What it does |
|---|---|
| `editor_relink.py` | Measures how long the editor takes to relink after a game change. |
