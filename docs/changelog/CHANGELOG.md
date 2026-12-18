# Changelog

What changed in each Quasar release. A release cannot ship without its entry.

There is one changelog page per month. Each page has one section per release, newest first, headed with the
release version and date and linked to its tagged source and to the commits since the previous release, so any
release's code is one click away. Changes on `main` that are not released yet go at the top of the newest page
under "Unreleased".

How it works: the release commit (the `update-and-push` skill in `.agents/skills`) bumps the version and writes
its section in the same commit, so the tag `vX.Y.Z` holds its own changelog entry. `python3 tools/changelog.py
check` runs in CI and fails while the workspace version in `Cargo.toml` has no section, and a release is tagged
only after CI is green. `python3 tools/changelog.py notes X.Y.Z` prints a release's notes.

## Releases

- [All release changelogs](changelog/index.md)

- [December 2026](changelog/12.2026.md)
- [November 2026](changelog/11.2026.md)
- [October 2026](changelog/10.2026.md)
