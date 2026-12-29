#!/bin/bash
# Packs target/release/Murmur.app (run bundle.sh first) into murmur-vX.Y.Z-macos-<arch>.dmg in the
# repo root, with a link to Applications to drag it onto, and its .sha256 beside it.
set -euo pipefail
cd "$(dirname "$0")/../.."

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)
app=target/release/Murmur.app
[ -d "$app" ] || { echo "no $app: run scripts/macos/bundle.sh first" >&2; exit 1; }
name="murmur-v$version-macos-$(uname -m)"

stage=$(mktemp -d)
app_tmp=""
trap 'rm -rf "$stage" "$app_tmp"' EXIT

# With MURMUR_NOTARY_PROFILE (a `xcrun notarytool store-credentials` profile name), notarize and
# staple Murmur.app before packing the DMG so the installed app carries its own offline ticket,
# then sign, notarize and staple the DMG as well.
if [ -n "${MURMUR_NOTARY_PROFILE:-}" ]; then
  app_tmp=$(mktemp -d)
  app_zip="$app_tmp/Murmur.app.zip"
  ditto -c -k --keepParent "$app" "$app_zip"
  xcrun notarytool submit "$app_zip" --keychain-profile "$MURMUR_NOTARY_PROFILE" --wait
  xcrun stapler staple "$app"
fi

# ditto keeps the bundle's signature, stapled ticket and extended attributes intact
ditto "$app" "$stage/Murmur.app"
ln -s /Applications "$stage/Applications"
hdiutil create -volname "Murmur $version" -srcfolder "$stage" -format UDZO -ov "$name.dmg" > /dev/null

if [ -n "${MURMUR_NOTARY_PROFILE:-}" ]; then
  identity=${MURMUR_SIGN_IDENTITY:?set MURMUR_SIGN_IDENTITY to the Developer ID Application identity}
  codesign --force --sign "$identity" --timestamp "$name.dmg"
  xcrun notarytool submit "$name.dmg" --keychain-profile "$MURMUR_NOTARY_PROFILE" --wait
  xcrun stapler staple "$name.dmg"
fi
shasum -a 256 "$name.dmg" > "$name.dmg.sha256"
echo "built $name.dmg"
