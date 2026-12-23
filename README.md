# Fujin Air Desktop

A desktop client for Nostr: relay-based groups (NIP-29) like Discord, direct
messages, feeds, live streams and music, the desktop sibling of the
[Fujin Air](https://github.com/gitraijin/Fujin-Air) phone app. Written in Rust
with [Iced](https://iced.rs) and [rust-nostr](https://github.com/rust-nostr/nostr);
Linux first, Windows and macOS (Apple Silicon) too. **Beta.**

Download: <https://raijinhub.com/fujin/#desktop> (Linux, Windows and macOS; the
checksums are in the PGP-signed `SHA256SUMS`).

## What it does

- **Groups (NIP-29):** saved groups in the rail, chat with replies, reactions,
  custom emoji, mentions, unread counters, threads (kind 11/1111), members and
  admins, moderation, creating groups, invite codes, voice rooms (LiveKit).
- **Direct messages:** NIP-17 gift wraps (and old NIP-04), replies, reactions,
  retries, voice calls between two people (WebRTC, signalled over Nostr).
- **Feeds:** everyone / your circle, threads, reposts, likes with emoji,
  saved notes (kind 10003), a reading view for articles (kind 30023).
- **Live and music:** NIP-53 streams with live chat, music and podcasts, one
  player for the whole app with a movable video window (GStreamer).
  Videos in the feed and in threads play muted by themselves while they are
  on screen; a click plays them with sound.
- **People:** find anyone by name (NIP-50 search relays), npub/nprofile or
  NIP-05 address (name@domain, checked addresses get a ✓): "People" tab on
  the home page and the search above your friends.
- **Accounts:** nsec, read-only npub, or a signer app (NIP-46: QR code or
  bunker:// link); several accounts; status (NIP-38).
- **Network:** your relay list (NIP-65: add, remove, read/write, state and
  ping, publish), your own start relays, and Tor (SOCKS5: only .onion relays,
  or everything incl. pictures and uploads) in Settings > Network & Tor.
- **Tray:** closing the window keeps Fujin Air running in the tray (menu:
  open/hide, status, notifications, settings, quit), start in the tray, start
  at login; switch it in Settings > Tray & start. On Linux it is a
  StatusNotifierItem: KDE, Cinnamon, XFCE and others show it, GNOME needs the
  AppIndicator extension (Fedora: `sudo dnf install
  gnome-shell-extension-appindicator`, log out and in, switch it on in
  Extensions). Without a tray, closing the window quits as before.
- **More:** 18 themes, zoom, 10 languages, translation through your own
  LibreTranslate, a snipping tool with drawing, Blossom uploads,
  notifications, and a console (F12) with live logs, commands and add-ons.

Updates: the app looks once a day at
`https://raijinhub.com/fujin-desktop/latest.json` (switch off in the console:
`update auto off`).

## Add-ons

Add-ons are part of the app (`src/addons.rs`) and only come from this
repository: nothing is downloaded or run from elsewhere. Ideas and new
add-ons are welcome as a pull request. In the app: `addons`, `addons on <id>`.

## Run the Linux download

Unpack the archive and start `fujin-air-desktop`. It needs GStreamer (with
the good/bad/libav plugins for videos and streams) and ALSA/PipeWire, which
most desktops have:

```sh
# Fedora
sudo dnf install gstreamer1 gstreamer1-plugins-base gstreamer1-plugins-good gstreamer1-plugins-bad-free gstreamer1-plugin-libav
# Debian / Ubuntu
sudo apt install libgstreamer1.0-0 gstreamer1.0-plugins-base gstreamer1.0-plugins-good gstreamer1.0-plugins-bad gstreamer1.0-libav
```

`install.sh` in the archive puts the app, its icon and a menu entry into
`~/.local`. Started without it, the app adds its own menu entry and icon to
`~/.local/share` (GNOME: Activities and the dock).

## Build

```sh
# Fedora
sudo dnf install gcc clang pkgconf-pkg-config wayland-devel libxkbcommon-devel fontconfig-devel freetype-devel \
  vulkan-loader-devel alsa-lib-devel gstreamer1-devel gstreamer1-plugins-base-devel
cargo run --release
```

Calls need clang (libwebrtc is built against libc++); without calls and
media: `cargo run --release --no-default-features`.

## Windows

Releases are built with MSVC on a Windows machine (the prebuilt libwebrtc for
calls exists only for MSVC) with GStreamer's MSVC x86_64 package installed in
`C:\gstreamer` (1.28, "full" install, it brings pkg-config):
`scripts/build-windows-msvc.sh` copies the sources over, builds with calls and
the player, and fetches the .exe into `dist/`. Then
`scripts/package-windows.sh <exe> <gstreamer copy>` makes
`fujin-air-desktop-<version>-<commit>-windows-x64.zip`: the app, the
GStreamer plugins playback needs and every DLL they import (about 63 MB, no
installation; the app points GStreamer at its own folder at start). The C
runtime is linked statically. A quick build without calls and player works on
Linux with MinGW: `scripts/build-windows.sh`. On machines without a GPU the
app renders in software (DX12 WARP).

## macOS

There is no Mac in the network, so the macOS builds run in GitHub Actions
(`.github/workflows/macos.yml`, Apple Silicon only, full features). There is
no Intel build: Homebrew has no bottles for Intel Macs since 2026.
`scripts/package-macos.sh <binary>` on a Mac packs the same `Fujin Air.app`
into a .dmg and a .zip with SHA256 sums. The app is ad-hoc signed (no Apple
certificate): on first start, right-click the app and choose Open. Like the
Linux build, the app links the system GStreamer, so a Mac needs
`brew install gstreamer` once — without it the app does not start.

## Testing without public relays

```sh
cargo run --example local_relay          # relay in memory on ws://127.0.0.1:7777
FUJIN_AUTH_DM=1 cargo run --example local_relay   # … gift wraps only after NIP-42 login
FUJIN_BOOTSTRAP=ws://127.0.0.1:7777 cargo run
```

`examples/test_bunker.rs` is a NIP-46 signer that approves everything
(`bunker <nsec> <relay,relay…>` prints a bunker:// link; `connect <nsec> <nostrconnect://…>`
plays the phone). `examples/kinko_sim.rs <nsec> <nostrconnect://…>` answers
a QR link the way Kinko does, and `examples/pair_probe.rs [relays]` plays the
app's side of the QR login against real relays. With
`FUJIN_CONNECT_RELAYS=ws://127.0.0.1:7777` and `FUJIN_PRINT_PAIRING=1` the
app pairs over the local relay and prints the link.

`examples/dm_probe.rs` is a second DM client for checking the app from the
other side: `keygen`, `inbox` (publish kind 10050), `send`, `listen`.

`FUJIN_BOOTSTRAP` (comma-separated) replaces the bootstrap relays for
accounts, profiles and DMs. Group relays are still the real ones.

## License

[AGPL-3.0-only](LICENSE). Manrope and Noto Color Emoji fonts: SIL Open Font License
(`assets/fonts/NotoColorEmoji-LICENSE.txt`).
