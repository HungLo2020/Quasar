#!/usr/bin/env python3
"""Check, build, preview or set up the Quasar wiki.

The wiki is the MkDocs Material site built from docs/ and published to
GitHub Pages (https://hunglo2020.github.io/Quasar/). Its Python environment
lives in .venv-wiki/ at the repository root and is created on first use.

    python3 tools/run_wiki.py            # check, then serve on http://127.0.0.1:8000
    python3 tools/run_wiki.py check      # indexes and local links only
    python3 tools/run_wiki.py build      # check, then mkdocs build --strict into site/
    python3 tools/run_wiki.py setup      # (re)create .venv-wiki
"""

from __future__ import annotations

import argparse
import os
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
VENV = ROOT / ".venv-wiki"


def venv_python() -> Path:
    if os.name == "nt":
        return VENV / "Scripts" / "python.exe"
    return VENV / "bin" / "python"


def run(command: list[str]) -> None:
    subprocess.run(command, cwd=ROOT, check=True, env={**os.environ, "NO_MKDOCS_2_WARNING": "1"})


def setup() -> None:
    print(f"Preparing wiki environment at {VENV}")
    run([os.environ.get("PYTHON", sys.executable), "-m", "venv", str(VENV)])
    run([str(venv_python()), "-m", "pip", "install", "--quiet", "--upgrade", "pip"])
    run([str(venv_python()), "-m", "pip", "install", "--quiet", "-r", str(ROOT / "requirements-docs.txt")])


def ensure_environment() -> None:
    ready = venv_python().is_file() and subprocess.run(
        [str(venv_python()), "-c", "import mkdocs, material"],
        cwd=ROOT, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, check=False,
    ).returncode == 0
    if not ready:
        setup()


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("command", nargs="?", default="serve", choices=("check", "serve", "build", "setup"))
    args = parser.parse_args()

    if args.command == "setup":
        setup()
        print("Wiki environment is ready.")
        return 0
    ensure_environment()
    run([str(venv_python()), str(ROOT / "tools" / "check_docs.py")])
    if args.command == "serve":
        run([str(venv_python()), "-m", "mkdocs", "serve"])
    elif args.command == "build":
        run([str(venv_python()), "-m", "mkdocs", "build", "--strict"])
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except subprocess.CalledProcessError as error:
        raise SystemExit(error.returncode)
