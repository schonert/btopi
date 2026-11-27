#!/bin/sh
# Regenerate the release icons on macOS with librsvg and ImageMagick installed.
set -eu
cd "$(dirname "$0")"
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
iconset="$scratch/btopi.iconset"
mkdir "$iconset"

for size in 16 24 32 48 64 128 256 512 1024; do
    rsvg-convert -w "$size" -h "$size" -o "btopi-$size.png" btopi.svg
done

for size in 16 32 128 256 512; do
    cp "btopi-$size.png" "$iconset/icon_${size}x${size}.png"
    cp "btopi-$((size * 2)).png" "$iconset/icon_${size}x${size}@2x.png"
done
iconutil -c icns "$iconset" -o btopi.icns
magick btopi-16.png btopi-24.png btopi-32.png btopi-48.png btopi-64.png \
    btopi-128.png btopi-256.png btopi.ico
