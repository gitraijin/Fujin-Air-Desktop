#!/usr/bin/env bash
# Builds the Windows .exe WITH voice calls (sound) on whendy (MSVC; the
# prebuilt libwebrtc is for MSVC only), into dist/.
#   once on whendy: Visual Studio Build Tools (C++), rustup (x86_64-pc-windows-msvc)
# The live/music player (GStreamer) stays off on Windows.
set -euo pipefail
cd "$(dirname "$0")/.."
remote='C:\Users\admin\claude\Fujin-Air-Desktop'
ssh whendy "if not exist $remote mkdir $remote"
tar --exclude=./target --exclude=./dist --exclude=./.git -cf - . | ssh whendy "cd $remote && tar -xf -"
ssh whendy "cd $remote && %USERPROFILE%\\.cargo\\bin\\cargo build --release --locked --no-default-features --features calls"
version=$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)
commit=$(git rev-parse --short HEAD)
mkdir -p dist
out="dist/fujin-air-$version-$commit-windows-x64.exe"
scp -q "whendy:C:/Users/admin/claude/Fujin-Air-Desktop/target/release/fujin-air-desktop.exe" "$out"
ls -la "$out"
