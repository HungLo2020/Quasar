#!/usr/bin/env python3
"""Quasar's release changelog: check it, prepare a release section, print release notes.

Every release needs a changelog section; a release without one is refused.

    python3 tools/changelog.py check              # layout + the workspace version has its section (CI)
    python3 tools/changelog.py check --tags       # also: every vX.Y.Z git tag has a section
    python3 tools/changelog.py prepare X.Y.Z      # turn "## Unreleased" into "## X.Y.Z (today)" with links
    python3 tools/changelog.py notes X.Y.Z        # release notes from the section, or exit 1
    python3 tools/changelog.py self-test

Layout (docs/changelog/CHANGELOG.md describes it for readers): one page per month,
docs/changelog/changelog/<M>.<YYYY>.md, listed newest first in docs/changelog/CHANGELOG.md
and docs/changelog/changelog/index.md. Inside a page, one "## X.Y.Z (YYYY-MM-DD)" section per
release, newest first, with a link to the tagged source and at least one "- " change line.
Changes on main that are not released yet sit at the top of the newest page under
"## Unreleased"; `prepare` renames that heading to the release.

The release commit (the update-and-push skill) holds the version bump and its section, so the
tag vX.Y.Z contains its own changelog. CI runs `check`, which fails while the workspace
version in Cargo.toml has no section, and the Full checks workflow tags only a release commit whose
every workflow is green, publishing `notes` as its release page (tools/release.py, docs/releasing.md).
"""
from __future__ import annotations

import argparse
import datetime as dt
import re
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REPO = "HungLo2020/Quasar"
CHANGELOG_DIR = Path("docs/changelog")
PAGES_DIR = CHANGELOG_DIR / "changelog"
MONTHS = ("January February March April May June July August September October November December").split()

PAGE_NAME_RE = re.compile(r"^(1[0-2]|[1-9])\.(\d{4})\.md$")
VERSION_RE = re.compile(r"^(\d+)\.(\d+)\.(\d+)$")
RELEASE_HEAD_RE = re.compile(r"^## (\d+\.\d+\.\d+) \((\d{4}-\d{2}-\d{2})\)\s*$")
UNRELEASED = "## Unreleased"
SECTION_INTRO = "Each release this month has its own section, newest first. A release's tag holds the exact source it was built from."


class ChangelogError(Exception):
    pass


def vkey(version: str) -> tuple[int, int, int]:
    m = VERSION_RE.match(version)
    if not m:
        raise ChangelogError(f"{version!r} is not an X.Y.Z version")
    return int(m[1]), int(m[2]), int(m[3])


def workspace_version(root: Path) -> str:
    text = (root / "Cargo.toml").read_text(encoding="utf-8")
    section = re.search(r"(?ms)^\[workspace\.package\]\s*$(.*?)(?=^\[|\Z)", text)
    version = section and re.search(r'(?m)^version\s*=\s*"([^"]+)"', section.group(1))
    if not version:
        raise ChangelogError("Cargo.toml has no [workspace.package] version")
    return version.group(1)


def page_month(name: str) -> tuple[int, int]:
    m = PAGE_NAME_RE.match(name)
    if not m:
        raise ChangelogError(f"{PAGES_DIR / name}: page names are <M>.<YYYY>.md")
    return int(m[2]), int(m[1])


def pages(root: Path) -> list[Path]:
    """Month pages, newest first."""
    found = [p for p in (root / PAGES_DIR).glob("*.md") if p.name != "index.md"]
    return sorted(found, key=lambda p: page_month(p.name), reverse=True)


def sections(page: Path) -> list[tuple[str, list[str]]]:
    """(heading, body lines) for each "## " section of a page, in file order."""
    out: list[tuple[str, list[str]]] = []
    for line in page.read_text(encoding="utf-8").splitlines():
        if line.startswith("## "):
            out.append((line.rstrip(), []))
        elif out:
            out[-1][1].append(line)
    return out


def source_link(version: str) -> str:
    return f"[Source at this release](https://github.com/{REPO}/tree/v{version})"


def compare_link(previous: str, version: str) -> str:
    return f"[Changes since {previous}](https://github.com/{REPO}/compare/v{previous}...v{version})"


def find_section(root: Path, version: str) -> tuple[Path, str, list[str]]:
    for page in pages(root):
        for head, body in sections(page):
            m = RELEASE_HEAD_RE.match(head)
            if m and m[1] == version:
                return page, m[2], body
    raise ChangelogError(
        f"no \"## {version} (YYYY-MM-DD)\" section in {PAGES_DIR}/; write the changelog before releasing "
        "(`python3 tools/changelog.py prepare " + version + "`, see the update-and-push skill)"
    )


def check(root: Path, tags: list[str] | None = None) -> list[str]:
    """Problems with the changelog; empty when it is good."""
    problems: list[str] = []
    try:
        all_pages = pages(root)
    except ChangelogError as e:
        return [str(e)]
    if not all_pages:
        return [f"{PAGES_DIR}/ has no month pages"]

    for index in (CHANGELOG_DIR / "CHANGELOG.md", PAGES_DIR / "index.md"):
        path = root / index
        if not path.is_file():
            problems.append(f"{index} is missing")
            continue
        listed = re.findall(r"\]\((?:changelog/)?((?:1[0-2]|[1-9])\.\d{4}\.md)\)", path.read_text(encoding="utf-8"))
        want = [p.name for p in all_pages]
        if listed != want:
            problems.append(f"{index} must list every month page newest first: {want} (lists {listed})")

    seen: dict[str, Path] = {}
    order: list[str] = []
    for n, page in enumerate(all_pages):
        rel = page.relative_to(root)
        year, month = page_month(page.name)
        text = page.read_text(encoding="utf-8")
        if not text.startswith(f"# {MONTHS[month - 1]} {year}\n"):
            problems.append(f"{rel}: first line must be \"# {MONTHS[month - 1]} {year}\"")
        for i, (head, body) in enumerate(sections(page)):
            if head == UNRELEASED:
                if n != 0 or i != 0:
                    problems.append(f"{rel}: \"## Unreleased\" belongs only at the top of the newest page")
                continue
            m = RELEASE_HEAD_RE.match(head)
            if not m:
                problems.append(f"{rel}: heading {head!r} is neither \"## Unreleased\" nor \"## X.Y.Z (YYYY-MM-DD)\"")
                continue
            version, date = m[1], m[2]
            try:
                day = dt.date.fromisoformat(date)
            except ValueError:
                problems.append(f"{rel}: {version} has an invalid date {date}")
                continue
            if (day.year, day.month) != (year, month):
                problems.append(f"{rel}: {version} ({date}) belongs on page {day.month}.{day.year}.md")
            if version in seen:
                problems.append(f"{rel}: {version} also has a section in {seen[version].relative_to(root)}")
            seen[version] = page
            order.append(version)
            if source_link(version) not in "\n".join(body):
                problems.append(f"{rel}: {version} lacks the link {source_link(version)}")
            if not any(line.startswith("- ") for line in body):
                problems.append(f"{rel}: {version} lists no changes (no \"- \" lines)")
            if any("TODO" in line for line in body):
                problems.append(f"{rel}: {version} still has a TODO line")

    for newer, older in zip(order, order[1:]):
        if vkey(newer) <= vkey(older):
            problems.append(f"sections must be newest first: {newer} comes before {older}")

    try:
        version = workspace_version(root)
        if version not in seen:
            problems.append(
                f"the workspace version {version} has no \"## {version} (YYYY-MM-DD)\" section: every release needs "
                f"its changelog (`python3 tools/changelog.py prepare {version}`, then list the changes)"
            )
    except ChangelogError as e:
        problems.append(str(e))

    for tag in tags or []:
        # A release checked for longer than the next one is published after it,
        # from a commit that does not know the newer version yet.
        if tag[1:] not in seen and vkey(tag[1:]) <= vkey(workspace_version(root)):
            problems.append(f"tag {tag} has no changelog section")
    return problems


def git_tags(root: Path) -> list[str]:
    out = subprocess.run(["git", "tag", "--list", "v*"], cwd=root, capture_output=True, text=True, check=True).stdout
    return [t for t in out.split() if VERSION_RE.match(t[1:])]


def prepare(root: Path, version: str, today: dt.date) -> Path:
    """Rename "## Unreleased" to the release (creating the month page when needed) and add its links.

    The change list itself is written by hand: `notes` and `check` refuse a section without "- " lines.
    """
    vkey(version)
    all_pages = pages(root)
    if any(RELEASE_HEAD_RE.match(h) and RELEASE_HEAD_RE.match(h)[1] == version for p in all_pages for h, _ in sections(p)):
        raise ChangelogError(f"{version} already has a changelog section")
    released = [RELEASE_HEAD_RE.match(h)[1] for p in all_pages for h, _ in sections(p) if RELEASE_HEAD_RE.match(h)]
    previous = max(released, key=vkey) if released else None

    # Take the Unreleased items from the newest page.
    items: list[str] = []
    if all_pages:
        newest = all_pages[0]
        lines = newest.read_text(encoding="utf-8").splitlines()
        if UNRELEASED in lines:
            start = lines.index(UNRELEASED)
            end = next((i for i in range(start + 1, len(lines)) if lines[i].startswith("## ")), len(lines))
            items = [l for l in lines[start + 1:end]]
            while items and not items[0].strip():
                items.pop(0)
            while items and not items[-1].strip():
                items.pop()
            rest = lines[:start] + lines[end:]
            newest.write_text("\n".join(rest).rstrip("\n") + "\n", encoding="utf-8")

    page = root / PAGES_DIR / f"{today.month}.{today.year}.md"
    if not page.exists():
        page.write_text(f"# {MONTHS[today.month - 1]} {today.year}\n\n{SECTION_INTRO}\n", encoding="utf-8")
        add_index_lines(root, page.name, today)

    links = source_link(version) + (f" ·\n{compare_link(previous, version)}" if previous else "")
    block = [f"## {version} ({today.isoformat()})", "", links, ""]
    block += items if items else ["- TODO: list the changes since the previous release, then delete this line."]
    lines = page.read_text(encoding="utf-8").splitlines()
    at = next((i for i, l in enumerate(lines) if l.startswith("## ")), len(lines))
    head = lines[:at]
    while head and not head[-1].strip():
        head.pop()
    tail = lines[at:]
    page.write_text("\n".join(head + [""] + block + ([""] + tail if tail else [])) + "\n", encoding="utf-8")
    return page


def add_index_lines(root: Path, name: str, month: dt.date) -> None:
    title = f"{MONTHS[month.month - 1]} {month.year}"
    for index, target in ((CHANGELOG_DIR / "CHANGELOG.md", f"changelog/{name}"), (PAGES_DIR / "index.md", name)):
        path = root / index
        lines = path.read_text(encoding="utf-8").splitlines()
        entry = f"- [{title}]({target})"
        # Month entries look like "- [Month YYYY](...<M>.<YYYY>.md)"; the new month goes before the first one.
        at = next((i for i, l in enumerate(lines) if re.match(r"^- \[\w+ \d{4}\]\(", l)), len(lines))
        lines.insert(at, entry)
        path.write_text("\n".join(lines) + "\n", encoding="utf-8")


def notes(root: Path, version: str) -> str:
    page, date, body = find_section(root, version)
    if not any(line.startswith("- ") for line in body):
        raise ChangelogError(f"the {version} section in {page.relative_to(root)} lists no changes")
    if any("TODO" in line for line in body):
        raise ChangelogError(f"the {version} section in {page.relative_to(root)} still has a TODO line")
    text = "\n".join(body).strip()
    rel = page.relative_to(root).as_posix()
    return f"Quasar {version} ({date})\n\n{text}\n\nFull changelog: https://github.com/{REPO}/blob/v{version}/{rel}\n"


def self_test() -> None:
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        (root / PAGES_DIR).mkdir(parents=True)
        (root / "Cargo.toml").write_text('[workspace.package]\nversion = "0.3.1"\n')
        (root / CHANGELOG_DIR / "CHANGELOG.md").write_text("# Changelog\n\n- [November 2026](changelog/11.2026.md)\n")
        (root / PAGES_DIR / "index.md").write_text("# Release changelogs\n\n- [November 2026](11.2026.md)\n")
        (root / PAGES_DIR / "11.2026.md").write_text(
            f"# November 2026\n\n{SECTION_INTRO}\n\n## Unreleased\n\n- Faster thing.\n\n"
            f"## 0.3.1 (2026-11-03)\n\n{source_link('0.3.1')}\n\n- First.\n"
        )
        assert check(root) == [], check(root)

        # A bump without its section is refused.
        (root / "Cargo.toml").write_text('[workspace.package]\nversion = "0.3.2"\n')
        assert any("0.3.2 has no" in p for p in check(root)), check(root)
        try:
            notes(root, "0.3.2")
            raise AssertionError("notes accepted a missing section")
        except ChangelogError:
            pass

        # prepare moves Unreleased into a new month page and indexes it.
        page = prepare(root, "0.3.2", dt.date(2026, 12, 2))
        assert page.name == "12.2026.md"
        assert check(root) == [], check(root)
        assert "- Faster thing." in notes(root, "0.3.2")
        assert "## Unreleased" not in (root / PAGES_DIR / "11.2026.md").read_text()
        assert "compare/v0.3.1...v0.3.2" in page.read_text()
        assert (root / PAGES_DIR / "index.md").read_text().index("12.2026") < (root / PAGES_DIR / "index.md").read_text().index("11.2026")

        # prepare with nothing unreleased leaves a TODO that notes refuses.
        (root / "Cargo.toml").write_text('[workspace.package]\nversion = "0.3.3"\n')
        prepare(root, "0.3.3", dt.date(2026, 12, 9))
        assert any("TODO" in p for p in check(root)), check(root)
        try:
            notes(root, "0.3.3")
            raise AssertionError("notes accepted a TODO section")
        except ChangelogError:
            pass

        # Out-of-order sections, empty sections and a stray Unreleased are refused.
        p12 = root / PAGES_DIR / "12.2026.md"
        p12.write_text(p12.read_text().replace("- TODO: list the changes since the previous release, then delete this line.\n", ""))
        assert any("0.3.3 lists no changes" in p for p in check(root)), check(root)
        p11 = root / PAGES_DIR / "11.2026.md"
        p11.write_text(p11.read_text() + "\n## Unreleased\n\n- Late.\n")
        assert any("Unreleased" in p for p in check(root)), check(root)
        assert any("tag v0.2.9" in p for p in check(root, ["v0.2.9"]))
        assert not any("tag v9.0.0" in p for p in check(root, ["v9.0.0"]))
    print("changelog self-test passed")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--root", type=Path, default=ROOT)
    sub = parser.add_subparsers(dest="cmd", required=True)
    c = sub.add_parser("check", help="validate the changelog and require a section for the workspace version")
    c.add_argument("--tags", action="store_true", help="also require a section for every vX.Y.Z git tag")
    p = sub.add_parser("prepare", help="start the release section from ## Unreleased")
    p.add_argument("version")
    p.add_argument("--date", type=dt.date.fromisoformat, default=None, help="release date (default: today, UTC)")
    n = sub.add_parser("notes", help="print the release notes for a version")
    n.add_argument("version")
    sub.add_parser("self-test")
    args = parser.parse_args()
    root = args.root.resolve()
    try:
        if args.cmd == "check":
            problems = check(root, git_tags(root) if args.tags else None)
            for problem in problems:
                print(f"changelog: {problem}", file=sys.stderr)
            if problems:
                return 1
            print(f"changelog ok ({workspace_version(root)} has its section)")
        elif args.cmd == "prepare":
            page = prepare(root, args.version, args.date or dt.datetime.now(dt.timezone.utc).date())
            print(f"{page.relative_to(root)}: started the {args.version} section; list the changes there")
        elif args.cmd == "notes":
            sys.stdout.write(notes(root, args.version))
        else:
            self_test()
    except ChangelogError as e:
        print(f"changelog: {e}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
