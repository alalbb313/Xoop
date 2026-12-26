#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
[ "$(uname -s)" = Darwin ] || { echo "需要 macOS" >&2; exit 1; }
. ./.local-env
host_arch=$(uname -m)
arch=${XOOP_MACOS_ARCH:-$host_arch}
case "${1:-}" in
    --ci-stage) test "${GITHUB_ACTIONS:-}" = true ;;
    ""|--archive-only|--stage-only|--adhoc-test) ;;
    *) echo "Unknown packaging option: $1" >&2; exit 2 ;;
esac
# Keep local user and checkout paths out of Rust panic messages in release builds.
if [ -z "${RUSTFLAGS:-}" ] && [ -z "${CARGO_ENCODED_RUSTFLAGS:-}" ]; then
    export CARGO_ENCODED_RUSTFLAGS="--remap-path-prefix=$PWD=."
fi
build_xoop_slice() {
    if [ "$1" = "$host_arch" ]; then
        cargo build --release --locked --bin xoop
        bin="$CARGO_TARGET_DIR/release/xoop"
    else
        case "$1" in
            x86_64) target=x86_64-apple-darwin; target_dir="$PWD/target/macos-intel" ;;
            arm64) target=aarch64-apple-darwin; target_dir="$PWD/target/macos-arm64" ;;
            *) echo "不支持的 macOS 架构 $1" >&2; exit 2 ;;
        esac
        CARGO_TARGET_DIR="$target_dir" cargo build --release --locked --bin xoop --target "$target"
        bin="$target_dir/$target/release/xoop"
    fi
    test "$(lipo -archs "$bin")" = "$1"
}
# Only sign a fresh bundle. A previously launched instance can carry the
# user's macOS custom icon in FinderInfo and Icon\r outside its Contents.
# PKG installs the payload as root. The console user must be able to read
# resources and execute Xoop even when the builder has a private umask.
umask 022
work=$(mktemp -d "$PWD/.local/package.XXXXXXXX")
app="$work/Xoop.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" "$PWD/dist"
# Published updaters require this exact ICNS path. Its artwork and the
# pre-launch catalog entry are both White, independent of the saved selection.
cp assets/macos/AppIcon-Classic.icns assets/macos/Assets.car LICENSE "$app/Contents/Resources/"
exe="$app/Contents/MacOS/Xoop"
if [ "$arch" = universal ]; then
    build_xoop_slice arm64
    arm_bin=$bin
    build_xoop_slice x86_64
    lipo -create "$arm_bin" "$bin" -output "$exe"
    lipo "$exe" -verify_arch arm64 x86_64
else
    build_xoop_slice "$arch"
    cp "$bin" "$exe"
fi
chmod 755 "$exe"
chmod 644 "$app"/Contents/Resources/*
version=$(awk -F '"' '/^version = /{print $2;exit}' Cargo.toml)
test -n "$version"
test "$version" = "${XOOP_VERSION:-$version}"
# Keep the increasing integer used by existing bundles (0.0.12 = 12).
build_number=$(printf '%s\n' "$version" | awk -F. '{print $1 * 10000 + $2 * 100 + $3}')
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleName</key><string>Xoop</string>
<key>CFBundleDevelopmentRegion</key><string>en</string>
<key>CFBundleLocalizations</key><array>
<string>en</string>
<string>zh-Hans</string>
<string>zh-Hant</string>
<string>ar</string>
<string>de</string>
<string>es</string>
<string>fr</string>
<string>hi</string>
<string>id</string>
<string>it</string>
<string>ja</string>
<string>ko</string>
<string>nl</string>
<string>pl</string>
<string>pt-BR</string>
<string>ru</string>
<string>th</string>
<string>tr</string>
<string>vi</string>
</array>
<key>CFBundleDisplayName</key><string>Xoop</string>
<key>CFBundleIdentifier</key><string>app.loop.gpui</string>
<key>CFBundleExecutable</key><string>Xoop</string>
<key>CFBundleIconFile</key><string>AppIcon-Classic</string>
<key>CFBundleIconName</key><string>AppIcon-White</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>$version</string>
<key>CFBundleVersion</key><string>$build_number</string>
<key>LSMinimumSystemVersion</key><string>13.0</string>
<key>NSMicrophoneUsageDescription</key><string>Include microphone audio when recording a video with the microphone enabled.</string>
<key>NSHighResolutionCapable</key><true/>
<key>CFBundleURLTypes</key><array><dict>
<key>CFBundleURLName</key><string>app.loop.gpui</string>
<key>CFBundleURLSchemes</key><array><string>xoop</string><string>loop</string></array>
</dict></array>
<key>NSPrincipalClass</key><string>NSApplication</string>
</dict></plist>
PLIST
plutil -lint "$app/Contents/Info.plist"
# CI signs in a separate step, with no build scripts or app tests in that step.
if [ "${1:-}" = --ci-stage ]; then
    printf 'XOOP_MACOS_STAGE=%s\nXOOP_MACOS_ARCH=%s\n' "$work" "$arch" >> "$GITHUB_ENV"
    exit 0
fi
if [ "${1:-}" = --adhoc-test ]; then
    # For contributors without release credentials. Never write to dist.
    codesign --force --sign - --timestamp=none "$app"
    codesign --verify --strict --all-architectures "$app"
    echo "$app"
    exit 0
fi
python3 -B scripts/sign-macos.py "$app"
if [ "${1:-}" = --stage-only ]; then
    echo "$app"
    exit 0
fi
if [ "${1:-}" = --archive-only ] || { [ "$arch" != "$host_arch" ] && [ "$arch" != universal ]; }; then
    trap 'rm -rf "$work"' EXIT
    sh scripts/archive-macos.sh "$work" "$arch" "$version"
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
codesign --verify --all-architectures "$out"
echo "$out"
