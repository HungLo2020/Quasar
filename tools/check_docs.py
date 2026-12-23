#!/usr/bin/env python3
"""Check the wiki's directory indexes and local links without building it.

Every directory under docs/ needs exactly one index (index.md, README.md,
home.md or <directory>.md) that links to every other Markdown page in it and
to each child directory's index. Local links must point at files that exist,
with headings that exist, and pages inside docs/ must use GitHub URLs for
repository files outside docs/ (the published site only has docs/). The links
in README.md and the crate and example READMEs are checked too.

    python3 tools/run_wiki.py check     # prepares the wiki environment first
    python3 tools/check_docs.py         # when mkdocs-material is installed
"""

from __future__ import annotations

from functools import lru_cache
from html.parser import HTMLParser
from pathlib import Path
from urllib.parse import unquote, urlsplit

ROOT = Path(__file__).resolve().parents[1]
INDEX_STEMS = {"index", "readme", "home"}


class PageLinks(HTMLParser):
    def __init__(self) -> None:
        super().__init__(convert_charrefs=True)
        self.links: list[tuple[str, bool]] = []
        self.ids: set[str] = set()

    def handle_starttag(self, tag, attrs):
        attributes = dict(attrs)
        if attributes.get("id"):
            self.ids.add(attributes["id"])
        if tag == "a":
            if attributes.get("name"):
                self.ids.add(attributes["name"])
            if "href" in attributes:
                self.links.append((attributes["href"] or "", False))
        elif tag in {"img", "source", "video", "audio", "script", "iframe"}:
            if attributes.get("src"):
                self.links.append((attributes["src"], True))

    handle_startendtag = handle_starttag


def main() -> int:
    try:
        import markdown
        from mkdocs.config import load_config
    except ImportError:
        print("Run python3 tools/run_wiki.py check to prepare the wiki dependencies.")
        return 1

    config = load_config(config_file=str(ROOT / "mkdocs.yml"))
    docs = Path(config.docs_dir).resolve()
    errors: list[str] = []

    @lru_cache(maxsize=None)
    def parse(page: Path) -> PageLinks:
        rendered = markdown.markdown(
            page.read_text(encoding="utf-8-sig"),
            extensions=config.markdown_extensions,
            extension_configs=config.mdx_configs,
        )
        result = PageLinks()
        result.feed(rendered)
        return result

    def display(path: Path) -> str:
        return str(path.relative_to(ROOT)) if path.is_relative_to(ROOT) else str(path)

    pages = sorted(p for p in docs.rglob("*") if p.is_file() and p.suffix.lower() == ".md")
    directories = {docs}
    for page in pages:
        directories.update(p for p in page.parents if p.is_relative_to(docs))

    indexes: dict[Path, Path] = {}
    for directory in sorted(directories):
        names = INDEX_STEMS | {directory.name.casefold()}
        candidates = [p for p in pages if p.parent == directory and p.stem.casefold() in names]
        if directory == docs:
            candidates = [p for p in candidates if p.name == "index.md"]
        if len(candidates) != 1:
            found = ", ".join(p.name for p in candidates) or "none"
            errors.append(f"{display(directory)}: expected one index (index.md, README.md, home.md "
                          f"or {directory.name}.md); found {found}")
        else:
            indexes[directory] = candidates[0]

    linked_pages: dict[Path, set[Path]] = {}
    readmes = [ROOT / "README.md", *(p for d in ("crates", "examples") for p in sorted((ROOT / d).glob("*/README.md")))]
    for page in [*readmes, *pages]:
        linked_pages[page] = set()
        for href, is_asset in parse(page).links:
            try:
                link = urlsplit(href)
            except ValueError:
                errors.append(f"{display(page)}: invalid link {href!r}")
                continue
            if link.scheme or link.netloc:
                continue  # Offline check: external URLs are not fetched.
            raw_path = unquote(link.path)
            if raw_path.startswith("/"):
                errors.append(f"{display(page)}: use a relative link instead of {href!r}")
                continue
            target = (page.parent / raw_path).resolve() if raw_path else page
            if not target.is_relative_to(ROOT):
                errors.append(f"{display(page)}: link escapes the repository: {href!r}")
                continue
            if page.is_relative_to(docs) and not target.is_relative_to(docs):
                errors.append(f"{display(page)}: use a GitHub URL for repository files "
                              f"outside docs/: {href!r}")
                continue
            if not target.exists():
                errors.append(f"{display(page)}: missing file {href!r}")
                continue
            if not is_asset:
                linked_pages[page].add(target)
            if link.fragment and target.suffix.lower() == ".md":
                if unquote(link.fragment) not in parse(target).ids:
                    errors.append(f"{display(page)}: missing heading/anchor {href!r}")

    for directory, index in sorted(indexes.items()):
        required = {p for p in pages if p.parent == directory and p != index}
        required.update(child for parent, child in indexes.items() if parent.parent == directory)
        for missing in sorted(required - linked_pages[index]):
            errors.append(f"{display(index)}: missing index entry for {display(missing)}")

    if errors:
        for error in sorted(set(errors)):
            print(f"ERROR: {error}")
        print(f"Documentation check failed: {len(set(errors))} problem(s).")
        return 1
    print(f"Documentation check passed: {len(pages)} wiki pages, {len(indexes)} directory "
          "indexes and README links. External URLs were not checked.")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
