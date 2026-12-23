#!/usr/bin/env python3
"""Run TLC model checker on golden-path TLA+ specs and broken counterexample configs.

For each selected golden path in golden-paths/registry.json:
  1. Runs TLC against specConfig  -> MUST PASS (exit 0, no error found).
  2. Runs TLC against every entry of brokenConfigs -> each MUST FAIL with a violation of
     exactly the invariant that entry names, proving TLC catches that bug on its own.

A broken config turns on exactly one constant of specConfig and checks only TypeOK and the
invariant it names, so a config that breaks several invariants cannot hide one that never fails.
Every Allow* constant of specConfig must be turned on by at least one broken config, and every
invariant specConfig checks (other than TypeOK) must be named by at least one broken config.
"""

from __future__ import annotations

import argparse
import concurrent.futures
import hashlib
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import urllib.request
from pathlib import Path

TLA_RELEASE_URL = "https://github.com/tlaplus/tlaplus/releases/download/v1.7.4/tla2tools.jar"
# Pinned SHA-256 of immutable stable tlaplus v1.7.4 ("Xenophanes", 2024-08-05) tla2tools.jar.
TLA_JAR_SHA256 = "936a262061c914694dfd669a543be24573c45d5aa0ff20a8b96b23d01e050e88"


def repo_root(explicit: str | None = None) -> Path:
    if explicit:
        return Path(explicit).resolve()
    proc = subprocess.run(
        ["git", "rev-parse", "--show-toplevel"],
        cwd=Path.cwd(),
        capture_output=True,
        text=True,
    )
    if proc.returncode == 0 and proc.stdout.strip():
        return Path(proc.stdout.strip()).resolve()
    return Path(__file__).resolve().parents[2]


def find_java() -> str:
    java_home = os.environ.get("JAVA_HOME")
    if java_home:
        candidate = Path(java_home) / "bin" / "java"
        if candidate.is_file():
            return str(candidate)
    for mac_jdk in (
        Path("/opt/homebrew/opt/openjdk@25/libexec/openjdk.jdk/Contents/Home/bin/java"),
        Path("/opt/homebrew/opt/openjdk/libexec/openjdk.jdk/Contents/Home/bin/java"),
        Path("/opt/homebrew/opt/openjdk@21/libexec/openjdk.jdk/Contents/Home/bin/java"),
        Path("/opt/homebrew/opt/openjdk@17/libexec/openjdk.jdk/Contents/Home/bin/java"),
    ):
        if mac_jdk.is_file():
            return str(mac_jdk)
    found = shutil.which("java")
    if found:
        return found
    raise RuntimeError("No Java executable found. Install OpenJDK 11+ or set JAVA_HOME.")


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for chunk in iter(lambda: f.read(65536), b""):
            h.update(chunk)
    return h.hexdigest()


def ensure_tla_jar(jar_path: Path) -> Path:
    if not jar_path.is_file():
        jar_path.parent.mkdir(parents=True, exist_ok=True)
        print(f"Downloading tla2tools.jar -> {jar_path}", flush=True)
        fd, tmp_name = tempfile.mkstemp(prefix="tla2tools-", suffix=".jar.tmp", dir=str(jar_path.parent))
        os.close(fd)
        tmp = Path(tmp_name)
        try:
            with urllib.request.urlopen(TLA_RELEASE_URL, timeout=60) as resp, tmp.open("wb") as out_f:
                shutil.copyfileobj(resp, out_f)
            downloaded_sha = sha256_file(tmp)
            if downloaded_sha != TLA_JAR_SHA256:
                raise RuntimeError(
                    f"Downloaded tla2tools.jar SHA-256 mismatch: expected {TLA_JAR_SHA256}, got {downloaded_sha}."
                )
            os.replace(tmp, jar_path)
        finally:
            if tmp.exists():
                tmp.unlink()
    actual = sha256_file(jar_path)
    if actual != TLA_JAR_SHA256:
        raise RuntimeError(
            f"tla2tools.jar SHA-256 mismatch at {jar_path}: expected {TLA_JAR_SHA256}, got {actual}. "
            "Delete the corrupt cache or verify the release checksum."
        )
    return jar_path


def parse_cfg(path: Path) -> tuple[str, dict[str, str], list[str]]:
    """SPECIFICATION name, CONSTANTS (name -> value) and INVARIANTS of a TLC config."""
    text = path.read_text(encoding="utf-8")
    spec = re.search(r"^\s*SPECIFICATION\s+(\w+)", text, re.M)
    section = None
    constants: dict[str, str] = {}
    invariants: list[str] = []
    for raw in text.splitlines():
        line = raw.split("\\*", 1)[0].strip()
        if not line:
            continue
        keyword = line.split()[0]
        if keyword in ("SPECIFICATION", "CONSTANTS", "CONSTANT", "INVARIANTS", "INVARIANT", "PROPERTIES", "PROPERTY"):
            section = keyword
            line = line[len(keyword):].strip()
            if not line:
                continue
        if section in ("CONSTANTS", "CONSTANT"):
            m = re.fullmatch(r"(\w+)\s*=\s*(.+)", line)
            if m:
                constants[m.group(1)] = m.group(2).strip()
        elif section in ("INVARIANTS", "INVARIANT"):
            invariants.extend(line.split())
    return (spec.group(1) if spec else ""), constants, invariants


def check_broken_configs(root: Path, entry: dict) -> tuple[list[dict], list[str]]:
    """Validate 1-to-1 brokenConfigs coverage for one golden path."""
    pid = entry["id"]
    errors: list[str] = []
    broken = entry.get("brokenConfigs")
    if not isinstance(broken, list) or not broken:
        return [], [f"[{pid}] golden-paths/registry.json has no brokenConfigs. Fix: name one broken config per invariant."]
    if not all(isinstance(b, dict) for b in broken):
        return [], [f"[{pid}] every brokenConfigs entry must be {{\"config\": ..., \"invariant\": ...}}."]
    ok_spec, ok_consts, ok_invs = parse_cfg(root / entry["specConfig"])
    configs = [b.get("config", "") for b in broken]
    if entry.get("brokenConfig") not in configs:
        errors.append(f"[{pid}] brokenConfig '{entry.get('brokenConfig')}' is not one of its brokenConfigs.")
    if len(set(configs)) != len(configs):
        errors.append(f"[{pid}] a broken config is listed twice in brokenConfigs.")
    flipped: set[str] = set()
    for b in broken:
        rel, inv = b.get("config", ""), b.get("invariant", "")
        label = f"[{pid}] {rel} ({inv})"
        if not rel or not (root / rel).is_file():
            errors.append(f"{label}: config file missing.")
            continue
        if not inv or inv == "TypeOK" or inv not in ok_invs:
            errors.append(f"{label}: the invariant must be one {entry['specConfig']} checks, other than TypeOK.")
        spec, consts, invs = parse_cfg(root / rel)
        if spec != ok_spec or set(consts) != set(ok_consts):
            errors.append(f"{label}: SPECIFICATION and CONSTANTS must be those of {entry['specConfig']}.")
            continue
        changed = [c for c in consts if consts[c] != ok_consts[c]]
        if len(changed) != 1:
            errors.append(f"{label}: must turn on exactly one constant of {entry['specConfig']}, turns on {changed}.")
        flipped.update(changed)
        if sorted(set(invs) - {"TypeOK"}) != [inv]:
            errors.append(f"{label}: must check only TypeOK and {inv}, checks {invs}.")
    named = {b.get("invariant", "") for b in broken}
    for inv in ok_invs:
        if inv != "TypeOK" and inv not in named:
            errors.append(
                f"[{pid}] no broken config names invariant {inv}. "
                "Fix: add an Allow* switch that models the bug it guards and a broken config that turns it on."
            )
    for name, value in ok_consts.items():
        if name.startswith("Allow") and value == "FALSE" and name not in flipped:
            errors.append(f"[{pid}] no broken config turns on {name}. Fix: add one that violates the invariant it guards.")
    return broken, errors


def run_tlc(java_bin: str, jar_path: Path, spec_file: Path, cfg_file: Path, work_dir: Path) -> tuple[int, str]:
    work_dir.mkdir(parents=True, exist_ok=True)
    spec_copy = work_dir / spec_file.name
    cfg_copy = work_dir / cfg_file.name
    shutil.copy2(spec_file, spec_copy)
    shutil.copy2(cfg_file, cfg_copy)
    meta_dir = work_dir / "states"
    jvm_tmp = work_dir / "tmp"
    jvm_tmp.mkdir(parents=True, exist_ok=True)
    cmd = [
        java_bin,
        f"-Djava.io.tmpdir={jvm_tmp}",
        "-Xmx512m",
        "-XX:+UseParallelGC",
        "-cp",
        str(jar_path),
        "tlc2.TLC",
        "-deadlock",
        "-workers",
        "1",
        "-cleanup",
        "-metadir",
        str(meta_dir),
        "-config",
        str(cfg_copy),
        str(spec_copy),
    ]
    proc = subprocess.run(cmd, capture_output=True, text=True, cwd=work_dir, timeout=180)
    output = (proc.stdout or "") + "\n" + (proc.stderr or "")
    return proc.returncode, output


def main() -> int:
    parser = argparse.ArgumentParser(description="Verify golden-path TLA+ specs and broken configs with TLC.")
    parser.add_argument("--paths", default="", help="Comma-separated path IDs (e.g. GP1). Empty = all.")
    parser.add_argument("--repo-root", default=None, help="Repository root directory.")
    parser.add_argument(
        "--jar",
        default=os.environ.get("TLA2TOOLS_JAR", str(Path.home() / ".cache" / "tla" / "tla2tools-v1.7.4.jar")),
        help="Path to tla2tools.jar cache.",
    )
    parser.add_argument(
        "--jobs",
        type=int,
        default=min(max((os.cpu_count() or 2) * 2, 4), 8),
        help="Maximum parallel TLC JVM processes.",
    )
    args = parser.parse_args()

    root = repo_root(args.repo_root)
    registry = json.loads((root / "golden-paths" / "registry.json").read_text(encoding="utf-8"))
    selected = {p.strip().upper() for p in args.paths.split(",") if p.strip()}
    known_ids = {p["id"].upper() for p in registry["paths"]}
    unknown = sorted(selected - known_ids)
    if unknown:
        print(
            f"ERROR: Unknown golden path ID(s): {', '.join(unknown)}. Valid IDs: {', '.join(sorted(known_ids))}",
            file=sys.stderr,
        )
        return 2

    entries = [p for p in registry["paths"] if not selected or p["id"].upper() in selected]
    if not entries:
        print(f"ERROR: No golden paths matched --paths={args.paths!r}", file=sys.stderr)
        return 2

    java_bin = find_java()
    jar_path = ensure_tla_jar(Path(args.jar))

    jobs = max(1, args.jobs)
    failures: list[str] = []
    with tempfile.TemporaryDirectory(prefix="tlc-") as tmp_dir:
        tasks: list[tuple[str, str, dict, Path, Path, Path, str, str]] = []
        for entry in entries:
            pid = entry["id"]
            spec = root / entry["spec"]
            cfg = root / entry["specConfig"]
            broken_configs, config_errors = check_broken_configs(root, entry)
            failures.extend(config_errors)
            tasks.append(("valid", pid, entry, spec, cfg, Path(tmp_dir) / f"{pid}-ok", "", ""))
            for i, item in enumerate(broken_configs):
                broken_rel = item.get("config", "")
                broken = root / broken_rel
                expected = item.get("invariant", "")
                if not broken.is_file():
                    continue
                tasks.append(
                    ("broken", pid, entry, spec, broken, Path(tmp_dir) / f"{pid}-broken-{i}", broken_rel, expected)
                )

        with concurrent.futures.ThreadPoolExecutor(max_workers=jobs) as pool:
            futures = [
                (task, pool.submit(run_tlc, java_bin, jar_path, task[3], task[4], task[5]))
                for task in tasks
            ]
            for (kind, pid, entry, spec, cfg_path, _work, broken_rel, expected), fut in futures:
                rc, out = fut.result()
                if kind == "valid":
                    if rc != 0 or "No error has been found." not in out:
                        failures.append(
                            f"[{pid}] Valid spec FAILED ({spec.name} + {cfg_path.name}, exit={rc}).\n"
                            f"Fix: repair the state transition or invariant in {entry['spec']} and re-run "
                            f"`python3 tools/tla/run-tlc.py --paths {pid}`.\n{out[-1200:]}"
                        )
                    else:
                        print(f"PASS  {pid} valid spec: {spec.name} ({cfg_path.name})")
                else:
                    violated = re.search(r"Invariant\s+(\w+)\s+is violated", out)
                    if rc == 0 or not violated or violated.group(1) != expected:
                        got = violated.group(1) if violated else "none"
                        failures.append(
                            f"[{pid}] Broken config DID NOT FAIL on {expected} "
                            f"({spec.name} + {cfg_path.name}, exit={rc}, violated: {got}).\n"
                            f"Fix: make {broken_rel} violate {expected} in {entry['spec']} "
                            f"so TLC proves it catches that bug.\n{out[-1200:]}"
                        )
                    else:
                        print(f"PASS  {pid} broken config caught bug: {violated.group(0)} ({cfg_path.name})")

    if failures:
        print("\n=== TLC VERIFICATION FAILED ===", file=sys.stderr)
        for msg in failures:
            print(msg, file=sys.stderr)
        return 1

    total_broken = sum(len(e.get("brokenConfigs", [])) for e in entries)
    print(
        f"\nAll {len(entries)} golden-path specs PASSED and all {total_broken} broken configs "
        "FAILED on the invariant each names."
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
