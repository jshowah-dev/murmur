#!/usr/bin/env python3
"""Drift lock for golden-path TLA+ specs.

Verifies two invariants:
  1. Registry integrity: every spec/config/broken-config/ownerFile/test in golden-paths/registry.json
     exists on disk, every .tla file in golden-paths/specs/ is registered, and every non-TypeOK
     invariant in specConfig has a brokenConfigs entry.
  2. Drift lock: any branch modifying a golden path's ownerFile (unioned across base and head
     registries so a branch cannot drop an ownerFile to evade lock) MUST also update that path's
     TLA+ spec (.tla) or spec config (.cfg) in the same diff.
"""

from __future__ import annotations

import argparse
import json
import re
import subprocess
import sys
from pathlib import Path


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


def load_registry(root: Path) -> dict:
    return json.loads((root / "golden-paths" / "registry.json").read_text(encoding="utf-8"))


def load_registry_from_git(root: Path, ref: str) -> dict | None:
    proc = subprocess.run(
        ["git", "show", f"{ref}:golden-paths/registry.json"],
        cwd=root,
        capture_output=True,
        text=True,
    )
    if proc.returncode != 0:
        return None
    return json.loads(proc.stdout)


def merge_registries(base_reg: dict | None, head_reg: dict) -> dict:
    """Union ownerFiles across base and head registries so a diff cannot drop an ownerFile to evade lock."""
    if base_reg is None:
        return head_reg
    merged_by_id: dict[str, dict] = {}
    for entry in base_reg.get("paths", []):
        merged_by_id[entry["id"]] = dict(entry, ownerFiles=list(entry.get("ownerFiles", [])))
    for entry in head_reg.get("paths", []):
        pid = entry["id"]
        if pid in merged_by_id:
            owners = sorted(set(merged_by_id[pid]["ownerFiles"]) | set(entry.get("ownerFiles", [])))
            merged_by_id[pid] = dict(entry, ownerFiles=owners)
        else:
            merged_by_id[pid] = dict(entry, ownerFiles=list(entry.get("ownerFiles", [])))
    return dict(head_reg, paths=list(merged_by_id.values()))


def cfg_invariants(path: Path) -> list[str]:
    """Names under INVARIANT(S) in a TLC config (comments stripped)."""
    names: list[str] = []
    in_section = False
    for raw in path.read_text(encoding="utf-8").splitlines():
        line = raw.split("\\*", 1)[0].strip()
        if not line:
            continue
        head = line.split()[0]
        if head in ("INVARIANT", "INVARIANTS"):
            in_section = True
            line = line[len(head):].strip()
        elif head in ("SPECIFICATION", "CONSTANT", "CONSTANTS", "PROPERTY", "PROPERTIES"):
            in_section = False
        if in_section:
            names.extend(re.findall(r"\w+", line))
    return names


def check_registry_integrity(root: Path, registry: dict) -> list[str]:
    errors: list[str] = []
    registered_specs: set[str] = set()
    for entry in registry.get("paths", []):
        pid = entry["id"]
        for key in ("spec", "specConfig", "brokenConfig"):
            rel = entry.get(key, "")
            if not rel or not (root / rel).is_file():
                errors.append(
                    f"[{pid}] Missing {key}: '{rel}'. "
                    f"Fix: create '{rel}' or update golden-paths/registry.json."
                )
        broken = entry.get("brokenConfigs")
        if not isinstance(broken, list) or not broken:
            errors.append(
                f"[{pid}] Missing brokenConfigs. "
                "Fix: list one {config, invariant} per invariant in golden-paths/registry.json."
            )
            broken = []
        broken_files = [b.get("config", "") if isinstance(b, dict) else "" for b in broken]
        for rel in broken_files:
            if not rel or not (root / rel).is_file():
                errors.append(
                    f"[{pid}] Missing brokenConfigs config: '{rel}'. "
                    f"Fix: create '{rel}' or update golden-paths/registry.json."
                )
        if broken and entry.get("brokenConfig") not in broken_files:
            errors.append(
                f"[{pid}] brokenConfig '{entry.get('brokenConfig')}' is not one of its brokenConfigs."
            )
        named = {b.get("invariant") for b in broken if isinstance(b, dict)}
        if entry.get("specConfig") and (root / entry["specConfig"]).is_file():
            for inv in cfg_invariants(root / entry["specConfig"]):
                if inv != "TypeOK" and inv not in named:
                    errors.append(
                        f"[{pid}] invariant {inv} has no brokenConfigs entry in golden-paths/registry.json."
                    )
        if entry.get("spec"):
            registered_specs.add(entry["spec"])
        owners = entry.get("ownerFiles", [])
        if not owners:
            errors.append(f"[{pid}] Has no ownerFiles in golden-paths/registry.json.")
        for owner in owners:
            if not (root / owner).is_file():
                errors.append(f"[{pid}] Missing ownerFile '{owner}'.")
        for list_key in ("e2eTests", "fuzzTests"):
            for test_path in entry.get(list_key, []):
                if not (root / test_path).is_file():
                    errors.append(f"[{pid}] Missing {list_key} file '{test_path}'.")

    specs_dir = root / "golden-paths" / "specs"
    if specs_dir.is_dir():
        for tla in sorted(specs_dir.glob("*.tla")):
            rel = tla.relative_to(root).as_posix()
            if rel not in registered_specs:
                errors.append(
                    f"Unregistered TLA+ spec '{rel}'. Register it in golden-paths/registry.json or delete it."
                )
    return errors


def find_drift_violations(registry: dict, changed_files: list[str]) -> list[str]:
    changed = {f.strip().lstrip("./") for f in changed_files if f.strip()}
    violations: list[str] = []
    for entry in registry.get("paths", []):
        pid = entry["id"]
        touched_owners = [o for o in entry.get("ownerFiles", []) if o in changed]
        if not touched_owners:
            continue
        spec_files = {entry["spec"], entry["specConfig"]}
        if not (changed & spec_files):
            owners_str = ", ".join(touched_owners)
            violations.append(
                f"[{pid} - {entry['name']}] Drift lock violation: "
                f"modified owner file(s) [{owners_str}] without updating '{entry['spec']}' "
                f"or '{entry['specConfig']}'.\n"
                f"  Fix: update '{entry['spec']}' to reflect the behavioral/state-machine change "
                f"(or confirm invariant impact), then run `python3 tools/tla/run-tlc.py --paths {pid}`."
            )
    return violations


def git_diff_range_args(root: Path, base: str, head: str) -> list[str]:
    obj = subprocess.run(
        ["git", "cat-file", "-t", base],
        cwd=root,
        capture_output=True,
        text=True,
    )
    if obj.returncode == 0 and obj.stdout.strip() == "commit":
        return [f"{base}...{head}"]
    return [base, head]


def git_changed_files(root: Path, base: str, head: str) -> list[str]:
    proc = subprocess.run(
        ["git", "-c", "core.quotepath=false", "diff", "--name-only", "--no-renames", *git_diff_range_args(root, base, head)],
        cwd=root,
        capture_output=True,
        text=True,
        check=True,
    )
    return [line.strip() for line in proc.stdout.splitlines() if line.strip()]


def main() -> int:
    parser = argparse.ArgumentParser(description="Enforce golden-path spec drift lock.")
    parser.add_argument("--base", help="Git base commit/ref for diff.")
    parser.add_argument("--head", default="HEAD", help="Git head commit/ref for diff.")
    parser.add_argument("--repo-root", default=None, help="Repository root directory.")
    parser.add_argument(
        "--changed-files",
        default=None,
        help="Comma-separated list of changed files (overrides git diff; useful for tests).",
    )
    parser.add_argument("--integrity-only", action="store_true", help="Only validate registry integrity.")
    args = parser.parse_args()

    root = repo_root(args.repo_root)
    head_registry = load_registry(root)
    base_registry = load_registry_from_git(root, args.base) if args.base else None

    errors = check_registry_integrity(root, head_registry)
    if not args.integrity_only:
        if args.changed_files is not None:
            changed = [p.strip() for p in args.changed_files.split(",") if p.strip()]
        elif args.base:
            changed = git_changed_files(root, args.base, args.head)
        else:
            changed = []
        effective_registry = merge_registries(base_registry, head_registry)
        errors.extend(find_drift_violations(effective_registry, changed))

    if errors:
        for err in errors:
            print(f"ERROR: {err}", file=sys.stderr)
        return 1

    print("Golden-path registry integrity and drift lock PASSED.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
