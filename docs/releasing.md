# Checks and releases

Three GitHub Actions workflows check every commit on `main`:

| Workflow | File | What it runs | Time |
|---|---|---|---|
| Check | `.github/workflows/ci.yml` | fmt, changelog check, workspace clippy and tests on Linux; compile checks on Windows and macOS; memory budgets on pull requests (Full checks has them otherwise) | 16 minutes with empty build caches |
| Full checks | `.github/workflows/full-checks.yml` | every section of `tools/full_checks.py` in parallel jobs, then the release job | 20 minutes with empty build caches, less with full ones |
| Wiki Pages | `.github/workflows/wiki-pages.yml` | builds and publishes this wiki (only when `docs/` changes) | about 1 minute |

**Full checks is the release gate.** It runs the feature-permutation checks,
optional-feature tests, native X11 window tests under Xvfb, GPU tests and
examples on Mesa's software Vulkan (lavapipe) and GL (llvmpipe), the voxel and
engine benchmarks and frame/memory budgets, the editor's GUI and golden-image
tests, and the wiki build. Every commit gets it, not just releases, so a
broken step shows up on the commit that broke it.

A commit that passed Check or Full checks on its branch is not checked by that
workflow again when it is pushed to `main`: the **Plan** job finds the earlier
run on the very same commit and the rest is skipped. A pull request's runs
don't count for this. Runs started by hand always check everything, and so does
the daily run of Full checks on `main`, which also refreshes the build caches
and never releases. So a release that was checked on its branch is out a few
minutes after it is pushed to `main`.

## How the full checks are split

`tools/full_checks.py` lists the steps by section. The workflow runs 18 jobs
side by side, one for each part of a large section and one for the small ones:

| Job | Command |
|---|---|
| headless, audio, 2D and wiki | `python3 tools/full_checks.py -s headless -s audio-native -s retro-2d -s wiki` |
| desktop 1/4 to 4/4 | `python3 tools/full_checks.py -s desktop --shard K/4` |
| gpu-composition | `python3 tools/full_checks.py -s gpu-composition` |
| voxel 1/3 to 3/3 | `python3 tools/full_checks.py -s voxel --shard K/3` |
| engine 1/5 to 5/5 | `python3 tools/full_checks.py -s engine --shard K/5` |
| budgets 1/4 to 4/4 | `python3 tools/full_checks.py -s budgets --shard K/4` |

`--shard K/N` runs part K of N equally long parts. Each step says about how many
minutes it takes on GitHub's machines (`minutes`), so give a new long step its
number, and split a step that takes more than about six minutes. A new example
with a `budgets.json` gets a step by itself. `python3 tools/full_checks.py
--self-test`, which Check runs, fails if the workflow's jobs leave out a step or
run one twice.

Each step builds what it needs, so a part runs on its own. Jobs cache their
dependency builds (`Swatinem/rust-cache`, saved from `main` only), build without
debug info, and run with `--keep-going`, so one run reports every failing step.
GitHub keeps 10 GB of caches for the repository, so jobs that build much the
same share one. Ubuntu packages are kept there too
(`.github/actions/packages`), because their servers can be very slow. To reproduce a failing job locally, run its command from the
table.

Programs that ship are measured as they ship, with link-time optimisation. The
voxel examples' own tests are optimised but built without it, because it is done
again for every test program and took 16 to 26 minutes.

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

   A newer commit's runs don't stop those of an older one. Cancel the older
   runs under **Actions** if nobody needs them, since they take up machines.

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
   the check jobs are skipped; otherwise they run now. When they have passed, the
   **Tag and publish** job waits for the commit's other workflows (Check, Wiki Pages)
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

`tools/release.py` holds the logic of the Plan and release jobs (`plan`, `checked`, `wait`,
`publish`, `self-test`). Tags and release pages created by the workflow's token start
no further workflow runs.
