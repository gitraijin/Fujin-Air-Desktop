# Fujin Air Desktop

A desktop client for Nostr: relay-based groups (NIP-29) like Discord, direct
messages, feeds, live streams and music, the desktop sibling of the
[Fujin Air](https://github.com/gitraijin/Fujin-Air) phone app. Written in Rust
with [Iced](https://iced.rs) and [rust-nostr](https://github.com/rust-nostr/nostr);
Linux first, Windows too. **Beta.**

Download: <https://raijinhub.com/fujin/#desktop> (Linux and Windows; the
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
  Videos in a thread play muted by themselves.
- **Accounts:** nsec, read-only npub, or a signer app (NIP-46: QR code or
  bunker:// link); several accounts; status (NIP-38).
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
`~/.local`.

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

Built on Linux with MinGW (no Visual Studio needed): `scripts/build-windows.sh`
puts `fujin-air-<version>-<commit>-windows-x64.exe` into `dist/`. Only Windows'
own DLLs are needed. On machines without a working GPU driver (some VMs),
start it with `ICED_BACKEND=tiny-skia` for software rendering.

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

AGPL-3.0. Manrope and Noto Color Emoji fonts: SIL Open Font License
(`assets/fonts/NotoColorEmoji-LICENSE.txt`).
