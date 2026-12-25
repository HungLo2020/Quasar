#!/usr/bin/env python3
"""Compile the Rust samples in the wiki, README.md and the crate READMEs.

Every ```rust block becomes the body of a function that has `quasar::prelude`,
an `app: App` and `commands: Commands` in scope. A comment on the line above a
block adapts it, and does not show on the page:

    <!-- sample: let speed = 2.0; -->     lines to put in front of the sample
    <!-- sample: skip, why -->            do not compile this one

    python3 tools/check_doc_samples.py                    # all of them
    python3 tools/check_doc_samples.py docs/physics.md    # some files
"""

from __future__ import annotations

import json
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
BLOCK = re.compile(
    r"(?:^[ ]*<!-- sample:(?P<setup>.*?)-->[ ]*\n)?^(?P<indent>[ ]*)```rust[^\n]*\n(?P<body>.*?)^[ ]*```[ ]*$",
    re.M | re.S,
)


def default_files() -> list[Path]:
    pages = [p for p in (ROOT / "docs").rglob("*.md") if "changelog" not in p.parts]
    return [ROOT / "README.md", *sorted(pages), *sorted((ROOT / "crates").glob("*/README.md"))]


def main() -> int:
    files = [Path(a).resolve() for a in sys.argv[1:]] or default_files()
    code = ["#![allow(warnings)]"]
    origin: list[tuple[int, str]] = []  # first generated line -> where the sample is
    skipped = 0
    for file in files:
        text = file.read_text(encoding="utf-8")
        for found in BLOCK.finditer(text):
            place = f"{file.relative_to(ROOT)}:{text.count(chr(10), 0, found.start('body')) + 1}"
            setup = (found["setup"] or "").strip()
            if setup.startswith("skip"):
                skipped += 1
                continue
            # Inner doc comments are only allowed at the top of a file, and
            # rustdoc hides lines that begin with "# ".
            body = [line.removeprefix("# ") for line in found["body"].splitlines() if not line.lstrip().startswith("//!")]
            origin.append((sum(part.count("\n") + 1 for part in code) + 1, place))
            code.append(
                f"mod sample_{len(origin)} {{ use quasar::prelude::*;\n"
                "fn sample(mut app: App, mut commands: Commands) -> Result<(), Box<dyn std::error::Error>> {\n"
                + setup + "\n" + "\n".join(body) + "\n;\nOk(()) } }"
            )
    source = "\n".join(code)
    crates = {p.parent.name for p in (ROOT / "crates").glob("*/Cargo.toml")}
    used = {name.replace("_", "-") for name in re.findall(r"\b(quasar_\w+|vulkanic_gal)::", source)} & crates
    manifest = ['[package]\nname = "doc-samples"\nversion = "0.0.0"\nedition = "2024"\n[workspace]\n[dependencies]']
    manifest.append(f"quasar = {{ path = {json.dumps(str(ROOT / 'crates/quasar'))}, features = [\"full\", \"noop\"] }}")
    manifest += [f"{name} = {{ path = {json.dumps(str(ROOT / 'crates' / name))} }}" for name in sorted(used)]
    manifest += ['serde = { version = "1", features = ["derive"] }', 'serde_json = "1"']
    with tempfile.TemporaryDirectory(prefix="quasar-doc-samples-") as folder:
        package = Path(folder)
        (package / "src").mkdir()
        (package / "Cargo.toml").write_text("\n".join(manifest) + "\n", encoding="utf-8")
        (package / "src" / "lib.rs").write_text(source + "\n", encoding="utf-8")
        shutil.copy(ROOT / "Cargo.lock", package / "Cargo.lock")
        result = subprocess.run(
            ["cargo", "check", "--message-format=json", "--target-dir", str(ROOT / "target"),
             "--manifest-path", str(package / "Cargo.toml")],
            stdout=subprocess.PIPE, text=True, check=False,
        )
    failed: set[str] = set()
    for line in result.stdout.splitlines():
        message = json.loads(line)
        if message["reason"] != "compiler-message" or message["message"]["level"] != "error":
            continue
        spans = [s for s in message["message"]["spans"] if s["is_primary"]]
        if not spans or message["target"]["name"] != "doc_samples":
            print(message["message"]["rendered"])
            continue
        place = [name for start, name in origin if start <= spans[0]["line_start"]][-1]
        failed.add(place)
        print(f"{place}: {message['message']['rendered']}")
    if result.returncode and not failed:
        print("The samples could not be checked: building Quasar itself failed.")
        return 1
    print(f"{len(origin)} samples, {len(failed)} do not compile, {skipped} skipped.")
    return 1 if result.returncode else 0


if __name__ == "__main__":
    raise SystemExit(main())
