#!/usr/bin/env python3
"""Checks fixture frame-time and memory budgets.

Each `examples/<fixture>/budgets.json` lists runs of the fixture's release
binary and the most each metric may reach:

    {
      "package": "voxel-blocks",
      "build": ["--no-default-features"],
      "runs": [
        {"name": "headless", "args": ["--headless", "--ticks", "600"],
         "budgets": {"tick_p99_ms": 12.0, "heap_peak_mb": 400}}
      ]
    }

A run may give `"command"` (a program and its arguments, from the
repository root) instead of `args` to measure something other than the
fixture binary, such as a build (`tools/editor_relink.py`).

A run with `"display": true` opens a window: it runs on the current display,
or under `xvfb-run` without one, and only when every kind of metric is
checked. `"env"` sets environment variables for a run.

Metrics come from `key=value` numbers the fixture prints (the last value of
a key wins; `QUASAR_MEMORY_REPORT=1` makes fixtures print `heap_peak_mb`),
plus `rss_peak_mb` (the process's peak resident set) and `wall_s`. A metric
with `_mb` in its name is a memory budget; `_ms` (or ending `_s`) a time
budget. Any
metric over budget, or missing, fails the check. A JSON report goes to
`target/budgets.json`.

    python3 tools/check_budgets.py                 # every fixture, every metric
    python3 tools/check_budgets.py --kind memory   # memory budgets only (CI)
    python3 tools/check_budgets.py --only nightwatch
    python3 tools/check_budgets.py --self-test     # the comparison logic
"""
from __future__ import annotations

import argparse
import json
import os
import re
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
NUMBER = re.compile(r"(?:^|\s)([a-z][a-z0-9_]*)=(-?[0-9]+(?:\.[0-9]+)?)(?=\s|$)")
TOKEN = re.compile(r"(?:^|\s)([a-z][a-z0-9_]*)=(\S+)")


def kind_of(metric: str) -> str:
    if "_mb" in metric:
        return "memory"
    if "_ms" in metric or metric.endswith("_s"):
        return "time"
    return "other"


def parse_metrics(stdout: str) -> dict[str, float]:
    metrics: dict[str, float] = {}
    for line in stdout.splitlines():
        for key, value in NUMBER.findall(line):
            metrics[key] = float(value)
    return metrics


def parse_tokens(stdout: str) -> dict[str, str]:
    tokens: dict[str, str] = {}
    for line in stdout.splitlines():
        for key, value in TOKEN.findall(line):
            tokens[key] = value
    return tokens


def compare(budgets: dict[str, float], metrics: dict[str, float], kind: str) -> list[dict]:
    """One row per checked budget: metric, limit, value, ok."""
    rows = []
    for metric, limit in sorted(budgets.items()):
        if kind != "all" and kind_of(metric) != kind:
            continue
        value = metrics.get(metric)
        rows.append(
            {
                "metric": metric,
                "limit": float(limit),
                "value": value,
                "ok": value is not None and value <= float(limit),
            }
        )
    return rows


def on_a_display(argv: list[str]) -> list[str]:
    """The command with a virtual display, if there is no real one."""
    if os.environ.get("DISPLAY") or os.environ.get("WAYLAND_DISPLAY"):
        return argv
    return ["xvfb-run", "-a", *argv]


def run_command(argv: list[str], extra_env: dict[str, str]) -> tuple[int, str, dict[str, float]]:
    """Runs a program; returns its exit code, output and metrics."""
    env = dict(os.environ, QUASAR_MEMORY_REPORT="1", **extra_env)
    started = time.monotonic()
    process = subprocess.Popen(
        argv,
        cwd=ROOT,
        env=env,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
    )
    assert process.stdout is not None
    stdout = process.stdout.read()
    extra = {}
    if hasattr(os, "wait4"):
        # Reap the child ourselves to get its own peak RSS (Linux reports
        # KiB, macOS bytes).
        _, status, usage = os.wait4(process.pid, 0)
        process.returncode = os.waitstatus_to_exitcode(status)
        scale = 1.0 if sys.platform == "darwin" else 1024.0
        extra["rss_peak_mb"] = usage.ru_maxrss * scale / 1048576.0
    else:
        process.wait()
    extra["wall_s"] = time.monotonic() - started
    metrics = parse_metrics(stdout)
    metrics.update(extra)
    return process.returncode, stdout, metrics


def self_test() -> None:
    out = "voxel-blocks settle_ms=812.4 tick_p99_ms=3.250\nx memory heap_peak_mb=120.5 allocations=9\n"
    metrics = parse_metrics(out)
    assert metrics == {
        "settle_ms": 812.4,
        "tick_p99_ms": 3.25,
        "heap_peak_mb": 120.5,
        "allocations": 9.0,
    }, metrics
    budgets = {"tick_p99_ms": 4.0, "heap_peak_mb": 100.0, "settle_ms": 1000}
    rows = {r["metric"]: r for r in compare(budgets, metrics, "all")}
    assert rows["tick_p99_ms"]["ok"] and rows["settle_ms"]["ok"]
    assert not rows["heap_peak_mb"]["ok"], "a regression over budget fails"
    assert [r["metric"] for r in compare(budgets, metrics, "memory")] == ["heap_peak_mb"]
    missing = compare({"server_ms_mean": 1.0}, metrics, "all")
    assert not missing[0]["ok"], "a missing metric fails"
    assert kind_of("rss_peak_mb") == "memory" and kind_of("wall_s") == "time"
    print("budget self-test passed")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--kind", choices=["all", "memory", "time"], default="all")
    parser.add_argument("--only", action="append", default=[], help="fixture package names")
    parser.add_argument("--no-build", action="store_true", help="use existing release binaries")
    parser.add_argument("--self-test", action="store_true")
    parser.add_argument(
        "--scale",
        type=float,
        default=1.0,
        help="multiply every budget (a tiny scale must fail: proves regressions are caught)",
    )
    args = parser.parse_args()
    if args.self_test:
        self_test()
        return 0

    files = sorted(ROOT.glob("examples/*/budgets.json"))
    report = []
    failed = False
    for file in files:
        spec = json.loads(file.read_text())
        package = spec["package"]
        if args.only and package not in args.only:
            continue
        # Runs with no budget of the kind asked for are skipped (and a
        # fixture with none is not built).
        runs = [
            r for r in spec["runs"]
            if args.kind == "all"
            or not r.get("display") and any(kind_of(m) == args.kind for m in r["budgets"])
        ]
        if not runs:
            continue
        if not args.no_build:
            build = ["cargo", "build", "--locked", "--release", "-p", package, *spec.get("build", [])]
            print("+", " ".join(build), flush=True)
            subprocess.run(build, cwd=ROOT, check=True)
        binary = ROOT / "target" / "release" / spec.get("binary", package)
        outputs: dict[str, str] = {}
        for run in runs:
            print(f"== {package}: {run['name']}", flush=True)
            argv = run["command"] if "command" in run else [str(binary), *run["args"]]
            if run.get("display"):
                argv = on_a_display(argv)
            code, stdout, metrics = run_command(argv, run.get("env", {}))
            if code != 0:
                print(stdout)
                print(f"FAILED: {package} {run['name']} exited with {code}")
                failed = True
                continue
            outputs[run["name"]] = stdout
            budgets = {k: v * args.scale for k, v in run["budgets"].items()}
            rows = compare(budgets, metrics, args.kind)
            # Runs that must reproduce another run exactly (for example the
            # same world on more worker threads).
            same = run.get("same_as")
            if same:
                mine, theirs = parse_tokens(stdout), parse_tokens(outputs.get(same["run"], ""))
                for key in same["keys"]:
                    ok = key in mine and mine.get(key) == theirs.get(key)
                    print(f"  {key} matches '{same['run']}': {'ok' if ok else 'MISMATCH'}")
                    failed |= not ok
            for r in rows:
                value = "missing" if r["value"] is None else f"{r['value']:.3f}"
                mark = "ok" if r["ok"] else "OVER BUDGET"
                print(f"  {r['metric']:<22} {value:>12} / {r['limit']:<10g} {mark}")
                failed |= not r["ok"]
            report.append({"package": package, "run": run["name"], "metrics": metrics, "checked": rows})
    out = ROOT / "target" / "budgets.json"
    out.parent.mkdir(exist_ok=True)
    out.write_text(json.dumps(report, indent=2) + "\n")
    if not report:
        print("no budget runs matched")
        return 1
    print("budgets " + ("FAILED" if failed else "passed") + f" (report: {out.relative_to(ROOT)})")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
