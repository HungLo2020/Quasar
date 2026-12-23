#!/usr/bin/env python3
"""Quasar's full check matrix: the feature-permutation checks, optional
feature tests, native X11, GPU, demo and documentation checks. GitHub Actions
runs it for every commit on main; run it locally to reproduce a failure (Linux;
the GPU steps need a Vulkan device and OpenGL).

    python3 tools/full_checks.py              # everything
    python3 tools/full_checks.py --list       # sections and steps
    python3 tools/full_checks.py -s gpu-composition --keep-going
    python3 tools/full_checks.py --clean-between   # small disks: clean target/ per section
    python3 tools/full_checks.py --clean-below 22  # small disks: clean target/ when free space < 22 GB
    python3 tools/full_checks.py -s desktop --shard 2/3   # the second of three equally long parts
    python3 tools/full_checks.py --self-test  # the workflow's jobs run every step once

GitHub Actions runs every section, split into parallel jobs with `--shard`
(.github/workflows/full-checks.yml); a green run on a release commit tags and
publishes the release (docs/releasing.md).
Each step builds what it needs, so any shard can run on its own.

Steps that ran under `xvfb-run` use it when installed, run on the current
display otherwise (except the forced-scale X11 check, which needs Xvfb), and
are skipped when there is neither. Run heavy steps under
a memory limit on a shared desktop, for example
`systemd-run --user --scope -p MemoryMax=8G -p MemorySwapMax=0 python3 tools/full_checks.py`.
"""
from __future__ import annotations

import argparse
import json
import os
import re
import shlex
import shutil
import subprocess
import sys
import textwrap
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]

WORKFLOW = ROOT / ".github" / "workflows" / "full-checks.yml"

# Each section is a list of (label, bash script, minutes) steps, run in this
# order, each with `bash -euo pipefail`. `minutes` is about what the step takes
# on GitHub's machines; --shard uses it to make parts of the same length, so a
# wrong number costs time and nothing else.
Step = tuple[str, str, float]


def step(script: str, minutes: float = 0.1) -> Step:
    """A one-line check, labelled with its own command."""
    return (script, script, minutes)


def named(label: str, script: str, minutes: float = 0.3) -> Step:
    """A check of one or more commands (one per line) with a description."""
    return (label, textwrap.dedent(script).strip("\n"), minutes)


def budget_steps() -> list[Step]:
    """One step for each example with a budgets.json."""
    minutes = {"delve": 4, "editor-hello-editor": 6.5, "nightwatch": 1, "voxel-blocks": 4}
    steps = [step("python3 tools/check_budgets.py --self-test")]
    for file in sorted(ROOT.glob("examples/*/budgets.json")):
        package = json.loads(file.read_text())["package"]
        script = f"python3 tools/check_budgets.py --only {package}"
        if package == "nightwatch":
            script += (
                f"\nif python3 tools/check_budgets.py --no-build --only {package} --scale 0.01 > /dev/null;"
                " then echo 'a budget regression was not caught'; exit 1; fi"
            )
        steps.append(named(f"Hold {package} to its budgets", script, minutes.get(package, 2.5)))
    return steps


SECTIONS: list[tuple[str, list[Step]]] = [
    (
        "headless",
        [
            step("cargo check --locked -p quasar-window --all-targets"),
            step("cargo check --locked -p quasar-app --all-targets"),
            step("cargo check --locked -p quasar-app --no-default-features --all-targets"),
            step("cargo check --locked -p quasar-jobs --all-targets"),
            step("cargo check --locked -p quasar-jobs --no-default-features --all-targets"),
            step("cargo check --locked -p quasar-sim --all-targets"),
            step("cargo check --locked -p quasar-sim --no-default-features --all-targets"),
            step("cargo check --locked -p quasar-sim --all-targets --features serde,jobs"),
            step("cargo check --locked -p quasar-sim --all-targets --features serde"),
            step("cargo check --locked -p quasar-sim --all-targets --features jobs"),
            step("cargo check --locked -p quasar-config --all-targets"),
            step("cargo check --locked -p quasar-config --no-default-features --all-targets"),
            step("cargo check --locked -p quasar-config --no-default-features --all-targets --features toml"),
            step("cargo check --locked -p quasar-config --no-default-features --all-targets --features json"),
            step("cargo check --locked -p quasar-config --all-targets --features storage"),
            step("cargo check --locked -p quasar-config --no-default-features --all-targets --features content"),
            step("cargo test --locked -p quasar-config --all-features --test content"),
            step("cargo test --locked -p quasar-net"),
            step("cargo run --locked -p quasar-net --example net_duel"),
            step("cargo check --locked -p quasar-profile --all-targets"),
            step("cargo check --locked -p quasar-profile --no-default-features --all-targets"),
            step("cargo check --locked -p quasar-spatial --all-targets"),
            step("cargo check --locked -p quasar-physics --all-targets"),
            step("cargo check --locked -p quasar-physics --no-default-features --all-targets"),
            step("cargo check --locked -p quasar-physics --no-default-features --features dim2 --all-targets"),
            step("cargo check --locked -p quasar-physics --no-default-features --features dim3 --all-targets"),
            step("cargo check --locked -p quasar-animation --all-targets"),
            step("cargo check --locked -p quasar-animation --no-default-features --all-targets"),
            step("cargo check --locked -p quasar-animation --features serde,sprite --all-targets"),
            step("cargo check --locked -p quasar-nav --all-targets"),
            step("cargo check --locked -p quasar-nav --no-default-features --all-targets"),
            step("cargo check --locked -p quasar-nav --no-default-features --features crowd2d --all-targets"),
            step("cargo check --locked -p quasar-nav --no-default-features --features crowd3d --all-targets"),
            step("cargo check --locked -p quasar-nav --all-features --all-targets"),
            step("cargo check --locked -p quasar-ui --lib"),
            step("cargo check --locked -p quasar-ui --lib --no-default-features"),
            step("cargo check --locked -p quasar-ui --lib --features input,config,serde"),
            step("cargo check --locked -p quasar-ui --lib --features text"),
            step("cargo test --locked -p quasar-ui --features controls-file --test controls"),
            step("cargo check --locked -p quasar-text --lib"),
            step("cargo check --locked -p quasar-text --lib --no-default-features"),
            step("cargo check --locked -p quasar-text --lib --features serde"),
            step("cargo check --locked -p quasar-input --features gilrs"),
            step("cargo test --locked -p quasar-runtime --features gamepads --lib"),
            step("cargo check --locked -p delve --features gamepads"),
            step("cargo check --locked -p quasar-assets --features serde,storage"),
            step("cargo check --locked -p quasar-assets --features async,hot-reload"),
            step("cargo check --locked -p quasar-diagnostics --features timing,serde"),
            step("cargo test --locked -p quasar-input -p pong -p quasar-tilemap -p tilequest -p quasar-audio --no-default-features"),
            step("cargo test --locked -p quasar-audio --no-default-features --features settings --test settings"),
            step("cargo test --locked -p quasar-workspace-checks"),
            step("python3 tools/check_backend_features.py"),
            named(
                "python3 tools/changelog.py check --tags",
                "python3 tools/changelog.py self-test && python3 tools/changelog.py check --tags",
            ),
            step("python3 tools/verify_pong.py"),
            step("python3 tools/verify_tilemap.py"),
        ],
    ),
    (
        "audio-native",
        [
            step("cargo check --locked -p quasar-audio --all-features"),
            step("cargo test --locked -p quasar-audio --features mp3,flac,aac --test formats"),
            step("cargo test --locked -p quasar-audio --test pulse -- --ignored"),
            step("cargo run --locked --release -p quasar-audio --example mix_benchmark -- --check"),
        ],
    ),
    (
        "desktop",
        [
            step("cargo fmt --all -- --check"),
            step("cargo test --workspace --locked", 9),
            named(
                "Test explicit 3D collision and headless FPS configurations",
                """
                    cargo test --locked -p quasar-physics --no-default-features --features model-assets
                    cargo test --locked -p quasar-physics --all-features
                    cargo test --locked -p quasar-nav --no-default-features --features physics3d
                    cargo test --locked -p nightwatch --no-default-features
                    cargo test --locked -p nightwatch --no-default-features --features quasar-physics/enhanced-determinism
                    cargo test --locked -p physics-playground --features quasar-physics/enhanced-determinism
                    cargo clippy --locked -p nightwatch --all-targets --all-features -- -D warnings
                    cargo clippy --locked -p nightwatch --all-targets --no-default-features -- -D warnings
                """,
                2,
            ),
            named(
                "Test optional feature layers",
                """
                    cargo test --locked -p quasar-input --features gilrs,diagnostics
                    cargo test --locked -p quasar-assets --features serde,storage,diagnostics
                    cargo test --locked -p quasar-assets --features async,hot-reload,serde,storage,diagnostics,zip
                    cargo test --locked -p quasar-diagnostics --features timing,serde
                    cargo test --locked -p quasar-app
                    cargo test --locked -p quasar-app --no-default-features
                    cargo test --locked -p quasar-jobs
                    cargo test --locked -p quasar-jobs --features diagnostics
                    cargo test --locked -p quasar-sim
                    cargo test --locked -p quasar-sim --features serde,jobs
                    cargo test --locked -p quasar-config
                    cargo test --locked -p quasar-config --no-default-features
                    cargo test --locked -p quasar-config --features storage
                    cargo test --locked -p quasar-config --no-default-features --features toml
                    cargo test --locked -p quasar-config --no-default-features --features json
                    cargo test --locked -p quasar-profile
                    cargo test --locked -p quasar-profile --no-default-features
                    cargo test --locked -p quasar-spatial
                    cargo test --locked -p quasar-spatial --features math
                    cargo test --locked -p quasar-math
                    cargo test --locked -p quasar-math --all-features
                    cargo test --locked -p quasar-core --features serde
                    cargo test --locked -p quasar-storage
                    cargo test --locked -p quasar-desktop
                    dbus-run-session --config-file crates/quasar-desktop/tests/bus.conf -- env QUASAR_DBUS_TESTS=1 cargo test --locked -p quasar-desktop --test portal
                    cargo test --locked -p quasar-icons
                    cargo test --locked -p quasar-pictures
                    cargo test --locked -p quasar-pictures --all-features --test formats
                    cargo test --locked -p quasar-document -p quasar-syntax -p quasar-process -p quasar-lsp -p quasar-terminal
                    cargo test --locked -p quasar-syntax --all-features
                    cargo test --locked -p quasar-text-view
                    cargo test --locked -p quasar-text-view --all-features
                    cargo run --release --locked -p quasar-text-view --example large_file -- --check
                    cargo test --locked -p quasar-lsp --test rust_analyzer -- --ignored
                    cargo test --locked -p quasar-ui --features pictures --test pictures
                    cargo test --locked -p picture-shelf --no-default-features
                    cargo test --locked -p desktop-notes --no-default-features
                    cargo test --locked -p quasar-sim --features serde --test rng
                    cargo test --locked -p quasar-frame --features png --test image
                    cargo test --locked -p quasar-ui --features math,render2d
                    cargo test --locked -p quasar-assets --features gltf
                    cargo test --locked -p quasar-assets --features bundle --test bundle --test stream
                    cargo test --locked -p quasar-assets --features bundle-lz4 --test bundle
                    cargo test --locked -p quasar-physics
                    cargo test --locked -p quasar-physics --features dim3
                    cargo test --locked -p quasar-physics --no-default-features --features dim2
                    cargo test --locked -p quasar-physics --no-default-features --features dim3
                    cargo test --locked -p quasar-physics --no-default-features --features dim2,dynamics
                    cargo test --locked -p quasar-physics --no-default-features --features dim2,dim3,dynamics,spatial
                    cargo test --locked -p quasar-animation
                    cargo test --locked -p quasar-animation --all-features
                    cargo test --locked -p quasar-nav
                    cargo test --locked -p quasar-nav --all-features
                    cargo test --locked -p quasar-ui
                    cargo test --locked -p quasar-ui --no-default-features
                    cargo test --locked -p quasar-ui --all-features
                    cargo test --locked -p quasar-ui --features input
                    cargo test --locked -p quasar-ui --features config
                    cargo test --locked -p quasar-ui --features text
                    cargo test --locked -p quasar-ui --features text-render2d
                    cargo test --locked -p quasar-render-2d --features text
                    cargo test --locked -p quasar-text
                    cargo test --locked -p quasar-text --no-default-features
                    cargo test --locked -p quasar-text --features serde
                    cargo test --locked -p quasar-text --features system-fonts
                    cargo test --locked -p starfall
                    cargo test --locked -p starfall --no-default-features
                    cargo test --locked -p falling-sand
                    cargo test --locked -p falling-sand --no-default-features
                    cargo test --locked -p physics-playground
                    cargo test --locked -p physics-playground --no-default-features
                """,
                6,
            ),
            named(
                "Lint optional feature layers",
                """
                    cargo clippy --locked -p quasar-storage --all-targets -- -D warnings
                    cargo clippy --locked -p quasar-desktop --all-targets -- -D warnings
                    cargo clippy --locked -p quasar-pictures --all-targets --all-features -- -D warnings
                    cargo clippy --locked -p quasar-text-view --all-targets --all-features -- -D warnings
                    cargo clippy --locked -p quasar-document -p quasar-syntax -p quasar-process -p quasar-lsp -p quasar-terminal --all-targets -- -D warnings
                    cargo clippy --locked -p quasar-syntax --all-targets --all-features -- -D warnings
                    cargo clippy --locked -p picture-shelf --all-targets --no-default-features -- -D warnings
                    cargo clippy --locked -p desktop-notes --all-targets --no-default-features -- -D warnings
                    cargo clippy --locked -p quasar-icons --all-targets -- -D warnings
                    cargo clippy --locked -p quasar-assets --all-targets --features bundle-lz4 -- -D warnings
                    cargo check --locked -p quasar-window --features diagnostics
                    cargo check --locked -p quasar-audio --features diagnostics
                    cargo check --locked -p quasar-frame --features diagnostics
                    cargo clippy --locked -p quasar-input --all-targets --features gilrs,diagnostics -- -D warnings
                    cargo clippy --locked -p quasar-assets --all-targets --features async,hot-reload,serde,storage,diagnostics,zip -- -D warnings
                    cargo clippy --locked -p quasar-diagnostics --all-targets --features timing,serde -- -D warnings
                    cargo clippy --locked -p quasar-app --all-targets -- -D warnings
                    cargo clippy --locked -p quasar-app --all-targets --no-default-features -- -D warnings
                    cargo clippy --locked -p quasar-jobs --all-targets -- -D warnings
                    cargo clippy --locked -p quasar-jobs --all-targets --features diagnostics -- -D warnings
                    cargo clippy --locked -p quasar-sim --all-targets -- -D warnings
                    cargo clippy --locked -p quasar-sim --all-targets --features serde,jobs -- -D warnings
                    cargo clippy --locked -p quasar-config --all-targets -- -D warnings
                    cargo clippy --locked -p quasar-config --all-targets --no-default-features -- -D warnings
                    cargo clippy --locked -p quasar-config --all-targets --features storage -- -D warnings
                    cargo clippy --locked -p quasar-config --all-targets --no-default-features --features toml -- -D warnings
                    cargo clippy --locked -p quasar-config --all-targets --no-default-features --features json -- -D warnings
                    cargo clippy --locked -p quasar-profile --all-targets -- -D warnings
                    cargo clippy --locked -p quasar-profile --all-targets --no-default-features -- -D warnings
                    cargo clippy --locked -p quasar-spatial --all-targets -- -D warnings
                    cargo clippy --locked -p quasar-physics --all-targets -- -D warnings
                    cargo clippy --locked -p quasar-physics --all-targets --features dim3 -- -D warnings
                    cargo clippy --locked -p quasar-physics --all-targets --all-features -- -D warnings
                    cargo clippy --locked -p quasar-physics --all-targets --no-default-features --features dim2 -- -D warnings
                    cargo clippy --locked -p quasar-physics --all-targets --no-default-features --features dim3,spatial -- -D warnings
                    cargo clippy --locked -p quasar-physics --all-targets --no-default-features --features dim2,dim3,dynamics,spatial -- -D warnings
                    cargo clippy --locked -p quasar-animation --all-targets --all-features -- -D warnings
                    cargo clippy --locked -p quasar-animation --all-targets --no-default-features -- -D warnings
                    cargo clippy --locked -p quasar-nav --all-targets --all-features -- -D warnings
                    cargo clippy --locked -p quasar-nav --all-targets --no-default-features -- -D warnings
                    cargo clippy --locked -p quasar-ui --all-targets --all-features -- -D warnings
                    cargo clippy --locked -p quasar-ui --all-targets --no-default-features -- -D warnings
                    cargo clippy --locked -p quasar-text --all-targets --all-features -- -D warnings
                    cargo clippy --locked -p quasar-text --all-targets --no-default-features -- -D warnings
                    cargo clippy --locked -p quasar-render-2d --all-targets --features text -- -D warnings
                    cargo clippy --locked -p starfall --all-targets -- -D warnings
                    cargo clippy --locked -p starfall --all-targets --no-default-features -- -D warnings
                    cargo clippy --locked -p falling-sand --all-targets -- -D warnings
                    cargo clippy --locked -p falling-sand --all-targets --no-default-features -- -D warnings
                    cargo clippy --locked -p physics-playground --all-targets -- -D warnings
                    cargo clippy --locked -p physics-playground --all-targets --no-default-features -- -D warnings
                """,
                3,
            ),
            named(
                "Run native X11 identity and resize tests",
                """
                    xvfb-run -a sh -c 'QUASAR_X11_TESTS=1 cargo test --locked -p quasar-window --test x11_native -- --test-threads=1'
                    xvfb-run -a sh -c 'QUASAR_X11_TESTS=1 cargo test --locked -p quasar-window --features diagnostics --test x11_native -- --test-threads=1'
                """,
            ),
            named(
                "Run quasar-app secondary windows and screen-reader bridge on X11",
                """
                    xvfb-run -a env QUASAR_X11_TESTS=1 cargo test --locked -p quasar-app --test windows_x11
                    xvfb-run -a env QUASAR_X11_TESTS=1 cargo test --locked -p quasar-app --test idle_x11
                    xvfb-run -a env QUASAR_X11_TESTS=1 cargo test --locked -p quasar-app --test files_x11
                    xvfb-run -a env QUASAR_X11_TESTS=1 cargo test --locked -p quasar-app --features accesskit --test windows_x11
                    cargo clippy --locked -p quasar-app --all-targets --features accesskit -- -D warnings
                    cargo clippy --locked -p quasar-window --all-targets --features accesskit -- -D warnings
                """,
            ),
            named(
                "Run quasar-window clipboard tests headless and on X11",
                """
                    cargo clippy --locked -p quasar-window --all-targets --features clipboard -- -D warnings
                    cargo test --locked -p quasar-window --features clipboard --test clipboard
                    xvfb-run -a cargo test --locked -p quasar-window --features clipboard --test clipboard
                """,
            ),
            named(
                "Verify native X11 properties with xprop and xdotool",
                """
                    cargo build --locked -p quasar-window --example desktop_identity
                    xvfb-run -a python3 tools/x11_window_smoke.py --timeout 15
                    xvfb-run -a python3 tools/x11_window_smoke.py --transparent --timeout 15
                """,
            ),
            named(
                "Verify DPI-scaled physical metadata",
                """
                    cargo build --locked -p quasar-window --example desktop_identity
                    xvfb-run -a env WINIT_X11_SCALE_FACTOR=2 QUASAR_X11_TESTS=1 cargo test --locked -p quasar-window --test x11_native -- --test-threads=1
                    xvfb-run -a env WINIT_X11_SCALE_FACTOR=2 python3 tools/x11_window_smoke.py --timeout 15
                """,
            ),
            step("cargo clippy --workspace --all-targets --locked -- -D warnings", 1.5),
            step("cargo clippy -p quasar-audio --all-targets --all-features --locked -- -D warnings"),
            named(
                "Check backend feature separation",
                """
                    cargo check --locked -p vulkanic-gal --no-default-features
                    cargo check --locked -p vulkanic-gal --no-default-features --features vulkan
                    cargo check --locked -p vulkanic-gal --no-default-features --features gles
                    cargo check --locked -p vulkanic-gal --no-default-features --features metal,dx12
                    cargo check --locked -p vulkanic-gal --no-default-features --features counters
                    cargo check --locked -p quasar-frame --no-default-features
                    cargo check --locked -p quasar-render-2d --no-default-features --features gpu
                    cargo check --locked -p quasar-render-2d --no-default-features --features gpu,vulkan
                    cargo check --locked -p quasar-render-2d --no-default-features --features gpu,gles
                    cargo check --locked -p quasar-render-2d --no-default-features --features gpu,metal,dx12
                    cargo check --locked -p quasar-render-3d --no-default-features --features vulkan
                    cargo check --locked -p quasar-render-3d --no-default-features --features gles
                    cargo check --locked -p quasar-window --no-default-features
                    cargo check --locked -p quasar-input --no-default-features
                    cargo check --locked -p quasar-assets --no-default-features
                    cargo check --locked -p quasar-diagnostics --no-default-features
                    cargo check --locked -p quasar-app --no-default-features
                    cargo check --locked -p quasar-jobs --no-default-features
                    cargo check --locked -p quasar-sim --no-default-features
                    cargo check --locked -p quasar-config --no-default-features
                    cargo check --locked -p quasar-profile --no-default-features
                    cargo check --locked -p quasar-spatial --no-default-features
                    cargo check --locked -p quasar-physics --no-default-features
                    cargo check --locked -p quasar-physics --no-default-features --features dim2
                    cargo check --locked -p quasar-physics --no-default-features --features dim3
                    cargo check --locked -p quasar-animation --no-default-features
                    cargo check --locked -p quasar-nav --no-default-features
                    cargo check --locked -p starfall --no-default-features
                    cargo check --locked -p falling-sand --no-default-features
                    cargo check --locked -p physics-playground --no-default-features
                    cargo clippy --locked -p quasar-window --all-targets --no-default-features -- -D warnings
                    cargo clippy --locked -p quasar-sim --all-targets --no-default-features -- -D warnings
                    cargo clippy --locked -p quasar-jobs --all-targets --no-default-features -- -D warnings
                    cargo clippy --locked -p quasar-app --all-targets --no-default-features -- -D warnings
                    cargo clippy --locked -p quasar-assets --all-targets --no-default-features -- -D warnings
                    cargo clippy --locked -p quasar-diagnostics --all-targets --no-default-features -- -D warnings
                    cargo clippy --locked -p vulkanic-gal --all-targets --no-default-features -- -D warnings
                    cargo clippy --locked -p vulkanic-gal --all-targets --no-default-features --features gles -- -D warnings
                    cargo clippy --locked -p vulkanic-gal --all-targets --no-default-features --features metal,dx12 -- -D warnings
                    cargo clippy --locked -p vulkanic-gal --all-targets --features gles,vulkan -- -D warnings
                    cargo clippy --locked -p vulkanic-gal --all-targets --features gles,counters -- -D warnings
                    cargo clippy --locked -p quasar-render-2d --all-targets --no-default-features --features gpu -- -D warnings
                    cargo clippy --locked -p quasar-render-2d --all-targets --no-default-features --features gpu,gles -- -D warnings
                    cargo clippy --locked -p quasar-render-3d --all-targets --no-default-features --features gles -- -D warnings
                """,
                0.7,
            ),
            named(
                "Verify optional collision integration dependencies",
                """
                    cargo tree --locked -p quasar-nav --no-default-features -e normal | (! grep -Eq 'rapier[23]d|parry[23]d')
                    cargo tree --locked -p quasar-physics --no-default-features --features model-assets -e normal | (! grep -Eq 'vulkanic-gal|quasar-render|gltf|quasar-window')
                    cargo tree --locked -p nightwatch --no-default-features -e normal | (! grep -Eq 'vulkanic-gal|quasar-render|quasar-window|quasar-audio|gltf')
                """,
            ),
            named(
                "Verify spatial/physics/nav dependency isolation",
                """
                    cargo tree --locked -p quasar-spatial -e normal | (! grep -Eq 'rapier[23]d|parry[23]d')
                    ! cargo tree --locked -p quasar-spatial -e normal | grep -q glam
                    ! cargo tree --locked -p quasar-ui -e normal | grep -q glam
                    cargo tree --locked -p quasar-physics --no-default-features -e normal | (! grep -Eq 'rapier[23]d|parry[23]d')
                    cargo tree --locked -p quasar-physics --no-default-features --features dim2 -e normal | grep -q 'rapier2d'
                    ! cargo tree --locked -p quasar-physics --no-default-features --features dim2 -e normal | grep -q 'rapier3d'
                    cargo tree --locked -p quasar-physics --no-default-features --features dim3 -e normal | grep -q 'rapier3d'
                    ! cargo tree --locked -p quasar-physics --no-default-features --features dim3 -e normal | grep -q 'rapier2d'
                    cargo tree --locked -p quasar-nav --no-default-features --features tilemap -e normal | (! grep -Eq 'quasar-render-2d|vulkanic-gal')
                    cargo tree --locked -p quasar-animation --features sprite -e normal | (! grep -Eq 'vulkanic-gal|shaderc')
                    cargo tree --locked -p quasar-ui -e normal | (! grep -Eq 'quasar-render-2d|vulkanic-gal|quasar-input|quasar-config')
                    cargo tree --locked -p quasar-ui --features render2d -e normal | grep -q 'quasar-render-2d'
                    cargo tree --locked -p quasar-text -e normal | (! grep -Eq 'quasar-render-2d|vulkanic-gal|quasar-window|quasar-input|quasar-ui')
                    cargo tree --locked -p quasar-render-2d -e normal | (! grep -q 'quasar-text')
                    cargo tree --locked -p quasar-tilemap --features lights -e normal | (! grep -Eq 'quasar-(ecs|components|runtime)')
                    cargo tree --locked -p quasar-audio -e normal | (! grep -q 'symphonia')
                    cargo tree --locked -p quasar-pictures -e normal | (! grep -Eq 'image-webp|gif')
                """,
            ),
            step("RUSTDOCFLAGS='-D warnings' cargo doc --workspace --no-deps --locked", 1.5),
        ],
    ),
    (
        "retro-2d",
        [
            named(
                "Headless indexed rendering and incremental tilemap feature matrix",
                """
                    cargo test --locked -p quasar-render-2d --no-default-features
                    cargo test --locked -p quasar-render-2d --no-default-features --features assets
                    cargo test --locked -p quasar-tilemap --no-default-features
                    cargo test --locked -p quasar-tilemap --no-default-features --features render-2d
                    cargo test --locked -p quasar-tilemap --no-default-features --features png
                    cargo test --locked -p quasar-tilemap --no-default-features --features lights,liquid
                    cargo clippy --locked -p quasar-tilemap -p quasar-render-2d --all-targets --features quasar-tilemap/lights,quasar-render-2d/lights -- -D warnings
                    cargo test --locked -p tilequest --no-default-features
                    cargo check --locked -p quasar-render-2d --no-default-features --features gpu
                    cargo check --locked -p quasar-render-2d --no-default-features --features gpu,vulkan
                    cargo check --locked -p quasar-render-2d --no-default-features --features gpu,metal,dx12
                    cargo check --locked -p quasar-render-2d --no-default-features --features gpu,gles
                """,
            ),
            named(
                "Native Vulkan indexed pixels, palette lifetimes and shared atlases",
                "WGPU_BACKEND=vulkan cargo test --locked -p quasar-render-2d --all-features -p quasar-composition -p tilequest --lib -- --include-ignored --test-threads=1",
            ),
            named(
                "GLES rendering or explicit upstream capability error",
                "WGPU_BACKEND=gl WGPU_VALIDATION_INDIRECT_CALL=0 cargo test --locked -p quasar-render-2d --all-features --lib gpu_backend_capability_errors_are_explicit -- --ignored --test-threads=1 --nocapture",
            ),
            named(
                "CPU-only retro example and GPU example parity",
                """
                    cargo run --locked -p tilequest --no-default-features --example retro -- /tmp/quasar-retro-cpu.png
                    cargo run --locked -p tilequest --example retro -- --gpu /tmp/quasar-retro-gpu.png
                """,
            ),
        ],
    ),
    (
        "gpu-composition",
        [
            named(
                "Run GPU lifetime and pixel tests",
                """
                    xvfb-run -a cargo test --locked -p quasar-composition -p quasar-render-2d -p tilequest -p vulkanic-gal -p pong --lib -- --include-ignored --test-threads=1
                    cargo test --locked -p quasar-render-3d --all-features --test post --test skinning --test primitives -- --include-ignored --test-threads=1
                    cargo test --locked -p quasar-frame --features vulkan,png --test native -- --include-ignored --test-threads=1
                """,
            ),
            named(
                "Test quasar-ui shared-GAL rendering",
                "xvfb-run -a cargo test --locked -p quasar-ui --all-features --test render --test icons --test pictures -- --ignored --test-threads=1",
            ),
            named(
                "Check native re-export and renderer conformance",
                """
                    xvfb-run -a cargo test --locked -p quasar-render-3d --all-features --tests -- --include-ignored --test-threads=1
                    cargo test --locked -p quasar-frame -p quasar-profile --features quasar-frame/vulkan --tests -- --ignored --test-threads=1
                """,
            ),
            named(
                "Exercise native resize and failed-frame recovery",
                "xvfb-run -a cargo run --locked -p quasar-composition -- --frames 40 --exercise-window",
            ),
            named(
                "Exercise native Pong window recovery",
                "xvfb-run -a cargo run --locked -p pong -- --autoplay --no-save --smoke-frames 30 --exercise-window",
            ),
            named(
                "Exercise native tilemap window recovery",
                "xvfb-run -a cargo run --locked -p tilequest -- --autoplay --smoke-frames 40 --exercise-window",
            ),
            named(
                "Exercise native quasar-app lifecycle",
                "xvfb-run -a cargo run --locked -p quasar-app --example desktop",
            ),
            named(
                "Exercise quasar-app headless lifecycle",
                "cargo run --locked -p quasar-app --example desktop -- --headless",
            ),
            named(
                "Exercise runner stress harness",
                """
                    cargo run --locked -p app-stress -- --headless --ticks 120
                    xvfb-run -a cargo run --locked -p app-stress -- --frames 40 --exercise-window
                """,
            ),
            named(
                "Exercise deterministic simulation replay",
                "cargo run --locked -p quasar-sim --example replay",
            ),
            named(
                "Exercise Starfall headless replay and screenshot",
                """
                    cargo run --locked -p starfall -- --headless --ticks 120 --record /tmp/starfall.json
                    cargo run --locked -p starfall -- --headless --replay /tmp/starfall.json
                    cargo run --locked -p starfall -- --headless --ticks 30 --screenshot /tmp/starfall.png
                """,
            ),
            named(
                "Test shared 3D+2D Starfall rendering",
                "xvfb-run -a cargo test --locked -p starfall --test render -- --ignored --test-threads=1",
            ),
            named(
                "Exercise Starfall benchmark",
                "xvfb-run -a cargo run --locked -p starfall -- --benchmark --benchmark-frames 30 --benchmark-file /tmp/starfall-profile.json",
            ),
            named(
                "Exercise Falling Sand headless simulation and screenshot",
                """
                    cargo run --locked -p falling-sand -- --headless --ticks 240 --autoplay
                    cargo run --locked -p falling-sand -- --headless --ticks 120 --autoplay --screenshot /tmp/falling-sand.png
                """,
            ),
            named(
                "Test Falling Sand shared-GAL rendering",
                "xvfb-run -a cargo test --locked -p falling-sand --test sand -- --ignored --test-threads=1",
            ),
            named(
                "Exercise Falling Sand benchmark",
                "xvfb-run -a cargo run --locked -p falling-sand -- --benchmark --benchmark-frames 20 --benchmark-file /tmp/falling-sand-profile.json",
            ),
            named(
                "Exercise Physics Playground headless simulation and screenshot",
                """
                    cargo run --locked -p physics-playground -- --headless --ticks 240 --autoplay
                    cargo run --locked -p physics-playground -- --headless --ticks 120 --autoplay --screenshot /tmp/physics-playground.png
                """,
            ),
            named(
                "Test Nightwatch shape-aware scene on native wgpu Vulkan",
                """
                    xvfb-run -a cargo test --locked -p nightwatch --test render -- --ignored --test-threads=1
                    cargo run --locked -p nightwatch --no-default-features --features graphics -- --headless --ticks 30 --autoplay --no-audio --resolution 640x360 --screenshot /tmp/nightwatch-graphics-headless.png
                """,
            ),
            named(
                "Test Physics Playground shared-GAL rendering",
                "xvfb-run -a cargo test --locked -p physics-playground --test playground -- --ignored --test-threads=1",
            ),
            named(
                "Exercise Physics Playground benchmark",
                "xvfb-run -a cargo run --locked -p physics-playground -- --benchmark --benchmark-frames 20 --benchmark-file /tmp/physics-playground-profile.json",
            ),
            named(
                "Exercise native software-framebuffer presentation",
                "xvfb-run -a cargo run --locked -p framebuffer -- --frames 30 --exercise-window",
            ),
            named(
                "Render a headless software-framebuffer screenshot",
                "xvfb-run -a cargo run --locked -p framebuffer -- --headless --screenshot /tmp/framebuffer.png",
            ),
            named(
                "Render deterministic offline audio",
                "cargo run --locked -p audio-example -- --offline /tmp/audio-example.wav --benchmark /tmp/audio-benchmark.json",
            ),
        ],
    ),
    (
        "voxel",
        [
            named(
                "Test voxel crates and adapters across features",
                """
                    cargo test --locked -p quasar-voxel
                    cargo test --locked -p quasar-liquid
                    cargo test --locked -p quasar-outdoors
                    cargo test --locked -p quasar-particles
                    cargo test --locked -p quasar-voxel --no-default-features
                    cargo test --locked -p quasar-voxel --all-features
                    cargo test --locked -p quasar-voxel-mesh
                    cargo test --locked -p quasar-voxel-mesh --all-features
                    cargo test --locked -p quasar-voxel-view
                    cargo test --locked -p quasar-voxel-view --all-features
                    cargo test --locked -p quasar-physics --features voxel
                    cargo test --locked -p quasar-nav --features voxel
                    cargo test --locked -p quasar-assets --features voxel
                    cargo clippy --locked -p quasar-liquid --all-targets -- -D warnings
                    cargo clippy --locked -p quasar-outdoors --all-targets -- -D warnings
                    cargo clippy --locked -p quasar-particles --all-targets -- -D warnings
                    cargo clippy --locked -p quasar-voxel --all-targets --all-features -- -D warnings
                    cargo clippy --locked -p quasar-voxel --all-targets --no-default-features -- -D warnings
                    cargo clippy --locked -p quasar-voxel-mesh --all-targets --all-features -- -D warnings
                    cargo clippy --locked -p quasar-voxel-view --all-targets --all-features -- -D warnings
                    cargo clippy --locked -p quasar-physics --all-targets --features voxel -- -D warnings
                    cargo clippy --locked -p quasar-nav --all-targets --features voxel -- -D warnings
                    cargo clippy --locked -p quasar-assets --all-targets --features voxel -- -D warnings
                    cargo clippy --locked -p voxel-blocks --all-targets --no-default-features -- -D warnings
                    cargo clippy --locked -p voxel-drift --all-targets --no-default-features -- -D warnings
                """,
                2.5,
            ),
            # Without link-time optimisation: it is done again for each of the
            # test programs, which took 16 to 26 minutes. The steps below and
            # the budgets run the examples as they ship, with it.
            named(
                "Test the voxel examples, optimised",
                """
                    CARGO_PROFILE_RELEASE_LTO=false cargo test --locked --release -p voxel-blocks
                    CARGO_PROFILE_RELEASE_LTO=false cargo test --locked --release -p voxel-drift
                """,
                6,
            ),
            named(
                "Check voxel core layers have no graphics dependencies",
                "for crate in quasar-voxel quasar-voxel-mesh quasar-voxel-view; do cargo tree --locked -p $crate --all-features -e normal | (! grep -Eq 'vulkanic-gal|wgpu|quasar-render|quasar-window|quasar-frame'); done",
            ),
            named(
                "Run voxel core and extraction benchmarks against the spec targets",
                """
                    cargo run --locked --release -p quasar-voxel --example voxel_benchmark -- --check
                    cargo run --locked --release -p quasar-voxel --example propagation_benchmark -- --check
                    cargo run --locked --release -p quasar-voxel --features liquid --example liquid_benchmark -- --check
                    cargo run --locked --release -p quasar-voxel-world --example grid_light_benchmark -- --check
                    cargo run --locked --release -p quasar-voxel-mesh --example mesh_benchmark -- --check
                    cargo run --locked --release -p quasar-voxel-view --example traversal_benchmark -- --check
                    CARGO_PROFILE_RELEASE_LTO=off cargo run --locked --release -p quasar-voxel-view --example traversal_benchmark -- --check
                    cargo run --locked --release -p quasar-voxel-view --example streaming_walk_benchmark -- --check
                """,
                0.7,
            ),
            named(
                "Test the voxel renderer on native wgpu Vulkan",
                """
                    cargo test --locked -p quasar-render-3d --features glsl --test records --test models -- --ignored --test-threads=1
                    cargo test --locked -p quasar-render-voxel --test render -- --ignored --test-threads=1
                    cargo test --locked -p quasar-render-voxel --test cell_light --test order -- --ignored --test-threads=1
                    cargo test --locked -p quasar-render-voxel --features glsl,spirv --test pass -- --ignored --test-threads=1
                    cargo run --locked --release -p quasar-render-3d --example model_benchmark -- --check
                    cargo run --locked --release -p quasar-render-voxel --example render_benchmark -- --check
                    cargo run --locked --release -p quasar-render-voxel --example pass_benchmark -- --check
                """,
                2.5,
            ),
            named(
                "Exercise the voxel examples headless with screenshots, then their native benchmarks",
                """
                    cargo run --locked --release -p voxel-blocks -- --headless --ticks 600 --autoplay --radius 6 --screenshot /tmp/voxel-blocks.png --benchmark-file /tmp/voxel-blocks.json
                    cargo run --locked --release -p voxel-blocks -- --headless --ticks 60 --radius 4 --far 4 --screenshot /tmp/voxel-blocks-far.png
                    cargo run --locked --release -p voxel-blocks -- --headless --ticks 60 --radius 4 --far 3 --pipeline examples/voxel-blocks/assets/pipelines/dusk/pipeline.json --screenshot /tmp/voxel-blocks-dusk.png
                    cargo run --locked --release -p voxel-drift -- --headless --ticks 600 --autoplay --screenshot /tmp/voxel-drift.png --benchmark-file /tmp/voxel-drift.json
                    xvfb-run -a cargo run --locked --release -p voxel-blocks -- --benchmark --benchmark-frames 30 --benchmark-file /tmp/voxel-blocks-profile.json
                    xvfb-run -a cargo run --locked --release -p voxel-drift -- --benchmark --benchmark-frames 30 --benchmark-file /tmp/voxel-drift-profile.json
                """,
                3,
            ),
        ],
    ),
    (
        "engine",
        [
            named(
                "Test the engine layer crates",
                """
                    cargo test --locked -p quasar-ecs -p quasar-runtime -p quasar-test -p quasar-tools -p quasar-reflect -p quasar -p engine-hello -p editor-hello -p editor-hello-editor -p voxel-blocks-editor
                    cargo test --locked -p quasar-components
                    cargo test --locked -p quasar-components --all-features
                    cargo test --locked -p quasar-world --all-features
                    cargo test --locked -p quasar-voxel-world --all-features
                    cargo test --locked -p host-driven -p quasar-replicate --all-features
                    cargo clippy --locked -p quasar-replicate --all-targets -- -D warnings
                    cargo test --locked -p quasar-test --all-features
                    for f in check voxel; do cargo clippy --locked -p quasar-test --all-targets --features $f -- -D warnings || exit 1; done
                    cargo test --locked -p quasar-memory --all-features
                    cargo test --locked -p quasar-ecs --all-features
                    cargo test --locked -p quasar-scene
                    cargo test --locked -p quasar-reflect -p quasar-scene --all-features
                    cargo test --locked -p quasar-ecs --no-default-features
                    cargo test --locked -p quasar-runtime --no-default-features
                    cargo test --locked -p quasar-workspace-checks
                """,
                4,
            ),
            named(
                "Test and lint the game systems",
                """
                    cargo test --locked -p quasar-systems --all-features
                    for f in physics-2d physics-3d vehicles physics-2d,navigation physics-3d,navigation tilemap tilemap,liquid physics-2d,tilemap sprites particles scenes scene-tools saves save-tools saves,voxel saves,tilemap content content-tools content,voxel content,saves multiplayer multiplayer-tools multiplayer,voxel multiplayer,tilemap multiplayer,terrain sprites sound sound-device ui voxel voxel-tools; do cargo clippy --locked -p quasar-systems --all-targets --features $f -- -D warnings || exit 1; done
                    cargo run --locked --release -p quasar-memory --example memory_benchmark -- --quick
                    cargo run --locked --release -p quasar-world --example graph_benchmark -- --check
                    cargo run --locked --release -p quasar-components --example behaviour_benchmark -- --check
                    cargo test --locked -p quasar-terrain
                """,
                6,
            ),
            named(
                "Test the editor",
                """
                    cargo test --locked -p quasar-editor --all-features
                    cargo test --locked -p quasar-editor --features terminal --test code_panels -- --ignored
                    xvfb-run -a cargo test --locked -p quasar-editor --all-features --test gui --test golden -- --include-ignored --test-threads=1
                    xvfb-run -a cargo run --locked -p quasar-editor --features gui -- gui --scene /tmp/quasar-editor-smoke.scene.json --frames 30
                """,
                3.5,
            ),
            named(
                "Test and lint the example games",
                """
                    cargo test --locked -p island-chase -- --include-ignored --test-threads=1
                    cargo clippy --locked -p island-chase --all-targets -- -D warnings
                    cargo test --locked -p cellar-key -- --include-ignored --test-threads=1
                    cargo clippy --locked -p cellar-key --all-targets -- -D warnings
                    cargo test --locked -p delve -- --include-ignored --test-threads=1
                    cargo clippy --locked -p delve --all-targets -- -D warnings
                    cargo test --locked -p terra-nova -- --include-ignored --test-threads=1
                    cargo clippy --locked -p terra-nova --all-targets -- -D warnings
                    cargo test --locked -p sunroom -- --include-ignored --test-threads=1
                    cargo clippy --locked -p sunroom --all-targets -- -D warnings
                    cargo test --locked -p gearworks -- --include-ignored --test-threads=1
                    cargo clippy --locked -p gearworks --all-targets -- -D warnings
                    cargo test --locked -p outpost -- --include-ignored --test-threads=1
                    cargo clippy --locked -p outpost --all-targets -- -D warnings
                """,
                7,
            ),
            named(
                "Test the render graph",
                """
                    xvfb-run -a cargo test --locked -p quasar-render-graph -p quasar-render-standard --all-features -- --include-ignored --test-threads=1
                """,
                3.5,
            ),
            named(
                "Lint the engine layer crates",
                """
                    cargo clippy --locked -p quasar-ecs -p quasar-ecs-macros -p quasar-runtime -p quasar-test -p quasar-tools -p quasar-reflect -p quasar-scene -p quasar-components -p quasar-world -p quasar-voxel-world -p quasar-render-graph -p quasar-render-standard -p quasar-replicate -p quasar-systems -p quasar-editor -p quasar-memory -p host-driven -p quasar -p engine-hello -p editor-hello -p editor-hello-editor -p voxel-blocks-editor --all-targets --all-features -- -D warnings
                    cargo clippy --locked -p quasar-ecs -p quasar-runtime --all-targets --no-default-features -- -D warnings
                    cargo clippy --locked -p quasar-editor --all-targets --features content -- -D warnings
                """,
                2,
            ),
            named(
                "Check the umbrella crate's features one at a time",
                "for f in core math input window app jobs sim config storage desktop-services icons pictures jpeg webp gif bmp document syntax syntax-grammars lsp terminal process assets diagnostics profile spatial physics physics-2d physics-3d physics-2d,navigation vehicles animation nav text system-fonts text-view text-view,ui,render-2d ui game-ui audio mp3 flac aac sound net gal frame render-2d render-3d tilemap particles lights-2d terrain sky water voxel voxel-mesh voxel-bevel voxel-view render-voxel tools reflect scene components systems world voxel-world render-graph render render,terrain render,sky render,water render,tilemap render,particles render,lights-2d render,tilemap,liquid render,spirv replicate streams editor editor-gui editor-tools memory test check check,voxel-world; do cargo check --locked -p quasar --no-default-features --features $f || exit 1; done",
                1.5,
            ),
            named(
                "Run the voxel fixture's engine gates",
                """
                    cargo test --locked -p voxel-blocks --test runtime_replay
                    cargo test --locked -p voxel-blocks --test conformance
                    xvfb-run -a cargo test --locked -p voxel-blocks --test render -- --include-ignored --test-threads=1
                    cargo test --locked -p voxel-blocks --test editor
                    cargo test --locked -p voxel-blocks-editor --test world -- --include-ignored
                    cargo test --locked -p voxel-blocks --test editor_stress -- --ignored --nocapture
                    cargo run --locked -p voxel-blocks -- --server --autoplay --ticks 200
                    cargo test --locked -p voxel-blocks --test together
                    cargo test --locked -p voxel-blocks --test server_loop
                    cargo test --locked -p voxel-blocks --test packs
                    cargo run --locked -p voxel-blocks -- --headless --ticks 60 --radius 2 --pack examples/voxel-blocks/tests/packs/brighter
                    (cargo run --locked -p voxel-blocks -- --headless --host 47811 --ticks 900 --radius 2 & host=$!; sleep 3; cargo run --locked -p voxel-blocks -- --headless --join 127.0.0.1:47811 --autoplay --ticks 200 --radius 2 && wait $host)
                """,
                4.5,
            ),
            named(
                "Run the shooter fixture's and other engine gates",
                """
                    cargo test --locked -p nightwatch --no-default-features --test brush --test map --test slots
                    cargo run --locked -p quasar-render-standard --example own_step -- /tmp/own-step.png
                    cargo test --locked -p nightwatch --no-default-features --test editor
                    for f in voxel gui,voxel tilemap animation; do cargo clippy --locked -p quasar-editor --all-targets --features $f -- -D warnings || exit 1; done
                    xvfb-run -a cargo test --locked -p nightwatch --test props -- --include-ignored --nocapture --test-threads=1
                    cargo test --locked -p pong --bin pong scripted
                    cargo test --locked -p nightwatch --no-default-features --test net
                    cargo test --locked -p quasar-config --features content,toml --test packs
                    cargo run --locked -p nightwatch --no-default-features -- --net-bots 64 --ticks 300
                    cargo test --locked -p quasar-jobs --test scaling
                """,
                3.5,
            ),
            named(
                "Run the engine examples headless",
                """
                    cargo run --locked -p engine-hello
                    cargo run --locked -p editor-hello -- --ticks 20
                    cargo run --locked -p quasar-runtime --example runtime-headless
                    cargo build --locked -p quasar-tools --example remote
                    target/debug/engine-hello --remote 127.0.0.1:7799 & PID=$!
                    sleep 1
                    OUT=$(target/debug/examples/remote 127.0.0.1:7799 '{"cmd":"ping"}' '{"cmd":"step","ticks":5}' '{"cmd":"quit"}')
                    echo "$OUT"
                    case "$OUT" in *'"result":"pong"'*) ;; *) kill $PID; exit 1;; esac
                    wait $PID
                    cargo run --locked -p host-driven -- --frames 20
                """,
            ),
        ],
    ),
    ("budgets", budget_steps()),
    (
        "wiki",
        [
            named(
                "Check and build the wiki (docs/, mkdocs.yml)",
                "python3 tools/run_wiki.py build",
            ),
        ],
    ),
]


def shard_of(steps: list[Step], shard: int, shards: int) -> list[Step]:
    """Part `shard` (from 1) of `shards` equally long parts: the longest step
    first, each to the part with the least to do. The order stays."""
    parts: list[list[int]] = [[] for _ in range(shards)]
    totals = [0.0] * shards
    for index in sorted(range(len(steps)), key=lambda index: -steps[index][2]):
        least = totals.index(min(totals))
        parts[least].append(index)
        totals[least] += steps[index][2]
    return [steps[index] for index in sorted(parts[shard - 1])]


def self_test() -> None:
    """The workflow's jobs together run every step of every section once."""
    for _, steps in SECTIONS:
        for shards in range(1, 8):
            parts = [one for shard in range(1, shards + 1) for one in shard_of(steps, shard, shards)]
            assert sorted(parts) == sorted(steps)
    everything = sorted((name, label) for name, steps in SECTIONS for label, _, _ in steps)
    assert len(set(everything)) == len(everything), "two steps of a section have the same label"
    jobs = re.findall(r"\{ name: .*?, args: (.*?)(?:, save: true)? \}", WORKFLOW.read_text())
    assert len(jobs) == WORKFLOW.read_text().count("args: -s"), "a job was not understood"
    run = []
    for job in jobs:
        words = shlex.split(job)
        shard, shards = 1, 1
        if "--shard" in words:
            shard, shards = (int(part) for part in words[words.index("--shard") + 1].split("/"))
        wanted = [value for flag, value in zip(words, words[1:]) if flag == "-s"]
        for name, steps in SECTIONS:
            if name in wanted:
                run += [(name, label) for label, _, _ in shard_of(steps, shard, shards)]
    missing = sorted(set(everything) - set(run))
    assert not missing, f"no job of {WORKFLOW.name} runs {missing}"
    assert sorted(run) == everything, f"two jobs of {WORKFLOW.name} run the same step"
    print(f"full_checks.py self-test passed: {len(jobs)} jobs run {len(run)} steps")


def prepare(script: str) -> tuple[str | None, str]:
    """`script` runnable here, or None and the reason it is skipped."""
    # CI's `python` is this interpreter.
    script = "\n".join(
        sys.executable + line[len("python"):] if line.startswith("python ") else line
        for line in script.split("\n")
    )
    if "xvfb-run" not in script or shutil.which("xvfb-run"):
        return script, ""
    # A forced X11 scale factor is only meaningful on Xvfb's unmanaged display;
    # a desktop window manager constrains the scaled resizes it checks.
    if "WINIT_X11_SCALE_FACTOR" in script:
        return None, "needs xvfb-run"
    if os.environ.get("DISPLAY") or os.environ.get("WAYLAND_DISPLAY"):
        return script.replace("xvfb-run -a ", ""), ""
    return None, "no display"


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("-s", "--section", action="append", help="run only these sections")
    parser.add_argument("--keep-going", action="store_true", help="continue after a failing step")
    parser.add_argument("--list", action="store_true", help="list sections and steps")
    parser.add_argument(
        "--shard",
        metavar="K/N",
        help="run only part K of N equally long parts of each selected section",
    )
    parser.add_argument(
        "--clean-below",
        type=float,
        metavar="GB",
        help="run `cargo clean` before a step when the disk has less than GB gigabytes free",
    )
    parser.add_argument(
        "--clean-between",
        action="store_true",
        help="run `cargo clean` after each section (keeps target/ small on space-limited machines)",
    )
    parser.add_argument("--self-test", action="store_true", help="check that the workflow runs every step")
    args = parser.parse_args()
    if args.self_test:
        self_test()
        return 0
    names = [name for name, _ in SECTIONS]
    for wanted in args.section or []:
        if wanted not in names:
            parser.error(f"unknown section {wanted!r}; choose from {', '.join(names)}")
    shard, shards = 1, 1
    if args.shard:
        try:
            shard, shards = (int(part) for part in args.shard.split("/"))
        except ValueError:
            parser.error("--shard takes K/N, for example 2/3")
        if not 1 <= shard <= shards:
            parser.error("--shard K/N needs 1 <= K <= N")
    failed: list[str] = []
    skipped: list[str] = []
    for name, steps in SECTIONS:
        if args.section and name not in args.section:
            continue
        for label, script, _ in shard_of(steps, shard, shards):
            if args.list:
                print(f"{name}: {label}")
                continue
            if args.clean_below is not None:
                free_gb = shutil.disk_usage(ROOT).free / 1e9
                if free_gb < args.clean_below:
                    print(f"== {free_gb:.1f} GB free: cargo clean", flush=True)
                    subprocess.run(["cargo", "clean"], cwd=ROOT, check=False)
            runnable, reason = prepare(script)
            if runnable is None:
                skipped.append(f"{name}: {label} ({reason})")
                print(f"== skip ({reason}) {name}: {label}", flush=True)
                continue
            print(f"== {name}: {label}", flush=True)
            result = subprocess.run(["bash", "-euo", "pipefail", "-c", runnable], cwd=ROOT)
            if result.returncode != 0:
                failed.append(f"{name}: {label}")
                print(f"!! failed ({result.returncode}): {name}: {label}", flush=True)
                if not args.keep_going:
                    break
        if failed and not args.keep_going:
            break
        if args.clean_between and not args.list:
            subprocess.run(["cargo", "clean"], cwd=ROOT, check=False)
    if args.list:
        return 0
    for one in skipped:
        print(f"skipped: {one}")
    for one in failed:
        print(f"FAILED: {one}")
    print("full checks passed" if not failed else f"{len(failed)} step(s) failed")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
