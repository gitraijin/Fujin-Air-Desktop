#!/usr/bin/env bash
# Packs a Linux release: dist/fujin-air-desktop-<version>-linux-x64.tar.gz with
# the binary, an install script, a menu entry, the icon, README and licence.
#   scripts/package-linux.sh <binary>
# Build the binary on an old glibc (Debian 12, see README) so it runs on
# most distributions, not only on the newest.
set -euo pipefail
bin=${1:?binary}
cd "$(dirname "$0")/.."
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
# TEST=<label>: a test package with its own name (never the released file).
name=fujin-air-desktop-$version${TEST:+-$TEST}-linux-x64
work=$(mktemp -d)
mkdir -p "$work/$name" dist
install -m 755 "$bin" "$work/$name/fujin-air-desktop"
strip "$work/$name/fujin-air-desktop" 2>/dev/null || true
if command -v magick >/dev/null; then magick assets/images/icon.png -resize 512x512 "$work/$name/fujin-air.png"; else install -m 644 assets/images/icon.png "$work/$name/fujin-air.png"; fi
install -m 644 LICENSE README.md "$work/$name/"
cat > "$work/$name/fujin-air.desktop" <<'DESKTOP'
[Desktop Entry]
Type=Application
Name=Fujin Air
GenericName=Nostr client
Comment=Groups, messages, feeds and live streams on Nostr
Exec=fujin-air-desktop
Icon=fujin-air
Terminal=false
Categories=Network;InstantMessaging;Chat;
StartupWMClass=fujin-air
DESKTOP
cat > "$work/$name/install.sh" <<'INSTALL'
#!/bin/sh
# Puts Fujin Air into ~/.local (no root needed). Remove: install.sh --remove
set -e
here=$(cd "$(dirname "$0")" && pwd)
bin="$HOME/.local/bin"; apps="$HOME/.local/share/applications"; icons="$HOME/.local/share/icons/hicolor/512x512/apps"
if [ "$1" = "--remove" ]; then
  rm -f "$bin/fujin-air-desktop" "$apps/fujin-air.desktop" "$icons/fujin-air.png" "$HOME/.config/autostart/fujin-air.desktop"
  echo "Fujin Air removed (settings stay in ~/.config/fujin-air)."
  exit 0
fi
mkdir -p "$bin" "$apps" "$icons"
install -m 755 "$here/fujin-air-desktop" "$bin/"
install -m 644 "$here/fujin-air.png" "$icons/"
sed "s|^Exec=.*|Exec=$bin/fujin-air-desktop|" "$here/fujin-air.desktop" > "$apps/fujin-air.desktop"
command -v update-desktop-database >/dev/null && update-desktop-database "$apps" 2>/dev/null || true
echo "Fujin Air installed: menu entry \"Fujin Air\", or run $bin/fujin-air-desktop"
INSTALL
chmod 755 "$work/$name/install.sh"
tar -C "$work" -czf "dist/$name.tar.gz" "$name"
rm -rf "$work"
echo "dist/$name.tar.gz"
