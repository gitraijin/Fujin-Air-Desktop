//! Calls in the UI: the voice room of a group, the "voice connected" panel
//! above my name, incoming calls, the call button in direct messages, and the
//! voice settings (devices, noise suppression, gate, echo, push to talk).

use std::collections::HashMap;
use std::time::Instant;

use iced::widget::{button, column, container, pick_list, row, slider, space, text, text_input, toggler, Column};
use iced::{Alignment, Element, Length, Task};
use nostr_sdk::prelude::*;

use crate::calls::{self, CallEvent, Command, Participant, Status};
use crate::icons::{self, Line};
use crate::groups::GroupRef;
use crate::store::{self, NoiseMode};
use crate::{net, settings_heading, settings_hint, style, tr, App, Message, Overlay};

#[derive(Debug, Clone, PartialEq)]
pub enum CallTarget {
    Room(GroupRef),
    Direct { peer: PublicKey, call_id: String },
}

#[derive(Debug, Clone)]
pub struct Incoming {
    pub peer: PublicKey,
    pub call_id: String,
    pub offer: String,
}

/// At most this many signals are kept for a call I have not taken yet.
const EARLY_MAX: usize = 40;

#[derive(Default)]
pub struct CallUi {
    pub status: Option<Status>,
    pub target: Option<CallTarget>,
    pub participants: Vec<Participant>,
    pub muted: bool,
    pub deafened: bool,
    pub level: f32,
    pub gate_open: bool,
    pub voice: f32,
    pub incoming: Option<Incoming>,
    /// The call I took, until its servers are known.
    pub answering: Option<Incoming>,
    /// Candidates that came before the engine had the call: who, which call, the signals.
    pub early: Option<(PublicKey, String, Vec<String>)>,
    /// This direct call runs through a relay: they do not see my IP address.
    pub protected: bool,
    pub mic_test: bool,
    pub devices: (Vec<String>, Vec<String>),
    pub error: Option<String>,
    pub volumes: HashMap<String, f32>,
    pub since: Option<Instant>,
    pub ptt_down: bool,
    pub screen: crate::screen_ui::ScreenUi,
}

#[derive(Debug, Clone)]
pub enum VoiceEdit {
    Input(String),
    Output(String),
    Noise(NoiseMode),
    Strength(f32),
    Gate(bool),
    GateDb(f32),
    Echo(bool),
    AutoGain(bool),
    Gain(f32),
    OutVolume(f32),
    PushToTalk(bool),
    PttKey(String),
    Protect(bool),
    Ice(String),
    Reset,
}

#[derive(Debug, Clone)]
pub enum CallMsg {
    JoinRoom(GroupRef),
    Ticket(GroupRef, Result<(String, String), String>),
    CallPeer(PublicKey),
    /// The relay servers for a direct call (None: peer to peer).
    Servers(String, Result<Option<Vec<calls::Turn>>, String>),
    Accept,
    Decline,
    Hangup,
    ToggleMute,
    ToggleDeafen,
    Event(CallEvent),
    SignalIn(Result<(PublicKey, String), String>),
    SignalSent(Result<(), String>),
    MicTest(bool),
    RefreshDevices,
    Voice(VoiceEdit),
    PushToTalk(bool),
    Volume(String, f32),
    Screen(crate::screen_ui::ScreenMsg),
    /// Every second while a call is live: the call timer.
    Tick,
}

/// Keys offered for push to talk.
pub const PTT_KEYS: [&str; 8] = ["F8", "F9", "F10", "CapsLock", "Backquote", "AltRight", "ControlRight", "Insert"];

impl App {
    pub fn update_call(&mut self, msg: CallMsg) -> Task<Message> {
        match msg {
            CallMsg::JoinRoom(g) => {
                if !self.can_sign() {
                    self.notice = Some(tr("Voice rooms need your key (log in with nsec or a signer).", "Sprachräume brauchen deinen Schlüssel (nsec oder Signer).").into());
                    return Task::none();
                }
                if self.call.target == Some(CallTarget::Room(g.clone())) {
                    return Task::none();
                }
                self.call.error = None;
                self.call.target = Some(CallTarget::Room(g.clone()));
                self.call.status = Some(Status::Connecting);
                self.push_voice_settings();
                let gg = g.clone();
                return Task::perform(net::voice_ticket(g), move |r| Message::Call(CallMsg::Ticket(gg.clone(), r)));
            }
            CallMsg::Ticket(g, res) => {
                if self.call.target != Some(CallTarget::Room(g)) {
                    return Task::none();
                }
                match res {
                    Ok((url, token)) => calls::command(Command::JoinRoom { url, token }),
                    Err(e) => {
                        self.call.target = None;
                        self.call.status = None;
                        self.call.error = Some(e.clone());
                        self.toast = Some((format!("🔊 {e}"), Instant::now()));
                        self.notice = Some(e);
                    }
                }
            }
            CallMsg::CallPeer(peer) => {
                if !self.can_sign() || self.call.target.is_some() {
                    return Task::none();
                }
                let call_id = format!("{:016x}", rand_u64());
                self.call.error = None;
                self.call.target = Some(CallTarget::Direct { peer, call_id: call_id.clone() });
                self.call.status = Some(Status::Connecting);
                self.push_voice_settings();
                return self.call_servers(call_id);
            }
            CallMsg::Accept => {
                let Some(inc) = self.call.incoming.take() else { return Task::none() };
                if self.call.target.is_some() {
                    calls::command(Command::Hangup);
                }
                self.call.target = Some(CallTarget::Direct { peer: inc.peer, call_id: inc.call_id.clone() });
                self.call.status = Some(Status::Connecting);
                self.push_voice_settings();
                let call_id = inc.call_id.clone();
                self.call.error = None;
                self.call.answering = Some(inc);
                if self.overlay.as_ref().is_some_and(|o| matches!(o, Overlay::IncomingCall)) {
                    self.overlay = None;
                }
                return self.call_servers(call_id);
            }
            CallMsg::Servers(id, res) => {
                let peer = match &self.call.target {
                    Some(CallTarget::Direct { peer, call_id }) if *call_id == id => *peer,
                    _ => return Task::none(), // hung up meanwhile
                };
                let answering = self.call.answering.take();
                let relay = match res {
                    Ok(relay) => relay,
                    Err(e) => {
                        // Never peer to peer behind their back.
                        self.call.target = None;
                        self.call.status = None;
                        self.call.error = Some(e.clone());
                        self.toast = Some((format!("📞 {e}"), Instant::now()));
                        self.notice = Some(e);
                        return if answering.is_some() { self.reject_call(peer, id) } else { Task::none() };
                    }
                };
                self.call.protected = relay.is_some();
                match answering {
                    None => calls::command(Command::Call { peer: peer.to_hex(), call_id: id, relay }),
                    Some(inc) => {
                        calls::command(Command::Answer { peer: peer.to_hex(), call_id: id.clone(), offer: inc.offer, relay });
                        if let Some((from, call, signals)) = self.call.early.take()
                            && from == peer
                            && call == id
                        {
                            for json in signals {
                                calls::command(Command::Remote { peer: peer.to_hex(), json });
                            }
                        }
                    }
                }
            }
            CallMsg::Decline => {
                let Some(inc) = self.call.incoming.take() else { return Task::none() };
                if matches!(self.overlay, Some(Overlay::IncomingCall)) {
                    self.overlay = None;
                }
                return self.reject_call(inc.peer, inc.call_id);
            }
            CallMsg::Hangup => {
                calls::command(Command::Hangup);
                self.call.target = None;
                self.call.status = None;
                self.call.participants.clear();
                self.call.since = None;
                let screens = self.end_screens();
                // Taken, but the engine did not have it yet: tell them.
                if let Some(inc) = self.call.answering.take() {
                    return Task::batch([screens, self.reject_call(inc.peer, inc.call_id)]);
                }
                return screens;
            }
            CallMsg::ToggleMute => {
                self.call.muted = !self.call.muted;
                calls::command(Command::Mute(self.call.muted));
            }
            CallMsg::ToggleDeafen => {
                self.call.deafened = !self.call.deafened;
                calls::command(Command::Deafen(self.call.deafened));
                // Deafened also mutes, as in Discord.
                if self.call.deafened && !self.call.muted {
                    self.call.muted = true;
                    calls::command(Command::Mute(true));
                }
            }
            CallMsg::Event(e) => return self.on_call_event(e),
            CallMsg::SignalIn(res) => {
                let Ok((peer, json)) = res else { return Task::none() };
                let Ok(v) = serde_json::from_str::<serde_json::Value>(&json) else { return Task::none() };
                let kind = v.get("type").and_then(|t| t.as_str()).unwrap_or("");
                let call_id = v.get("call").and_then(|c| c.as_str()).unwrap_or("").to_string();
                if kind == "offer" {
                    if self.muted.contains(&peer) {
                        return Task::none();
                    }
                    if self.call.target.is_some() || self.call.incoming.is_some() {
                        let busy = serde_json::json!({"type": "busy", "call": call_id}).to_string();
                        return Task::perform(net::send_call_signal(peer, busy, self.main_dm_relays()), |r| Message::Call(CallMsg::SignalSent(r)));
                    }
                    let offer = v.get("sdp").and_then(|s| s.as_str()).unwrap_or("").to_string();
                    self.want(peer);
                    self.call.incoming = Some(Incoming { peer, call_id, offer });
                    self.overlay = Some(Overlay::IncomingCall);
                    self.queue_notification(format!("📞 {}", self.name(&peer)), tr("is calling you", "ruft dich an"));
                    return Task::none();
                }
                if self.call.incoming.as_ref().is_some_and(|i| i.peer == peer && i.call_id == call_id) && kind == "hangup" {
                    // They gave up before I answered.
                    self.call.incoming = None;
                    if matches!(self.overlay, Some(Overlay::IncomingCall)) {
                        self.overlay = None;
                    }
                    let missed = format!("{} {}", tr("Missed call from", "Verpasster Anruf von"), self.name(&peer));
                    self.toast = Some((format!("📞 {missed}"), Instant::now()));
                    self.notice = Some(missed);
                    return Task::none();
                }
                if kind == "candidate" && !self.engine_has(&call_id) {
                    if !self.muted.contains(&peer) {
                        self.keep_early(peer, call_id, json);
                    }
                    return Task::none();
                }
                if self.call.answering.as_ref().is_some_and(|i| i.peer == peer && i.call_id == call_id) && kind == "hangup" {
                    self.call.answering = None;
                    self.call.target = None;
                    self.call.status = None;
                    return Task::none();
                }
                calls::command(Command::Remote { peer: peer.to_hex(), json });
            }
            CallMsg::SignalSent(res) => {
                if let Err(e) = res {
                    self.call.error = Some(e);
                }
            }
            CallMsg::MicTest(on) => {
                self.call.mic_test = on;
                if on {
                    self.push_voice_settings();
                }
                calls::command(Command::MicTest(on));
                if !on {
                    self.call.level = 0.0;
                }
            }
            CallMsg::RefreshDevices => self.call.devices = calls::devices(),
            CallMsg::Voice(edit) => {
                let v = &mut self.settings.voice;
                match edit {
                    VoiceEdit::Input(s) => v.input = (s != default_device()).then_some(s),
                    VoiceEdit::Output(s) => v.output = (s != default_device()).then_some(s),
                    VoiceEdit::Noise(m) => v.noise = m,
                    VoiceEdit::Strength(x) => v.noise_strength = x,
                    VoiceEdit::Gate(on) => v.gate = on,
                    VoiceEdit::GateDb(x) => v.gate_db = x,
                    VoiceEdit::Echo(on) => v.echo_cancel = on,
                    VoiceEdit::AutoGain(on) => v.auto_gain = on,
                    VoiceEdit::Gain(x) => v.input_gain_db = x,
                    VoiceEdit::OutVolume(x) => v.output_volume = x,
                    VoiceEdit::PushToTalk(on) => v.push_to_talk = on,
                    VoiceEdit::PttKey(k) => v.ptt_key = k,
                    VoiceEdit::Protect(on) => v.protect = on,
                    VoiceEdit::Ice(s) => v.ice_servers = s,
                    VoiceEdit::Reset => *v = store::VoiceSettings::default(),
                }
                store::save_settings(&self.settings);
                self.push_voice_settings();
            }
            CallMsg::PushToTalk(down) => {
                if self.call.ptt_down != down {
                    self.call.ptt_down = down;
                    calls::command(Command::PushToTalk(down));
                }
            }
            CallMsg::Volume(id, v) => {
                self.call.volumes.insert(id.clone(), v);
                calls::command(Command::Volume(id, v));
            }
            CallMsg::Screen(m) => return self.update_screen(m),
            CallMsg::Tick => self.refresh_preview(),
        }
        Task::none()
    }

    /// The servers for a direct call: none for peer to peer, my own TURN
    /// servers for a protected one.
    fn call_servers(&self, call_id: String) -> Task<Message> {
        let v = &self.settings.voice;
        let own = calls::own_turn(&v.ice_servers);
        let servers = match (v.protect, own.is_empty()) {
            (false, _) => Ok(None),
            (true, false) => Ok(Some(own)),
            (true, true) => Err(tr(
                "No call: your IP address is to stay hidden, but there is no TURN server in the voice settings.",
                "Kein Anruf: Deine IP-Adresse soll verborgen bleiben, aber in den Spracheinstellungen steht kein TURN-Server.",
            )
            .to_string()),
        };
        Task::done(Message::Call(CallMsg::Servers(call_id, servers)))
    }

    fn reject_call(&self, peer: PublicKey, call_id: String) -> Task<Message> {
        let json = serde_json::json!({"type": "reject", "call": call_id}).to_string();
        Task::perform(net::send_call_signal(peer, json, self.main_dm_relays()), |r| Message::Call(CallMsg::SignalSent(r)))
    }

    /// The engine runs this direct call (I called, or took it and the servers are known).
    fn engine_has(&self, call_id: &str) -> bool {
        self.call.answering.is_none() && matches!(&self.call.target, Some(CallTarget::Direct { call_id: id, .. }) if id == call_id)
    }

    /// Keeps candidates of a call that still rings; the relays may even
    /// deliver them before the offer.
    fn keep_early(&mut self, peer: PublicKey, call_id: String, json: String) {
        let ringing = self.call.incoming.as_ref().or(self.call.answering.as_ref());
        if ringing.is_some_and(|i| i.peer != peer || i.call_id != call_id) {
            return;
        }
        match &mut self.call.early {
            Some((p, c, list)) if *p == peer && *c == call_id => {
                if list.len() < EARLY_MAX {
                    list.push(json);
                }
            }
            early => *early = Some((peer, call_id, vec![json])),
        }
    }

    fn push_voice_settings(&self) {
        calls::command(Command::Settings(self.settings.voice.clone()));
    }

    fn on_call_event(&mut self, e: CallEvent) -> Task<Message> {
        match e {
            CallEvent::Status(s) => {
                match &s {
                    Status::Live => {
                        self.call.since.get_or_insert_with(Instant::now);
                    }
                    Status::Ended(reason) => {
                        self.call.target = None;
                        self.call.participants.clear();
                        self.call.since = None;
                        if !reason.is_empty() {
                            self.notice = Some(reason.clone());
                            self.toast = Some((format!("📞 {reason}"), Instant::now()));
                        }
                    }
                    _ => {}
                }
                if matches!(s, Status::Ended(_)) {
                    self.call.status = None;
                    return self.end_screens();
                }
                self.call.status = Some(s);
            }
            CallEvent::Participants(list) => {
                for p in &list {
                    if let Some(pk) = participant_key(&p.id) {
                        self.want(pk);
                    }
                }
                self.call.participants = list;
            }
            CallEvent::Level { level, gate_open, voice } => {
                self.call.level = level;
                self.call.gate_open = gate_open;
                self.call.voice = voice;
            }
            CallEvent::Signal { peer, json } => {
                let Ok(peer) = PublicKey::from_hex(&peer) else { return Task::none() };
                return Task::perform(net::send_call_signal(peer, json, self.main_dm_relays()), |r| Message::Call(CallMsg::SignalSent(r)));
            }
            CallEvent::Share(s) => return self.update_screen(crate::screen_ui::ScreenMsg::Event(s)),
            CallEvent::Error(e) => {
                self.call.error = Some(e.clone());
                self.toast = Some((format!("⚠ {e}"), Instant::now()));
                self.notice = Some(e);
            }
        }
        Task::none()
    }

    pub fn in_call(&self) -> bool {
        self.call.target.is_some()
    }

    /* -------------------------------------------------------------- */
    /* Views                                                           */
    /* -------------------------------------------------------------- */

    /// "🔊 Voice room" in the group sidebar, with who is in it.
    pub fn voice_room_entry<'a>(&'a self, group: &GroupRef) -> Element<'a, Message> {
        let here = self.call.target == Some(CallTarget::Room(group.clone()));
        let label = row![icons::line(Line::Sound, 18.0), text(tr("Voice room", "Sprachraum")).size(14).width(Length::Fill)].spacing(10).align_y(Alignment::Center);
        let entry = button(label).width(Length::Fill).padding([7, 10]).style(style::row(here)).on_press_maybe((!here && calls::AVAILABLE).then(|| Message::Call(CallMsg::JoinRoom(group.clone()))));
        if !here {
            return entry.into();
        }
        let mut col = Column::new().spacing(2).push(entry);
        if let Some(me) = self.me() {
            col = col.push(self.voice_person(me.to_hex(), self.call.gate_open && !self.call.muted, self.call.muted, true));
        }
        for p in &self.call.participants {
            col = col.push(self.voice_person(p.id.clone(), p.speaking, p.muted, false));
        }
        col.into()
    }

    fn voice_person<'a>(&'a self, id: String, speaking: bool, muted: bool, me: bool) -> Element<'a, Message> {
        let key = participant_key(&id);
        let name = key.map(|k| self.name(&k)).unwrap_or_else(|| id.chars().take(12).collect());
        let avatar: Element<'a, Message> = match key {
            Some(k) => container(self.avatar(&k, 22)).padding(1).style(move |t: &iced::Theme| if speaking { style::speaking(t) } else { container::Style::default() }).into(),
            None => icons::line(Line::Account, 18.0).into(),
        };
        let mut r = row![space().width(22), avatar, crate::clip1(text(name).size(13).wrapping(text::Wrapping::None))].spacing(8).align_y(Alignment::Center);
        if muted {
            r = r.push(icons::line(Line::SoundOff, 13.0));
        }
        let line = container(r).padding([3, 8]);
        if me {
            return line.into();
        }
        // Right click: volume for this person.
        let vol = self.call.volumes.get(&id).copied().unwrap_or(1.0);
        let id2 = id.clone();
        let tip = container(
            column![
                text(format!("{} {}%", tr("Volume", "Lautstärke"), (vol * 100.0).round())).size(12),
                slider(0.0..=2.0, vol, move |v| Message::Call(CallMsg::Volume(id2.clone(), v))).step(0.05f32).width(160),
            ]
            .spacing(4),
        )
        .padding(8)
        .style(style::card);
        iced::widget::tooltip(line, tip, iced::widget::tooltip::Position::Right).into()
    }

    /// The 📞 / 🔊 button in a group's header.
    pub fn voice_header_button<'a>(&'a self, group: &GroupRef) -> Element<'a, Message> {
        if !calls::AVAILABLE {
            return space().width(0).into();
        }
        let here = self.call.target == Some(CallTarget::Room(group.clone()));
        let b = button(icons::line(if here { Line::Sound } else { Line::Phone }, 18.0))
            .padding([6, 9])
            .style(style::row(here))
            .on_press(if here { Message::Call(CallMsg::Hangup) } else { Message::Call(CallMsg::JoinRoom(group.clone())) });
        crate::ui::tip_below(b.into(), if here { tr("Leave the voice room", "Sprachraum verlassen") } else { tr("Join the voice room", "Sprachraum betreten") }.to_string())
    }

    /// The 📞 button in a direct conversation.
    pub fn dm_call_button(&self, peer: PublicKey) -> Element<'_, Message> {
        if !calls::AVAILABLE || !self.can_sign() {
            return space().width(0).into();
        }
        let here = matches!(&self.call.target, Some(CallTarget::Direct { peer: p, .. }) if *p == peer);
        let b = button(icons::line(if here { Line::PhoneOff } else { Line::Phone }, 18.0))
            .padding([6, 10])
            .style(style::row(here))
            .on_press_maybe(if here { Some(Message::Call(CallMsg::Hangup)) } else { (!self.in_call()).then_some(Message::Call(CallMsg::CallPeer(peer))) });
        crate::ui::tip_below(b.into(), if here { tr("Hang up", "Auflegen") } else { tr("Voice call", "Sprachanruf") }.to_string())
    }

    /// Above my name while in a call: where, how long, mute, deafen, hang up.
    pub fn view_call_panel(&self) -> Element<'_, Message> {
        let Some(target) = &self.call.target else { return container(Column::new()).into() };
        let (title, color) = match &self.call.status {
            Some(Status::Live) => (tr("Voice connected", "Sprache verbunden"), style::good()),
            Some(Status::Ringing) => (tr("Ringing…", "Klingelt …"), style::lilac()),
            _ => (tr("Connecting…", "Verbinde …"), style::lilac()),
        };
        let place = match target {
            CallTarget::Room(g) => format!("🔊 {}", self.metas.get(g).map(|m| m.name.clone()).unwrap_or_else(|| g.id.clone())),
            CallTarget::Direct { peer, .. } => format!("📞 {}", self.name(peer)),
        };
        let time = self.call.since.map(|t| {
            let s = t.elapsed().as_secs();
            format!("{}:{:02}", s / 60, s % 60)
        });
        let meter_w = (self.call.level * 100.0).clamp(2.0, 100.0);
        let meter = container(container(space().width(Length::Fixed(meter_w * 1.6)).height(4)).style(style::meter(self.call.level, self.call.gate_open && !self.call.muted)))
            .width(160)
            .style(style::fill(style::hover()));
        let icon = |icon: Line, active: bool, tip: &'static str, msg: Message| -> Element<'_, Message> {
            crate::ui::tip_below(button(icons::line(icon, 18.0)).padding([5, 8]).style(style::row(active)).on_press(msg).into(), tip.to_string())
        };
        let mut head = column![row![text("●").size(10).color(color), text(title).size(13).font(style::MANROPE_BOLD).color(color)].spacing(6).align_y(Alignment::Center)];
        head = head.push(crate::clip1(icons::labelled_in(place, 12.0, style::soft())));
        if let Some(t) = time {
            head = head.push(text(t).size(11).color(style::muted()));
        }
        if matches!(target, CallTarget::Direct { .. }) && self.call.status == Some(Status::Live) {
            head = head.push(text(if self.call.protected { tr("Protected: your IP is hidden", "Geschützt: deine IP ist verborgen") } else { tr("Direct: they can see your IP", "Direkt: deine IP ist sichtbar") }).size(11).color(if self.call.protected {
                style::good()
            } else {
                style::muted()
            }));
        }
        let mut col = column![
            row![
                head.width(Length::Fill),
                icon(Line::PhoneOff, false, tr("Hang up", "Auflegen"), Message::Call(CallMsg::Hangup)),
            ]
            .align_y(Alignment::Center),
            meter,
            row![
                icon(if self.call.muted { Line::MicOff } else { Line::Mic }, self.call.muted, tr("Mute (Ctrl+Shift+M)", "Stumm (Strg+Umschalt+M)"), Message::Call(CallMsg::ToggleMute)),
                icon(if self.call.deafened { Line::Deaf } else { Line::Music }, self.call.deafened, tr("Deafen (Ctrl+Shift+D)", "Taub (Strg+Umschalt+D)"), Message::Call(CallMsg::ToggleDeafen)),
                icon(Line::Settings, false, tr("Voice settings", "Spracheinstellungen"), Message::OpenSettingsTab(crate::SettingsTab::Voice)),
            ]
            .push(self.share_button())
            .spacing(4),
        ]
        .push(self.view_share_state())
        .spacing(6);
        if self.settings.voice.push_to_talk {
            col = col.push(
                text(format!("{} {}", tr("Push to talk:", "Push-to-talk:"), self.settings.voice.ptt_key)).size(11).color(if self.call.ptt_down { style::good() } else { style::muted() }),
            );
        }
        container(col).padding([10, 12]).width(Length::Fill).style(style::fill(style::rail())).into()
    }

    /// The ringing card for an incoming call.
    pub fn view_incoming(&self) -> Element<'_, Message> {
        let Some(inc) = &self.call.incoming else { return space().into() };
        let col = column![
            self.avatar(&inc.peer, 84),
            text(self.name(&inc.peer)).size(22).font(style::MANROPE_BOLD),
            text(tr("is calling you …", "ruft dich an …")).size(14).color(style::muted()),
            text(if self.settings.voice.protect {
                tr("Protected: they will not see your IP address.", "Geschützt: Deine IP-Adresse bleibt verborgen.")
            } else {
                tr("Direct: they will see your IP address when you answer.", "Direkt: Deine IP-Adresse wird sichtbar, wenn du annimmst.")
            })
            .size(12)
            .color(style::muted()),
            row![
                button(icons::labelled_bold(tr("📵 Decline", "📵 Ablehnen"), 14.0)).padding([10, 20]).style(style::danger_pill).on_press(Message::Call(CallMsg::Decline)),
                button(icons::labelled_bold(tr("📞 Answer", "📞 Annehmen"), 14.0)).padding([10, 20]).style(style::good_pill).on_press(Message::Call(CallMsg::Accept)),
            ]
            .spacing(14),
        ]
        .spacing(12)
        .align_x(Alignment::Center)
        .width(340);
        container(col).padding(26).style(style::dialog).into()
    }

    /// The sound menu next to the gear: which microphone and speakers, how
    /// loud, and a quick test. Everything else is in the settings.
    pub fn view_audio_menu(&self) -> Element<'_, Message> {
        let v = &self.settings.voice;
        let (ins, outs) = &self.call.devices;
        let on = calls::AVAILABLE;
        let devices = |list: &[String]| std::iter::once(default_device()).chain(list.iter().cloned()).collect::<Vec<_>>();
        let part = |icon: Line, label: &'static str, opts: Vec<String>, current: Option<String>, f: fn(String) -> VoiceEdit| -> Element<'_, Message> {
            column![
                row![icons::line_in(icon, 18.0, style::lilac()), text(label).size(13).font(style::MANROPE_BOLD)].spacing(8).align_y(Alignment::Center),
                pick_list(opts, Some(current.unwrap_or_else(default_device)), move |s| Message::Call(CallMsg::Voice(f(s)))).width(Length::Fill).padding(8).text_size(13),
            ]
            .spacing(6)
            .into()
        };
        let testing = self.call.mic_test;
        let mut col = column![
            part(Line::Mic, tr("Microphone", "Mikrofon"), devices(ins), v.input.clone(), VoiceEdit::Input),
            labelled_slider(
                tr("Microphone boost", "Mikrofon-Verstärkung"),
                format!("{:+.0} dB", v.input_gain_db),
                slider(-20.0..=20.0, v.input_gain_db, |x| Message::Call(CallMsg::Voice(VoiceEdit::Gain(x)))).step(1.0f32).into(),
            ),
            row![
                button(text(if testing { tr("Stop", "Stopp") } else { tr("Test", "Testen") }).size(12).font(style::MANROPE_BOLD))
                    .padding([5, 12])
                    .style(if testing { style::danger_pill } else { style::ghost_box })
                    .on_press_maybe(on.then_some(Message::Call(CallMsg::MicTest(!testing)))),
                container(container(space().width(Length::Fixed((self.call.level * 200.0).clamp(2.0, 200.0))).height(8)).style(style::meter(self.call.level, self.call.gate_open)))
                    .width(200)
                    .style(style::fill(style::hover())),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
            iced::widget::rule::horizontal(1),
            part(Line::Sound, tr("Speakers", "Lautsprecher"), devices(outs), v.output.clone(), VoiceEdit::Output),
            labelled_slider(
                tr("Speaker volume", "Lautsprecher-Lautstärke"),
                format!("{:.0} %", v.output_volume * 100.0),
                slider(0.0..=2.0, v.output_volume, |x| Message::Call(CallMsg::Voice(VoiceEdit::OutVolume(x)))).step(0.05f32).into(),
            ),
        ]
        .spacing(10);
        if self.in_call() {
            let toggle = |icon: Line, label: &'static str, active: bool, msg: CallMsg| {
                button(container(row![icons::line(icon, 17.0), text(label).size(12)].spacing(6).align_y(Alignment::Center)).center_x(Length::Fill)).width(Length::Fill).padding([7, 8]).style(style::tile(active)).on_press(Message::Call(msg))
            };
            col = col.push(
                row![
                    toggle(if self.call.muted { Line::MicOff } else { Line::Mic }, if self.call.muted { tr("Muted", "Stumm") } else { tr("Mute", "Stummschalten") }, self.call.muted, CallMsg::ToggleMute),
                    toggle(if self.call.deafened { Line::Deaf } else { Line::Music }, if self.call.deafened { tr("Deafened", "Taub") } else { tr("Deafen", "Taub schalten") }, self.call.deafened, CallMsg::ToggleDeafen),
                ]
                .spacing(6),
            );
        }
        if !on {
            col = col.push(settings_hint(tr("This build has no calls (Windows test build).", "Diese Version kann keine Anrufe (Windows-Testversion).")));
        }
        col = col.push(iced::widget::rule::horizontal(1));
        col = col.push(
            button(icons::labelled(format!("⚙ {}", tr("Noise, echo, push to talk…", "Rauschen, Echo, Push-to-talk …")), 13.0))
                .width(Length::Fill)
                .padding([6, 8])
                .style(style::row(false))
                .on_press(Message::MenuPick(Box::new(Message::OpenSettingsTab(crate::SettingsTab::Voice)))),
        );
        container(col).width(crate::AUDIO_MENU_WIDTH).padding(14).style(style::dialog).into()
    }

    /// Settings → Voice & audio.
    pub fn settings_voice(&self) -> Element<'_, Message> {
        let v = &self.settings.voice;
        let mut col = Column::new().spacing(12);
        if !calls::AVAILABLE {
            col = col.push(settings_hint(tr("This build has no calls (Windows test build).", "Diese Version kann keine Anrufe (Windows-Testversion).")));
        }
        col = col.push(settings_heading(tr("Devices", "Geräte")));
        let (ins, outs) = &self.call.devices;
        let mut in_opts = vec![default_device()];
        in_opts.extend(ins.iter().cloned());
        let mut out_opts = vec![default_device()];
        out_opts.extend(outs.iter().cloned());
        let device_row = |label: &'static str, opts: Vec<String>, current: String, f: fn(String) -> VoiceEdit| -> Element<'_, Message> {
            column![
                text(label).size(12).color(style::muted()),
                pick_list(opts, Some(current), move |s| Message::Call(CallMsg::Voice(f(s)))).width(Length::Fill).padding(8),
            ]
            .spacing(4)
            .into()
        };
        col = col.push(
            row![
                device_row(tr("Microphone", "Mikrofon"), in_opts, v.input.clone().unwrap_or_else(default_device), VoiceEdit::Input),
                device_row(tr("Speakers", "Lautsprecher"), out_opts, v.output.clone().unwrap_or_else(default_device), VoiceEdit::Output),
            ]
            .spacing(12),
        );
        col = col.push(button(icons::labelled(tr("↻ Look for devices again", "↻ Geräte neu suchen"), 12.0)).padding([4, 10]).style(style::ghost).on_press(Message::Call(CallMsg::RefreshDevices)));
        col = col.push(labelled_slider(
            tr("Microphone boost", "Mikrofon-Verstärkung"),
            format!("{:+.0} dB", v.input_gain_db),
            slider(-20.0..=20.0, v.input_gain_db, |x| Message::Call(CallMsg::Voice(VoiceEdit::Gain(x)))).step(1.0f32).into(),
        ));
        col = col.push(labelled_slider(
            tr("Speaker volume", "Lautsprecher-Lautstärke"),
            format!("{:.0} %", v.output_volume * 100.0),
            slider(0.0..=2.0, v.output_volume, |x| Message::Call(CallMsg::Voice(VoiceEdit::OutVolume(x)))).step(0.05f32).into(),
        ));

        // Mic test with a live meter and the gate threshold on it.
        col = col.push(settings_heading(tr("Mic test", "Mikrofontest")));
        col = col.push(settings_hint(tr(
            "Talk and listen to yourself through the whole chain below. Use headphones, or you hear an echo.",
            "Sprich und hör dich selbst durch die ganze Kette unten. Mit Kopfhörern, sonst gibt es ein Echo.",
        )));
        let testing = self.call.mic_test;
        col = col.push(
            row![
                button(text(if testing { tr("■ Stop test", "■ Test beenden") } else { tr("▶ Test my microphone", "▶ Mikrofon testen") }).size(13).font(style::MANROPE_BOLD))
                    .padding([8, 16])
                    .style(if testing { style::danger_pill } else { style::pill })
                    .on_press_maybe(calls::AVAILABLE.then_some(Message::Call(CallMsg::MicTest(!testing)))),
                self.level_meter(),
            ]
            .spacing(14)
            .align_y(Alignment::Center),
        );

        col = col.push(settings_heading(tr("Noise suppression", "Rauschunterdrückung")));
        let mode = |m: NoiseMode, title: &'static str, hint: &'static str| -> Element<'_, Message> {
            let selected = v.noise == m;
            button(
                row![
                    text(if selected { "◉" } else { "○" }).size(18).color(if selected { style::lilac() } else { style::muted() }),
                    column![text(title).size(14), text(hint).size(12).color(style::muted())].spacing(1),
                ]
                .spacing(12)
                .align_y(Alignment::Center),
            )
            .width(Length::Fill)
            .padding([8, 12])
            .style(style::tile(selected))
            .on_press(Message::Call(CallMsg::Voice(VoiceEdit::Noise(m))))
            .into()
        };
        col = col
            .push(mode(NoiseMode::Off, tr("Off", "Aus"), tr("Your microphone as it is.", "Dein Mikrofon, wie es ist.")))
            .push(mode(NoiseMode::Webrtc, tr("Standard (WebRTC)", "Standard (WebRTC)"), tr("Light and steady noise: fans, hum, hiss.", "Leises, gleichmäßiges Rauschen: Lüfter, Brummen, Zischen.")))
            .push(mode(
                NoiseMode::Rnnoise,
                tr("Strong (RNNoise, AI)", "Stark (RNNoise, KI)"),
                tr("Keyboards, traffic, dogs, voices in the room. Uses a little more CPU.", "Tastaturen, Verkehr, Hunde, Stimmen im Raum. Braucht etwas mehr CPU."),
            ));
        if v.noise == NoiseMode::Rnnoise {
            col = col.push(labelled_slider(
                tr("Strength", "Stärke"),
                format!("{:.0} %", v.noise_strength * 100.0),
                slider(0.0..=1.0, v.noise_strength, |x| Message::Call(CallMsg::Voice(VoiceEdit::Strength(x)))).step(0.05f32).into(),
            ));
            col = col.push(settings_hint(tr(
                "Lower keeps more of your voice's colour; above 80 % pauses are pressed down hard too.",
                "Weniger behält mehr Stimmfarbe; über 80 % werden Pausen zusätzlich stark gedämpft.",
            )));
            if testing {
                col = col.push(text(format!("{} {:.0} %", tr("Voice detected:", "Stimme erkannt:"), self.call.voice * 100.0)).size(12).color(style::muted()));
            }
        }
        col = col.push(toggle_row(
            tr("Echo cancellation", "Echo-Unterdrückung"),
            tr("Stops others from hearing themselves through your speakers.", "Andere hören sich nicht selbst über deine Lautsprecher."),
            v.echo_cancel,
            |on| Message::Call(CallMsg::Voice(VoiceEdit::Echo(on))),
        ));
        col = col.push(toggle_row(
            tr("Automatic gain", "Automatische Lautstärke"),
            tr("Keeps your voice at an even level.", "Hält deine Stimme gleichmäßig laut."),
            v.auto_gain,
            |on| Message::Call(CallMsg::Voice(VoiceEdit::AutoGain(on))),
        ));
        col = col.push(toggle_row(
            tr("Noise gate", "Noise Gate"),
            tr("The microphone stays closed below a level: no breathing or room noise between sentences.", "Das Mikrofon bleibt unter einer Schwelle zu: kein Atmen oder Raumgeräusch zwischen Sätzen."),
            v.gate,
            |on| Message::Call(CallMsg::Voice(VoiceEdit::Gate(on))),
        ));
        if v.gate {
            col = col.push(labelled_slider(
                tr("Gate threshold", "Schwelle"),
                format!("{:.0} dB", v.gate_db),
                slider(-80.0..=-10.0, v.gate_db, |x| Message::Call(CallMsg::Voice(VoiceEdit::GateDb(x)))).step(1.0f32).into(),
            ));
        }

        col = col.push(settings_heading(tr("Push to talk", "Push-to-talk")));
        col = col.push(toggle_row(
            tr("Push to talk", "Push-to-talk"),
            tr("Your microphone is only open while you hold the key (with the app in front).", "Das Mikrofon ist nur offen, solange du die Taste hältst (App im Vordergrund)."),
            v.push_to_talk,
            |on| Message::Call(CallMsg::Voice(VoiceEdit::PushToTalk(on))),
        ));
        if v.push_to_talk {
            col = col.push(
                row![
                    text(tr("Key", "Taste")).size(13),
                    pick_list(PTT_KEYS.iter().map(|k| k.to_string()).collect::<Vec<_>>(), Some(v.ptt_key.clone()), |k| Message::Call(CallMsg::Voice(VoiceEdit::PttKey(k)))).padding(6),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
            );
        }

        col = col.push(settings_heading(tr("Direct calls", "Direkte Anrufe")));
        // Hiding needs a server of one's own; without one the switch stays off
        // (but can always be turned off).
        let own = !calls::own_turn(&v.ice_servers).is_empty();
        col = col.push(
            toggler(v.protect)
                .label(tr("Hide my IP address (needs your own TURN server)", "Meine IP-Adresse verbergen (braucht einen eigenen TURN-Server)"))
                .size(18)
                .text_size(14)
                .on_toggle_maybe((own || v.protect).then_some(|on| Message::Call(CallMsg::Voice(VoiceEdit::Protect(on))))),
        );
        col = col.push(settings_hint(if v.protect {
            tr(
                "Calls run only through the TURN server in the list below: the people you talk to see its address, not yours. If it runs at your home, that is still your home's address.",
                "Anrufe laufen nur über den TURN-Server in der Liste unten: Deine Gesprächspartner sehen seine Adresse, nicht deine. Steht er bei dir zu Hause, ist das trotzdem die Adresse deines Anschlusses.",
            )
        } else {
            tr(
                "Calls go from device to device, encrypted: whoever you talk to can see your IP address, and with it roughly where you are.",
                "Anrufe laufen verschlüsselt von Gerät zu Gerät: Dein Gegenüber kann deine IP-Adresse sehen und damit ungefähr, wo du bist.",
            )
        }));
        col = col.push(settings_hint(tr(
            "Servers, one per line: STUN finds the way through routers for direct calls, TURN relays (turn:user:password@host:port).",
            "Server, einer pro Zeile: STUN findet bei direkten Anrufen den Weg durch Router, TURN leitet weiter (turn:nutzer:passwort@host:port).",
        )));
        col = col.push(
            text_input("stun:… / turn:user:pass@host:port", &v.ice_servers.replace('\n', " · "))
                .on_input(|s| Message::Call(CallMsg::Voice(VoiceEdit::Ice(s.split(" · ").map(str::trim).collect::<Vec<_>>().join("\n")))))
                .padding(8)
                .style(style::input),
        );
        col = col.push(button(text(tr("Reset voice settings", "Spracheinstellungen zurücksetzen")).size(12)).padding([4, 10]).style(style::ghost).on_press(Message::Call(CallMsg::Voice(VoiceEdit::Reset))));
        col.into()
    }

    /// The input level with the gate threshold marked.
    fn level_meter(&self) -> Element<'_, Message> {
        let width = 240.0;
        let level = self.call.level * width;
        let gate_x = ((self.settings.voice.gate_db + 60.0) / 60.0).clamp(0.0, 1.0) * width;
        let bar = container(space().width(Length::Fixed(level.max(2.0))).height(10)).style(style::meter(self.call.level, self.call.gate_open));
        let mut stack = iced::widget::Stack::new().push(container(bar).width(width).style(style::fill(style::hover())));
        if self.settings.voice.gate {
            stack = stack.push(container(container(space().width(2).height(14)).style(style::fill(style::text_c()))).padding(iced::Padding { left: gate_x, top: 0.0, ..iced::Padding::ZERO }));
        }
        let label = if !self.call.mic_test && !self.in_call() {
            tr("(meter runs during the test)", "(Anzeige läuft während des Tests)").to_string()
        } else if self.call.gate_open {
            tr("open", "offen").to_string()
        } else {
            tr("closed", "zu").to_string()
        };
        row![stack, text(label).size(12).color(style::muted())].spacing(10).align_y(Alignment::Center).into()
    }
}

fn labelled_slider<'a>(label: &'a str, value: String, s: Element<'a, Message>) -> Element<'a, Message> {
    column![row![text(label).size(13).width(Length::Fill), text(value).size(12).color(style::muted())], s].spacing(4).into()
}

fn toggle_row<'a>(title: &'a str, hint: &'a str, on: bool, f: impl Fn(bool) -> Message + 'a) -> Element<'a, Message> {
    container(row![column![text(title).size(14), text(hint).size(12).color(style::muted())].spacing(2).width(Length::Fill), toggler(on).on_toggle(f)].spacing(12).align_y(Alignment::Center))
        .padding([8, 12])
        .style(style::soft_box)
        .into()
}

fn default_device() -> String {
    tr("System default", "Systemstandard").to_string()
}

/// A participant id as a public key (pyramid uses the hex key; npub also works).
pub fn participant_key(id: &str) -> Option<PublicKey> {
    PublicKey::from_hex(id).ok().or_else(|| PublicKey::from_bech32(id).ok())
}

fn rand_u64() -> u64 {
    let k = Keys::generate();
    let b = k.public_key().to_bytes();
    u64::from_le_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]])
}

/// Is this key event the push-to-talk key?
pub fn is_ptt_key(physical: &iced::keyboard::key::Physical, want: &str) -> bool {
    use iced::keyboard::key::{Code, Physical};
    let Physical::Code(code) = physical else { return false };
    matches!(
        (want, code),
        ("F8", Code::F8)
            | ("F9", Code::F9)
            | ("F10", Code::F10)
            | ("CapsLock", Code::CapsLock)
            | ("Backquote", Code::Backquote)
            | ("AltRight", Code::AltRight)
            | ("ControlRight", Code::ControlRight)
            | ("Insert", Code::Insert)
    )
}
