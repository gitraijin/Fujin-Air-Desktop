#!/usr/bin/env bash
# Packs a macOS release: dist/fujin-air-desktop-<version>-macos-arm64.dmg and
# .zip, each holding "Fujin Air.app" (Info.plist, icon, ad-hoc signature) plus
# a SHA256 sums file.
#   scripts/package-macos.sh <binary>
# Runs on macOS (needs sips, iconutil, hdiutil, ditto). The app links the
# system GStreamer, like the Linux build links the distro one: a Mac needs
# "brew install gstreamer" once, or the app does not start.
set -euo pipefail
bin=${1:?binary}
cd "$(dirname "$0")/.."
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
# TEST=<label>: a test package with its own name (never the released file).
# Apple Silicon only: there is no Intel build (Homebrew has no bottles there).
if [ "$(uname -m)" != arm64 ]; then
  echo "package-macos.sh: Apple Silicon only, this is $(uname -m)" >&2
  exit 1
fi
arch=arm64
name=fujin-air-desktop-$version${TEST:+-$TEST}-macos-$arch
app="Fujin Air.app"
work=$(mktemp -d)
mkdir -p "$work/$app/Contents/MacOS" "$work/$app/Contents/Resources" dist

install -m 755 "$bin" "$work/$app/Contents/MacOS/fujin-air-desktop"

# Icon: the whole iconset from the PNG, then the .icns.
iconset="$work/icon.iconset"
mkdir "$iconset"
for s in 16 32 128 256 512; do
  sips -z "$s" "$s" assets/images/icon.png --out "$iconset/icon_${s}x${s}.png" >/dev/null
  sips -z "$((s * 2))" "$((s * 2))" assets/images/icon.png --out "$iconset/icon_${s}x${s}@2x.png" >/dev/null
done
iconutil -c icns "$iconset" -o "$work/$app/Contents/Resources/icon.icns"
rm -rf "$iconset"

cat > "$work/$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>Fujin Air</string>
  <key>CFBundleDisplayName</key><string>Fujin Air</string>
  <key>CFBundleIdentifier</key><string>com.raijin.fujin-air</string>
  <key>CFBundleExecutable</key><string>fujin-air-desktop</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>CFBundleIconFile</key><string>icon</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSMicrophoneUsageDescription</key><string>Fujin Air uses the microphone for voice calls.</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.social-networking</string>
</dict>
</plist>
PLIST
printf 'APPL????' > "$work/$app/Contents/PkgInfo"

# Ad-hoc signature (no Apple certificate, like the unsigned Windows build);
# Gatekeeper then asks once: right-click the app, Open.
codesign --force --sign - "$work/$app"

cat > "$work/Readme-macos.txt" <<README
Fujin Air $version for macOS ($(uname -m)).

Drag "Fujin Air" to "Applications" and start it. The app carries no Apple
certificate: on the first start, right-click the app and choose Open (once).

The app links GStreamer, as the Linux build links the distro one. Install it
once with Homebrew, or the app does not start:

  brew install gstreamer
README

# .dmg with the app, the readme and an Applications alias. hdiutil is
# occasionally busy on CI runners; retry a few times.
stage="$work/stage"
mkdir "$stage"
cp -R "$work/$app" "$stage/"
cp "$work/Readme-macos.txt" "$stage/"
ln -s /Applications "$stage/Applications"
for i in 1 2 3; do
  hdiutil create -volname "Fujin Air" -srcfolder "$stage" -ov -format UDZO "dist/$name.dmg" && break
  if [ "$i" = 3 ]; then echo "hdiutil failed three times" >&2; exit 1; fi
  sleep 5
done

# .zip of the same app (ditto keeps the signature and the permissions).
ditto -c -k --keepParent "$work/$app" "dist/$name.zip"

( cd dist && shasum -a 256 "$name.dmg" "$name.zip" > "$name.sha256" )
rm -rf "$work"
echo "dist/$name.dmg"
echo "dist/$name.zip"
