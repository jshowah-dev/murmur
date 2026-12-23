#!/bin/bash
# Automated macOS .dmg verification smoke check:
#   1. Verifies the companion .sha256 checksum matches the .dmg.
#   2. Mounts the .dmg read-only (with guaranteed unmount cleanup).
#   3. Verifies bundle structure (Applications symlink, Info.plist version, AppIcon.icns,
#      bundled sherpa-onnx + onnxruntime dylibs, strict deep code signature).
#   4. Launches the packaged Murmur binary directly from the mounted .dmg with --version
#      and --smoke-check to prove dyld linkage and FFI initialization succeed.
#
# Usage: scripts/macos/smoke-dmg.sh <path/to/murmur-vX.Y.Z-macos-<arch>.dmg> [expected-version]
set -euo pipefail

if [ $# -lt 1 ]; then
  echo "usage: $0 <dmg-path> [expected-version]" >&2
  exit 2
fi

dmg_input=$1
repo_root=$(cd "$(dirname "$0")/../.." && pwd)
expected_version=${2:-$(sed -n 's/^version = "\(.*\)"/\1/p' "$repo_root/Cargo.toml" | head -n 1)}

[ -f "$dmg_input" ] || { echo "ERROR: DMG not found: $dmg_input" >&2; exit 1; }
dmg_dir=$(cd "$(dirname "$dmg_input")" && pwd)
dmg_base=$(basename "$dmg_input")
dmg_path="$dmg_dir/$dmg_base"
sha_path="$dmg_path.sha256"

echo "==> [1/4] Verifying SHA-256 checksum: $sha_path"
[ -s "$sha_path" ] || { echo "ERROR: missing or empty checksum file: $sha_path" >&2; exit 1; }
(cd "$dmg_dir" && shasum -a 256 -c "$dmg_base.sha256")

echo "==> [2/4] Mounting DMG read-only: $dmg_path"
mount_dir=$(mktemp -d "${TMPDIR:-/tmp}/murmur-dmg-smoke.XXXXXX")
mounted=0
cleanup() {
  if [ "$mounted" -eq 1 ]; then
    if ! hdiutil detach "$mount_dir" -quiet -force 2>/dev/null; then
      echo "warning: failed to detach $mount_dir" >&2
    fi
  fi
  if [ -d "$mount_dir" ]; then
    rmdir "$mount_dir" 2>/dev/null || :
  fi
}
trap cleanup EXIT

hdiutil attach "$dmg_path" -nobrowse -readonly -mountpoint "$mount_dir" > /dev/null
mounted=1

echo "==> [3/4] Inspecting bundle layout, Info.plist, dylibs, and signature"
app="$mount_dir/Murmur.app"
exe="$app/Contents/MacOS/murmur"
plist="$app/Contents/Info.plist"

[ -L "$mount_dir/Applications" ] || { echo "ERROR: /Applications symlink missing in DMG" >&2; exit 1; }
link_target=$(readlink "$mount_dir/Applications")
[ "$link_target" = "/Applications" ] || { echo "ERROR: Applications symlink points to '$link_target', expected '/Applications'" >&2; exit 1; }

[ -d "$app" ] || { echo "ERROR: Murmur.app missing in DMG" >&2; exit 1; }
[ -x "$exe" ] || { echo "ERROR: Murmur executable missing or not executable: $exe" >&2; exit 1; }
[ -s "$app/Contents/Resources/AppIcon.icns" ] || { echo "ERROR: AppIcon.icns missing or empty" >&2; exit 1; }

plutil -lint "$plist" > /dev/null
plist_short=$(/usr/libexec/PlistBuddy -c "Print :CFBundleShortVersionString" "$plist")
plist_ver=$(/usr/libexec/PlistBuddy -c "Print :CFBundleVersion" "$plist")
[ "$plist_short" = "$expected_version" ] || { echo "ERROR: CFBundleShortVersionString='$plist_short' != '$expected_version'" >&2; exit 1; }
[ "$plist_ver" = "$expected_version" ] || { echo "ERROR: CFBundleVersion='$plist_ver' != '$expected_version'" >&2; exit 1; }

shopt -s nullglob
sherpa_libs=("$app"/Contents/MacOS/libsherpa-onnx*.dylib)
onnx_libs=("$app"/Contents/MacOS/libonnxruntime*.dylib)
shopt -u nullglob
[ "${#sherpa_libs[@]}" -gt 0 ] || { echo "ERROR: bundled libsherpa-onnx*.dylib missing from Murmur.app" >&2; exit 1; }
[ "${#onnx_libs[@]}" -gt 0 ] || { echo "ERROR: bundled libonnxruntime*.dylib missing from Murmur.app" >&2; exit 1; }

codesign --verify --deep --strict "$app"

echo "==> [4/4] Launch smoke from mounted DMG"
ver_out=$("$exe" --version)
[ "$ver_out" = "murmur $expected_version" ] || { echo "ERROR: --version printed '$ver_out', expected 'murmur $expected_version'" >&2; exit 1; }
smoke_out=$("$exe" --smoke-check)
[ "$smoke_out" = "murmur $expected_version smoke-check ok" ] || { echo "ERROR: --smoke-check printed '$smoke_out'" >&2; exit 1; }

hdiutil detach "$mount_dir" -quiet
mounted=0
echo "PASS: DMG mount, checksum, bundle layout, codesign, and launch smoke succeeded for $dmg_base (v$expected_version)."
