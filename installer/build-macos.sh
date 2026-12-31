#!/bin/bash
# Builds "dist/SDK Sweep.app" for the Mac this runs on. With --dmg also a disk image to share it.
# Needs Rust (https://rustup.rs) and Apple's command line tools (xcode-select --install).
set -euo pipefail
cd "$(dirname "$0")/.."

case "${1:-}" in
    "" | --dmg) ;;
    *) echo "Usage: $0 [--dmg]" >&2; exit 1 ;;
esac

command -v cargo >/dev/null || { echo "Rust is missing. Get it from https://rustup.rs" >&2; exit 1; }
xcode-select -p >/dev/null 2>&1 || { echo "Run this first: xcode-select --install" >&2; exit 1; }

cargo build --release --locked

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
output=${CARGO_TARGET_DIR:-target}
app="dist/SDK Sweep.app"
work=$(mktemp -d)
icons="$work/sweep.iconset"
trap 'rm -rf "$work"' EXIT

rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" "$icons"
cp "$output/release/sweep" "$app/Contents/MacOS/sweep"
for size in 16 32 128 256; do
    sips -z $size $size assets/icon.png --out "$icons/icon_${size}x${size}.png" >/dev/null
    sips -z $((size * 2)) $((size * 2)) assets/icon.png --out "$icons/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$icons" -o "$app/Contents/Resources/sweep.icns"

why="SDK Sweep looks for SDKs, caches and project dependencies here. It moves something to the Trash only after you chose and reviewed it."
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key><string>SDK Sweep</string>
    <key>CFBundleDisplayName</key><string>SDK Sweep</string>
    <key>CFBundleIdentifier</key><string>io.github.alifmufthi91.sdk-sweep</string>
    <key>CFBundleExecutable</key><string>sweep</string>
    <key>CFBundleIconFile</key><string>sweep</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>$version</string>
    <key>CFBundleVersion</key><string>$version</string>
    <key>LSMinimumSystemVersion</key><string>11.0</string>
    <key>NSHighResolutionCapable</key><true/>
    <key>NSDesktopFolderUsageDescription</key><string>$why</string>
    <key>NSDocumentsFolderUsageDescription</key><string>$why</string>
    <key>NSDownloadsFolderUsageDescription</key><string>$why</string>
    <key>NSRemovableVolumesUsageDescription</key><string>$why</string>
</dict>
</plist>
PLIST
plutil -lint "$app/Contents/Info.plist" >/dev/null
# Only for this Mac. Sharing the app needs a certificate from Apple.
codesign --force --sign - "$app"
echo "Built $app"

if [ "${1:-}" = --dmg ]; then
    dmg="dist/SDK-Sweep-$version-$(uname -m).dmg"
    mkdir "$work/dmg"
    ditto "$app" "$work/dmg/SDK Sweep.app"
    # To drag the app onto.
    ln -s /Applications "$work/dmg/Applications"
    hdiutil create -quiet -ov -volname "SDK Sweep" -srcfolder "$work/dmg" -fs HFS+ -format UDZO "$dmg"
    echo "Built $dmg"
fi
