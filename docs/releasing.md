# Checks and releases

`main` must be ready for a release at any time, so work is checked on a branch
before it is pushed there. A release is a commit on `main` that GitHub Actions tags
and publishes once all of its checks have passed.

| Workflow | What it runs |
|---|---|
| Check (`ci.yml`) | Formatting, the changelog check, clippy and the workspace's tests on Linux, and compile checks on Windows and macOS. Pull requests also run the memory budgets |
| Full checks (`full-checks.yml`) | Every step of `tools/full_checks.py`, then the release job |
| Wiki Pages (`wiki-pages.yml`) | Builds and publishes this site when its sources change |

The entire workspace includes the asset cooker, whose declared minimum is
Rust 1.98. Both workflows use the stable toolchain. Platform compile checks
are not runtime tests; see [platforms and toolchains](getting-started.md#platforms-and-toolchains).

Check has no graphics device. Mark a test that needs one with
`#[ignore = "requires a Vulkan-capable graphics device"]`, and make sure that a step of
Full checks runs it.

## Checking a branch

1. Merge `main` into the branch and push it.
2. Start both workflows on it, under **Actions → Run workflow** or with:

    ```sh
    for w in ci.yml full-checks.yml; do
      gh api -X POST "repos/HungLo2020/Quasar/actions/workflows/$w/dispatches" -f ref=my-branch
    done
    ```

3. When both have passed, push that same commit to `main`. If `main` has moved on,
   merge it and check again.

With empty build caches, Check takes about 16 minutes and Full checks about 20. If you
push a newer commit and start the workflows again, cancel the older runs. They don't
stop by themselves.

A push to `main` doesn't repeat a workflow that already passed on the same commit. The
Plan job looks for a run from a push or one started by hand; pull request runs don't
count. Runs started by hand always check everything. So does the daily run of Full
checks on `main`, which also refreshes the build caches and never releases.

## Full checks

`tools/full_checks.py` has the steps in sections: feature combinations, tests in X11
windows, tests and examples on Mesa's software Vulkan and OpenGL, benchmarks and
budgets, and the docs. The steps in windows are about X11, and each says which X server
it had. They never run on Wayland, not even when you start them in a Wayland session.
For that, run `tools/wayland_window_smoke.py` on a KDE desktop. The workflow runs the
steps in these parallel jobs:

| Job | Command |
|---|---|
| headless, audio, 2D and wiki | `python3 tools/full_checks.py -s headless -s audio-native -s retro-2d -s wiki` |
| desktop 1/4 to 4/4 | `python3 tools/full_checks.py -s desktop --shard K/4` |
| gpu-composition | `python3 tools/full_checks.py -s gpu-composition` |
| voxel 1/3 to 3/3 | `python3 tools/full_checks.py -s voxel --shard K/3` |
| engine 1/5 to 5/5 | `python3 tools/full_checks.py -s engine --shard K/5` |
| budgets 1/4 to 4/4 | `python3 tools/full_checks.py -s budgets --shard K/4` |

To reproduce a failure, run the job's command. `--list` prints the steps, and
`--keep-going` continues after a failed one. On a small disk, `--clean-below 6` runs
`cargo clean` before a step when less than 6 GB are free.

When you add a step:

- Give it the number of minutes it takes on GitHub's machines. `--shard` uses them to
  make parts of equal length. Split a step that takes more than about six minutes.
- It has to build everything it needs, because each job starts on its own machine.
- `python3 tools/full_checks.py --self-test` fails if a step is in no job of the
  workflow, or in two. Check runs it.

An example with a `budgets.json` gets its own step automatically.

GitHub keeps 10 GB of caches for the repository, so jobs that build much the same share
one (`cache:` in the workflow). Only runs on `main` save them.

Budgets are measured on programs built as they ship, with link-time optimization. The
voxel examples' tests are built without it, because linking every test program that way
takes too long.

## Releasing

Only release when the project owner has said to. One person or agent makes all
releases, and everyone else hands over checked work.

1. Bump the workspace version and write its changelog section. The `update-and-push`
   skill in `.agents/skills` does both; see [Changelog](changelog/CHANGELOG.md).
2. Commit with the subject `Release Quasar X.Y.Z`.
3. [Check the commit on a branch](#checking-a-branch) and push it to `main`.
4. **Push nothing else to `main` until the tag is there.**

Full checks sees that the commit is a release whose tag doesn't exist yet. When its own
checks have passed, now or on the branch, its **Tag and publish** job waits for the
commit's other workflows. It then creates the tag `vX.Y.Z` and a GitHub release with
the changelog section as its notes, which `python3 tools/changelog.py notes X.Y.Z`
prints. This takes a few minutes if the commit was checked on a branch.

Never push a tag by hand and never move one: a tag means that every workflow passed on
that commit.

If GitHub itself fails while the job creates the release, for example with an HTTP 500,
run the failed job again. A tag that is already there, on the same commit, only gets its
release page.

If a check fails, push the fix as a new commit whose subject starts the same way, such
as `Release Quasar X.Y.Z (retry: fix clippy)`. That commit is then checked and released
instead. A commit with any other subject is checked but not released.

You can also start a release under **Actions → Full checks → Run workflow** on `main`
with **release** ticked. That checks the newest commit and publishes its version if the
tag is missing. With **dry_run** it goes through all the steps and prints the notes,
but creates nothing.

`tools/release.py` contains the logic of the Plan and release jobs. Tags and releases
that the workflow creates don't start other workflows.
