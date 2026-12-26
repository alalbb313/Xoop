#!/bin/sh
# Package exactly the staged app without access to the code signing key.
set -eu
cd "$(dirname "$0")/.."
. ./.local-env
work=$1
arch=$2
version=$3
app="$work/Xoop.app"
case "$arch" in arm64|x86_64|universal) ;; *) exit 2 ;; esac
codesign --verify --strict --all-architectures "$app"
# Archive the signed bundle before Finder adds the local user's custom icon.
archive="Xoop-macos-$arch.zip"
ditto -c -k --norsrc --keepParent "$app" "$work/$archive"
# Match the in-app updater's strict layout, including duplicate detection.
python3 -B - "$work/$archive" <<'PY'
import sys, zipfile
files = {"Xoop.app/Contents/" + name for name in (
    "Info.plist", "_CodeSignature/CodeResources", "MacOS/Xoop",
    "Resources/AppIcon-Classic.icns", "Resources/Assets.car", "Resources/LICENSE",
)}
with zipfile.ZipFile(sys.argv[1]) as archive:
    names = archive.namelist()
    if len(set(names)) != len(names) or {n for n in names if not n.endswith("/")} != files:
        raise SystemExit("Unexpected macOS update ZIP contents")
    if any(n.endswith("/") and not any(f.startswith(n) for f in files) for n in names):
        raise SystemExit("Unexpected macOS update ZIP directory")
PY
# Keep the original ZIP layout for existing in-app updaters.
installer="Xoop-macos-$arch.pkg"
image="Xoop-macos-$arch.dmg"
sh scripts/package-macos-installer.sh "$work" "$arch" "$version"
sh scripts/package-macos-dmg.sh "$work" "$arch" "$version"
# For local testing, sign just this architecture. The release job signs
# all platforms together after collecting every tested package.
if [ "${GITHUB_ACTIONS:-}" != true ]; then
    python3 -B scripts/sign-updates.py "v$version" "$work" --macos-arch "$arch"
    mv "$work/SHA256SUMS" "$work/SHA256SUMS.sig" "$PWD/dist/"
fi
mv "$work/$installer" "$PWD/dist/$installer"
mv "$work/$image" "$PWD/dist/$image"
mv "$work/$archive" "$PWD/dist/$archive"
echo "$PWD/dist/$installer"
echo "$PWD/dist/$image"
echo "$PWD/dist/$archive"
