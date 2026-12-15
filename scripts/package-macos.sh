#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
[ "$(uname -s)" = Darwin ] || { echo "需要 macOS" >&2; exit 1; }
. ./.local-env
arch=${XOOP_MACOS_ARCH:-$(uname -m)}
# Keep local user and checkout paths out of Rust panic messages in release builds.
if [ -z "${RUSTFLAGS:-}" ] && [ -z "${CARGO_ENCODED_RUSTFLAGS:-}" ]; then
    export CARGO_ENCODED_RUSTFLAGS="--remap-path-prefix=$PWD=."
fi
case "$arch" in
    arm64) target=aarch64-apple-darwin ;;
    x86_64) target=x86_64-apple-darwin ;;
    *) echo "不支持的 macOS 架构 $arch" >&2; exit 2 ;;
esac
if [ "$arch" = "$(uname -m)" ]; then
    cargo build --release --locked --bin xoop
    bin="$CARGO_TARGET_DIR/release/xoop"
else
    case "$arch" in
        x86_64) export CARGO_TARGET_DIR="$PWD/target/macos-intel" ;;
        arm64) export CARGO_TARGET_DIR="$PWD/target/macos-arm64" ;;
    esac
    cargo build --release --locked --bin xoop --target "$target"
    bin="$CARGO_TARGET_DIR/$target/release/xoop"
fi
test "$(lipo -archs "$bin")" = "$arch"
# Only sign a fresh bundle. A previously launched instance can carry the
# user's macOS custom icon in FinderInfo and Icon\r outside its Contents.
work=$(mktemp -d "$PWD/.local/package.XXXXXXXX")
app="$work/Xoop.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" "$PWD/dist"
# Older updaters require this exact .icns path. Its contents match AppIcon-White.
cp assets/macos/AppIcon-Classic.icns assets/macos/Assets.car LICENSE "$app/Contents/Resources/"
cp "$bin" "$app/Contents/MacOS/Xoop"
version=$(awk -F '"' '/^version = /{print $2;exit}' Cargo.toml)
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleName</key><string>Xoop</string>
<key>CFBundleDisplayName</key><string>Xoop</string>
<key>CFBundleIdentifier</key><string>app.loop.gpui</string>
<key>CFBundleExecutable</key><string>Xoop</string>
<key>CFBundleIconFile</key><string>AppIcon-Classic</string>
<key>CFBundleIconName</key><string>AppIcon-White</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>$version</string>
<key>CFBundleVersion</key><string>4</string>
<key>LSMinimumSystemVersion</key><string>13.0</string>
<key>NSHighResolutionCapable</key><true/>
<key>CFBundleURLTypes</key><array><dict>
<key>CFBundleURLName</key><string>app.loop.gpui</string>
<key>CFBundleURLSchemes</key><array><string>xoop</string><string>loop</string></array>
</dict></array>
<key>NSPrincipalClass</key><string>NSApplication</string>
</dict></plist>
PLIST
plutil -lint "$app/Contents/Info.plist"
codesign --force --sign - --timestamp=none "$app"
codesign --verify --strict "$app"
if [ "${1:-}" = --stage-only ]; then
    echo "$app"
    exit 0
fi
# Archive the signed bundle before Finder adds the local user's custom icon.
archive="Xoop-macos-$arch.zip"
ditto -c -k --norsrc --keepParent "$app" "$work/$archive"
mv "$work/$archive" "$PWD/dist/$archive"
if [ "$arch" != "$(uname -m)" ] || [ "${1:-}" = --archive-only ]; then
    echo "$PWD/dist/$archive"
    exit 0
fi
# Keep existing custom icon metadata when updating the local app.
out="$PWD/dist/Xoop.app"
mkdir -p "$out"
if [ -d "$out/Contents" ]; then
    mv "$out/Contents" "$work/previous"
fi
if ! mv "$app/Contents" "$out/Contents"; then
    if [ -d "$work/previous" ]; then mv "$work/previous" "$out/Contents"; fi
    exit 1
fi
codesign --verify "$out"
echo "$out"
