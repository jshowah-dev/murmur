#!/usr/bin/env python3
"""Tamper-resistant CI guard integrity and Rust anti-bypass checker.

Loaded from the base commit via `git show` into $RUNNER_TEMP in `.github/workflows/land.yml`
so a branch cannot weaken the rules evaluating it. Enforces:
  1. Protected files in `golden-paths/registry.json` cannot be deleted or moved away (`--no-renames`).
  2. Zero new `#[ignore]` or `#[allow(...)]` (including `#![allow(...)]` and `cfg_attr(..., allow/ignore)`)
     in any Rust (`.rs`) file — checked both on added diff lines and via whole-file non-growth counts
     (so multi-line attribute splits cannot evade the check).
  3. Workflow and release-smoke scripts cannot add `--no-verify`, `continue-on-error: true`, `if: false`,
     or `|| true` / `; true` / `|| :` / `|| exit 0` bypasses on cargo/clippy/TLC/guard/DMG-smoke commands.
"""

from __future__ import annotations

import argparse
import fnmatch
import json
import re
import subprocess
import sys
from pathlib import Path

RUST_FORBIDDEN_ATTR_RE = re.compile(
    r"#!?\s*\[\s*(?:"
    r"ignore(?:\s*=|\s*\])|"
    r"allow\s*\(|"
    r"cfg_attr\s*\([^]]*\b(?:ignore\b|allow\s*\()"
    r")",
    re.DOTALL,
)

WORKFLOW_FORBIDDEN_RE = re.compile(
    r"--no-verify\b|"
    r"\bcontinue-on-error\s*:\s*true\b|"
    r"^\s*if\s*:\s*false\b|"
    r"(?:cargo\s+(?:clippy|test|build)|run-tlc|check_\w+|test_guards|smoke-dmg|shasum|hdiutil|codesign)"
    r"[^\n]*(?:\|\|\s*(?:true|:|exit\s+0)\b|;\s*true\b)"
)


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


def git_show(root: Path, ref: str, rel_path: str) -> str | None:
    proc = subprocess.run(
        ["git", "show", f"{ref}:{rel_path}"],
        cwd=root,
        capture_output=True,
        text=True,
    )
    if proc.returncode != 0:
        return None
    return proc.stdout


def strip_rust_comments_and_strings(source: str) -> str:
    """Strip Rust line/block comments and string literals so docs/tests mentioning attributes don't false-positive."""
    out: list[str] = []
    i = 0
    n = len(source)
    while i < n:
        ch = source[i]
        nxt = source[i + 1] if i + 1 < n else ""
        # Line comment
        if ch == "/" and nxt == "/":
            i += 2
            while i < n and source[i] != "\n":
                i += 1
            continue
        # Block comment (nested in Rust)
        if ch == "/" and nxt == "*":
            depth = 1
            i += 2
            while i < n and depth > 0:
                if i + 1 < n and source[i] == "/" and source[i + 1] == "*":
                    depth += 1
                    i += 2
                elif i + 1 < n and source[i] == "*" and source[i + 1] == "/":
                    depth -= 1
                    i += 2
                else:
                    if source[i] == "\n":
                        out.append("\n")
                    i += 1
            continue
        # Raw string literal: r#"..."# / br#"..."#
        if ch == "r" or (ch == "b" and nxt == "r"):
            j = i + (2 if ch == "b" else 1)
            hashes = 0
            while j < n and source[j] == "#":
                hashes += 1
                j += 1
            if j < n and source[j] == '"':
                # Only treat as raw string when not part of an identifier (e.g. `for#` isn't valid, `bar"..."` isn't)
                prev = source[i - 1] if i > 0 else " "
                if not (prev.isalnum() or prev == "_"):
                    j += 1
                    end_seq = '"' + ("#" * hashes)
                    end_idx = source.find(end_seq, j)
                    if end_idx == -1:
                        break
                    out.append('""')
                    i = end_idx + len(end_seq)
                    continue
        # Normal string literal
        if ch == '"':
            out.append('""')
            i += 1
            while i < n:
                if source[i] == "\\":
                    i += 2
                    continue
                if source[i] == '"':
                    i += 1
                    break
                i += 1
            continue
        out.append(ch)
        i += 1
    return "".join(out)


def count_rust_forbidden_attrs(source: str) -> int:
    cleaned = strip_rust_comments_and_strings(source)
    return len(RUST_FORBIDDEN_ATTR_RE.findall(cleaned))


def matches_any(path: str, patterns: list[str]) -> bool:
    for pat in patterns:
        if pat.endswith("/**"):
            prefix = pat[:-3].rstrip("/")
            if path == prefix or path.startswith(prefix + "/"):
                return True
        elif fnmatch.fnmatch(path, pat):
            return True
    return False


def check_protected_deletions(registry: dict, deleted_files: list[str]) -> list[str]:
    protected = registry.get("protectedFiles", [])
    errors: list[str] = []
    for path in deleted_files:
        if matches_any(path, protected):
            errors.append(
                f"Guard integrity violation: protected file '{path}' was deleted or moved away. "
                "Fix: restore the protected file; guardrails cannot be removed."
            )
    return errors


def check_rust_attr_growth(
    changed_rust_files: list[str],
    get_base: callable,
    get_head: callable,
) -> list[str]:
    errors: list[str] = []
    for rel in sorted(changed_rust_files):
        head_text = get_head(rel)
        if head_text is None:
            continue
        base_text = get_base(rel) or ""
        base_count = count_rust_forbidden_attrs(base_text)
        head_count = count_rust_forbidden_attrs(head_text)
        if head_count > base_count:
            errors.append(
                f"Guard integrity violation in {rel}: #[ignore]/#[allow(...)] count grew "
                f"({base_count} -> {head_count}). Fix: address the warning or test failure "
                "instead of suppressing clippy or ignoring tests."
            )
    return errors


def check_added_lines(diff_text: str) -> list[str]:
    errors: list[str] = []
    current_file = ""
    for line in diff_text.splitlines():
        if line.startswith("+++ "):
            current_file = line[6:].strip() if line.startswith("+++ b/") else ""
            continue
        if not line.startswith("+") or line.startswith("+++"):
            continue
        added = line[1:]
        if current_file.endswith(".rs"):
            code_part = strip_rust_comments_and_strings(added)
            m = RUST_FORBIDDEN_ATTR_RE.search(code_part)
            if m:
                errors.append(
                    f"Guard integrity violation in {current_file}: added forbidden attribute "
                    f"'{m.group().strip()}'. Fix: resolve the underlying warning or test failure "
                    "instead of adding #[ignore] or #[allow(...)]."
                )
        elif (
            (current_file.startswith(".github/workflows/") and current_file.endswith((".yml", ".yaml")))
            or current_file == "scripts/macos/smoke-dmg.sh"
        ):
            code_part = added.split("#", 1)[0]
            m = WORKFLOW_FORBIDDEN_RE.search(code_part)
            if m:
                errors.append(
                    f"Guard integrity violation in {current_file}: added CI/release bypass "
                    f"'{m.group().strip()}'. Fix: remove the skip/bypass construct."
                )
    return errors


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


def main() -> int:
    parser = argparse.ArgumentParser(description="Verify guard integrity and Rust anti-bypass rules.")
    parser.add_argument("--base", required=True, help="Git base commit/ref.")
    parser.add_argument("--head", default="HEAD", help="Git head commit/ref.")
    parser.add_argument("--repo-root", default=None, help="Repository root directory.")
    args = parser.parse_args()

    root = repo_root(args.repo_root)
    reg_raw = git_show(root, args.base, "golden-paths/registry.json")
    if reg_raw is None:
        reg_raw = (root / "golden-paths" / "registry.json").read_text(encoding="utf-8")
    registry = json.loads(reg_raw)

    errors: list[str] = []
    range_args = git_diff_range_args(root, args.base, args.head)

    # 1. Check deleted/moved protected files (--no-renames defeats git mv evasion)
    del_proc = subprocess.run(
        ["git", "-c", "core.quotepath=false", "diff", "--name-only", "--no-renames", "--diff-filter=D", *range_args],
        cwd=root,
        capture_output=True,
        text=True,
        check=True,
    )
    deleted = [l.strip() for l in del_proc.stdout.splitlines() if l.strip()]
    errors.extend(check_protected_deletions(registry, deleted))

    # 2. Check whole-file non-growth of #[ignore] / #[allow(...)] across all touched .rs files
    mod_proc = subprocess.run(
        ["git", "-c", "core.quotepath=false", "diff", "--name-only", "--no-renames", "--diff-filter=AM", *range_args],
        cwd=root,
        capture_output=True,
        text=True,
        check=True,
    )
    changed_rs = [l.strip() for l in mod_proc.stdout.splitlines() if l.strip().endswith(".rs")]
    errors.extend(
        check_rust_attr_growth(
            changed_rs,
            lambda rel: git_show(root, args.base, rel),
            lambda rel: git_show(root, args.head, rel),
        )
    )

    # 3. Check added diff lines for bypass patterns
    diff_proc = subprocess.run(
        ["git", "-c", "core.quotepath=false", "diff", "--unified=0", *range_args],
        cwd=root,
        capture_output=True,
        text=True,
        check=True,
    )
    errors.extend(check_added_lines(diff_proc.stdout))

    if errors:
        for err in errors:
            print(f"ERROR: {err}", file=sys.stderr)
        return 1

    print("Guard integrity and Rust anti-bypass checks PASSED.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
