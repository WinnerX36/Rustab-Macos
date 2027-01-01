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

# ./bundle.sh dmg also makes the installer image: drag the app onto Applications.
if [ "${1:-}" = "dmg" ]; then
    if [ -e /Volumes/rustab ]; then
        echo "Eject the mounted rustab disk image first." >&2
        exit 1
    fi
    WORK="$(mktemp -d)"
    trap 'hdiutil detach -quiet /Volumes/rustab 2>/dev/null || true; rm -rf "$WORK"' EXIT
    mkdir -p "$WORK/stage/.background"
    cp -R "$APP" "$WORK/stage/"
    cp assets/dmg/background.png "$WORK/stage/.background/"
    ln -s /Applications "$WORK/stage/Applications"
    hdiutil create -quiet -volname rustab -srcfolder "$WORK/stage" -fs HFS+ -format UDRW "$WORK/rw.dmg"
    hdiutil attach -quiet -noautoopen "$WORK/rw.dmg"
    # Finder stores the window layout in the image. macOS asks once to allow controlling Finder.
    osascript <<'APPLESCRIPT'
with timeout of 90 seconds
    tell application "Finder"
        tell disk "rustab"
            open
            set current view of container window to icon view
            set toolbar visible of container window to false
            set statusbar visible of container window to false
            set bounds of container window to {300, 200, 940, 628}
            set options to icon view options of container window
            set arrangement of options to not arranged
            set icon size of options to 128
            set text size of options to 14
            set background picture of options to file ".background:background.png"
            set position of item "rustab.app" of container window to {160, 200}
            set position of item "Applications" of container window to {480, 200}
            update without registering applications
            delay 2
            close
        end tell
    end tell
end timeout
APPLESCRIPT
    sync
    hdiutil detach -quiet /Volumes/rustab
    hdiutil convert -quiet "$WORK/rw.dmg" -format UDZO -ov -o rustab.dmg
fi
