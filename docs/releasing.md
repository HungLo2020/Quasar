# Checks and releases

Every push to `main` runs three GitHub Actions workflows:

| Workflow | File | What it runs | Time |
|---|---|---|---|
| Check | `.github/workflows/ci.yml` | fmt, changelog check, workspace clippy and tests, memory budgets on Linux; compile checks on Windows and macOS | about 12 minutes |
| Full checks | `.github/workflows/full-checks.yml` | every section of `tools/full_checks.py` in parallel jobs, then the release job | about 10 minutes (17 when its build caches are cold), release job included |
| Wiki Pages | `.github/workflows/wiki-pages.yml` | builds and publishes this wiki (only when `docs/` changes) | about 1 minute |

**Full checks is the release gate.** It runs the feature-permutation checks,
optional-feature tests, native X11 window tests under Xvfb, GPU tests and
demos on Mesa's software Vulkan (lavapipe) and GL (llvmpipe), the voxel and
engine benchmarks and frame/memory budgets, the editor's GUI and golden-image
tests, and the wiki build. It runs on every push, not just before releases,
so a broken step shows up on the commit that broke it.

## How the full checks are split

`tools/full_checks.py` lists the steps by section. The workflow runs 13 jobs
side by side, one per section or per shard of a large section:

| Job | Command |
|---|---|
| headless 1/2, 2/2 | `python3 tools/full_checks.py -s headless --shard K/2` |
| desktop 1/4 to 4/4 | `python3 tools/full_checks.py -s desktop --shard K/4` |
| retro-2d | `python3 tools/full_checks.py -s retro-2d` |
| gpu-composition 1/2, 2/2 | `python3 tools/full_checks.py -s gpu-composition --shard K/2` |
| voxel | `python3 tools/full_checks.py -s voxel` |
| engine 1/2, 2/2 | `python3 tools/full_checks.py -s engine --shard K/2` |
| audio-native and wiki | `python3 tools/full_checks.py -s audio-native -s wiki` |

`--shard K/N` runs steps K, K+N, K+2N and so on of each section, so a new
step lands in some job without editing the workflow. Each step builds what it
needs, so a shard runs on its own. Jobs cache their dependency builds
(`Swatinem/rust-cache`, one cache per job, saved from `main`), build without
debug info, and run with `--keep-going`, so one run reports every failing
step. To reproduce a failing job locally, run its command from the table.

Locally on a small disk, `--clean-below GB` runs `cargo clean` before a step
when less than that much disk is free (the jobs use `--clean-below 6`).

## Checking work before it is on main

`main` has to be ready for a release at any time, so work is checked on its
branch first:

1. Merge `main` into the branch and push it.
2. Start both workflows on it, under **Actions → Run workflow**, or:

   ```sh
   for w in ci.yml full-checks.yml; do
     gh api -X POST "repos/HungLo2020/Quasar/actions/workflows/$w/dispatches" -f ref=my-branch
   done
   ```

3. When Check and Full checks have both passed, push that commit to `main`. If
   `main` got other commits in between, merge them and check again.

Tests that need a graphics device are marked
`#[ignore = "requires a Vulkan-capable graphics device"]`: Check has none, and
Full checks runs them.

## Releasing

One person, or one of the project's agents, makes all releases, so that two
never get in each other's way. Everyone else hands over work that is checked.
Between a release commit and its tag nothing else is pushed to `main`.

A release is one commit on `main`, checked on a branch as above, so that only
the tag is left to do once it is on `main`:

1. Bump the workspace version and write its changelog section (the
   `update-and-push` skill in `.agents/skills` does both; see
   [the changelog](changelog/CHANGELOG.md)).
2. Commit with the subject `Release Quasar X.Y.Z`, check it on a branch, and
   push the same commit to `main`.
3. Full checks runs. Its **Plan** job sees a release commit whose `vX.Y.Z`
   tag does not exist yet. If Full checks passed on this very commit before,
   the check jobs are skipped; otherwise they run now. When they pass, the **Tag and
   publish** job waits for the commit's other workflows (Check, Wiki Pages)
   to pass, then creates the `vX.Y.Z` tag on that commit and the GitHub
   release page, with the changelog section (`python3 tools/changelog.py notes
   X.Y.Z`) as its notes, marked latest (unless a newer release is out already).
   Releases pushed close together may finish in any order.

Nobody pushes a tag by hand, and a tag only ever points at a commit whose
every workflow passed. If a check fails, fix it and push the fix with a
subject that again starts with `Release Quasar X.Y.Z` (for example
`Release Quasar X.Y.Z (retry: fix clippy)`): that commit is checked and
released instead. A commit with any other subject is checked but never
released. Release commits get their own concurrency group in the Check and Full
checks workflows, so a later push never cancels or replaces a release's runs.

To release by hand instead, open **Actions → Full checks → Run workflow**
on `main` and tick **release**: the chosen commit is checked and, if its
version's tag is missing, tagged and published. Ticking **dry_run** instead
runs the whole release path, waiting included, and prints the notes it would
publish without creating anything.

`tools/release.py` holds the release job's logic (`plan`, `wait`, `publish`,
`self-test`). Tags and release pages created by the workflow's token start
no further workflow runs.
