#!/usr/bin/env python3
"""Check that a consumer's GPU backend choice holds through the render stack.

Resolves each render crate with `default-features = false` plus one backend
(`cargo tree -e features -i wgpu`, every target platform) and fails if wgpu
ends up with any other backend feature: e.g. `quasar-render-voxel` with only
`vulkan` must not turn on wgpu's `gles`, `dx12` or `metal`.
"""

from __future__ import annotations

import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]

# (package, features it needs besides the backend)
CRATES = [
    ("quasar-frame", []),
    ("quasar-render-2d", ["gpu"]),
    ("quasar-render-3d", []),
    ("quasar-render-voxel", []),
]
# Crates with no backend features of their own: they must add none.
NO_BACKEND = [
    ("quasar-render-graph", ["runtime"]),
    ("quasar-render-standard", []),
]
BACKENDS = ("vulkan", "gles", "metal", "dx12")


def wgpu_backends(package: str, features: list[str]) -> set[str]:
    out = subprocess.run(
        [
            "cargo", "tree", "--locked", "-p", package, "--no-default-features",
            "--features", ",".join(f"{package}/{f}" for f in features),
            "-e", "normal,features", "--target", "all", "-i", "wgpu", "--prefix", "none",
        ],
        cwd=ROOT, check=True, capture_output=True, text=True,
    ).stdout
    found = set(re.findall(r'^wgpu feature "(\w+)"', out, re.MULTILINE))
    return found & set(BACKENDS)


def main() -> int:
    failures = []
    for package, extra in CRATES:
        for backend in ("vulkan", "gles"):
            found = wgpu_backends(package, extra + [backend])
            status = "ok"
            if found != {backend}:
                status = f"wgpu backends {sorted(found)}"
                failures.append(f"{package} with only `{backend}` gives wgpu {sorted(found)}")
            print(f"{package} [{backend}]: {status}")
    for package, features in NO_BACKEND:
        found = wgpu_backends(package, features)
        print(f"{package} [{','.join(features)}]: " + (f"wgpu backends {sorted(found)}" if found else "ok"))
        if found:
            failures.append(f"{package} turns on wgpu {sorted(found)} by itself")
    if failures:
        print("\n".join(failures), file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
