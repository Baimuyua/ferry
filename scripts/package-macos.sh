#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
cargo build --locked --release -p ferry
app="dist/Ferry.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
install -m 755 "${CARGO_TARGET_DIR:-target}/release/ferry" "$app/Contents/MacOS/Ferry"
install -m 644 resources/Info.plist "$app/Contents/Info.plist"
install -m 644 resources/Ferry.icns LICENSE-LUCIDE "$app/Contents/Resources/"
plutil -lint "$app/Contents/Info.plist"
codesign --force --sign - "$app"
codesign --verify --strict "$app"
echo "Ferry 已生成在 $app"
