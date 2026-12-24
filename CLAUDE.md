# Working in Quasar

- Docs must always be up to date. Every change that adds, changes or removes
  behaviour updates the guide in `docs/`, the crate or example README and the
  top-level README in the same commit, and adds an entry under `## Unreleased`
  in the newest page of `docs/changelog/changelog/`. Rules for wiki pages:
  [docs/wiki.md](docs/wiki.md). Check with `python3 tools/run_wiki.py check`.
- Check work on its branch before it goes to `main` (Check and Full checks,
  started by hand), and push nothing between a release commit and its tag:
  [docs/releasing.md](docs/releasing.md).
- Never cut a release (version bump, tag, the `update-and-push` skill) unless
  the project owner has said to.
- Before building anything, also for an issue, go through the four questions in
  [docs/what-quasar-is.md](docs/what-quasar-is.md#what-belongs-in-it) and write
  the answers in the issue or commit. If it doesn't belong, don't build it here.
  That page has the goals of the project; new exceptions and removals of public
  features are the project owner's decision.
- A feature is written once, in a library that works without the ECS, and its
  component only calls it. Anything added to a library, also for one game's
  issue, reaches the component in the same release, or the commit says why not:
  [docs/architecture.md](docs/architecture.md#two-ways-to-use-a-feature-one-implementation).
- Stress-test voxel work with the existing `examples/voxel-blocks`
  (`budgets.json`, `tools/check_budgets.py`); don't add another block game.
- Every commit on `main` passes the Full checks workflow (the whole
  `tools/full_checks.py` matrix on GitHub Actions), on its branch or on `main`. A release commit
  (`Release Quasar X.Y.Z`) is tagged and published by that workflow, never by
  hand: [docs/releasing.md](docs/releasing.md).
