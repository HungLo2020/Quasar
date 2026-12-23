---
name: update-and-push
description: Bumps the Quasar workspace version (third/patch digit by default), writes the required changelog section, commits it as "Release Quasar X.Y.Z" and pushes it, then waits while GitHub Actions runs the full check matrix and, when everything is green, tags that commit as vX.Y.Z and publishes its release notes. Use when the user says "update and push", "ship it", "cut a release", "bump the version", "push and tag", or asks to publish the current state.
license: MIT
compatibility: Requires git, cargo, python3, and an authenticated GitHub CLI (gh).
metadata:
  author: Quasar
  version: "2.0"
---

# Update and push

Ship the current tree as a versioned Quasar release. Keep the steps in order:
bump → changelog → push → full checks green → tag. You never push the tag:
the Full checks workflow tags and publishes the release commit itself once
every job on it has passed (docs/releasing.md), so every `vX.Y.Z` tag points
at a commit whose workflows are known to pass.

**Every release needs a changelog (required).** The release commit holds the
version bump and that version's section in `docs/changelog`, so the tag
contains its own changelog. CI runs `python3 tools/changelog.py check`, which
fails while the workspace version has no section, so a release without its
changelog never goes green and is never tagged. Format and layout:
[docs/changelog/CHANGELOG.md](../../../docs/changelog/CHANGELOG.md).

## Before you start

Work from the repository root. If the user asks for only part of the workflow
(for example "bump and commit but don't push"), stop at that step.

Version rules:

- Bump the **third** number by default: `0.2.1` → `0.2.2`.
- Bump major or minor only when the user explicitly asks for it.
- If the user names an exact version, use it exactly.
- All crates inherit `[workspace.package].version` from the root `Cargo.toml`.
  Do not edit individual crate manifests.

## Checklist

Copy this checklist into your response and tick items off:

```text
- [ ] 1. Inspect repository and version
- [ ] 2. Bump root workspace version
- [ ] 3. Write the changelog section
- [ ] 3b. Refresh Cargo.lock
- [ ] 4. Quick local checks (fmt, changelog)
- [ ] 5. Commit as "Release Quasar X.Y.Z"
- [ ] 6. Push main
- [ ] 7. Wait for every workflow; Full checks tags and publishes
- [ ] 8. Confirm the tag and release page
- [ ] 9. Report version, commit, tag, release URL, and CI results
```

### 1. Inspect

```bash
git status --short --branch
git remote -v
git fetch --tags origin
git tag --list --sort=-v:refname | head -20
```

- If the working tree has unrelated changes, ask whether to include them.
  Never stash, discard, reset, or rewrite the user's work.
- If the branch is behind `origin`, run `git pull --ff-only` before editing.
- If the target tag already exists, stop and ask rather than moving or reusing it.
- Confirm the branch is the one to release (normally `main`).

### 2. Bump the version

Use the bundled script so the patch bump is deterministic:

```bash
python3 .agents/skills/update-and-push/scripts/bump_version.py
```

For an explicit major/minor bump, pass `major` or `minor`. For an exact version,
pass `--version X.Y.Z`. The script updates the `version` field under
`[workspace.package]` and the checked-in release references (root README, render
crate READMEs, and the Pong runtime note), then runs
`python3 tools/changelog.py prepare X.Y.Z` to start the release's changelog
section (step 3).

### 3. Write the changelog section

`prepare` turns `## Unreleased` at the top of the newest month page
(`docs/changelog/changelog/<M>.<YYYY>.md`) into `## X.Y.Z (YYYY-MM-DD)` with
links to the tagged source and to the changes since the previous release.
A new month gets a new page and a line in `docs/changelog/CHANGELOG.md` and
`docs/changelog/changelog/index.md`. With nothing under Unreleased it leaves a
`- TODO` line.

Replace the TODO (or complete the Unreleased items) with a short list of what
changed since the previous release, written for developers who use Quasar:
new crates and APIs, behaviour changes, breaking changes (say what to change),
fixes, and closed issues by number. Build it from

```bash
git log --oneline vPREVIOUS..HEAD
```

and the issues closed since the previous tag. One `- ` line per change,
grouped by area, no commit hashes. Then check it:

```bash
python3 tools/changelog.py check --tags
python3 tools/changelog.py notes X.Y.Z
```

`check` must pass (no TODO, at least one change, pages and indexes in order);
`notes` prints the release notes exactly as the release job publishes them.

### 3b. Refresh Cargo.lock

Path packages record their versions in `Cargo.lock`, so update it before using
`--locked`:

```bash
cargo check --workspace --all-targets
git diff -- Cargo.lock
```

The lock diff should contain only the workspace package versions (`pong`,
`tilequest`, `quasar-*`, `vulkanic-gal`). If dependencies changed unexpectedly,
stop and investigate instead of hand-editing the lockfile.

### 4. Quick local checks

The release gate is the **Full checks** workflow on GitHub Actions
(`.github/workflows/full-checks.yml`): every section of `tools/full_checks.py`
(feature matrix, optional-feature tests, native X11, GPU on Mesa's software
Vulkan and GL, demos, benchmarks and budgets, docs) in parallel cached jobs, on
every commit once. Do not run `tools/full_checks.py` locally for a release;
run only the quick checks that catch a bad release commit before it is pushed:

```bash
cargo fmt --all -- --check
python3 tools/changelog.py check --tags
python3 tools/release.py self-test
```

(`cargo check` already ran in step 3b.) To reproduce a CI failure locally, run
the failing job's command, for example
`python3 tools/full_checks.py -s desktop --shard 2/4 --keep-going`.
Check `git status` afterwards and leave ignored artifacts such as `target/`,
`dist/`, and `data/` out of the commit.

### 5. Commit

```bash
git add -A
git commit -m "Release Quasar X.Y.Z"
git show --stat --oneline HEAD
```

The subject must start with exactly `Release Quasar X.Y.Z`: that is what tells
the Full checks workflow to tag and publish this commit. The commit must
contain the version bump, `Cargo.lock`, the release references and the
changelog section. Do not amend a commit that is already pushed unless the
user explicitly asks.

### 6. Check on a branch, then push

Push the commit to a branch and start both workflows there:

```bash
git push origin HEAD:BRANCH
for w in ci.yml full-checks.yml; do
  gh api -X POST "repos/HungLo2020/Quasar/actions/workflows/$w/dispatches" -f ref=BRANCH
done
```

When both have passed on it, push the same commit to `main` (if `main` moved,
merge it and check again). Both workflows see that the commit passed, and
it is tagged within a few minutes. Push nothing else to `main` until the tag is there.

```bash
git push origin HEAD:main
git rev-parse HEAD
```

Never force-push. Save the printed SHA for the remaining steps. Do not push a
tag: the workflow creates it.

### 7. Wait for every workflow, including the release job

```bash
python3 .agents/skills/update-and-push/scripts/wait_for_checks.py
```

The script polls every workflow run for `HEAD` (through `gh api`) until all
complete and exits non-zero if any run fails or is cancelled. Full checks
takes about 10 minutes (17 with cold build caches), plus a minute for the release job; its last job, **Tag and publish vX.Y.Z**, waits for
the commit's other workflows (Check, Wiki Pages), then creates the `vX.Y.Z`
tag on this exact commit and the GitHub release page with the changelog
section as its notes. It runs only when the subject starts with `Release
Quasar X.Y.Z` and the tag does not exist yet, so a tag always points at a
commit whose every workflow passed.

If a run fails, read its failed job's log:

```bash
gh api "repos/HungLo2020/Quasar/actions/runs/RUN_ID/jobs?per_page=100" \
  --jq '.jobs[] | select(.conclusion=="failure") | [.id,.name] | @tsv'
gh api "repos/HungLo2020/Quasar/actions/jobs/JOB_ID/logs" | tail -200
```

Fix the cause and push the fix as a new commit whose subject again starts with
the release subject, for example `Release Quasar X.Y.Z (retry: fix clippy on
1.101)`, then repeat this step. A commit with any other subject is checked but
never released. A release run that was cancelled can be re-run with
`gh api -X POST repos/HungLo2020/Quasar/actions/runs/RUN_ID/rerun`.

### 8. Confirm the tag and release page

```bash
git fetch --tags origin
git rev-parse "vX.Y.Z^{commit}"     # must be the SHA from step 6 (or the retry)
gh api repos/HungLo2020/Quasar/releases/tags/vX.Y.Z --jq '.html_url'
```

The tag is lightweight, like every earlier Quasar tag. Tags and releases made
by the workflow's token start no further workflow runs.

If the workflow cannot publish (for example the repository's Actions token is
limited to read access), the release job fails and says why; report it rather
than tagging by hand, unless the user asks for the manual fallback
(`git tag vX.Y.Z SHA && git push origin vX.Y.Z`, then
`gh release create vX.Y.Z --verify-tag --title "Quasar X.Y.Z" --notes-file
<(python3 tools/changelog.py notes X.Y.Z) --latest`). Running Full checks by
hand from the Actions tab with "release" ticked publishes the workspace
version from the chosen commit of main when its tag is missing.

### 9. Report

Give the user:

- old → new version
- commit SHA and commit subject
- tag name and the GitHub release URL
- the changelog section (page and heading)
- workflow names, final conclusions and how long Full checks took

## Failure rules

- Never tag before the commit's workflows are green; let the workflow tag.
- Never release without a changelog section for the version; never paper over
  `tools/changelog.py check` failing.
- Never reuse, move, or force-push an existing tag.
- Never bump major/minor or invent a version without explicit permission.
- Never discard uncommitted user changes to get a clean release.
- If `gh` is unauthenticated or the remote is unreachable, stop and report
  instead of tagging locally and hoping CI passes later.
