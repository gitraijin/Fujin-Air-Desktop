//! The call engine: one call at a time, a LiveKit room or a direct call.

use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures::StreamExt;
use livekit::options::TrackPublishOptions;
use livekit::prelude::*;
use livekit::webrtc::audio_frame::AudioFrame;
use livekit::webrtc::audio_source::native::NativeAudioSource;
use livekit::webrtc::audio_source::{AudioSourceOptions, RtcAudioSource};
use livekit::webrtc::audio_stream::native::NativeAudioStream;
use livekit::webrtc::ice_candidate::IceCandidate;
use livekit::webrtc::media_stream_track::MediaStreamTrack;
use livekit::webrtc::peer_connection::{AnswerOptions, OfferOptions, PeerConnection, PeerConnectionState};
use livekit::webrtc::peer_connection_factory::native::PeerConnectionFactoryExt;
use livekit::webrtc::peer_connection_factory::{ContinualGatheringPolicy, IceServer, IceTransportsType, PeerConnectionFactory, RtcConfiguration};
use livekit::webrtc::session_description::{SdpType, SessionDescription};
use serde_json::json;
use tokio::sync::mpsc;

use super::audio::{self, Shared, FRAME, RATE};
use super::{emit, CallEvent, Command, Participant, Status};
use crate::store::VoiceSettings;

/// How long a direct call rings before it gives up.
const RING_TIMEOUT: Duration = Duration::from_secs(45);

/// Test hook: FUJIN_DEBUG_CALL=1 prints what the call does.
pub(super) fn trace(what: impl std::fmt::Display) {
    if std::env::var("FUJIN_DEBUG_CALL").is_ok() {
        eprintln!("CALL {what}");
    }
    if crate::console::enabled(crate::console::Level::Debug) {
        crate::console::debug("call", what.to_string());
    }
}

pub fn start(rx: mpsc::UnboundedReceiver<Command>) {
    std::thread::Builder::new()
        .name("fujin-calls".into())
        .spawn(move || {
            let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().expect("call runtime");
            rt.block_on(Engine::default().run(rx));
        })
        .expect("call thread");
}

/// What the callbacks of a call tell the engine.
enum Internal {
    Joined(String),
    Left(String),
    Ended(String),
    Connected,
}

enum Active {
    Room {
        room: Room,
    },
    Direct {
        pc: PeerConnection,
        /// The factory must outlive its peer connection.
        _factory: PeerConnectionFactory,
        peer: String,
        call_id: String,
        remote_set: bool,
        pending: Vec<IceCandidate>,
    },
}

#[derive(Default)]
struct Engine {
    settings: VoiceSettings,
    shared: Option<Arc<Shared>>,
    audio_thread: Option<std::thread::JoinHandle<()>>,
    call: Option<Active>,
    mic_test: bool,
    /// Everybody else in the call.
    people: Arc<Mutex<Vec<String>>>,
    ringing_since: Option<Instant>,
    muted: bool,
}

impl Engine {
    async fn run(mut self, mut rx: mpsc::UnboundedReceiver<Command>) {
        let (itx, mut irx) = mpsc::unbounded_channel::<Internal>();
        let mut tick = tokio::time::interval(Duration::from_millis(250));
        loop {
            tokio::select! {
                cmd = rx.recv() => {
                    let Some(cmd) = cmd else { break };
                    if let Err(e) = self.on_command(cmd, &itx).await {
                        emit(CallEvent::Error(e));
                    }
                }
                Some(i) = irx.recv() => self.on_internal(i).await,
                _ = tick.tick() => self.on_tick().await,
            }
        }
        self.end(None).await;
    }

    fn ensure_audio(&mut self) -> Arc<Shared> {
        if let Some(s) = &self.shared {
            return s.clone();
        }
        let shared = Shared::new(self.settings.clone());
        shared.muted.store(self.muted, Ordering::Relaxed);
        let s = shared.clone();
        self.audio_thread = std::thread::Builder::new().name("fujin-audio".into()).spawn(move || audio::run(s)).ok();
        self.shared = Some(shared.clone());
        shared
    }

    fn stop_audio_if_idle(&mut self) {
        if self.call.is_some() || self.mic_test {
            return;
        }
        if let Some(s) = self.shared.take() {
            s.running.store(false, Ordering::Relaxed);
        }
        if let Some(t) = self.audio_thread.take() {
            let _ = t.join();
        }
    }

    /// Restarts the audio devices (another microphone or speaker was chosen).
    fn restart_audio(&mut self) {
        let Some(old) = self.shared.take() else { return };
        old.running.store(false, Ordering::Relaxed);
        if let Some(t) = self.audio_thread.take() {
            let _ = t.join();
        }
        let shared = self.ensure_audio();
        *shared.sink.lock().unwrap() = old.sink.lock().unwrap().take();
        shared.loopback.store(old.loopback.load(Ordering::Relaxed), Ordering::Relaxed);
        shared.deafened.store(old.deafened.load(Ordering::Relaxed), Ordering::Relaxed);
    }

    async fn on_command(&mut self, cmd: Command, itx: &mpsc::UnboundedSender<Internal>) -> Result<(), String> {
        match cmd {
            Command::Settings(s) => {
                let devices_changed = s.input != self.settings.input || s.output != self.settings.output;
                self.settings = s.clone();
                if let Some(shared) = &self.shared {
                    *shared.settings.write().unwrap() = s;
                    shared.settings_changed.store(true, Ordering::Relaxed);
                }
                if devices_changed {
                    self.restart_audio();
                }
            }
            Command::MicTest(on) => {
                self.mic_test = on;
                if on {
                    let shared = self.ensure_audio();
                    shared.loopback.store(true, Ordering::Relaxed);
                } else {
                    if let Some(s) = &self.shared {
                        s.loopback.store(false, Ordering::Relaxed);
                        s.forget("__self");
                    }
                    self.stop_audio_if_idle();
                }
            }
            Command::Mute(on) => {
                self.muted = on;
                if let Some(s) = &self.shared {
                    s.muted.store(on, Ordering::Relaxed);
                }
            }
            Command::Deafen(on) => {
                if let Some(s) = &self.shared {
                    s.deafened.store(on, Ordering::Relaxed);
                    if on {
                        for (q, _) in s.mix.lock().unwrap().values_mut() {
                            q.clear();
                        }
                    }
                }
            }
            Command::PushToTalk(down) => {
                if let Some(s) = &self.shared {
                    s.ptt_down.store(down, Ordering::Relaxed);
                }
            }
            Command::Volume(id, v) => {
                if let Some(s) = &self.shared {
                    s.set_volume(&id, v.clamp(0.0, 2.0));
                }
            }
            Command::JoinRoom { url, token } => {
                self.end(None).await;
                emit(CallEvent::Status(Status::Connecting));
                self.join_room(url, token, itx.clone()).await?;
            }
            Command::Call { peer, call_id } => {
                self.end(None).await;
                emit(CallEvent::Status(Status::Connecting));
                let (pc, factory) = self.direct(&peer, &call_id, itx.clone())?;
                self.add_mic(&pc, &factory)?;
                // The default (Some(false)) would make the offer send-only: no audio back.
                let options = OfferOptions { offer_to_receive_audio: None, offer_to_receive_video: None, ..OfferOptions::default() };
                let offer = pc.create_offer(options).await.map_err(|e| e.to_string())?;
                pc.set_local_description(offer.clone()).await.map_err(|e| e.to_string())?;
                emit(CallEvent::Signal { peer: peer.clone(), json: json!({"type": "offer", "call": call_id, "sdp": offer.to_string(), "media": "audio"}).to_string() });
                self.call = Some(Active::Direct { pc, _factory: factory, peer, call_id, remote_set: false, pending: Vec::new() });
                self.ringing_since = Some(Instant::now());
                emit(CallEvent::Status(Status::Ringing));
            }
            Command::Answer { peer, call_id, offer } => {
                self.end(None).await;
                emit(CallEvent::Status(Status::Connecting));
                let (pc, factory) = self.direct(&peer, &call_id, itx.clone())?;
                let desc = SessionDescription::parse(&offer, SdpType::Offer).map_err(|e| e.to_string())?;
                pc.set_remote_description(desc).await.map_err(|e| e.to_string())?;
                // The microphone after the offer: it then rides on the offered
                // audio transceiver (send and receive), not on a new one that
                // the answer would leave out.
                self.add_mic(&pc, &factory)?;
                let answer = pc.create_answer(AnswerOptions::default()).await.map_err(|e| e.to_string())?;
                pc.set_local_description(answer.clone()).await.map_err(|e| e.to_string())?;
                emit(CallEvent::Signal { peer: peer.clone(), json: json!({"type": "answer", "call": call_id, "sdp": answer.to_string()}).to_string() });
                self.call = Some(Active::Direct { pc, _factory: factory, peer, call_id, remote_set: true, pending: Vec::new() });
            }
            Command::Remote { peer, json } => self.on_remote(&peer, &json).await?,
            Command::Hangup => {
                if let Some(Active::Direct { peer, call_id, .. }) = &self.call {
                    emit(CallEvent::Signal { peer: peer.clone(), json: json!({"type": "hangup", "call": call_id}).to_string() });
                }
                self.end(Some(crate::tr("Call ended", "Anruf beendet").into())).await;
            }
        }
        Ok(())
    }

    async fn on_remote(&mut self, from: &str, text: &str) -> Result<(), String> {
        let v: serde_json::Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
        let Some(Active::Direct { pc, peer, call_id, remote_set, pending, .. }) = self.call.as_mut() else { return Ok(()) };
        if peer != from || v.get("call").and_then(|c| c.as_str()) != Some(call_id.as_str()) {
            return Ok(());
        }
        match v.get("type").and_then(|t| t.as_str()).unwrap_or("") {
            "answer" => {
                let sdp = v.get("sdp").and_then(|s| s.as_str()).unwrap_or("");
                let desc = SessionDescription::parse(sdp, SdpType::Answer).map_err(|e| e.to_string())?;
                pc.set_remote_description(desc).await.map_err(|e| e.to_string())?;
                trace("answer applied");
                *remote_set = true;
                for c in pending.drain(..) {
                    let _ = pc.add_ice_candidate(c).await;
                }
                self.ringing_since = None;
                emit(CallEvent::Status(Status::Connecting));
            }
            "candidate" => {
                let cand = v.get("candidate").and_then(|s| s.as_str()).unwrap_or("");
                let mid = v.get("sdpMid").and_then(|s| s.as_str()).unwrap_or("0");
                let index = v.get("sdpMLineIndex").and_then(|s| s.as_i64()).unwrap_or(0) as i32;
                if let Ok(c) = IceCandidate::parse(mid, index, cand) {
                    if *remote_set {
                        let _ = pc.add_ice_candidate(c).await;
                    } else {
                        pending.push(c);
                    }
                }
            }
            "hangup" => self.end(Some(crate::tr("The other side hung up", "Die andere Seite hat aufgelegt").into())).await,
            "reject" | "busy" => self.end(Some(crate::tr("Call declined", "Anruf abgelehnt").into())).await,
            _ => {}
        }
        Ok(())
    }

    async fn on_internal(&mut self, i: Internal) {
        match i {
            Internal::Joined(id) => {
                let mut p = self.people.lock().unwrap();
                if !p.contains(&id) {
                    p.push(id);
                }
            }
            Internal::Left(id) => {
                self.people.lock().unwrap().retain(|p| *p != id);
                if let Some(s) = &self.shared {
                    s.forget(&id);
                }
            }
            Internal::Connected => {
                self.ringing_since = None;
                emit(CallEvent::Status(Status::Live));
            }
            Internal::Ended(reason) => self.end(Some(reason)).await,
        }
    }

    async fn on_tick(&mut self) {
        if self.ringing_since.is_some_and(|t| t.elapsed() > RING_TIMEOUT) {
            if let Some(Active::Direct { peer, call_id, .. }) = &self.call {
                emit(CallEvent::Signal { peer: peer.clone(), json: json!({"type": "hangup", "call": call_id}).to_string() });
            }
            self.end(Some(crate::tr("No answer", "Keine Antwort").into())).await;
            return;
        }
        if self.call.is_none() {
            return;
        }
        let loud = self.shared.as_ref().map(|s| s.loudness.lock().unwrap().clone()).unwrap_or_default();
        let list: Vec<Participant> = self
            .people
            .lock()
            .unwrap()
            .iter()
            .map(|id| Participant { id: id.clone(), speaking: loud.get(id).copied().unwrap_or(0.0) > 0.015, muted: false })
            .collect();
        emit(CallEvent::Participants(list));
    }

    async fn end(&mut self, reason: Option<String>) {
        self.ringing_since = None;
        match self.call.take() {
            Some(Active::Room { room }) => {
                let _ = room.close().await;
            }
            Some(Active::Direct { pc, .. }) => pc.close(),
            None => {
                if reason.is_none() {
                    return;
                }
            }
        }
        self.people.lock().unwrap().clear();
        if let Some(s) = &self.shared {
            *s.sink.lock().unwrap() = None;
            let ids: Vec<String> = s.mix.lock().unwrap().keys().filter(|k| *k != "__self").cloned().collect();
            for id in ids {
                s.forget(&id);
            }
        }
        self.stop_audio_if_idle();
        emit(CallEvent::Participants(Vec::new()));
        emit(CallEvent::Status(Status::Ended(reason.unwrap_or_default())));
    }

    /// The processed microphone, 10 ms frames, into a WebRTC source.
    fn mic_source(&mut self) -> NativeAudioSource {
        let shared = self.ensure_audio();
        let source = NativeAudioSource::new(AudioSourceOptions::default(), RATE, 1, 100);
        let (tx, mut rx) = mpsc::channel::<Vec<i16>>(64);
        *shared.sink.lock().unwrap() = Some(tx);
        let s = source.clone();
        tokio::spawn(async move {
            while let Some(frame) = rx.recv().await {
                let frame = AudioFrame { data: frame.into(), sample_rate: RATE, num_channels: 1, samples_per_channel: FRAME as u32 };
                let _ = s.capture_frame(&frame).await;
            }
        });
        source
    }

    async fn join_room(&mut self, url: String, token: String, itx: mpsc::UnboundedSender<Internal>) -> Result<(), String> {
        let (room, mut events) = Room::connect(&url, &token, RoomOptions::default()).await.map_err(|e| e.to_string())?;
        let source = self.mic_source();
        let track = LocalAudioTrack::create_audio_track("microphone", RtcAudioSource::Native(source));
        room.local_participant()
            .publish_track(LocalTrack::Audio(track), TrackPublishOptions { source: TrackSource::Microphone, dtx: true, red: true, ..Default::default() })
            .await
            .map_err(|e| e.to_string())?;
        {
            let mut people = self.people.lock().unwrap();
            people.clear();
            for p in room.remote_participants().values() {
                people.push(p.identity().to_string());
            }
        }
        let shared = self.ensure_audio();
        tokio::spawn(async move {
            while let Some(ev) = events.recv().await {
                match ev {
                    RoomEvent::ParticipantConnected(p) => {
                        let _ = itx.send(Internal::Joined(p.identity().to_string()));
                    }
                    RoomEvent::ParticipantDisconnected(p) => {
                        let _ = itx.send(Internal::Left(p.identity().to_string()));
                    }
                    RoomEvent::TrackSubscribed { track: RemoteTrack::Audio(a), participant, .. } => {
                        let id = participant.identity().to_string();
                        let _ = itx.send(Internal::Joined(id.clone()));
                        let shared = shared.clone();
                        tokio::spawn(async move {
                            let mut stream = NativeAudioStream::new(a.rtc_track(), RATE as i32, 1);
                            while let Some(frame) = stream.next().await {
                                shared.play(&id, &frame.data, frame.num_channels as usize);
                            }
                        });
                    }
                    RoomEvent::Disconnected { reason } => {
                        let _ = itx.send(Internal::Ended(format!("{} ({reason:?})", crate::tr("Disconnected", "Getrennt"))));
                        break;
                    }
                    _ => {}
                }
            }
        });
        self.call = Some(Active::Room { room });
        emit(CallEvent::Status(Status::Live));
        Ok(())
    }

    /// A peer connection for a direct call, with my microphone on it.
    fn direct(&mut self, peer: &str, call_id: &str, itx: mpsc::UnboundedSender<Internal>) -> Result<(PeerConnection, PeerConnectionFactory), String> {
        let factory = PeerConnectionFactory::default();
        let mut config = RtcConfiguration::default();
        config.ice_servers = ice_servers(&self.settings.ice_servers);
        config.continual_gathering_policy = ContinualGatheringPolicy::GatherContinually;
        config.ice_transport_type = IceTransportsType::All;
        let pc = factory.create_peer_connection(config).map_err(|e| e.to_string())?;
        let (p, c) = (peer.to_string(), call_id.to_string());
        pc.on_ice_candidate(Some(Box::new(move |cand: IceCandidate| {
            emit(CallEvent::Signal {
                peer: p.clone(),
                json: json!({"type": "candidate", "call": c, "candidate": cand.candidate(), "sdpMid": cand.sdp_mid(), "sdpMLineIndex": cand.sdp_mline_index()}).to_string(),
            });
        })));
        let shared = self.ensure_audio();
        let handle = tokio::runtime::Handle::current();
        let id = peer.to_string();
        pc.on_track(Some(Box::new(move |ev| {
            trace(format!("track from {}", &id[..8]));
            if let MediaStreamTrack::Audio(a) = ev.track {
                let shared = shared.clone();
                let id = id.clone();
                handle.spawn(async move {
                    let mut stream = NativeAudioStream::new(a, RATE as i32, 1);
                    while let Some(frame) = stream.next().await {
                        shared.play(&id, &frame.data, frame.num_channels as usize);
                    }
                });
            }
        })));
        let itx2 = itx.clone();
        pc.on_connection_state_change(Some(Box::new(move |state| {
            trace(format!("state {state:?}"));
            match state {
            PeerConnectionState::Connected => {
                let _ = itx2.send(Internal::Connected);
            }
            PeerConnectionState::Failed => {
                let _ = itx2.send(Internal::Ended(crate::tr("Connection failed (try a TURN server in the settings)", "Verbindung fehlgeschlagen (TURN-Server in den Einstellungen probieren)").into()));
            }
            _ => {}
            }
        })));
        self.people.lock().unwrap().clear();
        self.people.lock().unwrap().push(peer.to_string());
        let _ = itx;
        Ok((pc, factory))
    }
}

impl Engine {
    fn add_mic(&mut self, pc: &PeerConnection, factory: &PeerConnectionFactory) -> Result<(), String> {
        let source = self.mic_source();
        let track = factory.create_audio_track("microphone", source);
        pc.add_track(MediaStreamTrack::Audio(track), &["fujin"]).map_err(|e| e.to_string())?;
        Ok(())
    }
}

/// "stun:host:port" and "turn:user:pass@host:port" lines.
fn ice_servers(text: &str) -> Vec<IceServer> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(|line| {
            let (scheme, rest) = line.split_once(':').unwrap_or(("stun", line));
            match rest.rsplit_once('@') {
                Some((cred, host)) => {
                    let (user, pass) = cred.split_once(':').unwrap_or((cred, ""));
                    IceServer { urls: vec![format!("{scheme}:{host}")], username: user.to_string(), password: pass.to_string() }
                }
                None => IceServer { urls: vec![line.to_string()], username: String::new(), password: String::new() },
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ice_lines() {
        let s = ice_servers("stun:stun.example.com:3478\nturn:alice:secret@turn.example.com:3478\n");
        assert_eq!(s.len(), 2);
        assert_eq!(s[1].urls[0], "turn:turn.example.com:3478");
        assert_eq!((s[1].username.as_str(), s[1].password.as_str()), ("alice", "secret"));
    }
}
