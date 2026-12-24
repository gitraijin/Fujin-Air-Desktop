# AGENTS.md – Fujin Air Desktop

Arbeitsanweisungen für Agenten in diesem Repo (Rust/Iced Nostr-Client,
AGPL-3.0-only). Sprache der Commits: Englisch, klein und fokussiert
(Stil `release: bump version to 0.2.3`, `media: fullscreen video mode`).

## Bauen und Testen

```sh
export PATH=$HOME/.cargo/bin:$PATH     # Rust 1.100
cargo build                            # debug
cargo test                             # Unit-Tests (DM-/Typing-Roundtrips in src/net.rs)
cargo run --release                    # features: calls (LiveKit/WebRTC), media (GStreamer)
cargo run --release --no-default-features
```

Build-Abhängigkeiten (Fedora): `gcc clang pkgconf-pkg-config wayland-devel
libxkbcommon-devel fontconfig-devel freetype-devel vulkan-loader-devel
alsa-lib-devel gstreamer1-devel gstreamer1-plugins-base-devel` (Details im README).

Technik: iced 0.14, nostr-sdk 0.45. Bekannte SDK-Kuriositäten:
`UnsignedEvent::new(pubkey, created_at, kind, tags, content)` (Tags VOR
Content), `EventId::to_bech32` braucht den `ToBech32`-Trait im Scope,
`iced::Text` braucht `.into()` für `Element`, `u32`-Capture in `'static`-
Closures braucht `move`.

## i18n (Pflicht)

- **Jeder** neue User-Text im Code: `tr("en", "de")` – nie freie Strings.
- Danach: `python3 scripts/i18n_extract.py` (schreibt `i18n/source.json`,
  meldet pro Sprache fehlende Schlüssel; `--missing` schreibt
  `i18n/<lang>.missing.json`).
- Fehlende Schlüssel in **alle 8** Dateien übersetzen: `i18n/es.json,
  fr.json, it.json, pt.json, ja.json, zh.json, ru.json, el.json`
  (JSON, sortierte Keys, 1-space-Einrückung).
- Verifikation: `python3 scripts/i18n_extract.py --check` muss mit 0
  enden. Die `i18n/*.missing.json` sind temporär und werden nach dem
  Ausfüllen gelöscht.

## Konsole und Add-ons

- Konsole (F12, „Geek mode"): Commands werden in `src/console.rs`
  dispatched, Add-ons in `src/addons.rs` (id, Name, Beschreibung, owner).
- Add-ons sind standardmäßig **aus**; an via `settings.json`
  (`"addons": ["id"]`) oder `addons on <id>` in der Konsole.
- Der Konsolenlog speichert 5000 Zeilen; lange Inhalte (z. B. NIP-Specs
  via `nip <number>`) gehören in die Seitenspalte (`ConsoleState.nip`),
  nicht in den Log.
- Relay-Zustand und NIP-11: `net::relay_report()` (Console-Command
  `relays`), NIP-11-Daten: `net::relay_info()`.

## GUI-Tests ohne Display (Xvfb)

1. `Xvfb :77 -screen 0 1440x900x24 &` und `xfwm4 &` (WM nötig, sonst
   verliert `xdotool windowactivate` den Fokus).
2. Eigene Config: `XDG_CONFIG_HOME=/tmp/…/.config` mit
   `fujin-air/accounts.json` (`{"list":[{"nsec":"…","pubkey":"<hex>","name":"…"}],"active":"<hex>"}`)
   und `fujin-air/settings.json` (z. B. `{"addons":["nostr","publish"]}`).
   Test-Keys: `nostr login --new` (CLI, v1.8.7 in `/usr/local/bin/nostr`)
   oder `examples/local_relay` (in-memory-Relay auf ws://127.0.0.1:7777,
   dazu `FUJIN_BOOTSTRAP=ws://127.0.0.1:7777`).
3. `DISPLAY=:77 XDG_CONFIG_HOME=… ./target/debug/fujin-air-desktop &`
4. Fenster (1280x800, WM stellt es auf 5,29): `xdotool search --name
   "Fujin Air"` → `xdotool windowactivate --sync <win>`, dann `F12` für
   die Konsole. Befehle in das Inputfeld unten: klicken
   (`xdotool mousemove <5+dx> <29+dy> click 1`), dann `xdotool type` +
   `Return`.
5. Screenshots: `import -window <win> datei.png`; Ausschnitte mit
   `convert … -crop`.
6. DMs/Typing von der anderen Seite testen: `examples/dm_probe.rs`
   (`keygen`, `inbox`, `send`, `listen`).

## Release-Prozess

1. Version in `Cargo.toml` erhöhen, Commit `release: bump version to X.Y.Z`.
2. **Linux:** auf alter glibc bauen (Debian 12), dann
   `scripts/package-linux.sh <binary>` →
   `dist/fujin-air-desktop-<ver>-linux-x64.tar.gz`
   (Test-Pakete: `TEST=<label>`; nie der Released-Name).
3. **Windows:** MSVC-Maschine mit GStreamer 1.28 „full“ in `C:\gstreamer`;
   `scripts/build-windows-msvc.sh` (holt die .exe nach `dist/`) +
   `scripts/package-windows.sh <exe> <gst-verzeichnis>` →
   `fujin-air-desktop-<ver>-<commit>-windows-x64.zip`.
4. **macOS:** kein Mac im Netz – baut `.github/workflows/macos.yml` auf
   GitHub (nur Apple Silicon `macos-latest`, GStreamer aus Homebrew). Kein
   Intel-Build: Homebrew hat dort seit 2026 keine Bottles mehr (Tier 3), der
   Quell-Build lief jedes Mal in Fehler oder Zeitlimits – entfernt 2026-12-18.
   Artefakte (`.dmg`/`.zip`/`.sha256`, Test-Label wie oben via
   `workflow_dispatch`-Eingabe `test`) nach `dist/` holen. Die App braucht
   zur Laufzeit `brew install gstreamer` – wie Linux die Distro-Pakete.
5. Artefakte + PGP-signierte `SHA256SUMS` unter
   `raijinhub.com/downloads/` ausliefern (Webseite: vps01).
6. `~/claude/raijinhub-site/fujin-desktop/latest.json` aktualisieren
   (`version`, `date`, `notes`, `downloads`, `sha256`) – das liest der
   App-Update-Check (`src/update.rs`, einmal täglich). Die Datei erzeugt der
   Site-Build aus `src/fujin-desktop-downloads.json`; neue Plattformen erst
   in dessen `plat`-Zuordnung in `scripts/build.mjs` eintragen. Deploy der
   Webseite: `raijin-deploy`-Skill laden (vps01).
7. **GitHub-Releases:** `scripts/publish-release.sh <ver> <datei>...` legt das
   `v<ver>`-Release an (oder hängt an ein bestehendes an): dieselben
   kanonisch benannten Dateien wie auf der Webseite
   (`raijinhub-site/downloads/`), dazu eine eigene signierte `SHA256SUMS`.
   Die macOS-Dateien aus dem CI-Lauf (Schritt 4) gehören mit hinein.
   `TARGET=<commit>` setzt den Tag auf den Release-Commit
   (`release: bump version to <ver>`).
8. **Homebrew-Tap:** `~/claude/homebrew-raijinhub/Casks/fujin-air.rb` auf die
   neue Version setzen (`version` und `sha256 arm:` aus der
   Release-DMG — Anleitung im README des Tap-Repos), Commit + Push. Nutzer
   installieren damit mit
   `brew tap gitraijin/raijinhub && brew install --cask fujin-air`.

## Git und Doku

- RaijinHub-Repo (remote `git@github.com:gitraijin/Fujin-Air-Desktop.git`):
  vor jedem `git commit`/`git push` den `raijin-git`-Skill laden.
- Betriebliche Änderungen am App-Verhalten dokumentieren: neue Seite unter
  `~/claude/raijin-admin/handbook/content/fujin-desktop/` (nächste
  fortlaufende Nummer, `_nav.json` ergänzen, Commit als Smith (Claude: als Raider),
  Deploy: `scripts/deploy-handbook.sh`, `raijin-deploy`-Skill laden).
