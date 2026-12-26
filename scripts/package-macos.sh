#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
[ "$(uname -s)" = Darwin ] || { echo "需要 macOS" >&2; exit 1; }
. ./.local-env
host_arch=$(uname -m)
arch=${XOOP_MACOS_ARCH:-$host_arch}
# Pin the local certificate across rebuilds without storing keys in the project.
# A missing or invalid requested identity must fail, never silently sign ad hoc.
identity_file="$PWD/.local/macos-signing-identity"
if [ "${XOOP_CODESIGN_IDENTITY+x}" = x ]; then
    identity=${XOOP_CODESIGN_IDENTITY:?请指定签名证书，或用 - 显式选择临时签名}
elif [ "${GITHUB_ACTIONS:-}" != true ] && { [ -e "$identity_file" ] || [ -L "$identity_file" ]; }; then
    [ -f "$identity_file" ] || { echo "无效的签名配置文件 $identity_file" >&2; exit 2; }
    identity=$(cat "$identity_file")
    if [ "${#identity}" -ne 40 ] || ! printf '%s' "$identity" | grep -Eq '^[[:xdigit:]]{40}$'; then
        echo "$identity_file 需要一行 40 位的证书 SHA-1 指纹" >&2
        exit 2
    fi
else
    identity=-
fi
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
if [ "$identity" = - ]; then
    codesign --force --sign - --timestamp=none "$app"
else
    # Only the certificate signer needs access to the user's login keychain.
    env -u CFFIXED_USER_HOME -u HOME /usr/bin/codesign --force --sign "$identity" --timestamp=none "$app"
fi
codesign --verify --strict --all-architectures "$app"
if [ "${1:-}" = --stage-only ]; then
    echo "$app"
    exit 0
fi
if [ "${1:-}" = --archive-only ] || { [ "$arch" != "$host_arch" ] && [ "$arch" != universal ]; }; then
    trap 'rm -rf "$work"' EXIT
    # Archive the signed bundle before Finder adds the local user's custom icon.
    archive="Xoop-macos-$arch.zip"
    ditto -c -k --norsrc --keepParent "$app" "$work/$archive"
    # Keep the original ZIP layout for existing in-app updaters.
    installer="Xoop-macos-$arch.pkg"
    image="Xoop-macos-$arch.dmg"
    sh scripts/package-macos-installer.sh "$work" "$arch" "$version"
    sh scripts/package-macos-dmg.sh "$work" "$arch" "$version"
    mv "$work/$installer" "$PWD/dist/$installer"
    mv "$work/$image" "$PWD/dist/$image"
    mv "$work/$archive" "$PWD/dist/$archive"
    echo "$PWD/dist/$installer"
    echo "$PWD/dist/$image"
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
codesign --verify --all-architectures "$out"
echo "$out"
