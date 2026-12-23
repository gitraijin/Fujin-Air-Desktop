//! The saved accounts, in ~/.config/fujin-air/accounts.json (mode 0600;
//! older versions kept one account in account.json, taken over on start).
//!
//! The nsec sits in this file in plain text, readable only by the user.
//! Planned: the system keyring (Secret Service on Linux) instead.

use std::collections::HashMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SavedAccount {
    /// nsec (can write) …
    pub nsec: Option<String>,
    /// … or npub (read-only) …
    pub npub: Option<String>,
    /// … or a signer app (NIP-46): its bunker:// link and this app's own key
    /// for talking to it (not the account key).
    #[serde(default)]
    pub bunker: Option<String>,
    #[serde(default)]
    pub client_secret: Option<String>,
    /// The account's public key (hex): which entry this is. A signer-app
    /// login learns it only once the signer answered.
    #[serde(default)]
    pub pubkey: Option<String>,
    /// Name and picture from the profile, for the account list.
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub picture: Option<String>,
    /// Signed in for private messages too while another account is the main one.
    #[serde(default)]
    pub mail: bool,
}

impl SavedAccount {
    /// Has a key or a signer app: an npub alone cannot open messages.
    pub fn can_decrypt(&self) -> bool {
        self.nsec.is_some() || self.bunker.is_some()
    }
}

/// All accounts on this computer and the one in use.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Accounts {
    #[serde(default)]
    pub list: Vec<SavedAccount>,
    /// Public key (hex) of the account in use.
    #[serde(default)]
    pub active: Option<String>,
}

impl Accounts {
    pub fn get(&self, pubkey: &str) -> Option<&SavedAccount> {
        self.list.iter().find(|a| a.pubkey.as_deref() == Some(pubkey))
    }

    pub fn active(&self) -> Option<&SavedAccount> {
        self.active.as_deref().and_then(|p| self.get(p)).or(self.list.first())
    }

    /// Adds the account or replaces the entry with the same key (keeping its name and picture).
    pub fn upsert(&mut self, mut account: SavedAccount) {
        let Some(key) = account.pubkey.clone() else { return };
        if let Some(old) = self.list.iter_mut().find(|a| a.pubkey.as_deref() == Some(&key)) {
            account.name = account.name.or(old.name.take());
            account.picture = account.picture.or(old.picture.take());
            account.mail |= old.mail;
            *old = account;
        } else {
            self.list.push(account);
        }
        self.active = Some(key);
    }

    pub fn remove(&mut self, pubkey: &str) {
        self.list.retain(|a| a.pubkey.as_deref() != Some(pubkey));
        if self.active.as_deref() == Some(pubkey) {
            self.active = self.list.first().and_then(|a| a.pubkey.clone());
        }
    }
}

fn config_file(name: &str) -> Option<PathBuf> {
    directories::ProjectDirs::from("com", "raijin", "fujin-air").map(|d| d.config_dir().join(name))
}

/// The accounts; a single account.json of older versions comes along
/// (its public key is filled in by the caller, see `SavedAccount::pubkey`).
pub fn load_accounts() -> Accounts {
    if let Some(text) = config_file("accounts.json").and_then(|p| std::fs::read_to_string(p).ok()) {
        return serde_json::from_str(&text).unwrap_or_default();
    }
    let old: Option<SavedAccount> = config_file("account.json").and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| serde_json::from_str(&t).ok());
    Accounts { list: old.into_iter().collect(), active: None }
}

pub fn save_accounts(accounts: &Accounts) {
    let Some(path) = config_file("accounts.json") else { return };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    match serde_json::to_string_pretty(accounts) {
        Ok(text) => match write_private(&path, text.as_bytes()) {
            // The old single-account file is taken over now.
            Ok(()) => {
                if let Some(old) = config_file("account.json") {
                    let _ = std::fs::remove_file(old);
                }
            }
            Err(e) => crate::console::error("store", format!("could not save the accounts: {e}")),
        },
        Err(e) => crate::console::error("store", format!("could not save the accounts: {e}")),
    }
}

/* Settings: small preferences, in settings.json. */

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Settings {
    /// Blossom server for uploads; empty = the default.
    #[serde(default)]
    pub blossom: Option<String>,
    /// My GIF collection (links), newest first.
    #[serde(default)]
    pub gifs: Vec<String>,
    /// Spam filter for "All" and thread replies.
    #[serde(default)]
    pub spam: SpamFilter,
    /// Desktop notifications for DMs and mentions are on unless this is set.
    #[serde(default)]
    pub notifications_off: bool,
    /// Show the message text in notifications (else only who wrote).
    #[serde(default)]
    pub notification_hide_text: bool,
    /// GIFs move only when pointed at (saves power on weak machines).
    #[serde(default)]
    pub gifs_still: bool,
    /// Theme id (see style::LOOKS); empty = Fujin.
    #[serde(default)]
    pub theme: Option<String>,
    /// Accent colour on top of the theme ("#RRGGBB"); None = the theme's own.
    #[serde(default)]
    pub accent: Option<String>,
    /// Zoom of the whole app, 1.0 = 100 %.
    #[serde(default)]
    pub zoom: Option<f32>,
    /// Notifications per group (code host'id); missing = mentions and replies.
    #[serde(default)]
    pub group_notify: HashMap<String, NotifyLevel>,
    /// Microphone, speakers and noise suppression for calls.
    #[serde(default)]
    pub voice: VoiceSettings,
    /// Emoji reacted with most recently (quick reactions in the hover bar).
    #[serde(default)]
    pub recent_reactions: Vec<String>,
    /// How articles and saved notes are read.
    #[serde(default)]
    pub reader: ReaderSettings,
    /// Presence and status text of every account (hex key), so switching
    /// accounts does not carry one account's status over to the next.
    #[serde(default)]
    pub account_status: HashMap<String, AccountStatus>,
    /// My presence ("online", "away", "dnd", "offline"); None = never set.
    /// The active account's, filled from `account_status` at login.
    #[serde(default)]
    pub presence: Option<String>,
    /// My status text (NIP-38).
    #[serde(default)]
    pub status_text: String,
    /// Enter makes a new line (Ctrl + Enter sends) instead of sending.
    #[serde(default)]
    pub enter_newline: bool,
    /// Width of the live stream chat (logical pixels).
    #[serde(default = "default_live_chat_width")]
    pub live_chat_width: f32,
    /// Do NOT look once a day on raijinhub.com for a new version (off =
    /// false, so a fresh install without settings.json looks too).
    #[serde(default)]
    pub update_check_off: bool,
    /// When that happened last (seconds since 1970).
    #[serde(default)]
    pub update_checked: u64,
    /// Switched-on add-ons (ids from src/addons.rs).
    #[serde(default)]
    pub addons: Vec<String>,
    /// Width of the thread panel beside the feed (logical pixels).
    #[serde(default = "default_thread_width")]
    pub thread_width: f32,
    /// No movements (dialogs popping in, pages gliding).
    #[serde(default)]
    pub animations_off: bool,
    /// The resource tile (what the app uses) stands beside the page.
    #[serde(default)]
    pub resource_tile: bool,
    /// App language ("en", "de", …); None = as the system.
    #[serde(default)]
    pub language: Option<String>,
    /// LibreTranslate server (and API key, if it needs one).
    #[serde(default)]
    pub translate_server: Option<String>,
    #[serde(default)]
    pub translate_key: Option<String>,
    /// No icon in the tray (closing the window then quits).
    #[serde(default)]
    pub tray_off: bool,
    /// Closing the window quits even when the tray icon is there.
    #[serde(default)]
    pub close_quits: bool,
    /// Tor: off, only .onion relays, or everything (relays and HTTP).
    #[serde(default)]
    pub tor: TorMode,
    /// SOCKS5 address of Tor (127.0.0.1:9050; Tor Browser: 127.0.0.1:9150).
    #[serde(default)]
    pub tor_proxy: Option<String>,
    /// Start relays (profiles, lists, feeds) instead of the built-in ones.
    #[serde(default)]
    pub start_relays: Vec<String>,
    /// Videos in the feed do not play by themselves.
    #[serde(default)]
    pub feed_videos_still: bool,
    /// YouTube links without picture and title: Google is asked for nothing.
    #[serde(default)]
    pub youtube_plain: bool,
    /// Start without a window, only in the tray.
    #[serde(default)]
    pub start_hidden: bool,
    /// The side column (names, feeds) is folded to a narrow strip of icons.
    #[serde(default)]
    pub side_hidden: bool,
    /// The area open at start (Settings → Tray & start; "My circle" by default).
    #[serde(default)]
    pub start_area: StartArea,
    /// Nostr Wallet Connect string (NIP-47) for zaps: the zap's invoice is
    /// paid in the background through the connected wallet. The signer app
    /// (NIP-46 `pay_invoice`) is tried first; this stays the fallback.
    /// Empty = the invoice goes to a wallet app (lightning: link).
    #[serde(default)]
    pub zap_nwc: String,
}

fn default_live_chat_width() -> f32 {
    380.0
}

/// One account's presence and status text.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AccountStatus {
    #[serde(default)]
    pub presence: Option<String>,
    #[serde(default)]
    pub text: String,
}

fn default_thread_width() -> f32 {
    420.0
}

/// Text sizes of the reading view, as in the phone app.
pub const READER_SIZES: [f32; 6] = [0.85, 1.0, 1.15, 1.3, 1.5, 1.75];

/// How texts are read: background of the whole app ("app" = the theme,
/// "light", "sepia", "night", "red" = the red night light), size, serif, wide lines.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct ReaderSettings {
    pub mode: String,
    /// The background the red night light goes back to.
    pub before: String,
    /// Brightness of the red night light (see red::LEVELS).
    pub red_level: f32,
    pub size: f32,
    pub serif: bool,
    pub wide: bool,
}

impl Default for ReaderSettings {
    fn default() -> Self {
        Self { mode: "app".into(), before: "app".into(), red_level: 0.7, size: 1.0, serif: false, wide: false }
    }
}

/// How Fujin Air uses Tor (a SOCKS5 proxy, e.g. the Tor service or Tor Browser).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TorMode {
    #[default]
    Off,
    /// Only .onion relays go through Tor.
    Onion,
    /// All relays, pictures, uploads and other web requests go through Tor.
    All,
}

pub const TOR_DEFAULT: &str = "127.0.0.1:9050";

impl Settings {
    /// The Tor SOCKS address to use, if Tor is on and the address parses.
    pub fn tor_addr(&self) -> Option<std::net::SocketAddr> {
        if self.tor == TorMode::Off {
            return None;
        }
        self.tor_proxy.as_deref().filter(|s| !s.trim().is_empty()).unwrap_or(TOR_DEFAULT).trim().parse().ok()
    }
}

/// How much a group may notify.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NotifyLevel {
    /// Every message.
    All,
    /// Replies, @mentions and reactions to my messages.
    #[default]
    Mentions,
    /// Nothing, not even mentions.
    Muted,
}

/// Noise suppression for the microphone.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NoiseMode {
    Off,
    /// WebRTC's own suppressor: light, steady noise (fans, hum).
    Webrtc,
    /// RNNoise (a small neural network): keyboards, traffic, voices in the room.
    #[default]
    Rnnoise,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct VoiceSettings {
    /// Device names; None = the system default.
    pub input: Option<String>,
    pub output: Option<String>,
    pub noise: NoiseMode,
    /// How much of the suppressed signal is used, 0.0 … 1.0.
    pub noise_strength: f32,
    /// Noise gate: below this level (dBFS) the microphone stays closed.
    pub gate: bool,
    pub gate_db: f32,
    pub echo_cancel: bool,
    pub auto_gain: bool,
    /// Microphone boost in dB (-20 … +20).
    pub input_gain_db: f32,
    /// Speaker volume, 0.0 … 2.0.
    pub output_volume: f32,
    /// Push to talk: the microphone is only open while the key is held.
    pub push_to_talk: bool,
    /// Key for push to talk (iced key name, e.g. "F8", "Space" with Ctrl).
    pub ptt_key: String,
    /// Calls run only through my TURN server, so the other side never learns
    /// my IP address (off = peer to peer).
    pub protect: bool,
    /// STUN/TURN servers for direct calls, one per line ("turn:user:pass@host:port").
    pub ice_servers: String,
}

impl Default for VoiceSettings {
    fn default() -> Self {
        Self {
            input: None,
            output: None,
            noise: NoiseMode::Rnnoise,
            noise_strength: 0.85,
            gate: true,
            gate_db: -50.0,
            echo_cancel: true,
            auto_gain: true,
            input_gain_db: 0.0,
            output_volume: 1.0,
            push_to_talk: false,
            ptt_key: "F8".into(),
            protect: false,
            ice_servers: "stun:stun.cloudflare.com:3478\nstun:stun.l.google.com:19302".into(),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SpamFilter {
    Off,
    /// Junk patterns and people without a profile.
    #[default]
    Basic,
    /// Only people I follow and the people they follow.
    Network,
}

/// The area open when the app starts (Settings → Tray & start).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StartArea {
    /// The groups home page.
    Groups,
    /// The "All" feed.
    Everyone,
    /// The "My circle" feed.
    #[default]
    Circle,
    /// Live streams (NIP-53).
    Live,
    /// Music and podcasts.
    Music,
}

pub fn load_settings() -> Settings {
    config_file("settings.json")
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

pub fn save_settings(settings: &Settings) {
    let Some(path) = config_file("settings.json") else { return };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(text) = serde_json::to_string_pretty(settings) {
        let _ = std::fs::write(path, text);
    }
}

/* Read markers: per account, per group code ("host'id"), the time (unix
   seconds) up to which the user has seen the chat. Stays on this computer. */

type ReadMarkers = HashMap<String, HashMap<String, u64>>;

fn load_all_read() -> ReadMarkers {
    config_file("read.json")
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

pub fn load_read(account: &str) -> HashMap<String, u64> {
    load_all_read().remove(account).unwrap_or_default()
}

pub fn save_read(account: &str, markers: &HashMap<String, u64>) {
    let Some(path) = config_file("read.json") else { return };
    let mut all = load_all_read();
    all.insert(account.to_string(), markers.clone());
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(text) = serde_json::to_string(&all)
        && let Err(e) = write_private(&path, text.as_bytes())
    {
        crate::console::error("store", format!("could not save read markers: {e}"));
    }
}

#[cfg(unix)]
fn write_private(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut file = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(path)?;
    file.write_all(bytes)
}

#[cfg(not(unix))]
fn write_private(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    std::fs::write(path, bytes)
}

/* Reading bookmarks: where reading stopped per article (0 top … 1 end). */

pub fn load_readmarks() -> HashMap<String, f32> {
    config_file("readmarks.json").and_then(|p| std::fs::read_to_string(p).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

pub fn save_readmarks(marks: &HashMap<String, f32>) {
    let Some(path) = config_file("readmarks.json") else { return };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(text) = serde_json::to_string(marks) {
        let _ = std::fs::write(path, text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn start_area_defaults_to_circle() {
        let s: Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(s.start_area, StartArea::Circle);
    }

    #[test]
    fn start_area_round_trips() {
        let s: Settings = serde_json::from_str(r#"{"start_area":"live"}"#).unwrap();
        assert_eq!(s.start_area, StartArea::Live);
        assert_eq!(serde_json::to_string(&StartArea::Everyone).unwrap(), r#""everyone""#);
    }
}
