#!/bin/sh
# Package the exact signed Xoop.app staged by package-macos.sh.
set -eu
script_dir=$(cd "$(dirname "$0")" && pwd)
cd "$1"
arch=$2
version=$3
case "$arch" in
    arm64|x86_64) hosts=$arch ;;
    universal) hosts=arm64,x86_64 ;;
    *) exit 2 ;;
esac
app=Xoop.app
info="$app/Contents/Info.plist"
bundle_id=$(plutil -extract CFBundleIdentifier raw "$info")
minimum=$(plutil -extract LSMinimumSystemVersion raw "$info")
test "$bundle_id" = app.loop.gpui
test "$(plutil -extract CFBundleShortVersionString raw "$info")" = "$version"
pkg_id=app.xoop.installer
installer="Xoop-macos-$arch.pkg"

# Limit the payload to the app. Never relocate onto another Xoop.app found
# by Launch Services, or merge stale files into the new signed bundle.
mkdir payload installer-scripts
install -m 755 "$script_dir/macos-postinstall.sh" installer-scripts/postinstall
/bin/sh -n installer-scripts/postinstall
ditto --norsrc "$app" "payload/$app"
cat > components.plist <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><array><dict>
    <key>RootRelativeBundlePath</key><string>Xoop.app</string>
    <key>BundleIsRelocatable</key><false/>
    <key>BundleIsVersionChecked</key><true/>
    <key>BundleHasStrictIdentifier</key><true/>
    <key>BundleOverwriteAction</key><string>upgrade</string>
</dict></array></plist>
PLIST
pkgbuild --root payload --install-location /Applications \
    --scripts installer-scripts \
    --component-plist components.plist --ownership recommended \
    --identifier "$pkg_id" --version "$version" Xoop.pkg

# Keep artwork and localized text in the product archive, outside Xoop.app.
# Installer selects the appearance and the .lproj folder at display time.
python3 "$script_dir/installer/macos/pages.py" "$info" resources
for image in Installer InstallerDark; do
    sips -s format png -s dpiWidth 144 -s dpiHeight 144 -z 836 1240 \
        "$script_dir/../assets/macos/$image.svg" --out "resources/$image.png" >/dev/null
done

cat > Distribution.xml <<XML
<?xml version="1.0" encoding="UTF-8"?>
<installer-gui-script minSpecVersion="2">
    <title>Xoop $version</title>
    <product id="$bundle_id" version="$version"/>
    <background file="Installer.png" mime-type="image/png" scaling="tofit" alignment="bottomleft"/>
    <background-darkAqua file="InstallerDark.png" mime-type="image/png" scaling="tofit" alignment="bottomleft"/>
    <welcome file="welcome.rtf" mime-type="text/rtf"/>
    <conclusion file="conclusion.rtf" mime-type="text/rtf"/>
    <options customize="never" require-scripts="false" hostArchitectures="$hosts"/>
    <domains enable_anywhere="false" enable_currentUserHome="false" enable_localSystem="true"/>
    <volume-check><allowed-os-versions><os-version min="$minimum"/></allowed-os-versions></volume-check>
    <choices-outline><line choice="xoop"/></choices-outline>
    <choice id="xoop" visible="false"><pkg-ref id="$pkg_id"/></choice>
    <pkg-ref id="$pkg_id" version="$version">Xoop.pkg</pkg-ref>
    <pkg-ref id="$pkg_id"><must-close><app id="$bundle_id"/></must-close></pkg-ref>
</installer-gui-script>
XML
productbuild --distribution Distribution.xml --resources resources --package-path . "$installer"

# Validate the installer without installing or launching it. The arm64
# archive is also packaged on Intel runners.
pkgutil --expand-full "$installer" expanded
component=expanded/Xoop.pkg
installed="$component/Payload/$app"
diff -qr resources expanded/Resources
test "$(xmllint --xpath 'string(/installer-gui-script/options/@hostArchitectures)' expanded/Distribution)" = "$hosts"
test "$(xmllint --xpath 'string(//os-version/@min)' expanded/Distribution)" = "$minimum"
test "$(xmllint --xpath 'string(/pkg-info/@install-location)' "$component/PackageInfo")" = /Applications
test "$(xmllint --xpath 'string(/pkg-info/@identifier)' "$component/PackageInfo")" = "$pkg_id"
test "$(xmllint --xpath 'string(/pkg-info/@version)' "$component/PackageInfo")" = "$version"
test "$(xmllint --xpath 'string(/pkg-info/@relocatable)' "$component/PackageInfo")" = false
test "$(xmllint --xpath 'string(/pkg-info/upgrade-bundle/bundle/@id)' "$component/PackageInfo")" = "$bundle_id"
test "$(xmllint --xpath 'count(/pkg-info/scripts/postinstall)' "$component/PackageInfo")" = 1
test -x "$component/Scripts/postinstall"
cmp installer-scripts/postinstall "$component/Scripts/postinstall"
test -x "$installed/Contents/MacOS/Xoop"
if [ "$arch" = universal ]; then
    lipo "$installed/Contents/MacOS/Xoop" -verify_arch arm64 x86_64
else
    test "$(lipo -archs "$installed/Contents/MacOS/Xoop")" = "$arch"
fi
diff -qr payload "$component/Payload"
diff -qr "$app" "$installed"
codesign --verify --strict --all-architectures "$installed"
