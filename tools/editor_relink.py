#!/usr/bin/env python3
"""Measures how long the editor takes to relink after a game change.

The design target: after a one-line change in the game's code, `cargo
editor` is ready again in under 10 seconds. This builds the template
example's editor (`examples/editor-hello`, package `editor-hello-editor`)
once, appends a comment to the game library, times the rebuild, and puts
the file back. It also checks that the shipped game never depends on the
editor.

Prints `key=value` metrics for tools/check_budgets.py:

    relink_s=1.38 game_editor_crates=0

Uses the dev profile with incremental builds, as `cargo editor` does.
"""
from __future__ import annotations

import os
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
GAME_LIB = ROOT / "examples" / "editor-hello" / "game" / "src" / "lib.rs"


def build(env: dict[str, str]) -> float:
    started = time.monotonic()
    subprocess.run(
        ["cargo", "build", "--locked", "-p", "editor-hello-editor"],
        cwd=ROOT,
        env=env,
        check=True,
    )
    return time.monotonic() - started


def main() -> int:
    env = dict(os.environ, CARGO_INCREMENTAL="1")
    print(f"warm_build_s={build(env):.2f}", flush=True)
    original = GAME_LIB.read_bytes()
    try:
        GAME_LIB.write_bytes(original + b"\n// relink probe\n")
        relink = build(env)
    finally:
        GAME_LIB.write_bytes(original)
    print(f"relink_s={relink:.2f}", flush=True)
    tree = subprocess.run(
        ["cargo", "tree", "--locked", "-p", "editor-hello", "-e", "normal", "--prefix", "none"],
        cwd=ROOT,
        check=True,
        capture_output=True,
        text=True,
    ).stdout
    editor = sorted({line.split()[0] for line in tree.splitlines() if "quasar-editor" in line})
    print(f"game_editor_crates={len(editor)}", flush=True)
    if editor:
        print("the shipped game depends on: " + ", ".join(editor), file=sys.stderr)
    return 0


if __name__ == "__main__":
    sys.exit(main())
