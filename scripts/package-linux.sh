#!/usr/bin/env bash
# Build the desktop installer from the exact executable used for in-app updates.
set -euo pipefail
umask 022
cd "$(dirname "$0")/.."

arch=${1:?expected x86_64, x86 or arm64}
version=${2:?expected Xoop version}
case "$arch" in
    x86_64) deb_arch=amd64 ;;
    x86) deb_arch=i386 ;;
    arm64) deb_arch=arm64 ;;
    *) echo "Unsupported Linux architecture $arch" >&2; exit 2 ;;
esac
if [[ ! "$version" =~ ^[0-9]+[.][0-9]+[.][0-9]+$ ]]; then
    echo "Expected a numeric Xoop release version" >&2
    exit 2
fi

prefix=.local/linux
binary="dist/xoop-linux-$arch"
cmp "$binary" "$prefix/bin/xoop"
work=$(mktemp -d "$PWD/.local/deb.XXXXXXXX")
trap 'rm -rf -- "$work"' EXIT
export TMPDIR="$work"
root="$work/package"
app_id=app.xoop.gpui

# Copy only the staged application, launcher and icons. Never package user data.
install -Dm755 "$prefix/bin/xoop" "$root/usr/bin/xoop"
launcher="share/applications/$app_id.desktop"
install -Dm644 "$prefix/$launcher" "$root/usr/$launcher"
for size in 16 24 32 48 64 96 128 256 512; do
    icon="share/icons/hicolor/${size}x${size}/apps/$app_id.png"
    install -Dm644 "$prefix/$icon" "$root/usr/$icon"
done
install -Dm644 LICENSE "$root/usr/share/doc/xoop/copyright"

mkdir "$root/DEBIAN"
cat > "$root/DEBIAN/control" <<EOF
Package: xoop
Version: $version
Architecture: $deb_arch
Section: x11
Priority: optional
Maintainer: alalbb313 <alalbb313@users.noreply.github.com>
Homepage: https://github.com/alalbb313/Xoop
Installed-Size: $(du -sk --apparent-size "$root/usr" | cut -f1)
Depends: libc6 (>= 2.35), libgcc-s1, libstdc++6, libx11-6, libx11-xcb1, libxcb1, libxcursor1, libxi6, libxkbcommon0, libxkbcommon-x11-0, libfontconfig1, libfreetype6, curl, ca-certificates, xdg-utils
Recommends: fonts-dejavu-core, iputils-ping, poppler-utils, zenity
Suggests: fonts-noto-cjk, pulseaudio-utils, ffmpeg, nodejs (>= 18)
Description: Radial window management and desktop tools for X11
 Arrange windows with keyboard shortcuts or a radial menu. Capture and
 annotate screenshots, recognize text, and manage clipboard history.
EOF

deb="$work/xoop.deb"
dpkg-deb --root-owner-group -Zxz --build "$root" "$deb"
test "$(dpkg-deb --field "$deb" Package)" = xoop
test "$(dpkg-deb --field "$deb" Version)" = "$version"
test "$(dpkg-deb --field "$deb" Architecture)" = "$deb_arch"
dpkg-deb --extract "$deb" "$work/check"
diff -r "$root/usr" "$work/check/usr"
test -x "$work/check/usr/bin/xoop"
python3 scripts/verify-target.py "$work/check/usr/bin/xoop" linux "$arch"
mv "$deb" "$binary.deb"
