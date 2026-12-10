#!/usr/bin/env bash
# Packs the Windows build with its own GStreamer (player, live streams, videos
# in the feed) into dist/fujin-air-desktop-<version>-<commit>-windows-x64.zip.
#   scripts/package-windows.sh <fujin-air-desktop.exe> <gstreamer dir>
# <gstreamer dir>: a copy of the MSVC x86_64 GStreamer runtime (bin, lib/
# gstreamer-1.0, lib/gio, libexec, etc/ssl, share/licenses), e.g. fetched with
#   ssh whendy 'cd C:\gstreamer && tar -cf - bin lib/gstreamer-1.0 lib/gio libexec etc/ssl share/licenses' | tar -xf -
# Only the plugins playback needs go in, plus every DLL they (and the app)
# load, found by reading the import tables (objdump from mingw64-binutils).
set -euo pipefail
exe=${1:?exe}
gst=${2:?gstreamer dir}
cd "$(dirname "$0")/.."
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
commit=$(git rev-parse --short HEAD)
name=fujin-air-desktop-$version-$commit-windows-x64
work=$(mktemp -d)
out="$work/$name"
mkdir -p "$out/lib/gstreamer-1.0" "$out/lib/gio/modules" "$out/libexec/gstreamer-1.0" "$out/etc/ssl/certs" dist

# Plugins for playbin3: HTTP/HLS/DASH, MP4/WebM/MKV/TS/Ogg, H.264/H.265/VP8/
# VP9/AV1 (libav, dav1d, vpx, Direct3D/Media Foundation decoders), AAC/MP3/
# Opus/Vorbis/FLAC, Windows sound (WASAPI), speeds (scaletempo in audiofx).
plugins="coreelements playback typefindfunctions videoconvertscale audioconvert audioresample volume app
autodetect wasapi wasapi2 directsound soup gio adaptivedemux2 hls dash isomp4 matroska mpegtsdemux ogg
libav dav1d vpx openh264 d3d11 d3d12 mediafoundation codectimestamper videoparsersbad audioparsers
id3demux icydemux audiofx opus opusparse vorbis flac mpg123 wavparse pbtypes rawparse videorate
videofilter deinterlace"
for p in $plugins; do
  install -m 644 "$gst/lib/gstreamer-1.0/gst$p.dll" "$out/lib/gstreamer-1.0/"
done
install -m 644 "$gst/lib/gio/modules/gioopenssl.dll" "$out/lib/gio/modules/"
install -m 755 "$gst/libexec/gstreamer-1.0/gst-plugin-scanner.exe" "$out/libexec/gstreamer-1.0/"
install -m 644 "$gst/etc/ssl/certs/ca-certificates.crt" "$out/etc/ssl/certs/"
install -m 755 "$exe" "$out/fujin-air-desktop.exe"

# Every DLL from GStreamer's bin that something in the package imports.
python3 -I - "$out" "$gst/bin" <<'PY'
import os, shutil, subprocess, sys
out, binDir = sys.argv[1], sys.argv[2]
have = {f.lower(): f for f in os.listdir(binDir) if f.lower().endswith('.dll')}
todo = [os.path.join(r, f) for r, _, fs in os.walk(out) for f in fs if f.lower().endswith(('.dll', '.exe'))]
copied = set()
while todo:
    pe = todo.pop()
    dump = subprocess.run(['x86_64-w64-mingw32-objdump', '-p', pe], capture_output=True, text=True).stdout
    for line in dump.splitlines():
        line = line.strip()
        if not line.startswith('DLL Name:'):
            continue
        dll = line.split(':', 1)[1].strip().lower()
        if dll in have and dll not in copied:
            copied.add(dll)
            dst = os.path.join(out, have[dll])
            shutil.copy2(os.path.join(binDir, have[dll]), dst)
            todo.append(dst)
print(f'{len(copied)} DLLs from GStreamer')
PY

install -m 644 LICENSE README.md "$out/"
mkdir -p "$out/licenses"
cp -r "$gst/share/licenses/." "$out/licenses/" 2>/dev/null || true
cat > "$out/README-Windows.txt" <<'TXT'
Fujin Air for Windows
=====================

Start fujin-air-desktop.exe. Keep the folder together: the player
(live streams, music, videos) uses the GStreamer files beside it
(DLLs, lib\gstreamer-1.0). Nothing is installed; delete the folder to
remove it (settings stay in %APPDATA%\Raijin\fujin-air).

GStreamer (LGPL) and its libraries keep their own licences, see licenses\.
TXT
(cd "$work" && rm -f "$OLDPWD/dist/$name.zip" && zip -qr -9 "$OLDPWD/dist/$name.zip" "$name")
du -sh "$out" | cut -f1 | sed 's/^/unpacked: /'
rm -rf "$work"
ls -la "dist/$name.zip"
