//! Calls: voice rooms of NIP-29 groups (LiveKit, as pyramid offers them) and
//! direct calls between two people (WebRTC peer to peer, signalled over
//! Nostr with encrypted ephemeral events, kind 25050).
//!
//! Both share one audio chain: microphone → gain → echo cancellation and
//! auto gain (WebRTC APM) → noise suppression (WebRTC or RNNoise, with an
//! adjustable strength) → noise gate → push to talk / mute → the call. The
//! speakers play a mix of everybody, each with its own volume.
//!
//! The engine runs on its own thread with its own Tokio runtime; the UI sends
//! `Command`s and listens to `CallEvent`s.

use std::sync::OnceLock;

use futures::Stream;

use crate::store::VoiceSettings;

#[cfg(feature = "calls")]
mod audio;
#[cfg(feature = "calls")]
mod engine;
#[cfg(feature = "calls")]
mod screen;

/// Kind of the encrypted call signals (offer, answer, ICE candidates, hang up).
pub const SIGNAL_KIND: u16 = 25050;

/// Calls work in this build (libwebrtc is linked in).
pub const AVAILABLE: bool = cfg!(feature = "calls");

#[derive(Debug, Clone, PartialEq)]
pub enum Status {
    /// Asking the relay for a room ticket, or connecting.
    Connecting,
    /// Calling someone, waiting for them to pick up.
    Ringing,
    Live,
    Ended(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Participant {
    /// LiveKit identity (pyramid: the public key in hex) or the peer's key.
    pub id: String,
    pub speaking: bool,
    pub muted: bool,
}

#[derive(Debug, Clone)]
pub enum CallEvent {
    Status(Status),
    Participants(Vec<Participant>),
    /// Microphone level for the meter: 0..1 (of -60 … 0 dBFS), gate open, voice probability.
    Level { level: f32, gate_open: bool, voice: f32 },
    /// A signal for the peer of a direct call: send it over Nostr.
    Signal { peer: String, json: String },
    Share(Share),
    Error(String),
}

/// Screen sharing in a direct call.
#[derive(Debug, Clone, PartialEq)]
pub enum Share {
    /// Their app can show and share screens (older versions cannot).
    Possible,
    /// They see my screen from now on, or not any more (why, if I did not stop it).
    Mine(bool, Option<String>),
    /// They share theirs, or stopped.
    Theirs(bool),
}

/// Something to share.
#[derive(Debug, Clone, PartialEq)]
pub struct ShareSource {
    /// A window (true) or a whole screen; None: the desktop asks (Wayland).
    pub window: Option<bool>,
    pub id: u64,
    /// The window's title; screens often have none.
    pub title: String,
}

/// One picture of a shared screen, RGBA.
#[derive(Clone)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub seq: u64,
}

/// The latest picture of their screen, and a small one of mine.
#[cfg(feature = "calls")]
static THEIRS: screen::Slot = screen::Slot(std::sync::Mutex::new((0, None)));
#[cfg(feature = "calls")]
static MINE: screen::Slot = screen::Slot(std::sync::Mutex::new((0, None)));

/// The next picture of a shared screen (`mine`: the small one of my own).
pub fn screen_picture(mine: bool, seen: u64) -> Option<Picture> {
    #[cfg(feature = "calls")]
    {
        if mine { &MINE } else { &THEIRS }.take(seen)
    }
    #[cfg(not(feature = "calls"))]
    {
        let _ = (mine, seen);
        None
    }
}

/// The screens and windows I can share. Blocks for a moment.
pub fn share_sources() -> Vec<ShareSource> {
    #[cfg(feature = "calls")]
    {
        screen::sources()
    }
    #[cfg(not(feature = "calls"))]
    {
        Vec::new()
    }
}

/// A TURN server with its login: it passes the (encrypted) call on.
#[derive(Clone, PartialEq)]
pub struct Turn {
    pub urls: Vec<String>,
    pub username: String,
    pub password: String,
}

impl std::fmt::Debug for Turn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Turn({})", self.urls.join(", "))
    }
}

/// One line of the server list: "stun:host:port" or "turn:user:pass@host:port".
pub fn server_line(line: &str) -> Turn {
    let (scheme, rest) = line.split_once(':').unwrap_or(("stun", line));
    match rest.rsplit_once('@') {
        Some((cred, host)) => {
            let (user, pass) = cred.split_once(':').unwrap_or((cred, ""));
            Turn { urls: vec![format!("{scheme}:{host}")], username: user.to_string(), password: pass.to_string() }
        }
        None => Turn { urls: vec![line.to_string()], username: String::new(), password: String::new() },
    }
}

fn is_turn(url: &str) -> bool {
    url.starts_with("turn:") || url.starts_with("turns:")
}

/// The TURN servers in the server list: what protected calls run through.
pub fn own_turn(text: &str) -> Vec<Turn> {
    text.lines().map(str::trim).filter(|l| is_turn(l)).map(server_line).collect()
}

/// What the other side may see of a candidate in a protected call: only the
/// relay's address. Everything else, and the hint where the relay got it from
/// (raddr), stays here.
#[cfg_attr(not(feature = "calls"), allow(dead_code))]
fn relay_only(candidate: &str) -> Option<String> {
    let mut words: Vec<&str> = candidate.split_whitespace().collect();
    let typ = words.iter().position(|w| *w == "typ")?;
    if words.get(typ + 1) != Some(&"relay") {
        return None;
    }
    for (key, clean) in [("raddr", "0.0.0.0"), ("rport", "0")] {
        if let Some(i) = words.iter().position(|w| *w == key)
            && let Some(value) = words.get_mut(i + 1)
        {
            *value = clean;
        }
    }
    Some(words.join(" "))
}

#[derive(Debug, Clone)]
pub enum Command {
    /// Join a LiveKit room with a ticket from the group relay.
    JoinRoom { url: String, token: String },
    /// Call someone directly (their public key in hex).
    /// `relay`: protected, only through these servers; None: peer to peer.
    Call { peer: String, call_id: String, relay: Option<Vec<Turn>> },
    /// Take an incoming call: their offer.
    Answer { peer: String, call_id: String, offer: String, relay: Option<Vec<Turn>> },
    /// A signal from the peer (answer, candidate, hangup).
    Remote { peer: String, json: String },
    Hangup,
    /// Share this, or stop sharing (None).
    Share(Option<ShareSource>),
    Mute(bool),
    Deafen(bool),
    PushToTalk(bool),
    Settings(VoiceSettings),
    /// Volume of one participant, 0.0 … 2.0.
    Volume(String, f32),
    /// Hear yourself through the whole chain (to set it up).
    MicTest(bool),
}

static TX: OnceLock<tokio::sync::mpsc::UnboundedSender<Command>> = OnceLock::new();
static EVENTS: OnceLock<tokio::sync::broadcast::Sender<CallEvent>> = OnceLock::new();

fn events_tx() -> &'static tokio::sync::broadcast::Sender<CallEvent> {
    EVENTS.get_or_init(|| tokio::sync::broadcast::channel(256).0)
}

pub(crate) fn emit(e: CallEvent) {
    let _ = events_tx().send(e);
}

/// Sends a command to the engine (starting it the first time).
pub fn command(c: Command) {
    #[cfg(feature = "calls")]
    {
        let tx = TX.get_or_init(|| {
            let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
            engine::start(rx);
            tx
        });
        let _ = tx.send(c);
    }
    #[cfg(not(feature = "calls"))]
    {
        let _ = (&TX, c);
        emit(CallEvent::Error(crate::tr("Calls are not available in this build.", "Anrufe gibt es in dieser Version nicht.").into()));
    }
}

/// Everything the engine reports, for an iced subscription.
pub fn events() -> impl Stream<Item = CallEvent> {
    let rx = events_tx().subscribe();
    futures::stream::unfold(rx, |mut rx| async move {
        loop {
            match rx.recv().await {
                Ok(e) => return Some((e, rx)),
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(_) => return None,
            }
        }
    })
}

/// Names of the microphones and speakers.
pub fn devices() -> (Vec<String>, Vec<String>) {
    #[cfg(feature = "calls")]
    {
        audio::devices()
    }
    #[cfg(not(feature = "calls"))]
    {
        (Vec::new(), Vec::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_relay_shows() {
        let relay = "candidate:1 1 udp 41885439 198.51.100.7 50123 typ relay raddr 203.0.113.9 rport 61000 generation 0";
        assert_eq!(relay_only(relay).unwrap(), "candidate:1 1 udp 41885439 198.51.100.7 50123 typ relay raddr 0.0.0.0 rport 0 generation 0");
        assert_eq!(relay_only("candidate:1 1 udp 2122260223 192.168.1.5 50000 typ host generation 0"), None);
        assert_eq!(relay_only("candidate:1 1 udp 1686052607 203.0.113.9 50000 typ srflx raddr 192.168.1.5 rport 50000"), None);
        assert_eq!(relay_only(""), None);
    }

    #[test]
    fn turn_lines() {
        assert!(own_turn("stun:stun.example.com:3478").is_empty());
        let t = own_turn("stun:stun.example.com:3478\n turn:alice:secret@turn.example.com:3478");
        assert_eq!((t[0].urls[0].as_str(), t[0].username.as_str(), t[0].password.as_str()), ("turn:turn.example.com:3478", "alice", "secret"));
        assert!(!format!("{t:?}").contains("secret"));
    }
}
