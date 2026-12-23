#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
icons="${CARGO_TARGET_DIR:-target}/Ferry.iconset"
mkdir -p "$icons"
for n in 16 32 128 256 512; do
  sips -z "$n" "$n" resources/Ferry.png --out "$icons/icon_${n}x${n}.png" >/dev/null
  retina="$((2*n))"
  sips -z "$retina" "$retina" resources/Ferry.png --out "$icons/icon_${n}x${n}@2x.png" >/dev/null
done
cp "$icons/icon_32x32@2x.png" resources/Ferry-small.png
iconutil --convert icns "$icons" -o resources/Ferry.icns
