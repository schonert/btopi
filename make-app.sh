#!/bin/sh
# Builds btopi and wraps it in a macOS .app bundle you can drag to /Applications.
set -eu
cd "$(dirname "$0")"

export MACOSX_DEPLOYMENT_TARGET="${MACOSX_DEPLOYMENT_TARGET:-11.0}"
skip_build=false
if [ "${1:-}" = "--skip-build" ]; then
    skip_build=true
    shift
fi
if [ "$#" -gt 1 ]; then
    echo "Usage: $0 [--skip-build] [Rust target triple]" >&2
    exit 2
fi

build_target="${1:-${CARGO_BUILD_TARGET:-}}"
target_dir="${CARGO_TARGET_DIR:-target}"
if [ -n "$build_target" ]; then
    target_dir="$target_dir/$build_target"
    set -- --target "$build_target"
else
    set --
fi
if ! "$skip_build"; then
    cargo build --locked --release "$@"
fi

version=$(awk -F '"' '/^version = / { print $2; exit }' Cargo.toml)
binary="$target_dir/release/btopi"
if [ ! -x "$binary" ]; then
    echo "Release binary not found: $binary" >&2
    exit 1
fi

APP="${BTOPI_APP_OUTPUT_DIR:-$target_dir}/btopi.app"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$binary" "$APP/Contents/MacOS/btopi"
cp assets/icons/btopi.icns "$APP/Contents/Resources/btopi.icns"
cp LICENSE THIRD-PARTY-LICENSES.txt "$APP/Contents/Resources/"

cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key><string>btopi</string>
    <key>CFBundleDisplayName</key><string>btopi</string>
    <key>CFBundleIdentifier</key><string>app.btopi</string>
    <key>CFBundleExecutable</key><string>btopi</string>
    <key>CFBundleIconFile</key><string>btopi.icns</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleVersion</key><string>$version</string>
    <key>CFBundleShortVersionString</key><string>$version</string>
    <key>LSMinimumSystemVersion</key><string>$MACOSX_DEPLOYMENT_TARGET</string>
    <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
PLIST

# Sign the bundle ad hoc for local use.
codesign --force --sign - "$APP"

echo "built $APP"
