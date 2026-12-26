#!/bin/sh
# Build the Finder drag-and-drop disk image from the same signed bundle as the PKG.
set -eu
cd "$(dirname "$0")/.."
work=$1
arch=$2
version=$3
app="$work/Xoop.app"
case "$arch" in arm64|x86_64|universal) ;; *) exit 2 ;; esac
test "$(plutil -extract CFBundleShortVersionString raw "$app/Contents/Info.plist")" = "$version"
codesign --verify --strict --all-architectures "$app"

# Mount only inside the project, in a directory separate from the caller's
# bundle staging area. Never recursively delete a still-mounted volume.
mkdir -p target
tmp=$(mktemp -d "$PWD/target/dmg.XXXXXXXX")
mount="$tmp/Xoop"
rw="$tmp/working.dmg"
dmg="$tmp/Xoop-macos-$arch.dmg"
detach() {
    hdiutil detach "$mount" -quiet || hdiutil detach "$mount" -force -quiet
}
cleanup() {
    if [ -e "$mount" ]; then
        rmdir "$mount" 2>/dev/null || detach || return
    fi
    rm -rf "$tmp"
}
trap cleanup EXIT
trap 'exit 1' HUP INT TERM
export TMPDIR="$tmp/" PYTHONDONTWRITEBYTECODE=1
python3 -m pip --isolated --disable-pip-version-check install --quiet \
    --only-binary=:all: --no-cache-dir --no-compile --no-deps --require-hashes \
    --target "$tmp/python" -r scripts/macos-dmg-requirements.txt
layout() {
    PYTHONPATH="$tmp/python" python3 -s scripts/macos-dmg-layout.py "$1" "$mount"
}

# Store both representations in one TIFF. Finder chooses 1x or 2x at the
# window's actual display scale, while the point dimensions stay identical.
for scale in 1 2; do
    dpi=$((72 * scale))
    sips -s format tiff -s formatOptions lzw -s dpiWidth "$dpi" -s dpiHeight "$dpi" \
        -z "$((380 * scale))" "$((680 * scale))" assets/macos/Install.svg \
        --out "$tmp/$scale.tiff" >/dev/null
done
tiffutil -cathidpicheck "$tmp/1.tiff" "$tmp/2.tiff" -out "$tmp/Install.tiff"

kb=$(du -sk "$app" | cut -f1)
hdiutil create -quiet -volname Xoop -layout NONE -fs HFS+ -size "$((kb / 1024 + 48))m" "$rw"
hdiutil attach -quiet -nobrowse -noautoopen -mountpoint "$mount" "$rw"
mkdir "$mount/.background"
cp "$tmp/Install.tiff" "$mount/.background/Install.tiff"
cp "$app/Contents/Resources/AppIcon-Classic.icns" "$mount/.VolumeIcon.icns"
SetFile -a C "$mount"
touch "$mount/.xoop-dmg"
ditto --norsrc "$app" "$mount/Xoop.app"
ln -s /Applications "$mount/Applications"
layout write
detach

hdiutil convert -quiet "$rw" -format UDZO -imagekey zlib-level=9 -o "$dmg"
hdiutil verify -quiet "$dmg"
hdiutil attach -quiet -readonly -nobrowse -noautoopen -mountpoint "$mount" "$dmg"
layout verify
test -f "$mount/.xoop-dmg"
test "$(readlink "$mount/Applications")" = /Applications
cmp "$tmp/Install.tiff" "$mount/.background/Install.tiff"
diff -qr "$app" "$mount/Xoop.app"
codesign --verify --strict --all-architectures "$mount/Xoop.app"
exe="$mount/Xoop.app/Contents/MacOS/Xoop"
if [ "$arch" = universal ]; then
    lipo "$exe" -verify_arch arm64 x86_64
else
    test "$(lipo -archs "$exe")" = "$arch"
fi
detach
mv "$dmg" "$work/"
