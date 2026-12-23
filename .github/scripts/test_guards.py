#!/usr/bin/env python3
"""Self-tests for murmur's drift-lock and Rust anti-bypass guard scripts."""

from __future__ import annotations

import sys
import unittest
from pathlib import Path

SCRIPTS_DIR = Path(__file__).resolve().parent
sys.path.insert(0, str(SCRIPTS_DIR))

import check_golden_path_drift as drift  # noqa: E402
import check_guard_integrity as guard  # noqa: E402


class TestGuardIntegrity(unittest.TestCase):
    def test_protected_file_deletion_fails(self) -> None:
        reg = {"protectedFiles": ["golden-paths/specs/**", "scripts/macos/smoke-dmg.sh"]}
        errs = guard.check_protected_deletions(reg, ["golden-paths/specs/GP1MurmurAudioClipboardLifecycle.tla"])
        self.assertEqual(len(errs), 1)
        errs2 = guard.check_protected_deletions(reg, ["scripts/macos/smoke-dmg.sh"])
        self.assertEqual(len(errs2), 1)
        self.assertEqual(guard.check_protected_deletions(reg, ["README.md"]), [])

    def test_rust_allow_and_ignore_added_lines_fail(self) -> None:
        for snippet in (
            "#[ignore]\n",
            '#[ignore = "flaky"]\n',
            "#[allow(dead_code)]\n",
            "#![allow(clippy::all)]\n",
            "#[allow(clippy::too_many_arguments)]\n",
            "#[cfg_attr(target_os = \"macos\", allow(unused))]\n",
            "#[cfg_attr(test, ignore)]\n",
        ):
            diff = f"+++ b/src/app.rs\n+{snippet}"
            errs = guard.check_added_lines(diff)
            self.assertEqual(len(errs), 1, f"expected violation for {snippet!r}")

    def test_rust_comments_and_strings_do_not_false_positive(self) -> None:
        diff = (
            "+++ b/tests/doc.rs\n"
            "+// Do not add #[ignore] or #[allow(dead_code)] here\n"
            '+let msg = "blocked #[allow(clippy::all)]";\n'
            '+let raw = r#"#[ignore]"#;\n'
        )
        self.assertEqual(guard.check_added_lines(diff), [])

    def test_multiline_rust_attr_growth_caught(self) -> None:
        base = {"src/foo.rs": "fn ok() {}\n"}
        head = {"src/foo.rs": "#[\n  allow(dead_code)\n]\nfn ok() {}\n"}
        errs = guard.check_rust_attr_growth(
            ["src/foo.rs"],
            lambda p: base.get(p),
            lambda p: head.get(p),
        )
        self.assertEqual(len(errs), 1)
        self.assertIn("0 -> 1", errs[0])

    def test_existing_unchanged_attr_allowed(self) -> None:
        base = {"src/stt.rs": "#[allow(deprecated)]\nfn old() {}\n"}
        head = {"src/stt.rs": "#[allow(deprecated)]\nfn old() {}\nfn new_clean() {}\n"}
        errs = guard.check_rust_attr_growth(
            ["src/stt.rs"],
            lambda p: base.get(p),
            lambda p: head.get(p),
        )
        self.assertEqual(errs, [])

    def test_workflow_bypasses_caught(self) -> None:
        for snippet in (
            "continue-on-error: true",
            "if: false",
            "cargo clippy --all-targets -- -D warnings || true",
            "cargo test --lib ; true",
            "./scripts/macos/smoke-dmg.sh foo.dmg || exit 0",
        ):
            diff = f"+++ b/.github/workflows/land.yml\n+{snippet}\n"
            errs = guard.check_added_lines(diff)
            self.assertEqual(len(errs), 1, f"expected violation for {snippet!r}")

        # Normal trap cleanup in smoke-dmg.sh uses `hdiutil detach ... || true` — wait: check our own script!
        smoke_diff = "+++ b/scripts/macos/smoke-dmg.sh\n+shasum -a 256 -c foo.sha256 || true\n"
        self.assertEqual(len(guard.check_added_lines(smoke_diff)), 1)


class TestGoldenPathDrift(unittest.TestCase):
    def test_owner_file_without_spec_update_fails(self) -> None:
        reg = {
            "paths": [
                {
                    "id": "GP1",
                    "name": "Audio & Clipboard",
                    "spec": "golden-paths/specs/GP1MurmurAudioClipboardLifecycle.tla",
                    "specConfig": "golden-paths/specs/GP1MurmurAudioClipboardLifecycle.cfg",
                    "ownerFiles": ["src/app.rs", "src/clipboard.rs"],
                }
            ]
        }
        errs = drift.find_drift_violations(reg, ["src/clipboard.rs"])
        self.assertEqual(len(errs), 1)
        self.assertEqual(
            drift.find_drift_violations(
                reg,
                ["src/clipboard.rs", "golden-paths/specs/GP1MurmurAudioClipboardLifecycle.tla"],
            ),
            [],
        )

    def test_dropping_owner_file_in_head_cannot_evade_base_lock(self) -> None:
        base = {
            "paths": [
                {
                    "id": "GP1",
                    "name": "Audio & Clipboard",
                    "spec": "golden-paths/specs/GP1MurmurAudioClipboardLifecycle.tla",
                    "specConfig": "golden-paths/specs/GP1MurmurAudioClipboardLifecycle.cfg",
                    "ownerFiles": ["src/app.rs", "src/clipboard.rs"],
                }
            ]
        }
        head = {
            "paths": [
                {
                    "id": "GP1",
                    "name": "Audio & Clipboard",
                    "spec": "golden-paths/specs/GP1MurmurAudioClipboardLifecycle.tla",
                    "specConfig": "golden-paths/specs/GP1MurmurAudioClipboardLifecycle.cfg",
                    "ownerFiles": ["src/app.rs"],
                }
            ]
        }
        merged = drift.merge_registries(base, head)
        self.assertEqual(len(drift.find_drift_violations(merged, ["src/clipboard.rs"])), 1)


if __name__ == "__main__":
    unittest.main()
