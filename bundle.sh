#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"

# Keep the builder's home folder out of the binary.
RUSTFLAGS="--remap-path-prefix=$HOME=/build" cargo build --release

APP="rustab.app"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp target/release/rustab "$APP/Contents/MacOS/rustab"
cp Info.plist "$APP/Contents/Info.plist"
cp assets/AppIcon.icns "$APP/Contents/Resources/"

if security find-identity -p codesigning 2>/dev/null | grep -q "rustab-dev"; then
    codesign --force --sign "rustab-dev" "$APP"
else
    echo "Notice: codesigning identity 'rustab-dev' not found; using ad-hoc signing."
    echo "Notice: Accessibility must be granted again after each rebuild."
    codesign --force --sign - "$APP"
fi

codesign --verify --strict --verbose=2 "$APP"

# ./bundle.sh dmg also makes the installer image.
if [ "${1:-}" = "dmg" ]; then
    STAGE="$(mktemp -d)"
    trap 'rm -rf "$STAGE"' EXIT
    cp -R "$APP" "$STAGE/"
    ln -s /Applications "$STAGE/Applications"
    hdiutil create -volname rustab -srcfolder "$STAGE" -format UDZO -ov rustab.dmg
fi
