# AGENTS.md — murmur

Lean index for agents working in `murmur` (local speech-to-text desktop app for macOS & Windows). Enforceable rules live in code, TLA+, and CI, not prose.

## Golden Paths & Formal Proofs
- **Registry:** `golden-paths/registry.json` (`GP1`: Hotkey -> Mic Capture -> Transcription -> Clipboard/Paste Lifecycle)
- **TLA+ Spec & Broken Configs:** `golden-paths/specs/GP1MurmurAudioClipboardLifecycle.tla` + `.cfg` + 6 1-to-1 `Broken*.cfg`
- **Owner Files (drift-locked):** `src/app.rs`, `src/audio.rs`, `src/hotkey.rs`, `src/pipeline.rs`, `src/clipboard.rs`, `src/inject/{mod,mac,win,restore}.rs`

## Verification Commands
Run before pushing (all enforced on `macos-15` in `.github/workflows/land.yml`):
```bash
python3 .github/scripts/test_guards.py
python3 .github/scripts/check_guard_integrity.py --base origin/main --head HEAD
python3 .github/scripts/check_golden_path_drift.py --base origin/main --head HEAD
python3 tools/tla/run-tlc.py
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --lib && cargo test --locked --bin murmur
cargo test --locked --test golden_audio_e2e --test fuzz_boundaries
```

## Release Smoke (macOS `.dmg`)
Enforced on every `v*` tag / manual dispatch in `.github/workflows/release.yml`:
```bash
./scripts/macos/bundle.sh
./scripts/macos/dmg.sh
./scripts/macos/smoke-dmg.sh "murmur-v$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)-macos-$(uname -m).dmg"
```

## Landing & Release
- **No PRs:** commit on a branch, merge `origin/main` (`git pull --no-rebase origin main`), and push. `Land` runs secrets, guards (zero new `#[ignore]` / `#[allow(...)]`), drift lock, TLC, clippy `-D warnings`, and tests before merging to `main`. Branches under `hold/` never land.
- **Releases:** landing never releases; cutting a release requires a `v*` tag matching `Cargo.toml`.
- **Transcription/formatting fixes:** add Jeff's exact failing sentence as a test case first and verify it through the full cleanup pipeline.
