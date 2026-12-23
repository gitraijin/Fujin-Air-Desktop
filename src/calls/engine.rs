//! The call engine: one call at a time, a LiveKit room or a direct call.

use std::sync::atomic::{AtomicBool, Ordering};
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
use livekit::webrtc::video_source::{VideoResolution, native::NativeVideoSource};
use livekit::webrtc::peer_connection::{AnswerOptions, OfferOptions, PeerConnection, PeerConnectionState};
use livekit::webrtc::peer_connection_factory::native::PeerConnectionFactoryExt;
use livekit::webrtc::peer_connection_factory::{ContinualGatheringPolicy, IceServer, IceTransportsType, PeerConnectionFactory, RtcConfiguration};
use livekit::webrtc::rtp_parameters::DegradationPreference;
use livekit::webrtc::rtp_sender::RtpSender;
use livekit::webrtc::session_description::{SdpType, SessionDescription};
use serde_json::json;
use tokio::sync::mpsc;

use super::audio::{self, Shared, FRAME, RATE};
use super::screen::{self, Capture, Report};
use super::{emit, relay_only, server_line, CallEvent, Command, Participant, Share, Status, Turn};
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
    /// From the capture with this number.
    Screen(u64, Report),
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
        /// My candidates so far. While it rings the other app may not keep
        /// them, so they go out once more after the answer.
        sent: Arc<Mutex<Vec<String>>>,
        screen: Screen,
    },
}

/// The screens in a direct call.
struct Screen {
    /// My end of the video line (None: their app has none).
    line: Option<Line>,
    /// What I share, with its number, and its track (it goes on the line with
    /// the first picture).
    mine: Option<(u64, Capture, MediaStreamTrack)>,
    /// They see it (they were told).
    told: bool,
    /// They say they share.
    theirs: Arc<AtomicBool>,
    /// Numbers of the last "share" signal out and in: relays may mix up the order.
    out: u64,
    seen: u64,
}

impl Screen {
    fn new(line: Option<Line>, theirs: Arc<AtomicBool>) -> Self {
        Self { line, mine: None, told: false, theirs, out: 0, seen: 0 }
    }

    /// Tells the other side whether my screen is on.
    fn tell(&mut self, peer: &str, call: &str, on: bool) {
        self.told = on;
        self.out += 1;
        emit(CallEvent::Signal { peer: peer.to_string(), json: json!({"type": "share", "call": call, "on": on, "n": self.out}).to_string() });
    }

    fn stop(&mut self) {
        self.mine = None;
        if let Some(line) = &self.line {
            let _ = line.sender.set_track(Some(line.quiet.clone()));
        }
        super::MINE.clear();
    }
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
    /// Numbers the captures: a late report of a stopped one must not count.
    captures: u64,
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
            Command::Call { peer, call_id, relay } => {
                self.end(None).await;
                emit(CallEvent::Status(Status::Connecting));
                let (pc, factory, sent, theirs) = self.direct(&peer, &call_id, relay, itx.clone())?;
                self.add_mic(&pc, &factory)?;
                // The line for screens: nothing runs over it until somebody
                // shares, and then nothing has to be agreed on again.
                let line = video_line(&pc, &factory)?;
                // The default (Some(false)) would make the offer send-only: no audio back.
                let options = OfferOptions { offer_to_receive_audio: None, offer_to_receive_video: None, ..OfferOptions::default() };
                let offer = pc.create_offer(options).await.map_err(|e| e.to_string())?;
                pc.set_local_description(offer.clone()).await.map_err(|e| e.to_string())?;
                emit(CallEvent::Signal { peer: peer.clone(), json: json!({"type": "offer", "call": call_id, "sdp": offer.to_string(), "media": "audio"}).to_string() });
                self.call = Some(Active::Direct { pc, _factory: factory, peer, call_id, remote_set: false, pending: Vec::new(), sent, screen: Screen::new(Some(line), theirs) });
                self.ringing_since = Some(Instant::now());
                emit(CallEvent::Status(Status::Ringing));
            }
            Command::Answer { peer, call_id, offer, relay } => {
                self.end(None).await;
                emit(CallEvent::Status(Status::Connecting));
                let (pc, factory, sent, theirs) = self.direct(&peer, &call_id, relay, itx.clone())?;
                let desc = SessionDescription::parse(&offer, SdpType::Offer).map_err(|e| e.to_string())?;
                pc.set_remote_description(desc).await.map_err(|e| e.to_string())?;
                // The microphone after the offer: it then rides on the offered
                // audio transceiver (send and receive), not on a new one that
                // the answer would leave out.
                self.add_mic(&pc, &factory)?;
                let line = if screen::both_ways(&offer) { Some(video_line(&pc, &factory)?) } else { None };
                let answer = pc.create_answer(AnswerOptions::default()).await.map_err(|e| e.to_string())?;
                pc.set_local_description(answer.clone()).await.map_err(|e| e.to_string())?;
                emit(CallEvent::Signal { peer: peer.clone(), json: json!({"type": "answer", "call": call_id, "sdp": answer.to_string()}).to_string() });
                self.call = Some(Active::Direct { pc, _factory: factory, peer, call_id, remote_set: true, pending: Vec::new(), sent, screen: Screen::new(line.clone(), theirs) });
                if line.is_some() {
                    emit(CallEvent::Share(Share::Possible));
                }
            }
            Command::Remote { peer, json } => self.on_remote(&peer, &json).await?,
            Command::Share(what) => self.share(what, itx)?,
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
        let Some(Active::Direct { pc, peer, call_id, remote_set, pending, sent, screen, .. }) = self.call.as_mut() else { return Ok(()) };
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
                for json in sent.lock().unwrap().iter() {
                    emit(CallEvent::Signal { peer: peer.clone(), json: json.clone() });
                }
                self.ringing_since = None;
                emit(CallEvent::Status(Status::Connecting));
                if screen::both_ways(sdp) {
                    emit(CallEvent::Share(Share::Possible));
                } else {
                    screen.line = None;
                }
            }
            "share" => {
                let on = v.get("on").and_then(|o| o.as_bool()).unwrap_or(false);
                let n = v.get("n").and_then(|n| n.as_u64()).unwrap_or(0);
                if n > screen.seen {
                    screen.seen = n;
                    screen.theirs.store(on, Ordering::Relaxed);
                    super::THEIRS.clear();
                    emit(CallEvent::Share(Share::Theirs(on)));
                }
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
            Internal::Screen(n, report) => {
                let Some(Active::Direct { peer, call_id, screen, .. }) = self.call.as_mut() else { return };
                let Some((_, _, track)) = screen.mine.as_ref().filter(|m| m.0 == n) else { return };
                match report {
                    Report::Started => {
                        let Some(line) = &screen.line else { return };
                        if let Err(e) = line.sender.set_track(Some(track.clone())) {
                            screen.stop();
                            emit(CallEvent::Share(Share::Mine(false, Some(e.to_string()))));
                            return;
                        }
                        trace("screen on the line");
                        let mut p = line.sender.parameters();
                        // Text must stay readable: rather fewer pictures than blurred ones.
                        p.set_degradation_preference(DegradationPreference::MaintainResolution);
                        for e in &mut p.encodings {
                            e.max_bitrate = Some(screen::MAX_BITRATE);
                            e.max_framerate = Some(screen::RATE);
                        }
                        if let Err(e) = line.sender.set_parameters(p) {
                            trace(format!("video parameters: {e}"));
                        }
                        screen.tell(peer, call_id, true);
                        emit(CallEvent::Share(Share::Mine(true, None)));
                    }
                    Report::Ended { started } => {
                        screen.stop();
                        if screen.told {
                            screen.tell(peer, call_id, false);
                        }
                        let why = if started {
                            crate::tr("Screen sharing ended: the window was closed.", "Bildschirmteilen beendet: Das Fenster wurde geschlossen.")
                        } else {
                            crate::tr("The screen could not be shared.", "Der Bildschirm konnte nicht geteilt werden.")
                        };
                        emit(CallEvent::Share(Share::Mine(false, Some(why.into()))));
                    }
                }
            }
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
            Some(Active::Direct { pc, mut screen, .. }) => {
                screen.stop();
                screen.theirs.store(false, Ordering::Relaxed);
                super::THEIRS.clear();
                pc.close();
            }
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

    /// A peer connection for a direct call. With `relay` it only ever uses
    /// those servers: no way around them, even if that means no call.
    fn direct(&mut self, peer: &str, call_id: &str, relay: Option<Vec<Turn>>, itx: mpsc::UnboundedSender<Internal>) -> Result<Direct, String> {
        let factory = PeerConnectionFactory::default();
        let mut config = RtcConfiguration::default();
        let protected = relay.is_some();
        config.ice_servers = match relay {
            Some(list) if list.is_empty() => return Err(crate::tr("No relay server for a protected call.", "Kein Relay-Server für einen geschützten Anruf.").into()),
            Some(list) => list.into_iter().map(ice_server).collect(),
            None => ice_servers(&self.settings.ice_servers),
        };
        config.continual_gathering_policy = ContinualGatheringPolicy::GatherContinually;
        config.ice_transport_type = if protected { IceTransportsType::Relay } else { IceTransportsType::All };
        let pc = factory.create_peer_connection(config).map_err(|e| e.to_string())?;
        let (p, c) = (peer.to_string(), call_id.to_string());
        let sent = Arc::new(Mutex::new(Vec::new()));
        let keep = sent.clone();
        pc.on_ice_candidate(Some(Box::new(move |cand: IceCandidate| {
            let line = if protected { relay_only(&cand.candidate()) } else { Some(cand.candidate()) };
            let Some(line) = line else { return };
            let json = json!({"type": "candidate", "call": c, "candidate": line, "sdpMid": cand.sdp_mid(), "sdpMLineIndex": cand.sdp_mline_index()}).to_string();
            keep.lock().unwrap().push(json.clone());
            emit(CallEvent::Signal { peer: p.clone(), json });
        })));
        let shared = self.ensure_audio();
        let handle = tokio::runtime::Handle::current();
        let id = peer.to_string();
        let theirs = Arc::new(AtomicBool::new(false));
        let on = theirs.clone();
        pc.on_track(Some(Box::new(move |ev| {
            trace(format!("track from {}", &id[..8]));
            match ev.track {
                MediaStreamTrack::Audio(a) => {
                    let shared = shared.clone();
                    let id = id.clone();
                    handle.spawn(async move {
                        let mut stream = NativeAudioStream::new(a, RATE as i32, 1);
                        while let Some(frame) = stream.next().await {
                            shared.play(&id, &frame.data, frame.num_channels as usize);
                        }
                    });
                }
                MediaStreamTrack::Video(v) => {
                    handle.spawn(screen::show(v, on.clone()));
                }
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
        Ok((pc, factory, sent, theirs))
    }
}

impl Engine {
    fn add_mic(&mut self, pc: &PeerConnection, factory: &PeerConnectionFactory) -> Result<(), String> {
        let source = self.mic_source();
        let track = factory.create_audio_track("microphone", source);
        pc.add_track(MediaStreamTrack::Audio(track), &["fujin"]).map_err(|e| e.to_string())?;
        Ok(())
    }

    fn share(&mut self, what: Option<super::ShareSource>, itx: &mpsc::UnboundedSender<Internal>) -> Result<(), String> {
        let Some(Active::Direct { _factory: factory, peer, call_id, screen, .. }) = self.call.as_mut() else { return Ok(()) };
        // Another choice replaces the first; they see a short gap.
        screen.stop();
        if screen.told {
            screen.tell(peer, call_id, false);
        }
        let Some(what) = what else {
            emit(CallEvent::Share(Share::Mine(false, None)));
            return Ok(());
        };
        if screen.line.is_none() {
            emit(CallEvent::Share(Share::Mine(false, None)));
            return Err(crate::tr("Their app is too old for screen sharing.", "Die App der anderen Seite ist zu alt für Bildschirmteilen.").into());
        }
        self.captures += 1;
        let n = self.captures;
        let itx = itx.clone();
        let (capture, source) = screen::start(what, move |r| {
            let _ = itx.send(Internal::Screen(n, r));
        })?;
        let track = factory.create_video_track("screen", source);
        screen.mine = Some((n, capture, MediaStreamTrack::Video(track)));
        Ok(())
    }
}

/// My end of the video line. It always has a track: without one the answer
/// would not say "both ways", and `RtpSender::set_track(None)` crashes in
/// webrtc-sys 0.4.
#[derive(Clone)]
struct Line {
    sender: RtpSender,
    /// On the line while I share nothing.
    quiet: MediaStreamTrack,
}

fn video_line(pc: &PeerConnection, factory: &PeerConnectionFactory) -> Result<Line, String> {
    // "Encoded": the only kind of source that sends nothing by itself.
    let quiet = NativeVideoSource::new_encoded(VideoResolution { width: 1280, height: 720 });
    let quiet = MediaStreamTrack::Video(factory.create_video_track("screen", quiet));
    let sender = pc.add_track(quiet.clone(), &["screen"]).map_err(|e| e.to_string())?;
    Ok(Line { sender, quiet })
}

/// A connection, its factory, the candidates it has sent, and whether they share.
type Direct = (PeerConnection, PeerConnectionFactory, Arc<Mutex<Vec<String>>>, Arc<AtomicBool>);

/// "stun:host:port" and "turn:user:pass@host:port" lines.
fn ice_servers(text: &str) -> Vec<IceServer> {
    text.lines().map(str::trim).filter(|l| !l.is_empty()).map(|l| ice_server(server_line(l))).collect()
}

fn ice_server(t: Turn) -> IceServer {
    IceServer { urls: t.urls, username: t.username, password: t.password }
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

    /// Two engines call each other through a real TURN server and nothing
    /// but the relay's address may reach the other side:
    ///
    ///     FUJIN_TEST_TURN=turn:user:pass@host:3478 cargo test protected_call -- --ignored
    ///
    /// FUJIN_TEST_TURN=direct: the same call peer to peer.
    #[test]
    #[ignore = "needs a TURN server"]
    fn protected_call() {
        let what = std::env::var("FUJIN_TEST_TURN").expect("FUJIN_TEST_TURN");
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(4).enable_all().build().unwrap();
        rt.block_on(async move {
            let protected = what != "direct";
            let relay = protected.then(|| super::super::own_turn(&what));
            let (a, b) = ("aaaaaaaaaaaa".to_string(), "bbbbbbbbbbbb".to_string());
            let mut events = super::super::events_tx().subscribe();
            let (ta, ra) = mpsc::unbounded_channel();
            let (tb, rb) = mpsc::unbounded_channel();
            std::thread::spawn(move || tokio::runtime::Runtime::new().unwrap().block_on(Engine::default().run(ra)));
            std::thread::spawn(move || tokio::runtime::Runtime::new().unwrap().block_on(Engine::default().run(rb)));
            let id = "call".to_string();
            ta.send(Command::Call { peer: b.clone(), call_id: id.clone(), relay: relay.clone() }).unwrap();
            let (mut live, mut candidates) = (0, 0);
            let done = tokio::time::timeout(Duration::from_secs(25), async {
                while live < 2 {
                    match events.recv().await.unwrap() {
                        CallEvent::Status(Status::Live) => live += 1,
                        CallEvent::Status(Status::Ended(why)) if !why.is_empty() => panic!("ended: {why}"),
                        // A build machine has no microphone; the connection is what counts.
                        CallEvent::Error(e) => println!("error: {e}"),
                        CallEvent::Signal { peer, json } => {
                            let v: serde_json::Value = serde_json::from_str(&json).unwrap();
                            if let Some(c) = v["candidate"].as_str() {
                                candidates += 1;
                                println!("{c}");
                                assert!(!protected || c.contains("typ relay") && c.contains("raddr 0.0.0.0 rport 0"), "{c}");
                            }
                            for line in v["sdp"].as_str().unwrap_or("").lines() {
                                assert!(!protected || !line.starts_with("a=candidate") && !(line.starts_with("c=") && !line.contains("0.0.0.0")), "{line}");
                            }
                            // Like the app: what comes while it rings is lost here, the
                            // caller has to send it again.
                            if v["type"] == "offer" {
                                tokio::time::sleep(Duration::from_secs(2)).await;
                                tb.send(Command::Answer { peer: a.clone(), call_id: id.clone(), offer: v["sdp"].as_str().unwrap().into(), relay: relay.clone() }).unwrap();
                            } else if peer == b {
                                tb.send(Command::Remote { peer: a.clone(), json }).unwrap();
                            } else {
                                ta.send(Command::Remote { peer: b.clone(), json }).unwrap();
                            }
                        }
                        _ => {}
                    }
                }
            })
            .await;
            assert!(done.is_ok(), "no connection ({live} of 2 sides, {candidates} candidates)");
            assert!(candidates > 1);
        });
    }

    /// Two engines, a call peer to peer, the screen shared one way and then
    /// the other. Needs an X server with one plain red screen:
    ///
    ///     DISPLAY=:77 xsetroot -solid '#ff0000'
    ///     DISPLAY=:77 cargo test shared_screen -- --ignored
    #[test]
    #[ignore = "needs a red screen"]
    fn shared_screen() {
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(4).enable_all().build().unwrap();
        rt.block_on(async move {
            let names = ["aaaaaaaaaaaa".to_string(), "bbbbbbbbbbbb".to_string()];
            let mut events = super::super::events_tx().subscribe();
            let (ta, ra) = mpsc::unbounded_channel();
            let (tb, rb) = mpsc::unbounded_channel();
            std::thread::spawn(move || tokio::runtime::Runtime::new().unwrap().block_on(Engine::default().run(ra)));
            std::thread::spawn(move || tokio::runtime::Runtime::new().unwrap().block_on(Engine::default().run(rb)));
            let tx = [ta, tb];
            let id = "call".to_string();
            tx[0].send(Command::Call { peer: names[1].clone(), call_id: id.clone(), relay: None }).unwrap();
            let screens = super::super::share_sources();
            println!("{screens:?}");
            let screen = screens.into_iter().find(|s| s.window == Some(false)).expect("a screen");
            // Passes the signals on until `want` shows up (None: for a while).
            let mut run = async |want: Option<CallEvent>, ms: u64| {
                let done = tokio::time::timeout(Duration::from_millis(ms), async {
                    loop {
                        let e = events.recv().await.unwrap();
                        if want.as_ref().is_some_and(|w| format!("{w:?}") == format!("{e:?}")) {
                            break;
                        }
                        let CallEvent::Signal { peer, json } = e else { continue };
                        let to = names.iter().position(|n| *n == peer).unwrap();
                        let from = names[1 - to].clone();
                        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
                        let cmd = if v["type"] == "offer" {
                            println!("offer: {} bytes", json.len());
                            Command::Answer { peer: from, call_id: id.clone(), offer: v["sdp"].as_str().unwrap().into(), relay: None }
                        } else {
                            Command::Remote { peer: from, json }
                        };
                        tx[to].send(cmd).unwrap();
                    }
                })
                .await;
                assert!(want.is_none() || done.is_ok(), "never came: {want:?}");
            };
            // Both sides know that it works.
            run(Some(CallEvent::Share(Share::Possible)), 20_000).await;
            run(Some(CallEvent::Share(Share::Possible)), 20_000).await;
            run(Some(CallEvent::Status(Status::Live)), 20_000).await;
            run(None, 1500).await;
            assert!(super::super::screen_picture(false, 0).is_none(), "a picture before anybody shares");
            for side in &tx {
                side.send(Command::Share(Some(screen.clone()))).unwrap();
                run(Some(CallEvent::Share(Share::Theirs(true))), 10_000).await;
                let (mut n, mut last) = (0, None);
                for _ in 0..60 {
                    run(None, 50).await;
                    if let Some(p) = super::super::screen_picture(false, 0) {
                        n += 1;
                        last = Some(p);
                    }
                }
                let p = last.expect("no picture");
                let at = ((p.height / 2 * p.width + p.width / 4) * 4) as usize;
                println!("{n} pictures in 3 s, {} x {}, colour {:?}", p.width, p.height, &p.rgba[at..at + 4]);
                assert!(p.rgba[at] > 200 && p.rgba[at + 1] < 60 && p.rgba[at + 2] < 60 && p.rgba[at + 3] == 255);
                assert!(n > 20, "only {n} pictures");
                assert!(super::super::screen_picture(true, 0).is_some_and(|p| p.width <= 320), "no small picture of mine");
                side.send(Command::Share(None)).unwrap();
                run(Some(CallEvent::Share(Share::Theirs(false))), 10_000).await;
                run(None, 1000).await;
                assert!(super::super::screen_picture(false, 0).is_none(), "a picture after the end");
            }
        });
    }
}
