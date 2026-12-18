---
name: update-and-push
description: Bumps the Quasar workspace version (third/patch digit by default), writes the required changelog section, verifies the tree, commits and pushes it, waits for every GitHub workflow to succeed, then tags that commit as vX.Y.Z and publishes its release notes. Use when the user says "update and push", "ship it", "cut a release", "bump the version", "push and tag", or asks to publish the current state.
license: MIT
compatibility: Requires git, cargo, python3, and an authenticated GitHub CLI (gh).
metadata:
  author: Quasar
  version: "1.1"
---

# Update and push

Ship the current tree as a versioned Quasar release. Keep the steps in order:
bump → changelog → verify → push → CI green → tag. Tagging last means every
`vX.Y.Z` tag points at a commit whose workflows are known to pass.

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
- [ ] 4. run fmt + tests + clippy + verify scripts
- [ ] 5. Commit
- [ ] 6. Push branch
- [ ] 7. Wait for all workflows on the commit
- [ ] 8. Create and push vX.Y.Z tag
- [ ] 9. Publish the GitHub release with the changelog notes
- [ ] 10. Confirm no tag-triggered workflow runs
- [ ] 11. Report version, commit, tag, changelog section, and CI results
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
`notes` prints the release notes exactly as step 9 publishes them.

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

### 4. Verify

These local checks are the release gate; CI is only a light last-ditch catch.
Do not continue if a command you can run fails. On a shared desktop, run the
heavy ones under a memory limit (`systemd-run --user --scope -p MemoryMax=8G
-p MemorySwapMax=0 ...`).

```bash
cargo fmt --all -- --check
cargo test --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
python3 tools/verify_pong.py
python3 tools/verify_tilemap.py
python3 tools/full_checks.py --keep-going
```

`tools/full_checks.py` runs the feature matrix, optional-feature tests, native
X11, GPU, demo and documentation checks. Its GPU and window steps need a
Vulkan device, OpenGL and a display (Xvfb when installed); it reports steps it
skips. If a graphics environment is unavailable, say so; never claim they ran.
Fix failures, rerun the affected command, and include the fix in the release
commit. Check `git status` afterwards and leave ignored artifacts such as
`target/`, `dist/`, and `data/` out of the commit.

### 5. Commit

```bash
git add -A
git commit -m "Release Quasar X.Y.Z"
git show --stat --oneline HEAD
```

The commit must contain the version bump, `Cargo.lock`, the release
references and the changelog section.

Match the existing release style. Do not amend a commit that is already pushed
unless the user explicitly asks.

### 6. Push

```bash
git push origin HEAD
git rev-parse HEAD
```

Never force-push. Save the printed SHA for the remaining steps.

### 7. Wait for workflows on the commit

```bash
python3 .agents/skills/update-and-push/scripts/wait_for_checks.py
```

The script polls every workflow run for `HEAD` until all complete and exits
non-zero if any run fails or is cancelled. If a run fails:

```bash
gh run view <run-id> --log-failed
```

Fix the cause, commit, push, and repeat from step 4. Tag only when the current
tip commit is green. Treat `skipped` and `neutral` as acceptable; `cancelled`
and `failure` are not.

### 8. Tag the green commit

Existing Quasar tags are lightweight and look like `v0.2.1`:

```bash
git tag "vX.Y.Z"
git push origin "vX.Y.Z"
```

The tag must point at the commit that passed CI. Verify it:

```bash
git rev-parse HEAD
git ls-remote --tags origin "refs/tags/vX.Y.Z"
```

### 9. Publish the GitHub release

The release notes are the changelog section; `notes` refuses a missing,
empty or TODO section.

```bash
python3 tools/changelog.py notes X.Y.Z > /tmp/quasar-X.Y.Z-notes.md
gh release create "vX.Y.Z" --verify-tag --title "Quasar X.Y.Z" \
  --notes-file /tmp/quasar-X.Y.Z-notes.md --latest
gh release view "vX.Y.Z" --json tagName,isLatest
```

`--verify-tag` makes sure the release uses the tag from step 8 instead of
creating a new one. If the release cannot be created, report it; the tag and
the changelog in it still stand.

### 10. Confirm no tag-triggered workflow runs

CI runs on pushes to `main` and on pull requests, not on tags, so the tag
starts no workflow. If one does run for it (a workflow changed), wait for it:

```bash
python3 .agents/skills/update-and-push/scripts/wait_for_checks.py
```

If a tag-triggered run fails, report it and ask before deleting or moving the
tag. A published tag should be treated as immutable.

### 11. Report

Give the user:

- old → new version
- commit SHA and commit subject
- tag name and that it was pushed
- the changelog section (page and heading) and the GitHub release URL
- workflow names and final conclusions
- any checks that could not run locally and why

## Failure rules

- Never tag before the commit's workflows are green.
- Never release without a changelog section for the version; never paper over
  `tools/changelog.py check` failing.
- Never reuse, move, or force-push an existing tag.
- Never bump major/minor or invent a version without explicit permission.
- Never discard uncommitted user changes to get a clean release.
- If `gh` is unauthenticated or the remote is unreachable, stop and report
  instead of tagging locally and hoping CI passes later.
