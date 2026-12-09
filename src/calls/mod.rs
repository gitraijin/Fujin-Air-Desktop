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
    Error(String),
}

#[derive(Debug, Clone)]
pub enum Command {
    /// Join a LiveKit room with a ticket from the group relay.
    JoinRoom { url: String, token: String },
    /// Call someone directly (their public key in hex).
    Call { peer: String, call_id: String },
    /// Take an incoming call: their offer.
    Answer { peer: String, call_id: String, offer: String },
    /// A signal from the peer (answer, candidate, hangup).
    Remote { peer: String, json: String },
    Hangup,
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
