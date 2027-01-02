#!/usr/bin/env python3
"""Release automation for the Full checks workflow (.github/workflows/full-checks.yml).

A release is a commit on main whose subject starts with "Release Quasar X.Y.Z",
where X.Y.Z is the workspace version and the tag vX.Y.Z does not exist yet.
When every full-check job passes on such a commit, the workflow's release job
waits for the commit's other workflows, then creates the tag and the GitHub
release page from the version's changelog section. docs/releasing.md has the
whole flow.

    python3 tools/release.py plan                 # version, and whether HEAD is a release to publish
    python3 tools/release.py checked --workflow ci.yml   # whether that workflow passed on HEAD before
    python3 tools/release.py wait --sha SHA       # every other workflow run on SHA passed
    python3 tools/release.py publish --version X.Y.Z --sha SHA
    python3 tools/release.py self-test

`plan` writes `version=`, `release=` and `checked=` to $GITHUB_OUTPUT when it
is set, and `checked` writes `checked=`. `plan`, `checked`, `wait` and `publish` call the GitHub API through `gh` (GH_TOKEN).
"""
from __future__ import annotations

import argparse
import json
import os
import re
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REPO = os.environ.get("GITHUB_REPOSITORY", "HungLo2020/Quasar")
ACCEPTABLE = {"success", "skipped", "neutral"}
SECTION_RE = re.compile(r"(?ms)^\[workspace\.package\]\s*$(.*?)(?=^\[|\Z)")
VERSION_LINE_RE = re.compile(r'(?m)^version\s*=\s*"(\d+\.\d+\.\d+)"')


def workspace_version(cargo_toml: str) -> str:
    section = SECTION_RE.search(cargo_toml)
    found = VERSION_LINE_RE.search(section.group(1)) if section else None
    if not found:
        raise SystemExit("error: no version under [workspace.package] in Cargo.toml")
    return found.group(1)


def is_release_subject(subject: str, version: str) -> bool:
    """`Release Quasar X.Y.Z`, optionally followed by more words (a retry)."""
    prefix = f"Release Quasar {version}"
    rest = subject[len(prefix):]
    return subject.startswith(prefix) and (rest == "" or not (rest[0].isdigit() or rest[0] == "."))


def git(*arguments: str) -> str:
    return subprocess.check_output(["git", *arguments], cwd=ROOT, text=True).strip()


def tag_exists(tag: str) -> bool:
    """The tag is in this clone or on origin (a shallow clone may lack tags)."""
    local = subprocess.run(
        ["git", "rev-parse", "-q", "--verify", f"refs/tags/{tag}"],
        cwd=ROOT,
        capture_output=True,
    )
    return local.returncode == 0 or bool(git("ls-remote", "--tags", "origin", f"refs/tags/{tag}"))


def gh_api(path: str) -> dict | None:
    """GET a GitHub API path; None on 404."""
    result = subprocess.run(["gh", "api", path], capture_output=True, text=True)
    if result.returncode != 0:
        if "Not Found" in result.stderr or "HTTP 404" in result.stderr:
            return None
        raise SystemExit(f"error: gh api {path} failed: {result.stderr.strip()}")
    return json.loads(result.stdout)


def remote_tag_sha(tag: str) -> str | None:
    ref = gh_api(f"repos/{REPO}/git/ref/tags/{tag}")
    return ref["object"]["sha"] if ref else None


def latest_runs(runs: list[dict]) -> list[dict]:
    """The newest run of each workflow: an earlier one that failed or was
    cancelled on the same commit says nothing any more."""
    newest: dict[str, dict] = {}
    for run in runs:
        name = run["name"]
        if name not in newest or run["id"] > newest[name]["id"]:
            newest[name] = run
    return list(newest.values())


def passed_before(runs: list[dict], own_run: str, workflow: str = "full-checks.yml") -> bool:
    """Whether `workflow` already passed on the very same commit, on the
    branch it was checked on. Runs that a pull request started don't count:
    its author decides what they do."""
    return any(
        run["path"].split("@")[0] == f".github/workflows/{workflow}"
        and run["event"] in ("push", "workflow_dispatch")
        and run["conclusion"] == "success"
        and str(run["id"]) != own_run
        for run in runs
    )


def checked_before(workflow: str) -> bool:
    """Whether this run was started by a push of a commit that `workflow`
    passed on before. Any other run was asked for, so it checks."""
    if os.environ.get("GITHUB_EVENT_NAME") != "push":
        return False
    data = gh_api(f"repos/{REPO}/actions/runs?head_sha={git('rev-parse', 'HEAD')}&per_page=100") or {}
    return passed_before(data.get("workflow_runs", []), os.environ.get("GITHUB_RUN_ID", ""), workflow)


def write_outputs(**outputs: str) -> None:
    """Hands values to the workflow's later jobs."""
    path = os.environ.get("GITHUB_OUTPUT")
    if path:
        with open(path, "a", encoding="utf-8") as handle:
            handle.writelines(f"{name}={value}\n" for name, value in outputs.items())


def checked(args: argparse.Namespace) -> int:
    before = str(checked_before(args.workflow)).lower()
    print(f"{args.workflow} passed on this commit before: {before}")
    write_outputs(checked=before)
    return 0


def plan(_: argparse.Namespace) -> int:
    version = workspace_version((ROOT / "Cargo.toml").read_text())
    tag = f"v{version}"
    subject = git("log", "-1", "--format=%s")
    forced = os.environ.get("FORCE_RELEASE") == "true"
    dry_run = os.environ.get("DRY_RUN") == "true"
    on_main = os.environ.get("GITHUB_REF", "refs/heads/main") == "refs/heads/main"
    if dry_run:
        release, why = True, "dry run: the release job runs but creates nothing"
    elif tag_exists(tag):
        release, why = False, f"{tag} already exists"
    elif os.environ.get("GITHUB_EVENT_NAME") == "schedule":
        release, why = False, "the daily run never releases"
    elif not on_main:
        release, why = False, "not on main"
    elif forced:
        release, why = True, "requested by hand"
    elif is_release_subject(subject, version):
        release, why = True, f"release commit: {subject!r}"
    else:
        release, why = False, f"not a release commit ({subject!r})"
    before = str(checked_before("full-checks.yml")).lower()
    print(f"version {version}; release: {str(release).lower()} ({why}); checked before: {before}")
    write_outputs(version=version, release=str(release).lower(), checked=before)
    return 0


def wait(args: argparse.Namespace) -> int:
    own_workflow = os.environ.get("GITHUB_WORKFLOW", "Full checks")
    started = time.monotonic()
    complete_since = None
    while True:
        data = gh_api(f"repos/{REPO}/actions/runs?head_sha={args.sha}&per_page=100") or {}
        runs = [
            run
            for run in data.get("workflow_runs", [])
            if str(run["id"]) != str(args.exclude_run) and run["name"] != own_workflow
        ]
        runs = latest_runs(runs)
        pending = [run for run in runs if run["status"] != "completed"]
        if pending:
            complete_since = None
            names = ", ".join(sorted({run["name"] for run in pending}))
            print(f"waiting for {len(pending)} run(s): {names}", flush=True)
        else:
            complete_since = complete_since or time.monotonic()
            if time.monotonic() - complete_since >= args.settle:
                break
        if time.monotonic() - started > args.timeout:
            print(f"error: timed out after {args.timeout}s", file=sys.stderr)
            return 2
        time.sleep(args.interval)
    failed = [run for run in runs if (run.get("conclusion") or "") not in ACCEPTABLE]
    for run in runs:
        print(f"{run['name']}: {run['conclusion']} ({run['html_url']})")
    if failed:
        print(f"error: {len(failed)} other workflow run(s) did not pass; not releasing", file=sys.stderr)
        return 1
    print(f"all {len(runs)} other workflow run(s) on {args.sha} passed")
    return 0


def is_newest(version: str, latest: str | None) -> bool:
    """Whether `version` should be the release marked latest. An older one can
    finish its checks after a newer one."""
    def number(text: str) -> tuple[int, ...]:
        return tuple(int(part) for part in text.removeprefix("v").split("."))

    return latest is None or number(version) > number(latest)


def publish(args: argparse.Namespace) -> int:
    tag = f"v{args.version}"
    existing = remote_tag_sha(tag)
    if args.dry_run:
        notes = subprocess.check_output(
            [sys.executable, "tools/changelog.py", "notes", args.version], cwd=ROOT, text=True
        )
        state = f"exists at {existing}" if existing else "does not exist yet"
        print(f"dry run: {tag} {state}; would release {args.sha} with these notes:\n{notes}")
        return 0
    if existing and existing != args.sha:
        print(f"error: {tag} already exists at {existing}; tags are never moved", file=sys.stderr)
        return 1
    if existing and gh_api(f"repos/{REPO}/releases/tags/{tag}"):
        print(f"{tag} is already published")
        return 0
    # GitHub sometimes makes the tag and then fails: the page is made now.
    subprocess.run([sys.executable, "tools/changelog.py", "check", "--tags"], cwd=ROOT, check=True)
    notes = subprocess.check_output(
        [sys.executable, "tools/changelog.py", "notes", args.version], cwd=ROOT, text=True
    )
    with tempfile.NamedTemporaryFile("w", suffix=".md", delete=False) as handle:
        handle.write(notes)
    latest = (gh_api(f"repos/{REPO}/releases/latest") or {}).get("tag_name")
    subprocess.run(
        [
            "gh", "release", "create", tag,
            "--repo", REPO,
            "--target", args.sha,
            "--title", f"Quasar {args.version}",
            "--notes-file", handle.name,
            f"--latest={str(is_newest(args.version, latest)).lower()}",
        ],
        check=True,
    )
    tagged = remote_tag_sha(tag)
    if tagged != args.sha:
        print(f"error: {tag} points at {tagged}, expected {args.sha}", file=sys.stderr)
        return 1
    print(f"published {tag} at {args.sha}: https://github.com/{REPO}/releases/tag/{tag}")
    return 0


def self_test(_: argparse.Namespace) -> int:
    toml = '[package]\nversion = "9.9.9"\n[workspace.package]\nedition = "2024"\nversion = "0.2.34"\n[x]\n'
    assert workspace_version(toml) == "0.2.34"
    assert is_release_subject("Release Quasar 0.2.34", "0.2.34")
    assert is_release_subject("Release Quasar 0.2.34 (retry: fix clippy)", "0.2.34")
    assert not is_release_subject("Release Quasar 0.2.345", "0.2.34")
    assert not is_release_subject("Release Quasar 0.2.3", "0.2.34")
    assert not is_release_subject("Release Quasar 0.2.34.1", "0.2.34")
    assert not is_release_subject("Fix Release Quasar 0.2.34", "0.2.34")
    assert is_newest("0.2.34", None)
    assert is_newest("0.2.100", "v0.2.99")
    assert not is_newest("0.2.46", "v0.2.47")
    old, new = ({"id": i, "name": "Check", "conclusion": c} for i, c in ((1, "cancelled"), (2, "success")))
    assert latest_runs([new, old]) == latest_runs([old, new]) == [new]
    run = {
        "id": 7,
        "path": ".github/workflows/full-checks.yml",
        "event": "workflow_dispatch",
        "conclusion": "success",
    }
    assert passed_before([run], "8")
    assert not passed_before([run], "7")
    for other in ({"event": "pull_request"}, {"conclusion": "failure"}, {"path": ".github/workflows/ci.yml"}):
        assert not passed_before([run | other], "8")
    assert not passed_before([run], "8", "ci.yml")
    assert passed_before([run | {"path": ".github/workflows/ci.yml@refs/heads/x"}], "8", "ci.yml")
    print("release.py self-test passed")
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    sub = parser.add_subparsers(dest="command", required=True)
    sub.add_parser("plan").set_defaults(func=plan)
    c = sub.add_parser("checked")
    c.add_argument("--workflow", required=True, help="file name of the workflow, such as ci.yml")
    c.set_defaults(func=checked)
    w = sub.add_parser("wait")
    w.add_argument("--sha", required=True)
    w.add_argument("--exclude-run", default="")
    w.add_argument("--timeout", type=int, default=3600)
    w.add_argument("--interval", type=int, default=20)
    w.add_argument("--settle", type=int, default=30, help="seconds all runs must stay complete")
    w.set_defaults(func=wait)
    p = sub.add_parser("publish")
    p.add_argument("--version", required=True)
    p.add_argument("--sha", required=True)
    p.add_argument("--dry-run", action="store_true", help="check and print, create nothing")
    p.set_defaults(func=publish)
    sub.add_parser("self-test").set_defaults(func=self_test)
    args = parser.parse_args()
    return args.func(args)


if __name__ == "__main__":
    sys.exit(main())
