#!/usr/bin/env bash
# Builds the Windows .exe on Linux (MinGW cross build), into dist/: WITHOUT
# calls (no sound). Releases: scripts/build-windows-msvc.sh (on whendy, with calls).
#   once: sudo dnf install mingw64-gcc mingw64-gcc-c++ mingw64-winpthreads-static
#         rustup target add x86_64-pc-windows-gnu
set -euo pipefail
cd "$(dirname "$0")/.."
export PATH="$HOME/.cargo/bin:$PATH"
# Without calls: the prebuilt libwebrtc is for MSVC, not MinGW.
cargo build --release --target x86_64-pc-windows-gnu --no-default-features
version=$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)
commit=$(git rev-parse --short HEAD)
mkdir -p dist
out="dist/fujin-air-$version-$commit-windows-x64.exe"
cp target/x86_64-pc-windows-gnu/release/fujin-air-desktop.exe "$out"
ls -la "$out"
