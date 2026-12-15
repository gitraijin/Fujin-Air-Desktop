//! Live streams with their chat, music and podcasts, the mini player and the
//! floating video window, profile pages inside the app, the reading view
//! with its settings (like the phone app), and my status (NIP-38).

use std::collections::{HashMap, HashSet};
use std::time::Instant;

use iced::widget::{button, column, container, image, mouse_area, row, slider, space, text, toggler, Column, Row};
use iced::{Alignment, Element, Length, Task, Theme};
use nostr_sdk::prelude::*;

use crate::discover::{self, Episode, Live};
use crate::icons::{icon, Icon};
use crate::media::Fit;
use crate::player::{self, Track};
use crate::ui::page_header;
use crate::{clip1, excerpt, feed, kinetic, net, rounded, store, style, tr, vscroll, App, Menu, Message, Section};


#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum AudioTab {
    #[default]
    Music,
    Podcasts,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubKind {
    Live,
    Chat,
    Audio(AudioTab),
    Profile,
    Status,
    Comments,
}

#[derive(Debug, Clone)]
pub enum ReaderEdit {
    Mode(&'static str),
    Size(i32),
    Serif(bool),
    Wide(bool),
}

#[derive(Debug, Clone)]
pub enum MediaMsg {
    ShowLive,
    ShowMusic(AudioTab),
    Watched(SubKind, Option<SubscriptionId>),
    OpenStream(String),
    ChatInput(iced::widget::text_editor::Action),
    SendChat,
    ChatSent(Result<Event, String>),
    Play(Track),
    Toggle,
    Stop,
    SeekBy(f64),
    Volume(f32),
    Tick,
    FrameTick,
    FrameReady(Option<iced::widget::image::Allocation>),
    HideFloat,
    ShowProfile(PublicKey),
    Back,
    Read(EventId),
    Reader(ReaderEdit),
    SetPresence(String),
    StatusInput(String),
    SaveStatus,
    StatusSaved(Result<Event, String>),
    Statuses(Vec<Event>),
    RefreshPresence,
    /// A stream in mpv, VLC or Celluloid (else the browser).
    External(String),
    /// Moving the time slider (seeks when let go).
    SeekDrag(f32),
    SeekCommit,
    /// Next playback speed.
    CycleRate,
    /// Moving the floating player by its title bar.
    DragStart,
    DragMove(iced::Point),
    /// Pressed on the bar left of the thread panel.
    ThreadResizeStart,
    DragEnd,
    ToggleChat,
    /// Shows the floating video window again after it was minimised.
    ShowFloat,
    /// Toggles the video fullscreen: the whole window becomes the picture
    /// (native fullscreen, F11, double click on the video).
    ToggleFullscreen,
    /// Dragging the bar between video and live chat (wider/narrower chat).
    ChatResizeStart,
    ReaderScrolled(f32),
    SetMark,
    RemoveMark,
    ReaderSelect(bool),
    ArticleLoaded(EventId, Vec<Event>),
    JumpMark(f32),
}

#[derive(Default)]
pub struct MediaUi {
    pub lives: HashMap<String, Live>,
    pub live_sub: Option<SubscriptionId>,
    pub stream: Option<String>,
    pub chat: HashMap<String, Vec<Event>>,
    pub chat_seen: HashSet<EventId>,
    pub chat_sub: Option<SubscriptionId>,
    pub chat_input: crate::draft::Draft,
    pub chat_sending: bool,
    pub audio_tab: AudioTab,
    pub episodes: HashMap<AudioTab, Vec<Episode>>,
    pub audio_subs: HashMap<AudioTab, SubscriptionId>,
    pub now: Option<Track>,
    pub state: player::State,
    pub frame: Option<image::Handle>,
    pub frame_seq: u64,
    /// Keeps the shown frame in GPU memory; a new frame replaces it only
    /// once it is uploaded (else software rendering flickers black).
    pub frame_alloc: Option<iced::widget::image::Allocation>,
    /// A frame is being uploaded: no new one until it is done.
    pub frame_pending: bool,
    pub volume: Option<f32>,
    pub float_hidden: bool,
    /// The video fills the whole window (native fullscreen on its monitor).
    pub fullscreen: bool,
    pub profile: Option<PublicKey>,
    pub profile_notes: Vec<EventId>,
    pub profile_sub: Option<SubscriptionId>,
    /// Where "Back" on the profile page goes.
    pub back: Option<Section>,
    /// Where "Back" in the reading view goes (kept apart, so reader →
    /// profile → back → back works).
    pub reader_back: Option<Section>,
    pub reading: Option<EventId>,
    pub statuses: HashMap<PublicKey, discover::Status>,
    pub status_sub: Option<SubscriptionId>,
    pub status_input: String,
    pub error_shown: Option<String>,
    pub seeking: Option<f32>,
    /// Top-left corner of the floating player; None = bottom right.
    pub float_pos: Option<(f32, f32)>,
    /// While dragging it: where the pointer grabbed it.
    pub drag: Option<(f32, f32)>,
    pub chat_hidden: bool,
    /// While dragging the live chat's edge.
    pub chat_resizing: bool,
    /// The bar left of the feed's thread panel is being dragged.
    pub thread_resizing: bool,
    /// The reading view: where it is scrolled to (0 top, 1 end), the replies,
    /// the way back through opened replies, text selection.
    pub reader_y: f32,
    pub comments: Vec<EventId>,
    pub comments_sub: Option<SubscriptionId>,
    pub read_stack: Vec<EventId>,
    pub reader_select: bool,
    /// Reading bookmarks (where reading stopped), loaded once.
    pub marks: Option<HashMap<String, f32>>,
}

/// Playback speeds offered, in the order a click goes through them.
const RATES: [f64; 7] = [1.0, 1.25, 1.5, 1.75, 2.0, 0.5, 0.75];

impl App {

    /// A note of the person whose profile is open, sorted in (newest first).
    pub fn add_profile_note(&mut self, event: &Event) {
        let kinds = [Kind::TextNote, Kind::Repost, Kind::LongFormTextNote, Kind::Custom(21), Kind::Custom(22)];
        if self.media.profile != Some(event.pubkey) || !kinds.contains(&event.kind) || self.media.profile_notes.contains(&event.id) {
            return;
        }
        self.want_pictures(&event.content);
        let id = event.id;
        let at = event.created_at;
        self.notes.entry(id).or_insert(event.clone());
        let notes = &self.notes;
        let pos = self.media.profile_notes.partition_point(|x| notes.get(x).is_some_and(|n| n.created_at > at));
        self.media.profile_notes.insert(pos, id);
    }
    pub fn update_media(&mut self, msg: MediaMsg) -> Task<Message> {
        match msg {
            MediaMsg::ShowLive => {
                self.leave_dm();
                self.section = Section::Live;
                self.media.stream = None;
                if self.media.live_sub.is_none() {
                    let sub = SubscriptionId::generate();
                    self.media.live_sub = Some(sub.clone());
                    let since = Timestamp::from(Timestamp::now().as_secs().saturating_sub(24 * 3600));
                    let filters = vec![Filter::new().kind(Kind::Custom(discover::LIVE)).since(since).limit(300)];
                    let relays = discover::LIVE_RELAYS.iter().map(|s| s.to_string()).collect();
                    return Task::perform(net::watch_general_as(sub, filters, relays), |r| Message::Media(MediaMsg::Watched(SubKind::Live, r.ok())));
                }
            }
            MediaMsg::ShowMusic(tab) => {
                self.leave_dm();
                self.section = Section::Music;
                self.media.audio_tab = tab;
                if !self.media.audio_subs.contains_key(&tab) {
                    let sub = SubscriptionId::generate();
                    self.media.audio_subs.insert(tab, sub.clone());
                    let filters = match tab {
                        AudioTab::Music => vec![Filter::new().kind(Kind::Custom(discover::MUSIC)).limit(80)],
                        AudioTab::Podcasts => vec![Filter::new().kinds(discover::EPISODE_KINDS.map(Kind::Custom)).limit(100)],
                    };
                    let mut relays: Vec<String> = discover::AUDIO_RELAYS.iter().map(|s| s.to_string()).collect();
                    relays.extend(self.read_relays.iter().take(1).cloned());
                    return Task::perform(net::watch_general_as(sub, filters, relays), move |r| Message::Media(MediaMsg::Watched(SubKind::Audio(tab), r.ok())));
                }
            }
            MediaMsg::Watched(kind, id) => {
                let Some(id) = id else { return Task::none() };
                match kind {
                    SubKind::Live => self.media.live_sub = Some(id),
                    SubKind::Chat => self.media.chat_sub = Some(id),
                    SubKind::Audio(tab) => {
                        self.media.audio_subs.insert(tab, id);
                    }
                    SubKind::Profile => self.media.profile_sub = Some(id),
                    SubKind::Status => self.media.status_sub = Some(id),
                    SubKind::Comments => self.media.comments_sub = Some(id),
                }
            }
            MediaMsg::OpenStream(addr) => {
                self.leave_dm();
                self.section = Section::Live;
                self.media.stream = Some(addr.clone());
                self.media.float_hidden = false;
                let Some(live) = self.media.lives.get(&addr).cloned() else { return Task::none() };
                self.want(live.host);
                let mut tasks = Vec::new();
                // Starts playing unless it already does.
                if let Some(url) = live.stream.clone().or(live.recording.clone())
                    && self.media.now.as_ref().is_none_or(|t| t.url != url)
                {
                    tasks.push(self.update_media(MediaMsg::Play(Track {
                        url,
                        title: live.title.clone(),
                        artist: Some(self.name(&live.host)),
                        artwork: live.image.clone(),
                        live: Some(addr.clone()),
                    })));
                }
                // Its chat (kind 1311), live.
                if let Some(old) = self.media.chat_sub.take() {
                    tasks.push(Task::future(net::unwatch_general(old)).discard());
                }
                let filters = vec![Filter::new().kind(Kind::Custom(discover::LIVE_CHAT)).custom_tag(SingleLetterTag::from_char('a').expect("a is a single letter"), addr.clone()).limit(150)];
                let mut relays: Vec<String> = discover::LIVE_RELAYS.iter().map(|s| s.to_string()).collect();
                relays.extend(live.relays.iter().filter(|r| !relays.contains(r)).cloned().collect::<Vec<_>>());
                let sub = SubscriptionId::generate();
                self.media.chat_sub = Some(sub.clone());
                tasks.push(Task::perform(net::watch_general_as(sub, filters, relays), |r| Message::Media(MediaMsg::Watched(SubKind::Chat, r.ok()))));
                return Task::batch(tasks);
            }
            MediaMsg::ChatInput(a) => self.media.chat_input.perform(a),
            MediaMsg::SendChat => {
                let (Some(addr), text) = (self.media.stream.clone(), self.media.chat_input.trim().to_string()) else { return Task::none() };
                if text.is_empty() || !self.can_sign() || self.media.chat_sending {
                    return Task::none();
                }
                self.media.chat_sending = true;
                // Uploaded files go along as NIP-92 imeta.
                let imeta = self.imeta_for(&text);
                let builder = EventBuilder::new(Kind::Custom(discover::LIVE_CHAT), text).tag(Tag::custom("a", [addr, discover::LIVE_RELAYS[0].to_string()])).tags(imeta);
                return Task::perform(net::publish_general(builder), |r| Message::Media(MediaMsg::ChatSent(r)));
            }
            MediaMsg::ChatSent(res) => {
                self.media.chat_sending = false;
                match res {
                    Ok(e) => {
                        self.media.chat_input.clear();
                        self.add_live_chat(e);
                    }
                    Err(e) => self.toast = Some((format!("⚠ {e}"), Instant::now())),
                }
            }
            MediaMsg::Play(track) if crate::feed::is_video_page(&track.url) => {
                // YouTube, Twitch …: a web page, not a stream: the browser.
                self.toast = Some((tr("Opens in the browser (YouTube/Twitch pages cannot play in the app).", "Öffnet im Browser (YouTube-/Twitch-Seiten laufen nicht in der App).").to_string(), Instant::now()));
                return self.update(Message::OpenLink(track.url));
            }
            MediaMsg::Play(track) => {
                if self.media.now.as_ref().is_some_and(|t| t.url == track.url) {
                    if !self.media.state.playing {
                        player::toggle();
                        self.media.state.playing = true;
                    }
                    return Task::none();
                }
                match player::play(&track.url) {
                    Ok(()) => {
                        // The old picture is gone until the new track's first
                        // frame: out of the fullscreen, window restored.
                        let leave = self.leave_fullscreen();
                        player::set_volume(self.media.volume.unwrap_or(1.0) as f64);
                        if let Some(a) = &track.artwork {
                            self.want_image(Fit::Square, a);
                        }
                        self.media.state = player::State { playing: true, buffering: true, ..Default::default() };
                        self.media.frame = None;
                        self.media.frame_alloc = None;
                        self.media.frame_seq = 0;
                        self.media.float_hidden = false;
                        self.media.error_shown = None;
                        self.media.now = Some(track);
                        return leave;
                    }
                    Err(e) => {
                        // No player in this build: the system player.
                        self.toast = Some((format!("⚠ {e}"), Instant::now()));
                        return self.update(Message::OpenLink(track.url));
                    }
                }
            }
            MediaMsg::Toggle => {
                player::toggle();
                self.media.state.playing = !self.media.state.playing;
            }
            MediaMsg::Stop => {
                player::stop();
                self.media.now = None;
                self.media.frame = None;
                self.media.frame_alloc = None;
                self.media.state = player::State::default();
                return self.leave_fullscreen();
            }
            MediaMsg::SeekBy(s) => player::seek_by(s),
            MediaMsg::Volume(v) => {
                self.media.volume = Some(v);
                player::set_volume(v as f64);
            }
            MediaMsg::Tick => {
                if let Some(s) = player::state() {
                    if let Some(e) = s.error.clone()
                        && self.media.error_shown.as_ref() != Some(&e)
                    {
                        self.toast = Some((format!("⚠ {e}"), Instant::now()));
                        self.media.error_shown = Some(e);
                    }
                    let rate = self.media.state.rate;
                    self.media.state = s;
                    if self.media.state.rate == 0.0 {
                        self.media.state.rate = rate;
                    }
                }
            }
            MediaMsg::FrameTick => {
                if self.media.frame_pending {
                    return Task::none();
                }
                if let Some((w, h, rgba, seq)) = player::frame(self.media.frame_seq) {
                    self.media.frame_seq = seq;
                    self.media.frame_pending = true;
                    return iced::widget::image::allocate(image::Handle::from_rgba(w, h, rgba)).map(|r| Message::Media(MediaMsg::FrameReady(r.ok())));
                }
            }
            MediaMsg::FrameReady(alloc) => {
                self.media.frame_pending = false;
                // Stopped meanwhile: keep it empty.
                if let Some(a) = alloc.filter(|_| self.media.now.is_some()) {
                    self.media.frame = Some(a.handle().clone());
                    self.media.frame_alloc = Some(a);
                }
            }
            MediaMsg::HideFloat => self.media.float_hidden = true,
            MediaMsg::ShowProfile(pk) => {
                self.menu = None;
                self.overlay = None;
                if self.section != Section::Profile {
                    self.media.back = Some(self.section);
                }
                self.leave_dm();
                self.section = Section::Profile;
                self.want(pk);
                if let Some(url) = self.profiles.get(&pk).and_then(|m| m.banner.clone()) {
                    self.want_image(Fit::Banner, &url);
                }
                if self.media.profile == Some(pk) {
                    return Task::none();
                }
                self.media.profile = Some(pk);
                self.media.profile_notes.clear();
                // nostr-sdk hands every event out once per run: notes a feed
                // or thread already got never reach the profile's REQ.
                let known: Vec<Event> = self.notes.values().filter(|e| e.pubkey == pk).cloned().collect();
                for e in &known {
                    self.add_profile_note(e);
                }
                let mut tasks = Vec::new();
                if let Some(old) = self.media.profile_sub.take() {
                    tasks.push(Task::future(net::unwatch_general(old)).discard());
                }
                let filters = vec![
                    Filter::new().author(pk).kinds([Kind::TextNote, Kind::Repost, Kind::LongFormTextNote, Kind::Custom(21), Kind::Custom(22)]).limit(60),
                    Filter::new().author(pk).kind(Kind::Custom(discover::STATUS)).limit(2),
                ];
                let sub = SubscriptionId::generate();
                self.media.profile_sub = Some(sub.clone());
                tasks.push(Task::perform(net::watch_general_as(sub, filters, self.feed_relays()), |r| Message::Media(MediaMsg::Watched(SubKind::Profile, r.ok()))));
                return Task::batch(tasks);
            }
            MediaMsg::Back => {
                if self.section == Section::Reader
                    && let Some(prev) = self.media.read_stack.pop()
                {
                    self.media.reading = None;
                    let task = self.update_media(MediaMsg::Read(prev));
                    // Read() pushed nothing (no current): keep the stack as it is.
                    return task;
                }
                let target = if self.section == Section::Reader { self.media.reader_back.take() } else { self.media.back.take() };
                self.section = match target.unwrap_or(Section::Home) {
                    Section::Reader if self.media.reading.is_some() && self.section != Section::Reader => Section::Reader,
                    Section::Profile if self.media.profile.is_some() && self.section != Section::Profile => Section::Profile,
                    Section::Reader | Section::Profile => Section::Home,
                    s => s,
                };
            }
            MediaMsg::Read(id) => {
                if !matches!(self.section, Section::Reader) {
                    self.media.reader_back = Some(self.section);
                    self.media.read_stack.clear();
                } else if let Some(cur) = self.media.reading.filter(|c| *c != id) {
                    self.media.read_stack.push(cur);
                }
                self.leave_dm();
                self.section = Section::Reader;
                self.media.reading = Some(id);
                self.media.reader_select = false;
                self.media.reader_y = 0.0;
                self.media.comments.clear();
                let Some(note) = self.notes.get(&id).cloned().or_else(|| self.chats.values().flatten().find(|e| e.id == id).cloned()) else { return Task::none() };
                // A saved note that points to an article: straight to the article (as the phone app does).
                if note.kind != Kind::LongFormTextNote
                    && let Some(coord) = linked_article(&note.content)
                {
                    if let Some(found) = self.notes.values().find(|e| e.kind == coord.kind && e.pubkey == coord.public_key && e.tags.identifier().as_deref() == Some(coord.identifier.as_str())) {
                        let found = found.id;
                        return self.update_media(MediaMsg::Read(found));
                    }
                    let filters = vec![Filter::new().kind(coord.kind).author(coord.public_key).identifier(coord.identifier.clone()).limit(1)];
                    let mut relays = self.feed_relays();
                    relays.extend(coord.relays.iter().map(|r| r.to_string()).filter(|r| !relays.contains(r)).collect::<Vec<_>>());
                    return Task::perform(net::fetch_general(filters, relays), move |e| Message::Media(MediaMsg::ArticleLoaded(id, e)));
                }
                self.reader_text = iced::widget::text_editor::Content::with_text(&self.plain_text(&note.content));
                // Articles: Markdown parsed once.
                // The title shows above the text: a first "# Title" line would repeat it.
                let body = match feed::article_title(&note) {
                    Some(t) => note.content.trim_start().strip_prefix(&format!("# {t}")).map(str::to_string).unwrap_or(note.content.clone()),
                    None => note.content.clone(),
                };
                self.reader_md = (note.kind == Kind::LongFormTextNote).then(|| iced::widget::markdown::Content::parse(&body));
                self.want_pictures(&note.content);
                if let Some(u) = feed::article_image(&note) {
                    self.want_image(Fit::Inline, &u);
                }
                // Replies and comments, live.
                let mut tasks = Vec::new();
                if let Some(old) = self.media.comments_sub.take() {
                    tasks.push(Task::future(net::unwatch_general(old)).discard());
                }
                let e = SingleLetterTag::from_char('e').expect("e");
                let big_e = SingleLetterTag::from_char('E').expect("E");
                let mut filters = vec![
                    Filter::new().kinds([Kind::TextNote, Kind::Custom(1111)]).custom_tag(e, id.to_hex()).limit(200),
                    Filter::new().kind(Kind::Custom(1111)).custom_tag(big_e, id.to_hex()).limit(200),
                ];
                if let Some(addr) = coordinate_of(&note) {
                    let a = SingleLetterTag::from_char('a').expect("a");
                    let big_a = SingleLetterTag::from_char('A').expect("A");
                    filters.push(Filter::new().kinds([Kind::TextNote, Kind::Custom(1111)]).custom_tag(a, addr.clone()).limit(200));
                    filters.push(Filter::new().kind(Kind::Custom(1111)).custom_tag(big_a, addr).limit(200));
                }
                let sub = SubscriptionId::generate();
                self.media.comments_sub = Some(sub.clone());
                tasks.push(Task::perform(net::watch_general_as(sub, filters, self.feed_relays()), |r| Message::Media(MediaMsg::Watched(SubKind::Comments, r.ok()))));
                // Back to where reading stopped (the reading bookmark).
                if let Some(at) = self.read_mark(&note) {
                    self.toast = Some((tr("🔖 Back where you stopped reading", "🔖 Weiter, wo du aufgehört hast").into(), Instant::now()));
                    // A moment later: the reading view must be on screen (and laid out) first.
                    tasks.push(Task::perform(tokio::time::sleep(std::time::Duration::from_millis(200)), move |_| Message::Media(MediaMsg::JumpMark(at))));
                }
                return Task::batch(tasks);
            }
            MediaMsg::ArticleLoaded(from, events) => {
                match events.into_iter().max_by_key(|e| e.created_at) {
                    Some(article) => {
                        let id = article.id;
                        self.want(article.pubkey);
                        self.notes.insert(id, article);
                        // Straight to the article: the linking note is not a step back
                        // (it would only lead here again).
                        let _ = from;
                        self.media.reading = None;
                        return self.update_media(MediaMsg::Read(id));
                    }
                    None => {
                        self.toast = Some((tr("The linked article was not found; showing the note.", "Der verlinkte Artikel wurde nicht gefunden; zeige die Notiz.").into(), Instant::now()));
                        if let Some(note) = self.notes.get(&from).cloned() {
                            self.reader_text = iced::widget::text_editor::Content::with_text(&self.plain_text(&note.content));
                            self.reader_md = None;
                        }
                    }
                }
            }
            MediaMsg::ReaderScrolled(y) => self.media.reader_y = y,
            MediaMsg::JumpMark(at) => return iced::widget::operation::snap_to("reader_scroll", iced::widget::scrollable::RelativeOffset { x: 0.0, y: at }),
            MediaMsg::SetMark => {
                if let Some(key) = self.media.reading.and_then(|id| self.notes.get(&id)).map(mark_key) {
                    let at = self.media.reader_y;
                    self.marks_mut().insert(key, at);
                    store::save_readmarks(self.media.marks.as_ref().expect("loaded"));
                    self.toast = Some((tr("🔖 Reading bookmark set", "🔖 Lesezeichen gesetzt").into(), Instant::now()));
                }
            }
            MediaMsg::RemoveMark => {
                if let Some(key) = self.media.reading.and_then(|id| self.notes.get(&id)).map(mark_key) {
                    self.marks_mut().remove(&key);
                    store::save_readmarks(self.media.marks.as_ref().expect("loaded"));
                }
            }
            MediaMsg::ReaderSelect(on) => self.media.reader_select = on,
            MediaMsg::SeekDrag(v) => self.media.seeking = Some(v),
            MediaMsg::SeekCommit => {
                if let Some(v) = self.media.seeking.take() {
                    player::seek_to(v as f64);
                    self.media.state.position = v as f64;
                }
            }
            MediaMsg::CycleRate => {
                let cur = self.media.state.rate;
                let i = RATES.iter().position(|r| (r - cur).abs() < 0.01).unwrap_or(0);
                let next = RATES[(i + 1) % RATES.len()];
                player::set_rate(next);
                self.media.state.rate = next;
            }
            MediaMsg::DragStart => {
                let at = crate::cursor::last();
                let (x, y) = self.float_xy();
                self.media.drag = Some((at.x - x, at.y - y));
            }
            MediaMsg::DragMove(p) => {
                if let Some((gx, gy)) = self.media.drag {
                    let (w, h) = (self.layout_width(), self.layout_height());
                    self.media.float_pos = Some(((p.x - gx).clamp(0.0, (w - FLOAT_W).max(0.0)), (p.y - gy).clamp(0.0, (h - FLOAT_H).max(0.0))));
                } else if self.media.chat_resizing {
                    // The chat ends 18 px before the window edge; keep the video usable.
                    // Rail, sidebar and at least ~300 px of video stay on the left.
                    let w = self.layout_width() - p.x - 18.0;
                    self.settings.live_chat_width = w.clamp(260.0, (self.layout_width() - 700.0).max(260.0));
                } else if self.media.thread_resizing {
                    self.settings.thread_width = (self.layout_width() - p.x).clamp(THREAD_MIN, self.thread_max());
                }
            }
            MediaMsg::DragEnd => {
                if self.media.chat_resizing || self.media.thread_resizing {
                    store::save_settings(&self.settings);
                }
                self.media.drag = None;
                self.media.chat_resizing = false;
                self.media.thread_resizing = false;
            }
            MediaMsg::ChatResizeStart => self.media.chat_resizing = true,
            MediaMsg::ThreadResizeStart => self.media.thread_resizing = true,
            MediaMsg::ShowFloat => self.media.float_hidden = false,
            MediaMsg::ToggleFullscreen => {
                // Only pictures go fullscreen (audio has none). The stream
                // page counts: its first frame is on the way.
                if self.media.frame.is_none() && !self.on_stream_page() {
                    return Task::none();
                }
                self.media.fullscreen = !self.media.fullscreen;
                if let Some(w) = self.window {
                    let mode = if self.media.fullscreen { iced::window::Mode::Fullscreen } else { iced::window::Mode::Windowed };
                    return iced::window::set_mode(w, mode);
                }
            }
            MediaMsg::ToggleChat => self.media.chat_hidden = !self.media.chat_hidden,
            MediaMsg::Reader(edit) => {
                let r = &mut self.settings.reader;
                match edit {
                    ReaderEdit::Mode(m) => r.mode = m.to_string(),
                    ReaderEdit::Size(d) => {
                        let i = store::READER_SIZES.iter().position(|s| (s - r.size).abs() < 0.01).unwrap_or(1) as i32;
                        r.size = store::READER_SIZES[(i + d).clamp(0, store::READER_SIZES.len() as i32 - 1) as usize];
                    }
                    ReaderEdit::Serif(on) => r.serif = on,
                    ReaderEdit::Wide(on) => r.wide = on,
                }
                store::save_settings(&self.settings);
            }
            MediaMsg::SetPresence(p) => {
                self.menu = None;
                self.settings.presence = Some(p);
                self.remember_account_status();
                store::save_settings(&self.settings);
                return self.publish_status();
            }
            MediaMsg::StatusInput(s) => self.media.status_input = s,
            MediaMsg::SaveStatus => {
                self.menu = None;
                self.settings.status_text = self.media.status_input.trim().to_string();
                if self.settings.presence.is_none() {
                    self.settings.presence = Some("online".into());
                }
                self.remember_account_status();
                store::save_settings(&self.settings);
                return self.publish_status();
            }
            MediaMsg::StatusSaved(res) => match res {
                Ok(e) => {
                    if let Some(s) = discover::parse_status(&e) {
                        self.media.statuses.insert(e.pubkey, s);
                    }
                    self.toast = Some((tr("Status set", "Status gesetzt").into(), Instant::now()));
                }
                Err(e) => self.toast = Some((format!("⚠ {e}"), Instant::now())),
            },
            MediaMsg::Statuses(events) => {
                for e in events {
                    self.add_status(&e);
                }
            }
            MediaMsg::External(url) => {
                player::stop();
                self.media.now = None;
                let leave = self.leave_fullscreen();
                // Only web addresses: anything else could be read as an option.
                if !(url.starts_with("https://") || url.starts_with("http://")) {
                    return leave;
                }
                for app in ["mpv", "vlc", "celluloid", "totem"] {
                    if std::process::Command::new(app).arg(&url).spawn().is_ok() {
                        return leave;
                    }
                }
                return Task::batch([leave, self.update(Message::OpenLink(url))]);
            }
            MediaMsg::RefreshPresence => {
                if self.settings.presence.as_deref().is_some_and(|p| p != "offline") {
                    return self.publish_status();
                }
            }
        }
        Task::none()
    }

    /// Leaves the video fullscreen (if in it) and gives the window back.
    /// Call it whenever the track behind the picture goes away.
    fn leave_fullscreen(&mut self) -> Task<Message> {
        if !self.media.fullscreen {
            return Task::none();
        }
        self.media.fullscreen = false;
        if let Some(w) = self.window {
            return iced::window::set_mode(w, iced::window::Mode::Windowed);
        }
        Task::none()
    }

    /// My status (NIP-38, kind 30315 "general"): the text, plus our
    /// "presence" tag. Expires after two hours; the app refreshes it hourly.
    pub fn publish_status(&mut self) -> Task<Message> {
        if !self.can_sign() {
            return Task::none();
        }
        let presence = self.settings.presence.clone().unwrap_or_else(|| "online".into());
        let mut builder = EventBuilder::new(Kind::Custom(discover::STATUS), self.settings.status_text.clone())
            .tag(Tag::identifier("general"))
            .tag(Tag::custom("presence", [presence.clone()]));
        if presence != "offline" {
            builder = builder.tag(Tag::expiration(Timestamp::from(Timestamp::now().as_secs() + 7200)));
        }
        Task::perform(net::publish_general(builder), |r| Message::Media(MediaMsg::StatusSaved(r)))
    }

    /// Statuses of the people I follow, live.
    pub fn watch_statuses(&mut self) -> Task<Message> {
        let mut authors: Vec<PublicKey> = self.contacts.as_ref().map(crate::groups::parse_people).unwrap_or_default().into_iter().take(400).collect();
        authors.extend(self.me());
        if authors.is_empty() || self.media.status_sub.is_some() {
            return Task::none();
        }
        let sub = SubscriptionId::generate();
        self.media.status_sub = Some(sub.clone());
        let filters = vec![Filter::new().kind(Kind::Custom(discover::STATUS)).authors(authors).identifier("general").limit(500)];
        Task::perform(net::watch_general_as(sub, filters, self.feed_relays()), |r| Message::Media(MediaMsg::Watched(SubKind::Status, r.ok())))
    }

    /// Statuses of a group's members (once, when it opens).
    pub fn fetch_statuses(&self, people: Vec<PublicKey>) -> Task<Message> {
        let people: Vec<PublicKey> = people.into_iter().filter(|p| !self.media.statuses.contains_key(p)).take(300).collect();
        if people.is_empty() {
            return Task::none();
        }
        let filters = vec![Filter::new().kind(Kind::Custom(discover::STATUS)).authors(people).identifier("general").limit(300)];
        Task::perform(net::fetch_general(filters, self.feed_relays()), |e| Message::Media(MediaMsg::Statuses(e)))
    }

    fn add_status(&mut self, e: &Event) {
        if let Some(s) = discover::parse_status(e)
            && self.media.statuses.get(&e.pubkey).is_none_or(|old| old.at <= s.at)
        {
            self.media.statuses.insert(e.pubkey, s);
        }
    }

    /// Someone's presence: "online", "away", "dnd", "offline", or None (unknown).
    pub fn presence(&self, p: &PublicKey) -> Option<&str> {
        if Some(*p) == self.me() {
            return self.settings.presence.as_deref();
        }
        self.media.statuses.get(p).and_then(|s| s.presence.as_deref())
    }

    fn add_live_chat(&mut self, e: Event) {
        if !self.media.chat_seen.insert(e.id) {
            return;
        }
        let Some(addr) = e.tags.iter().map(|t| t.as_slice()).find(|t| t.len() >= 2 && t[0] == "a").map(|t| t[1].clone()) else { return };
        self.want(e.pubkey);
        let list = self.media.chat.entry(addr).or_default();
        let at = list.partition_point(|x| x.created_at <= e.created_at);
        list.insert(at, e);
    }

    /// Events of the media subscriptions; true when one was taken.
    pub fn on_media_event(&mut self, sub: &SubscriptionId, event: &Event) -> bool {
        let m = &self.media;
        if m.live_sub.as_ref() == Some(sub) {
            if let Some(l) = discover::parse_live(event)
                && self.media.lives.get(&l.addr).is_none_or(|o| o.updated <= l.updated)
            {
                if let Some(img) = &l.image {
                    self.want_image(Fit::Thumb, img);
                }
                self.want(l.host);
                self.media.lives.insert(l.addr.clone(), l);
            }
            return true;
        }
        if m.chat_sub.as_ref() == Some(sub) {
            self.add_live_chat(event.clone());
            return true;
        }
        if let Some(tab) = m.audio_subs.iter().find(|(_, id)| *id == sub).map(|(t, _)| *t) {
            if let Some(ep) = discover::parse_episode(event) {
                let list = self.media.episodes.entry(tab).or_default();
                if !list.iter().any(|x| x.id == ep.id || (x.audio == ep.audio)) {
                    if let Some(img) = &ep.image {
                        self.want_image(Fit::Square, img);
                    }
                    self.want(ep.author);
                    let list = self.media.episodes.entry(tab).or_default();
                    let at = list.partition_point(|x| x.published > ep.published);
                    list.insert(at, ep);
                }
            }
            return true;
        }
        if m.profile_sub.as_ref() == Some(sub) {
            if event.kind == Kind::Custom(discover::STATUS) {
                self.add_status(event);
                return true;
            }
            self.add_profile_note(event);
            return true;
        }
        if m.comments_sub.as_ref() == Some(sub) {
            if !self.media.comments.contains(&event.id) && Some(event.id) != self.media.reading {
                self.want(event.pubkey);
                self.want_pictures(&event.content);
                self.notes.entry(event.id).or_insert(event.clone());
                let at = event.created_at;
                let notes = &self.notes;
                let pos = self.media.comments.partition_point(|x| notes.get(x).is_some_and(|n| n.created_at <= at));
                self.media.comments.insert(pos, event.id);
            }
            return true;
        }
        if m.status_sub.as_ref() == Some(sub) {
            self.add_status(event);
            return true;
        }
        false
    }

    fn marks_mut(&mut self) -> &mut HashMap<String, f32> {
        self.media.marks.get_or_insert_with(store::load_readmarks)
    }

    fn read_mark(&mut self, note: &Event) -> Option<f32> {
        let key = mark_key(note);
        self.marks_mut().get(&key).copied()
    }

    /// Takes the logged-in account's own presence and status text. Settings
    /// from before statuses were kept per account belong to the first
    /// account that logs in.
    pub fn load_account_status(&mut self) {
        let Some(me) = self.me().map(|p| p.to_hex()) else { return };
        match self.settings.account_status.get(&me) {
            Some(s) => {
                self.settings.presence = s.presence.clone();
                self.settings.status_text = s.text.clone();
            }
            None if self.settings.account_status.is_empty() && (self.settings.presence.is_some() || !self.settings.status_text.is_empty()) => {
                self.remember_account_status();
                store::save_settings(&self.settings);
            }
            None => {
                self.settings.presence = None;
                self.settings.status_text.clear();
            }
        }
    }

    /// Stores the current presence and status text for the logged-in account.
    pub fn remember_account_status(&mut self) {
        let Some(me) = self.me().map(|p| p.to_hex()) else { return };
        let status = store::AccountStatus { presence: self.settings.presence.clone(), text: self.settings.status_text.clone() };
        self.settings.account_status.insert(me, status);
    }

    /// How wide the thread panel may get: the feed keeps ~380 px.
    pub fn thread_max(&self) -> f32 {
        let side = if self.layout_width() < 1150.0 { 0.0 } else { 260.0 };
        (self.layout_width() - 72.0 - side - 380.0).max(THREAD_MIN)
    }

    /// The thread panel's width now (also after the window got smaller).
    pub fn thread_width(&self) -> f32 {
        self.settings.thread_width.clamp(THREAD_MIN, self.thread_max())
    }

    /// Where the floating player sits now (top-left corner).
    pub fn float_xy(&self) -> (f32, f32) {
        let (w, h) = (self.layout_width(), self.layout_height());
        let (x, y) = self.media.float_pos.unwrap_or((w - FLOAT_W - 20.0, h - FLOAT_H - 20.0));
        // Kept inside the window, also after it got smaller.
        (x.clamp(0.0, (w - FLOAT_W).max(0.0)), y.clamp(0.0, (h - FLOAT_H).max(0.0)))
    }

    /// Does anything on screen show the video right now?
    pub fn video_visible(&self) -> bool {
        self.media.now.is_some() && self.media.state.playing && (self.on_stream_page() || !self.media.float_hidden)
    }

    fn on_stream_page(&self) -> bool {
        self.section == Section::Live && self.media.stream.is_some() && self.media.now.as_ref().and_then(|t| t.live.as_ref()) == self.media.stream.as_ref()
    }

    /* -------------------------------------------------------------- */
    /* Views                                                           */
    /* -------------------------------------------------------------- */

    pub fn view_live(&self) -> Element<'_, Message> {
        if let Some(addr) = &self.media.stream
            && let Some(live) = self.media.lives.get(addr)
        {
            return self.view_stream(live);
        }
        let head = page_header("🔴", tr("Live", "Live"), text(tr("NIP-53 streams on zap.stream and others", "NIP-53-Streams von zap.stream und anderen")).size(12).color(style::muted()).into());
        let mut lives: Vec<&Live> = self.media.lives.values().filter(|l| l.is_live()).collect();
        lives.sort_by_key(|l| std::cmp::Reverse(l.viewers.unwrap_or(0)));
        let mut planned: Vec<&Live> = self.media.lives.values().filter(|l| l.is_planned()).collect();
        planned.sort_by_key(|l| l.starts.unwrap_or(0));
        // As many cards side by side as fit (at least 260 px each), stretched
        // so the row ends at the right edge. Rail 72 + sidebar 260 + padding.
        let room = (self.layout_width() - 72.0 - 260.0 - 48.0 - 12.0).max(260.0);
        let cols = ((room + 14.0) / (260.0 + 14.0)).floor().max(1.0);
        let card_w = ((room - 14.0 * (cols - 1.0)) / cols).floor().min(420.0);
        let mut col = Column::new().spacing(14).padding([20, 24]);
        if lives.is_empty() {
            col = col.push(text(if self.media.live_sub.is_some() { tr("Nobody is live right now (or the relays are still answering).", "Gerade ist niemand live (oder die Relays antworten noch).") } else { "…" }).color(style::muted()));
        } else {
            col = col.push(Row::with_children(lives.into_iter().take(60).map(|l| self.live_card(l, card_w))).spacing(14).wrap().vertical_spacing(14));
        }
        if !planned.is_empty() {
            col = col.push(crate::section(tr("PLANNED", "GEPLANT")));
            col = col.push(Row::with_children(planned.into_iter().take(20).map(|l| self.live_card(l, card_w))).spacing(14).wrap().vertical_spacing(14));
        }
        // Cards fill the whole width, centred (as the group cards on Home).
        let body = kinetic::kinetic(vscroll(container(col).center_x(Length::Fill)).height(Length::Fill));
        container(column![head, body]).width(Length::Fill).height(Length::Fill).style(style::main_bg).into()
    }

    fn live_card<'a>(&'a self, l: &'a Live, w: f32) -> Element<'a, Message> {
        let (pw, ph) = (w - 16.0, (w - 16.0) * 9.0 / 16.0);
        let picture: Element<'a, Message> = match l.image.as_deref().and_then(|u| self.picture(Fit::Thumb, u)) {
            Some(h) => image(h.clone()).width(pw).height(ph).content_fit(iced::ContentFit::Cover).border_radius(12.0).into(),
            None => container(text("🔴").size(40)).center_x(pw).center_y(ph).style(style::banner_box(l.addr.as_bytes())).into(),
        };
        let mut badges = row![container(text(if l.is_live() { tr("● LIVE", "● LIVE") } else { tr("PLANNED", "GEPLANT") }).size(11).font(style::MANROPE_BOLD).color(iced::Color::WHITE))
            .padding([2, 8])
            .style(move |_: &Theme| style::chip_solid(if l.is_live() { iced::color!(0xE5243B) } else { iced::color!(0x6B7280) }))]
        .spacing(6);
        if let Some(v) = l.viewers.filter(|_| l.is_live()) {
            badges = badges.push(container(text(format!("👁 {v}")).size(11).color(iced::Color::WHITE)).padding([2, 8]).style(|_: &Theme| style::chip_solid(iced::Color { a: 0.6, ..iced::Color::BLACK })));
        }
        let top = iced::widget::stack![picture, container(badges).padding(8)];
        let info = row![
            self.avatar(&l.host, 32),
            column![clip1(text(l.title.clone()).size(14).font(style::MANROPE_BOLD).wrapping(text::Wrapping::None)), clip1(text(self.name(&l.host)).size(12).color(style::muted()).wrapping(text::Wrapping::None))]
                .width(Length::Fill),
        ]
        .spacing(8)
        .align_y(Alignment::Center);
        mouse_area(button(column![top, info].spacing(8)).width(w).padding(8).style(style::tile(false)).on_press(Message::Media(MediaMsg::OpenStream(l.addr.clone()))))
            .on_right_press(Message::Context(Menu::User(l.host)))
            .into()
    }

    fn view_stream<'a>(&'a self, l: &'a Live) -> Element<'a, Message> {
        let back: Element<'a, Message> = button(text(tr("← All streams", "← Alle Streams")).size(13)).padding([6, 12]).style(style::ghost).on_press(Message::Media(MediaMsg::ShowLive)).into();
        let head = page_header("🔴", &l.title, back);
        let playing_this = self.on_stream_page();
        let video: Element<'a, Message> = match (&self.media.frame, playing_this) {
            (Some(h), true) => mouse_area(image(h.clone()).width(Length::Fill).height(Length::Fill).content_fit(iced::ContentFit::Contain))
                .on_double_click(Message::Media(MediaMsg::ToggleFullscreen))
                .into(),
            _ => {
                let msg = if l.stream.is_none() && l.recording.is_none() {
                    tr("This stream has no video link.", "Dieser Stream hat keinen Video-Link.")
                } else if !player::AVAILABLE {
                    tr("No player in this build: opened in the system player.", "Kein Player in dieser Version: im System-Player geöffnet.")
                } else if self.media.state.error.is_some() {
                    tr("The stream does not play.", "Der Stream spielt nicht.")
                } else {
                    tr("Loading the stream …", "Stream lädt …")
                };
                let mut c = column![text(msg).color(iced::Color::WHITE)].spacing(12).align_x(Alignment::Center);
                if let Some(url) = l.stream.clone().or(l.recording.clone()).filter(|_| self.media.state.error.is_some() || !player::AVAILABLE) {
                    c = c.push(button(text(tr("Open in the system player", "Im System-Player öffnen")).size(13)).padding([8, 14]).style(style::ghost_box).on_press(Message::Media(MediaMsg::External(url))));
                }
                container(c).center(Length::Fill).into()
            }
        };
        let screen = container(video).width(Length::Fill).height(Length::FillPortion(3)).style(|_: &Theme| container::Style {
            background: Some(iced::Color::BLACK.into()),
            border: iced::Border { radius: 12.0.into(), ..Default::default() },
            ..Default::default()
        });
        let chat_toggle = crate::ui::tip_below(
            button(row![icon(Icon::Chat, 16.0, style::muted()), text(if self.media.chat_hidden { tr("Show chat", "Chat zeigen") } else { tr("Hide chat", "Chat ausblenden") }).size(12)].spacing(6).align_y(Alignment::Center))
                .padding([6, 10])
                .style(style::ghost_box)
                .on_press(Message::Media(MediaMsg::ToggleChat))
                .into(),
            tr("Live chat on/off", "Live-Chat an/aus").to_string(),
        );
        let controls = row![
            if playing_this { self.player_controls(false) } else {
                button(container(icon(Icon::Play, 24.0, style::look().on_accent)).center(44)).padding(0).style(style::play_button).on_press(Message::Media(MediaMsg::OpenStream(l.addr.clone()))).into()
            },
            space().width(Length::Fill),
            text(if self.media.state.buffering { tr("buffering …", "puffert …") } else { "" }).size(12).color(style::muted()),
            text(l.viewers.map(|v| format!("👁 {v}")).unwrap_or_default()).size(13).color(style::muted()),
            chat_toggle,
        ]
        .spacing(10)
        .align_y(Alignment::Center);
        let host = row![
            mouse_area(self.avatar(&l.host, 40)).on_press(Message::Media(MediaMsg::ShowProfile(l.host))).interaction(iced::mouse::Interaction::Pointer),
            column![text(l.title.clone()).size(17).font(style::MANROPE_BOLD), text(self.name(&l.host)).size(13).color(style::lilac())].width(Length::Fill),
        ]
        .spacing(12)
        .align_y(Alignment::Center);
        let mut left = column![screen, controls, host].spacing(10).width(Length::FillPortion(3));
        if !l.summary.is_empty() {
            left = left.push(text(excerpt(&l.summary, 400)).size(13).color(style::soft()));
        }
        // Live chat.
        let mut chat = Column::new().spacing(6).padding([10, 12]);
        let lines = self.media.chat.get(&l.addr).map(Vec::as_slice).unwrap_or(&[]);
        if lines.is_empty() {
            chat = chat.push(text(tr("No chat yet.", "Noch kein Chat.")).size(13).color(style::muted()));
        }
        for e in lines.iter().rev().take(200).rev().filter(|e| !self.muted.contains(&e.pubkey)) {
            let name = mouse_area(text(self.name(&e.pubkey)).size(13).font(style::MANROPE_BOLD).color(style::person_color(&e.pubkey.to_bytes())))
                .on_press(Message::Media(MediaMsg::ShowProfile(e.pubkey)))
                .on_right_press(Message::Context(Menu::User(e.pubkey)))
                .interaction(iced::mouse::Interaction::Pointer);
            // Emoji, custom emoji and GIFs show as pictures.
            let body = self.body_with_pictures(&e.content, &crate::media::emoji_tags(e));
            chat = chat.push(row![self.avatar(&e.pubkey, 22), column![name, body].spacing(1).width(Length::Fill)].spacing(8));
        }
        fn chat_action(a: iced::widget::text_editor::Action) -> Message {
            Message::Media(MediaMsg::ChatInput(a))
        }
        let input = crate::draft::editor(
            &self.media.chat_input,
            "live_chat",
            if self.can_sign() { tr("Say something", "Schreib etwas") } else { tr("Read-only", "Nur lesen") },
            (self.can_sign() && !self.media.chat_sending).then_some(chat_action as fn(_) -> _),
            Message::Media(MediaMsg::SendChat),
            10,
        );
        let picker_open = matches!(self.picker, Some(crate::Picker::Live));
        let picker: Element<'a, Message> = if picker_open { container(self.view_picker(&crate::Picker::Live)).padding([0, 8]).into() } else { container(Column::new()).into() };
        let emoji = button(text("😊").size(16))
            .padding([6, 8])
            .style(style::row(picker_open))
            .on_press_maybe(self.can_sign().then(|| if picker_open { Message::ClosePicker } else { Message::OpenPicker(crate::Picker::Live) }));
        let chat_panel = container(column![
            container(text(tr("LIVE CHAT", "LIVE-CHAT")).size(12).font(style::MANROPE_BOLD).color(style::muted())).padding([12, 12]),
            kinetic::kinetic(vscroll(chat).anchor_bottom().height(Length::Fill)),
            picker,
            container(row![emoji, self.attach_button(), input, crate::draft::enter_switch(Message::ToggleEnter)].spacing(2).align_y(Alignment::Center)).padding(10),
        ])
        .width(Length::Fixed(if self.settings.live_chat_width < 200.0 { 380.0 } else { self.settings.live_chat_width.min((self.layout_width() - 700.0).max(260.0)) }))
        .height(Length::Fill)
        .style(style::soft_box);
        // The bar between video and chat: drag it to make the chat wider.
        let splitter = splitter(self.media.chat_resizing, Message::Media(MediaMsg::ChatResizeStart));
        let left = left.width(Length::Fill);
        let body = if self.media.chat_hidden { row![left] } else { row![left, splitter, chat_panel] }.padding([14, 18]).height(Length::Fill);
        container(column![head, body]).width(Length::Fill).height(Length::Fill).style(style::main_bg).into()
    }

    pub fn view_music(&self) -> Element<'_, Message> {
        let head = page_header("🎵", tr("Music & podcasts", "Musik & Podcasts"), text(tr("keeps playing in the background", "spielt im Hintergrund weiter")).size(12).color(style::muted()).into());
        let tab = |label: &'static str, t: AudioTab| -> Element<'_, Message> {
            button(container(text(label).size(14).font(style::MANROPE_BOLD)).center_x(Length::Fill))
                .width(Length::Fill)
                .padding([8, 8])
                .style(style::tab(self.media.audio_tab == t))
                .on_press(Message::Media(MediaMsg::ShowMusic(t)))
                .into()
        };
        let tabs = container(row![tab(tr("🎵 Music", "🎵 Musik"), AudioTab::Music), tab(tr("🎙 Podcasts", "🎙 Podcasts"), AudioTab::Podcasts)].spacing(4)).padding(4).max_width(420).style(style::segment);
        let mut col = Column::new().spacing(4).padding([16, 24]).push(tabs).push(space().height(8));
        let list = self.media.episodes.get(&self.media.audio_tab).map(Vec::as_slice).unwrap_or(&[]);
        if list.is_empty() {
            col = col.push(text(tr("Loading …", "Lädt …")).color(style::muted()));
        }
        // A daily show would fill the list: the newest four per author.
        let mut per: HashMap<PublicKey, usize> = HashMap::new();
        for ep in list.iter().filter(|e| {
            let n = per.entry(e.author).or_default();
            *n += 1;
            *n <= 4
        }).take(120)
        {
            col = col.push(self.episode_row(ep));
        }
        let mut page = column![head, kinetic::kinetic(vscroll(col).height(Length::Fill))];
        // Now playing: big controls with the time bar and the speed.
        if let Some(t) = self.media.now.as_ref().filter(|t| t.live.is_none()) {
            let art: Element<'_, Message> = match t.artwork.as_deref().and_then(|u| self.picture(Fit::Square, u)) {
                Some(h) => rounded(h, 56.0, 8.0),
                None => container(text("🎵").size(24)).center(56).style(style::soft_box).into(),
            };
            page = page.push(
                container(
                    row![
                        art,
                        column![
                            clip1(text(t.title.clone()).size(15).font(style::MANROPE_BOLD).wrapping(text::Wrapping::None)),
                            clip1(text(t.artist.clone().unwrap_or_default()).size(12).color(style::muted()).wrapping(text::Wrapping::None)),
                        ]
                        .width(Length::FillPortion(1)),
                        container(self.player_controls(false)).width(Length::FillPortion(2)),
                    ]
                    .spacing(14)
                    .align_y(Alignment::Center),
                )
                .padding([12, 20])
                .style(style::header_bg),
            );
        }
        container(page).width(Length::Fill).height(Length::Fill).style(style::main_bg).into()
    }

    fn episode_row<'a>(&'a self, ep: &'a Episode) -> Element<'a, Message> {
        let current = self.media.now.as_ref().is_some_and(|t| t.url == ep.audio);
        let art: Element<'a, Message> = match ep.image.as_deref().and_then(|u| self.picture(Fit::Square, u)) {
            Some(h) => rounded(h, 52.0, 8.0),
            None => container(text("🎵").size(22)).center(52).style(style::soft_box).into(),
        };
        let who = ep.artist.clone().unwrap_or_else(|| self.name(&ep.author));
        let mut meta = who.clone();
        if let Some(d) = ep.duration {
            meta = format!("{meta} · {}", discover::clock(d as f64));
        }
        meta = format!("{meta} · {}", crate::ui::short_day(ep.published));
        let msg = if current {
            Message::Media(MediaMsg::Toggle)
        } else {
            Message::Media(MediaMsg::Play(Track { url: ep.audio.clone(), title: ep.title.clone(), artist: Some(who), artwork: ep.image.clone(), live: None }))
        };
        let r = row![
            art,
            column![
                clip1(text(ep.title.clone()).size(15).font(style::MANROPE_BOLD).color(if current { style::lilac() } else { style::text_c() }).wrapping(text::Wrapping::None)),
                clip1(text(meta).size(12).color(style::muted()).wrapping(text::Wrapping::None)),
                clip1(text(excerpt(&ep.description, 140)).size(12).color(style::soft()).wrapping(text::Wrapping::None)),
            ]
            .spacing(2)
            .width(Length::Fill),
            container(icon(if current && self.media.state.playing { Icon::Pause } else { Icon::Play }, 18.0, if current { style::look().on_accent } else { style::text_c() }))
                .center(40)
                .style(move |t: &Theme| if current { style::chip_solid(style::look().accent) } else { style::soft_box(t) }),
        ]
        .spacing(12)
        .align_y(Alignment::Center);
        mouse_area(button(r).width(Length::Fill).padding([8, 10]).style(style::row(current)).on_press(msg)).on_right_press(Message::Context(Menu::User(ep.author))).into()
    }

    /// Player buttons: ⏪ ⏯ ⏩ ⏹, the time slider and the speed (not for live).
    pub fn player_controls(&self, compact: bool) -> Element<'_, Message> {
        let Some(t) = &self.media.now else { return space().into() };
        let s = &self.media.state;
        let live = t.live.is_some();
        let fg = style::text_c();
        let small = |i: Icon, m: Message, tip: &'static str| -> Element<'_, Message> {
            crate::ui::tip_below(button(container(icon(i, if compact { 16.0 } else { 20.0 }, fg)).center(if compact { 26 } else { 34 })).padding(0).style(style::icon_button).on_press(m).into(), tip.to_string())
        };
        let big = button(container(icon(if s.playing { Icon::Pause } else { Icon::Play }, if compact { 18.0 } else { 24.0 }, style::look().on_accent)).center(if compact { 32 } else { 44 }))
            .padding(0)
            .style(style::play_button)
            .on_press(Message::Media(MediaMsg::Toggle));
        let mut buttons = row![].spacing(if compact { 2 } else { 8 }).align_y(Alignment::Center);
        if !live {
            buttons = buttons.push(small(Icon::Back, Message::Media(MediaMsg::SeekBy(-15.0)), tr("15 s back", "15 s zurück")));
        }
        buttons = buttons.push(big);
        if !live {
            buttons = buttons.push(small(Icon::Forward, Message::Media(MediaMsg::SeekBy(30.0)), tr("30 s on", "30 s vor")));
        }
        buttons = buttons.push(small(Icon::Stop, Message::Media(MediaMsg::Stop), tr("Stop", "Stopp")));
        if !live {
            buttons = buttons.push(
                crate::ui::tip_below(
                    button(text(format!("{}×", trim_rate(s.rate))).size(if compact { 11 } else { 13 }).font(style::MANROPE_BOLD))
                        .padding([3, 7])
                        .style(style::ghost_box)
                        .on_press(Message::Media(MediaMsg::CycleRate))
                        .into(),
                    tr("Speed", "Geschwindigkeit").to_string(),
                ),
            );
        }
        if !compact {
            let vol = self.media.volume.unwrap_or(1.0);
            buttons = buttons
                .push(space().width(10))
                .push(button(icon(if vol == 0.0 { Icon::Mute } else { Icon::Volume }, 18.0, style::muted())).padding(4).style(style::icon_button).on_press(Message::Media(MediaMsg::Volume(if vol == 0.0 { 1.0 } else { 0.0 }))))
                .push(slider(0.0..=1.5, vol, |v| Message::Media(MediaMsg::Volume(v))).step(0.05f32).width(110));
        }
        let mut col = Column::new().spacing(4).push(buttons);
        if live {
            return col.into();
        }
        let dur = s.duration.unwrap_or(0.0).max(s.position) as f32;
        let pos = self.media.seeking.unwrap_or(s.position as f32).min(dur.max(0.01));
        let bar = slider(0.0..=dur.max(0.01), pos, |v| Message::Media(MediaMsg::SeekDrag(v))).on_release(Message::Media(MediaMsg::SeekCommit)).step(0.5f32);
        col = col.push(
            row![
                text(discover::clock(pos as f64)).size(10).color(style::muted()),
                bar,
                text(s.duration.map(discover::clock).unwrap_or_else(|| "–:––".into())).size(10).color(style::muted()),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        );
        col.into()
    }

    /// The mini player above my name (and above the call panel).
    pub fn view_mini_player(&self) -> Element<'_, Message> {
        let Some(t) = &self.media.now else { return container(Column::new()).into() };
        let art: Element<'_, Message> = match (&self.media.frame, t.artwork.as_deref().and_then(|u| self.picture(Fit::Square, u))) {
            // The whole picture, letterboxed on dark: a 16:9 video must not
            // be cropped to a square (the floating window does the same).
            (Some(f), _) => container(image(f.clone()).width(Length::Fill).height(Length::Fill).content_fit(iced::ContentFit::Contain))
                .width(40)
                .height(40)
                .style(|_: &Theme| container::Style {
                    background: Some(iced::color!(0x0B0B10).into()),
                    border: iced::Border { radius: 6.0.into(), ..Default::default() },
                    ..Default::default()
                })
                .into(),
            (None, Some(h)) => rounded(h, 40.0, 6.0),
            _ => container(text(if t.live.is_some() { "🔴" } else { "🎵" }).size(18)).center(40).style(style::soft_box).into(),
        };
        let open = match &t.live {
            Some(addr) => Message::Media(MediaMsg::OpenStream(addr.clone())),
            None => Message::Media(MediaMsg::ShowMusic(self.media.audio_tab)),
        };
        let sub = if self.media.state.buffering {
            tr("buffering …", "puffert …").to_string()
        } else if t.live.is_some() {
            format!("● {}", tr("live", "live"))
        } else {
            t.artist.clone().unwrap_or_default()
        };
        let info = mouse_area(
            row![
                art,
                column![
                    clip1(text(t.title.clone()).size(13).font(style::MANROPE_BOLD).wrapping(text::Wrapping::None)),
                    clip1(text(sub).size(11).color(style::muted()).wrapping(text::Wrapping::None)),
                ]
                .width(Length::Fill),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        )
        .on_press(open)
        .interaction(iced::mouse::Interaction::Pointer);
        let mut col = column![info, self.player_controls(true)].spacing(6);
        if self.media.float_hidden && self.media.state.video && !self.on_stream_page() {
            col = col.push(
                button(row![icon(Icon::Expand, 13.0, style::muted()), text(tr("Show video window", "Videofenster zeigen")).size(12)].spacing(6).align_y(Alignment::Center))
                    .width(Length::Fill)
                    .padding([4, 8])
                    .style(style::ghost_box)
                    .on_press(Message::Media(MediaMsg::ShowFloat)),
            );
        }
        container(col).padding([8, 10]).width(Length::Fill).style(style::fill(style::rail())).into()
    }

    /// The floating video window while a stream or video plays elsewhere in
    /// the app: drag it by its top bar, click the picture to go back.
    /// Is the floating video window on screen?
    pub fn float_shown(&self) -> bool {
        self.media.now.is_some() && !self.on_stream_page() && !self.media.float_hidden && self.media.state.video && self.media.frame.is_some()
    }

    pub fn floating_video(&self) -> Option<Element<'_, Message>> {
        let t = self.media.now.as_ref()?;
        if self.on_stream_page() || self.media.float_hidden || self.media.fullscreen || !self.media.state.video {
            return None;
        }
        let frame = self.media.frame.as_ref()?;
        let white = iced::Color::WHITE;
        // Expand button and double click: the video goes fullscreen (F11).
        let open = Message::Media(MediaMsg::ToggleFullscreen);
        let grip = mouse_area(
            container(
                row![
                    icon(Icon::Grip, 14.0, iced::Color { a: 0.6, ..white }),
                    clip1(text(t.title.clone()).size(12).color(white).wrapping(text::Wrapping::None)),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .width(Length::Fill)
            .padding([6, 8]),
        )
        .on_press(Message::Media(MediaMsg::DragStart))
        .interaction(if self.media.drag.is_some() { iced::mouse::Interaction::Grabbing } else { iced::mouse::Interaction::Grab });
        let top = row![
            grip,
            button(icon(Icon::Expand, 14.0, white)).padding(5).style(style::icon_button).on_press(open.clone()),
            button(icon(Icon::Minimize, 14.0, white)).padding(5).style(style::icon_button).on_press(Message::Media(MediaMsg::HideFloat)),
            button(icon(Icon::Close, 14.0, white)).padding(5).style(style::icon_button).on_press(Message::Media(MediaMsg::Stop)),
        ]
        .align_y(Alignment::Center);
        // Drag it anywhere on the picture too; a double click goes to the stream.
        let video = mouse_area(container(image(frame.clone()).width(Length::Fill).height(Length::Fill).content_fit(iced::ContentFit::Contain)).width(Length::Fill).height(FLOAT_VIDEO_H).clip(true))
            .on_press(Message::Media(MediaMsg::DragStart))
            .on_double_click(open.clone())
            .interaction(if self.media.drag.is_some() { iced::mouse::Interaction::Grabbing } else { iced::mouse::Interaction::Grab });
        let win = container(column![top, video, container(self.player_controls(true)).padding([4, 8])])
            .width(FLOAT_W)
            .height(FLOAT_H)
            .padding(1)
            .clip(true)
            .style(|_: &Theme| container::Style {
                background: Some(iced::color!(0x0B0B10).into()),
                text_color: Some(iced::Color::WHITE),
                border: iced::Border { radius: 12.0.into(), width: 1.0, color: iced::Color { a: 0.25, ..iced::Color::WHITE } },
                shadow: iced::Shadow { color: iced::Color { a: 0.55, ..iced::Color::BLACK }, offset: iced::Vector::new(0.0, 8.0), blur_radius: 24.0 },
                ..Default::default()
            });
        let (x, y) = self.float_xy();
        Some(iced::widget::pin(crate::anim::appear(iced::widget::opaque(win), self.anim_float, crate::anim::Kind::Pop)).x(x).y(y).into())
    }

    /// The video fullscreen (F11, double click, the ⤢ of the floating window):
    /// the whole window is the picture, letterboxed on black, controls below.
    pub fn view_fullscreen_video(&self) -> Element<'_, Message> {
        let Some(t) = &self.media.now else { return space().into() };
        let white = iced::Color::WHITE;
        let video: Element<'_, Message> = match self.media.frame.clone() {
            Some(f) => image(f).width(Length::Fill).height(Length::Fill).content_fit(iced::ContentFit::Contain).into(),
            None => {
                let live = t.live.is_some();
                let msg = if self.media.state.error.is_some() {
                    if live { tr("The stream does not play.", "Der Stream spielt nicht.") } else { tr("The video does not play.", "Das Video spielt nicht.") }
                } else if self.media.state.buffering {
                    tr("buffering …", "puffert …")
                } else if live {
                    tr("Loading the stream …", "Stream lädt …")
                } else {
                    tr("Loading the video …", "Video lädt …")
                };
                let mut c = column![text(msg).size(13).color(white)].spacing(12).align_x(Alignment::Center);
                if let Some(url) = Some(t.url.clone()).filter(|_| self.media.state.error.is_some() || !player::AVAILABLE) {
                    c = c.push(button(text(tr("Open in the system player", "Im System-Player öffnen")).size(13)).padding([8, 14]).style(style::ghost_box).on_press(Message::Media(MediaMsg::External(url))));
                }
                container(c).center(Length::Fill).into()
            }
        };
        // Double click on the picture leaves the fullscreen (Esc and F11 too).
        let video = mouse_area(video).on_double_click(Message::Media(MediaMsg::ToggleFullscreen));
        let sub = if t.live.is_some() {
            format!("● {}", tr("live", "live"))
        } else {
            t.artist.clone().unwrap_or_default()
        };
        let exit = crate::ui::tip_below(
            button(container(icon(Icon::Shrink, 16.0, white)).center(30)).padding(0).style(style::icon_button).on_press(Message::Media(MediaMsg::ToggleFullscreen)).into(),
            tr("Exit fullscreen", "Vollbild beenden").to_string(),
        );
        let bar = container(
            row![
                column![
                    clip1(text(t.title.clone()).size(13).color(white).font(style::MANROPE_BOLD).wrapping(text::Wrapping::None)),
                    clip1(text(sub).size(11).color(iced::Color { a: 0.7, ..white }).wrapping(text::Wrapping::None)),
                ]
                .spacing(2)
                .width(Length::FillPortion(3)),
                container(self.player_controls(false)).width(Length::FillPortion(6)),
                exit,
            ]
            .spacing(14)
            .align_y(Alignment::Center),
        )
        .padding([10, 16])
        .width(Length::Fill)
        .style(|_: &Theme| container::Style {
            background: Some(iced::color!(0x0B0B10).into()),
            text_color: Some(iced::Color::WHITE),
            ..Default::default()
        });
        container(column![video, bar])
            .width(Length::Fill)
            .height(Length::Fill)
            .style(|_: &Theme| container::Style {
                background: Some(iced::Color::BLACK.into()),
                text_color: Some(iced::Color::WHITE),
                ..Default::default()
            })
            .into()
    }

    /// Someone's profile as a page: banner, picture, about, buttons, their notes.
    pub fn view_profile(&self) -> Element<'_, Message> {
        let Some(pk) = self.media.profile else { return space().into() };
        let meta = self.profiles.get(&pk);
        let me = self.me() == Some(pk);
        let back: Element<'_, Message> = button(text(tr("← Back", "← Zurück")).size(13)).padding([6, 12]).style(style::ghost).on_press(Message::Media(MediaMsg::Back)).into();
        let name = self.name(&pk);
        let head = page_header("👤", tr("Profile", "Profil"), back);
        let mut col = Column::new().spacing(12).padding([0, 0]);
        let banner: Element<'_, Message> = match meta.and_then(|m| m.banner.as_deref()).and_then(|u| self.picture(Fit::Banner, u)) {
            Some(h) => image(h.clone()).width(Length::Fill).height(180).content_fit(iced::ContentFit::Cover).into(),
            None => container(space()).width(Length::Fill).height(120).style(style::banner_box(&pk.to_bytes())).into(),
        };
        col = col.push(banner);
        let mut names = column![text(name.clone()).size(24).font(style::MANROPE_BOLD)].spacing(2);
        if let Some(n) = meta.and_then(|m| m.nip05.clone()).filter(|n| !n.is_empty()) {
            names = names.push(text(n.trim_start_matches("_@").to_string()).size(13).color(style::lilac()));
        }
        names = names.push(text(crate::short_npub(&pk)).size(12).color(style::muted()));
        if let Some(s) = self.media.statuses.get(&pk) {
            let label = format!("{} {}", presence_dot(s.presence.as_deref()), if s.text.is_empty() { presence_label(s.presence.as_deref()).to_string() } else { s.text.clone() });
            names = names.push(text(label).size(13).color(style::soft()));
        }
        let mut buttons = row![].spacing(6).align_y(Alignment::Center);
        if me {
            buttons = buttons.push(button(text(tr("Edit profile", "Profil bearbeiten")).size(13).font(style::MANROPE_BOLD)).padding([8, 16]).style(style::pill).on_press_maybe((self.can_sign() && self.account_loaded).then_some(Message::EditProfile)));
        } else if self.can_sign() {
            let following = self.follows(&pk);
            buttons = buttons
                .push(button(text(if following { tr("Following ✓", "Folge ich ✓") } else { tr("Follow", "Folgen") }).size(13).font(style::MANROPE_BOLD)).padding([8, 16]).style(if following { style::ghost_box } else { style::pill }).on_press_maybe(self.contacts.is_some().then_some(Message::ToggleFollow(pk))))
                .push(button(text(tr("✉ Message", "✉ Nachricht")).size(13)).padding([8, 14]).style(style::ghost_box).on_press(Message::OpenDm(pk)))
                .push(self.dm_call_button(pk));
        }
        buttons = buttons.push(button(text("⋯").size(14)).padding([8, 12]).style(style::ghost_box).on_press(Message::Context(Menu::User(pk))));
        col = col.push(container(row![self.avatar(&pk, 88), names.width(Length::Fill), buttons].spacing(16).align_y(Alignment::Center)).padding([0, 24]));
        if let Some(about) = meta.and_then(|m| m.about.clone()).filter(|a| !a.trim().is_empty()) {
            col = col.push(container(self.rich_body(&about, &[])).padding([0, 24]));
        }
        let mut info = row![].spacing(14);
        if let Some(site) = meta.and_then(|m| m.website.clone()).filter(|w| !w.is_empty()) {
            info = info.push(button(text(format!("🔗 {site}")).size(13).color(style::lilac())).padding(0).style(style::ghost).on_press(Message::OpenLink(site)));
        }
        if let Some(ln) = meta.and_then(|m| m.lud16.clone()).filter(|w| !w.is_empty()) {
            info = info.push(text(format!("⚡ {ln}")).size(13).color(style::muted()));
        }
        // A zap needs a lightning address (or LNURL) and an account that can sign.
        let has_zap = meta.is_some_and(|m| m.lud16.as_deref().is_some_and(|w| !w.trim().is_empty()) || m.lud06.as_deref().is_some_and(|w| !w.trim().is_empty()));
        if has_zap && self.can_sign() {
            info = info.push(button(text(format!("⚡ {}", tr("Zap", "Zap"))).size(13)).padding([6, 12]).style(style::ghost_box).on_press(Message::Zap(pk)));
        }
        col = col.push(container(info).padding([0, 24]));
        col = col.push(container(iced::widget::rule::horizontal(1)).padding([4, 24]));
        let mut notes = Column::new().spacing(10).padding([0, 24]).max_width(760);
        if self.media.profile_notes.is_empty() {
            notes = notes.push(text(tr("Loading notes …", "Notizen werden geladen …")).color(style::muted()));
        }
        for id in self.media.profile_notes.iter().take(120) {
            let Some(e) = self.notes.get(id) else { continue };
            notes = notes.push(self.note_card(e, feed::reposted(e)));
        }
        col = col.push(container(notes).center_x(Length::Fill));
        let _ = name;
        let scroll = vscroll(col.push(space().height(24))).id("profile_scroll").on_scroll(move |v| Message::Scrolled(crate::ScrollSpot::Profile(pk), v.absolute_offset().y)).height(Length::Fill);
        container(column![head, kinetic::kinetic(scroll)]).width(Length::Fill).height(Length::Fill).style(style::main_bg).into()
    }

    /// The reading view (saved notes and articles) with the phone app's options.
    pub fn view_reading(&self) -> Element<'_, Message> {
        let r = &self.settings.reader;
        let back: Element<'_, Message> = button(text(tr("← Back", "← Zurück")).size(13)).padding([6, 12]).style(style::ghost).on_press(Message::Media(MediaMsg::Back)).into();
        let head = page_header("📖", tr("Reading", "Lesen"), back);
        let mode = |id: &'static str, label: &'static str| -> Element<'_, Message> {
            button(text(label).size(12)).padding([5, 10]).style(style::tab(r.mode == id)).on_press(Message::Media(MediaMsg::Reader(ReaderEdit::Mode(id)))).into()
        };
        let options = container(
            row![
                mode("app", tr("App", "App")),
                mode("light", tr("Light", "Hell")),
                mode("sepia", tr("Sepia", "Sepia")),
                mode("night", tr("Night", "Nacht")),
                space().width(12),
                button(text("A−").size(13)).padding([5, 10]).style(style::ghost_box).on_press(Message::Media(MediaMsg::Reader(ReaderEdit::Size(-1)))),
                text(format!("{:.0} %", r.size * 100.0)).size(12).color(style::muted()),
                button(text("A+").size(13)).padding([5, 10]).style(style::ghost_box).on_press(Message::Media(MediaMsg::Reader(ReaderEdit::Size(1)))),
                space().width(12),
                text(tr("Serif", "Serifen")).size(12),
                toggler(r.serif).on_toggle(|on| Message::Media(MediaMsg::Reader(ReaderEdit::Serif(on)))),
                text(tr("Wide lines", "Weiter Abstand")).size(12),
                toggler(r.wide).on_toggle(|on| Message::Media(MediaMsg::Reader(ReaderEdit::Wide(on)))),
                space().width(12),
                button(text(tr("🔖 Bookmark here", "🔖 Lesezeichen hier")).size(12)).padding([5, 10]).style(style::ghost_box).on_press(Message::Media(MediaMsg::SetMark)),
                button(text(if self.media.reader_select { tr("📖 Read", "📖 Lesen") } else { tr("✂ Select text", "✂ Text markieren") }).size(12))
                    .padding([5, 10])
                    .style(style::tab(self.media.reader_select))
                    .on_press(Message::Media(MediaMsg::ReaderSelect(!self.media.reader_select))),
            ]
            .spacing(6)
            .align_y(Alignment::Center)
            .wrap()
            .vertical_spacing(6),
        )
        .padding([8, 12])
        .style(style::segment);
        let Some(note) = self.media.reading.and_then(|id| self.notes.get(&id).or_else(|| self.chats.values().flatten().find(|e| e.id == id))) else {
            return container(column![head, container(text(tr("Loading …", "Lädt …")).color(style::muted())).padding(24)]).width(Length::Fill).height(Length::Fill).style(style::main_bg).into();
        };
        let (bg, fg, theme) = reader_colors(&r.mode);
        let has_mark = self.media.marks.as_ref().is_some_and(|m| m.contains_key(&mark_key(note)));
        let size = 17.0 * r.size;
        let font = if r.serif { iced::Font { family: iced::font::Family::Serif, ..iced::Font::DEFAULT } } else { style::MANROPE };
        let line = iced::widget::text::LineHeight::Relative(if r.wide { 1.75 } else { 1.4 });
        let mut body = Column::new().spacing(if r.wide { 18 } else { 12 }).max_width(760);
        // Picture and name open the profile (right click: the person menu).
        let author = note.pubkey;
        let who = mouse_area(
            row![self.avatar(&author, 36), column![text(self.name(&author)).font(style::MANROPE_BOLD).color(fg), text(crate::time_label(note.created_at)).size(12).color(iced::Color { a: 0.6, ..fg })]]
                .spacing(10)
                .align_y(Alignment::Center),
        )
        .on_press(Message::Media(MediaMsg::ShowProfile(author)))
        .on_right_press(Message::Context(crate::Menu::User(author)))
        .interaction(iced::mouse::Interaction::Pointer);
        body = body.push(row![who]);
        if self.media.reader_select {
            // Selectable text: mark with the mouse, copy with Ctrl+C.
            body = body.push(
                iced::widget::text_editor(&self.reader_text)
                    .on_action(Message::ReaderAction)
                    .size(size)
                    .font(font)
                    .padding(0)
                    .height(Length::Shrink)
                    // In the reading colours: only the selection shows that it is an editor.
                    .style(move |_: &Theme, _| iced::widget::text_editor::Style {
                        background: iced::Background::Color(bg.unwrap_or(iced::Color::TRANSPARENT)),
                        border: iced::Border::default(),
                        placeholder: fg,
                        value: fg,
                        selection: iced::Color { a: 0.35, ..style::look().accent },
                    }),
            );
            body = body.push(text(tr("Mark text with the mouse, copy with Ctrl+C.", "Text mit der Maus markieren, kopieren mit Strg+C.")).size(12).color(iced::Color { a: 0.6, ..fg }));
        } else if note.kind == Kind::LongFormTextNote {
            if let Some(h) = feed::article_image(note).and_then(|u| self.picture(Fit::Inline, &u).cloned()) {
                body = body.push(image(h).width(Length::Fill).content_fit(iced::ContentFit::Cover).border_radius(10.0));
            }
            if let Some(t) = feed::article_title(note) {
                body = body.push(text(t).size(size * 1.7).font(iced::Font { weight: iced::font::Weight::Bold, ..font }).color(fg));
            }
            if let Some(md) = &self.reader_md {
                let mut settings = iced::widget::markdown::Settings::with_text_size(size, &theme);
                settings.style.font = font;
                if r.wide {
                    settings.spacing = (size * 1.1).into();
                }
                body = body.push(iced::widget::markdown::view(md.items(), settings).map(Message::OpenLink));
            }
        } else {
            let (rest, pictures) = crate::media::split_pictures(&note.content);
            for para in rest.split("\n\n").filter(|p| !p.trim().is_empty()) {
                body = body.push(text(self.plain_text(para)).size(size).font(font).line_height(line).color(fg));
            }
            for url in pictures {
                if let Some(h) = self.picture(Fit::Full, &url).or_else(|| self.picture(Fit::Inline, &url)) {
                    body = body.push(mouse_area(image(h.clone()).content_fit(iced::ContentFit::ScaleDown).border_radius(8.0)).on_press(Message::ViewPicture(url)));
                }
            }
        }
        let paper = container(container(body).center_x(Length::Fill).padding([28, 32])).width(Length::Fill).style(move |_: &Theme| container::Style {
            background: bg.map(iced::Background::Color),
            text_color: Some(fg),
            border: iced::Border { radius: 14.0.into(), ..Default::default() },
            ..Default::default()
        });
        let mut page = column![].spacing(14).padding([16, 24]);
        if has_mark {
            page = page.push(
                row![
                    text(tr("🔖 This one has a reading bookmark.", "🔖 Hier liegt ein Lesezeichen.")).size(12).color(style::muted()),
                    button(text(tr("Remove", "Entfernen")).size(12)).padding([3, 8]).style(style::ghost).on_press(Message::Media(MediaMsg::RemoveMark)),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            );
        }
        page = page.push(paper);
        // Replies and comments below it: a click opens one here (Back returns).
        let mut replies = Column::new().spacing(8).max_width(760);
        replies = replies.push(crate::section(if self.media.comments.is_empty() { tr("NO REPLIES YET", "NOCH KEINE ANTWORTEN") } else { tr("REPLIES", "ANTWORTEN") }));
        for id in &self.media.comments {
            let Some(c) = self.notes.get(id) else { continue };
            if self.muted.contains(&c.pubkey) {
                continue;
            }
            let replies_to_it = self.notes.values().filter(|n| n.tags.iter().any(|t| t.as_slice().get(1).map(String::as_str) == Some(c.id.to_hex().as_str()))).count();
            let head = row![
                mouse_area(self.avatar(&c.pubkey, 28)).on_press(Message::Media(MediaMsg::ShowProfile(c.pubkey))).interaction(iced::mouse::Interaction::Pointer),
                text(self.name(&c.pubkey)).size(13).font(style::MANROPE_BOLD).color(style::person_color(&c.pubkey.to_bytes())),
                text(crate::ui::short_age(c.created_at.as_secs())).size(11).color(style::muted()),
            ]
            .spacing(8)
            .align_y(Alignment::Center);
            let mut item = column![head, text(excerpt(&self.plain_text(&c.content), 400)).size(14)].spacing(4);
            if replies_to_it > 0 {
                item = item.push(text(format!("↳ {replies_to_it} {}", tr("more", "weitere"))).size(11).color(style::lilac()));
            }
            replies = replies.push(
                mouse_area(button(item).width(Length::Fill).padding([8, 12]).style(style::tile(false)).on_press(Message::Media(MediaMsg::Read(c.id))))
                    .on_right_press(Message::Context(Menu::Note(Box::new(c.clone())))),
            );
        }
        page = page.push(container(replies).center_x(Length::Fill));
        let scroll = vscroll(page).id("reader_scroll").on_scroll(|v| Message::Media(MediaMsg::ReaderScrolled(v.relative_offset().y))).height(Length::Fill);
        // The options stay on top while the text scrolls.
        container(column![head, container(options).padding(iced::Padding { top: 12.0, left: 24.0, right: 24.0, bottom: 0.0 }), kinetic::kinetic(scroll)])
            .width(Length::Fill)
            .height(Length::Fill)
            .style(style::main_bg)
            .into()
    }
}

/// Size of the floating video window.
pub const FLOAT_W: f32 = 340.0;
/// The thread panel is never narrower than this.
pub const THREAD_MIN: f32 = 320.0;

/// A bar to drag between two columns (live video | chat, feed | thread).
pub fn splitter<'a>(active: bool, start: Message) -> Element<'a, Message> {
    mouse_area(
        container(container(space()).width(3).height(48).style(style::fill(if active { style::look().accent } else { style::hover() })))
            .center_y(Length::Fill)
            .width(14)
            .center_x(14),
    )
    .on_press(start)
    .interaction(iced::mouse::Interaction::ResizingHorizontally)
    .into()
}
pub const FLOAT_H: f32 = 282.0;
/// The picture inside it (16:9 of the inner width).
const FLOAT_VIDEO_H: f32 = (FLOAT_W - 2.0) * 9.0 / 16.0;

/// Where a reading bookmark is kept: the article's address, else the note id.
fn mark_key(e: &Event) -> String {
    coordinate_of(e).unwrap_or_else(|| e.id.to_hex())
}

/// kind:pubkey:d of an addressable event (articles).
fn coordinate_of(e: &Event) -> Option<String> {
    (e.kind.as_u16() >= 30000 && e.kind.as_u16() < 40000).then(|| format!("{}:{}:{}", e.kind.as_u16(), e.pubkey.to_hex(), e.tags.identifier().unwrap_or_default()))
}

/// The first article (kind 30023) a note links with nostr:naddr1….
fn linked_article(content: &str) -> Option<Nip19Coordinate> {
    content.split(|c: char| c.is_whitespace()).find_map(|w| {
        let start = w.find("naddr1")?;
        let code: String = w[start..].chars().take_while(|c| c.is_ascii_alphanumeric()).collect();
        Nip19Coordinate::from_bech32(&code).ok().filter(|c| c.kind == Kind::LongFormTextNote)
    })
}

/// Background, text colour and a theme for Markdown, per reading mode.
fn reader_colors(mode: &str) -> (Option<iced::Color>, iced::Color, Theme) {
    let custom = |bg: iced::Color, fg: iced::Color, link: iced::Color| {
        Theme::custom("reader", iced::theme::Palette { background: bg, text: fg, primary: link, success: link, warning: link, danger: link })
    };
    match mode {
        "light" => {
            let (bg, fg) = (iced::color!(0xFFFFFF), iced::color!(0x1F2328));
            (Some(bg), fg, custom(bg, fg, iced::color!(0x6D28D9)))
        }
        "sepia" => {
            let (bg, fg) = (iced::color!(0xF4ECD8), iced::color!(0x5B4636));
            (Some(bg), fg, custom(bg, fg, iced::color!(0x8B4513)))
        }
        "night" => {
            let (bg, fg) = (iced::color!(0x000000), iced::color!(0xC9C9C9));
            (Some(bg), fg, custom(bg, fg, iced::color!(0xB794F4)))
        }
        _ => (None, style::text_c(), style::theme()),
    }
}

pub fn presence_dot(p: Option<&str>) -> &'static str {
    match p {
        Some("online") => "🟢",
        Some("away") => "🌙",
        Some("dnd") => "⛔",
        Some("offline") => "⚫",
        _ => "⚪",
    }
}

pub fn presence_label(p: Option<&str>) -> &'static str {
    match p {
        Some("online") => tr("Online", "Online"),
        Some("away") => tr("Away", "Abwesend"),
        Some("dnd") => tr("Do not disturb", "Nicht stören"),
        Some("offline") => tr("Invisible", "Unsichtbar"),
        _ => tr("No status", "Kein Status"),
    }
}

/// The colour of a presence dot on avatars.
pub fn presence_color(p: Option<&str>) -> Option<iced::Color> {
    match p {
        Some("online") => Some(style::good()),
        Some("away") => Some(iced::color!(0xFBBF24)),
        Some("dnd") => Some(iced::color!(0xEF4444)),
        _ => None,
    }
}

/// "1", "1.25", "0.5" …
fn trim_rate(r: f64) -> String {
    let s = format!("{r:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}
