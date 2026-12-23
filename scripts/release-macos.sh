#!/bin/sh
# Build the same downloadable archive on an Apple Silicon Mac and in Actions.
set -eu
cd "$(dirname "$0")/.."

version=$(cargo metadata --locked --no-deps --format-version 1 |
  jq -er '.packages[] | select(.name == "ferry") | .version')
bundle_version=$(plutil -extract CFBundleShortVersionString raw -o - resources/Info.plist)
tag=${1:-v$version}
if [ "$tag" != "v$version" ] || [ "$bundle_version" != "$version" ]; then
  echo "版本不一致，标签 ${tag}，Cargo ${version}，Info.plist ${bundle_version}" >&2
  exit 1
fi
if [ "$(uname -m)" != arm64 ]; then
  echo "发布包需要在 Apple Silicon Mac 上构建" >&2
  exit 1
fi

./scripts/package-macos.sh
archive="Ferry-$tag-macOS-arm64.zip"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
ditto -c -k --norsrc --keepParent dist/Ferry.app "$tmp/$archive"
ditto -x -k "$tmp/$archive" "$tmp/unpacked"
app="$tmp/unpacked/Ferry.app"
codesign --verify --strict "$app"
test -x "$app/Contents/MacOS/Ferry"
lipo "$app/Contents/MacOS/Ferry" -verify_arch arm64
cmp dist/Ferry.app/Contents/MacOS/Ferry "$app/Contents/MacOS/Ferry"

cd dist
mv "$tmp/$archive" "$archive"
shasum -a 256 "$archive" > SHA256SUMS
shasum -a 256 -c SHA256SUMS
