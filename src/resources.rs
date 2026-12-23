//! The resource tile: what the app uses right now, which part of it uses how
//! much, and switches for the parts that can do without.
//!
//! Measured, not guessed: processor and memory of the whole process come from
//! the system; the redraws and the time the interface needs are counted per
//! cause (`note_*`, called from `App::update` and `App::view`); traffic is what
//! the relay connections and picture downloads counted. What the graphics
//! driver does cannot be split by cause, so the tile does not claim to.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use iced::widget::{button, column, container, image, row, space, text, toggler, Column};
use iced::{Alignment, Element, Length, Subscription, Task};
use nostr_sdk::prelude::PublicKey;

use crate::{call_ui, console, icons, inline_video, kinetic, media_ui, net, player, store, style, tr, vscroll, App, Img, Message};

/// Width of the tile with its margin.
pub const WIDTH: f32 = 292.0;
/// Between two measurements while the tile is on.
const TICK: Duration = Duration::from_secs(2);

/// Why the window was drawn again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cause {
    Gifs,
    FeedVideos,
    Player,
    Calls,
    Pictures,
    Relays,
    /// Typing, clicking, scrolling, clocks.
    App,
}

const CAUSES: [Cause; 7] = [Cause::Gifs, Cause::FeedVideos, Cause::Player, Cause::Calls, Cause::Pictures, Cause::Relays, Cause::App];

impl Cause {
    pub fn of(m: &Message) -> Cause {
        match m {
            Message::AnimTick => Cause::Gifs,
            Message::InlineTick | Message::InlineReady(..) => Cause::FeedVideos,
            Message::Media(media_ui::MediaMsg::FrameTick | media_ui::MediaMsg::Tick) => Cause::Player,
            Message::Call(call_ui::CallMsg::Tick | call_ui::CallMsg::Event(_) | call_ui::CallMsg::Screen(_)) => Cause::Calls,
            Message::ImagesTick | Message::ImageLoaded(..) => Cause::Pictures,
            Message::Net(_) | Message::For(..) | Message::ProfilesTick => Cause::Relays,
            _ => Cause::App,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Cause::Gifs => tr("GIFs", "GIFs"),
            Cause::FeedVideos => tr("Videos in the feed", "Videos im Feed"),
            Cause::Player => tr("Player", "Player"),
            Cause::Calls => tr("Calls", "Anrufe"),
            Cause::Pictures => tr("Loading pictures", "Bilder laden"),
            Cause::Relays => tr("News from relays", "Neues von Relays"),
            Cause::App => tr("Using the app", "Bedienung"),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq)]
struct Work {
    redraws: u32,
    time: Duration,
}

struct Meter {
    work: [Work; CAUSES.len()],
    last: Cause,
    since: Option<Instant>,
}

static METER: Mutex<Meter> = Mutex::new(Meter { work: [Work { redraws: 0, time: Duration::ZERO }; CAUSES.len()], last: Cause::App, since: None });
static PICTURES_DOWN: AtomicU64 = AtomicU64::new(0);

/// A message was handled.
pub fn note_update(cause: Cause, time: Duration) {
    if let Ok(mut m) = METER.lock() {
        m.work[cause as usize].time += time;
        m.last = cause;
    }
}

/// The window's content was built again, because of the last message.
pub fn note_view(time: Duration) {
    if let Ok(mut m) = METER.lock() {
        let w = m.last as usize;
        m.work[w].redraws += 1;
        m.work[w].time += time;
    }
}

/// Bytes of a downloaded picture.
pub fn note_download(bytes: usize) {
    PICTURES_DOWN.fetch_add(bytes as u64, Ordering::Relaxed);
}

/// What happened since the last call: (seconds, work per cause).
fn take_work() -> (f32, [Work; CAUSES.len()]) {
    let Ok(mut m) = METER.lock() else { return (0.0, Default::default()) };
    let secs = m.since.replace(Instant::now()).map_or(0.0, |t| t.elapsed().as_secs_f32());
    (secs, std::mem::take(&mut m.work))
}

/// The process as the system sees it.
#[derive(Debug, Clone, Default)]
pub struct Process {
    /// Percent of the whole computer (all cores).
    pub cpu: f32,
    pub cores: usize,
    pub memory: u64,
    /// The part of `cpu` spent on decoding video and sound (Linux only: there
    /// the threads can be told apart).
    pub media_cpu: Option<f32>,
}

/// Processor and memory of this process; the processor since the last call.
fn process() -> Process {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};
    static SYSTEM: Mutex<Option<System>> = Mutex::new(None);
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    let Ok(pid) = sysinfo::get_current_pid() else { return Process { cores, ..Default::default() } };
    let Ok(mut slot) = SYSTEM.lock() else { return Process { cores, ..Default::default() } };
    let system = slot.get_or_insert_with(System::new);
    system.refresh_processes_specifics(ProcessesToUpdate::Some(&[pid]), true, ProcessRefreshKind::nothing().with_cpu().with_memory());
    let (cpu, memory) = system.process(pid).map_or((0.0, 0), |p| (p.cpu_usage() / cores as f32, p.memory()));
    Process { cpu, cores, memory, media_cpu: media_cpu(cores) }
}

/// GStreamer names its threads after the element and pad ("multiqueue0:src",
/// "avdec_h264-0:sr"); decoders with threads of their own keep the codec's name.
fn is_media_thread(name: &str) -> bool {
    name.contains(':') || ["av:", "avdec", "dav1d", "vp8", "vp9", "gst", "queue", "typefind"].iter().any(|p| name.starts_with(p))
}

#[cfg(target_os = "linux")]
fn media_cpu(cores: usize) -> Option<f32> {
    use std::collections::HashMap;
    static LAST: Mutex<Option<(Instant, HashMap<String, u64>)>> = Mutex::new(None);
    let mut now = HashMap::new();
    for task in std::fs::read_dir("/proc/self/task").ok()?.flatten() {
        // "tid (name) state …": the name may hold spaces and brackets.
        let Ok(stat) = std::fs::read_to_string(task.path().join("stat")) else { continue };
        let (Some(open), Some(close)) = (stat.find('('), stat.rfind(')')) else { continue };
        if !is_media_thread(&stat[open + 1..close]) {
            continue;
        }
        let ticks: u64 = stat[close + 1..].split_whitespace().skip(11).take(2).filter_map(|n| n.parse::<u64>().ok()).sum();
        now.insert(task.file_name().to_string_lossy().into_owned(), ticks);
    }
    let mut last = LAST.lock().ok()?;
    let (at, before) = last.replace((Instant::now(), now.clone()))?;
    let ticks: u64 = now.iter().map(|(tid, t)| t.saturating_sub(before.get(tid).copied().unwrap_or(0))).sum();
    // 100 ticks a second on every Linux platform the app is built for.
    Some(ticks as f32 / at.elapsed().as_secs_f32().max(0.1) / cores as f32)
}

#[cfg(not(target_os = "linux"))]
fn media_cpu(_: usize) -> Option<f32> {
    None
}

/// One measurement.
#[derive(Debug, Clone, Default)]
pub struct Sample {
    process: Process,
    secs: f32,
    work: [Work; CAUSES.len()],
    traffic: Vec<net::Traffic>,
    pictures_down: u64,
    /// Files and bytes of the picture cache.
    cache: (usize, u64),
}

/// Measures now. The cache folder is only counted now and then.
pub async fn sample() -> Sample {
    static CACHE: Mutex<Option<(Instant, (usize, u64))>> = Mutex::new(None);
    let traffic = net::traffic().await;
    let measured = tokio::task::spawn_blocking(|| {
        let mut slot = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        let cache = match *slot {
            Some((at, size)) if at.elapsed() < Duration::from_secs(60) => size,
            _ => {
                let size = console::picture_cache_size();
                *slot = Some((Instant::now(), size));
                size
            }
        };
        (process(), cache)
    })
    .await;
    let (process, cache) = measured.unwrap_or_default();
    let (secs, work) = take_work();
    Sample { process, secs, work, traffic, pictures_down: PICTURES_DOWN.load(Ordering::Relaxed), cache }
}

#[derive(Default)]
pub struct ResourceState {
    now: Option<Sample>,
    before: Option<Sample>,
}

#[derive(Debug, Clone)]
pub enum ResourceMsg {
    Show(bool),
    Tick,
    Measured(Box<Sample>),
}

fn mb(bytes: u64) -> String {
    match bytes as f64 / 1_048_576.0 {
        m if m >= 1024.0 => format!("{:.1} GB", m / 1024.0),
        m if m >= 10.0 => format!("{m:.0} MB"),
        m if m < 1.0 => format!("{:.0} kB", m * 1024.0),
        m => format!("{m:.1} MB"),
    }
}

fn rate(bytes_per_sec: f32) -> String {
    match bytes_per_sec / 1024.0 {
        k if k >= 1024.0 => format!("{:.1} MB/s", k / 1024.0),
        k if k >= 10.0 => format!("{k:.0} kB/s"),
        k => format!("{k:.1} kB/s"),
    }
}

/// Memory of a picture once it is drawn (4 bytes per pixel).
fn picture_bytes(h: &image::Handle) -> u64 {
    match h {
        image::Handle::Rgba { width, height, .. } => u64::from(*width) * u64::from(*height) * 4,
        // A PNG from the cache: its size stands at a fixed place in the file.
        image::Handle::Bytes(_, b) if b.len() > 24 && b.starts_with(&[0x89, b'P', b'N', b'G']) => {
            let side = |at: usize| u64::from(u32::from_be_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]));
            side(16) * side(20) * 4
        }
        image::Handle::Bytes(_, b) => b.len() as u64,
        image::Handle::Path(..) => 0,
    }
}

impl App {
    pub fn update_resources(&mut self, msg: ResourceMsg) -> Task<Message> {
        match msg {
            ResourceMsg::Show(on) => {
                self.settings.resource_tile = on;
                store::save_settings(&self.settings);
                self.resources = ResourceState::default();
                if on {
                    // Start counting from here.
                    let _ = take_work();
                    return Task::done(Message::Resources(ResourceMsg::Tick));
                }
            }
            ResourceMsg::Tick => return Task::perform(sample(), |s| Message::Resources(ResourceMsg::Measured(Box::new(s)))),
            ResourceMsg::Measured(s) => {
                self.resources.before = self.resources.now.replace(*s);
            }
        }
        Task::none()
    }

    pub fn resources_shown(&self) -> bool {
        self.settings.resource_tile && self.session.is_some() && !(self.media.fullscreen && self.media.now.is_some())
    }

    pub fn resources_subscription(&self) -> Option<Subscription<Message>> {
        self.resources_shown().then(|| iced::time::every(TICK).map(|_| Message::Resources(ResourceMsg::Tick)))
    }

    /// (number, bytes) of the still pictures and of the GIFs in memory.
    fn pictures_in_memory(&self) -> ((usize, u64), (usize, u64)) {
        let (mut stills, mut gifs) = ((0, 0), (0, 0));
        for img in self.images.values() {
            match img {
                Img::Ready(h) => stills = (stills.0 + 1, stills.1 + picture_bytes(h)),
                Img::Animated { frames, .. } => gifs = (gifs.0 + 1, gifs.1 + frames.iter().map(picture_bytes).sum::<u64>()),
                Img::Loading | Img::Failed => {}
            }
        }
        (stills, gifs)
    }

    fn traffic_name(&self, whose: net::Lane) -> String {
        match whose {
            net::Lane::General => tr("Feed and profiles", "Feed und Profile").into(),
            net::Lane::Groups => tr("Groups", "Gruppen").into(),
            net::Lane::Messages => tr("Messages", "Nachrichten").into(),
            net::Lane::Mail(p) => format!("✉ {}", self.account_name(&p)),
        }
    }

    /// Bytes per second since the measurement before.
    fn traffic_rate(&self, t: &net::Traffic, secs: f32) -> Option<f32> {
        let old = self.resources.before.as_ref()?.traffic.iter().find(|o| o.whose == t.whose)?;
        (secs > 0.1).then(|| ((t.down + t.up).saturating_sub(old.down + old.up)) as f32 / secs)
    }

    /// The same numbers as text, for the console's `resources`.
    pub fn resource_lines(&self, s: &Sample) -> Vec<String> {
        let p = &s.process;
        let mut out = vec![format!("{}: {:.1} % ({} {}) · {}: {}", tr("Processor", "Prozessor"), p.cpu, p.cores, tr("cores", "Kerne"), tr("Memory", "Arbeitsspeicher"), mb(p.memory))];
        if let Some(m) = p.media_cpu {
            out.push(format!("  {:<28} {m:.1} %", tr("of it video and sound", "davon Video und Ton")));
        }
        if s.secs > 0.1 {
            out.push(tr("Window redrawn, by cause (per second · interface time):", "Fenster neu gezeichnet, nach Ursache (pro Sekunde · Zeit der Oberfläche):").into());
            for (c, w) in CAUSES.iter().zip(&s.work) {
                out.push(format!("  {:<28} {:>5.1}/s · {:>6.1} ms/s", c.label(), w.redraws as f32 / s.secs, w.time.as_secs_f32() * 1000.0 / s.secs));
            }
        }
        let (stills, gifs) = self.pictures_in_memory();
        out.push(format!("{}: {} · {}   GIFs: {} · {}", tr("Pictures in memory", "Bilder im Speicher"), stills.0, mb(stills.1), gifs.0, mb(gifs.1)));
        out.push(format!("{}: {} {} · {}", tr("Picture cache on disk", "Bilder-Cache auf der Platte"), s.cache.0, tr("files", "Dateien"), mb(s.cache.1)));
        out.push(format!("{}: {}", tr("Videos playing in the feed", "Laufende Videos im Feed"), inline_video::count()));
        for t in &s.traffic {
            out.push(format!("  {:<28} {}/{} Relays · ↓ {} · ↑ {}", self.traffic_name(t.whose), t.connected, t.relays, mb(t.down), mb(t.up)));
        }
        out.push(format!("  {:<28} ↓ {}", tr("Pictures", "Bilder"), mb(s.pictures_down)));
        out
    }

    pub fn view_resources(&self) -> Element<'_, Message> {
        if !self.resources_shown() {
            return space().width(0).height(0).into();
        }
        let head = row![
            text(tr("Resources", "Ressourcen")).size(15).font(style::MANROPE_BOLD),
            space().width(Length::Fill),
            button(icons::line(icons::Line::Close, 15.0)).padding(4).style(style::ghost).on_press(Message::Resources(ResourceMsg::Show(false))),
        ]
        .align_y(Alignment::Center);
        let mut col = Column::new().spacing(10).push(head);
        let Some(s) = &self.resources.now else {
            col = col.push(text(tr("Measuring …", "Wird gemessen …")).size(13).color(style::muted()));
            return tile(col);
        };
        let p = &s.process;
        let number = |label: &'static str, value: String| column![text(value).size(20).font(style::MANROPE_BOLD), text(label).size(11).color(style::muted())].width(Length::Fill);
        col = col.push(row![number(tr("Processor", "Prozessor"), format!("{:.1} %", p.cpu)), number(tr("Memory", "Arbeitsspeicher"), mb(p.memory))]);
        if let Some(m) = p.media_cpu.filter(|m| *m >= 0.05) {
            col = col.push(line(tr("of it video and sound", "davon Video und Ton").into(), format!("{m:.1} %")));
        }

        // Parts that can be switched off, each with what it uses.
        let work = |c: Cause| {
            let w = s.work[c as usize];
            if s.secs > 0.1 { format!("{:.0} {}", w.redraws as f32 / s.secs, tr("redraws/s", "Zeichnungen/s")) } else { String::new() }
        };
        let (stills, gifs) = self.pictures_in_memory();
        col = col.push(heading(tr("CAN BE SWITCHED OFF", "ABSCHALTBAR")));
        col = col.push(switch("GIFs".into(), format!("{} · {} · {}", gifs.0, mb(gifs.1), work(Cause::Gifs)), !self.settings.gifs_still, Some(Message::SetGifsMove(self.settings.gifs_still))));
        col = col.push(switch(
            tr("Videos in the feed", "Videos im Feed").into(),
            format!("{} {} · {}", inline_video::count(), tr("playing", "laufen"), work(Cause::FeedVideos)),
            player::AVAILABLE && !self.settings.feed_videos_still,
            player::AVAILABLE.then_some(Message::SetFeedVideos(self.settings.feed_videos_still)),
        ));
        col = col.push(switch(
            tr("YouTube previews", "YouTube-Vorschau").into(),
            format!("{} {}", self.youtube.len(), tr("asked for at Google", "bei Google angefragt")),
            !self.settings.youtube_plain,
            Some(Message::SetYouTube(self.settings.youtube_plain)),
        ));
        col = col.push(switch(tr("Animations", "Animationen").into(), tr("only while something moves", "nur während sich etwas bewegt").into(), !self.settings.animations_off, Some(Message::ToggleAnimations)));
        let me = self.me().map(|p| p.to_hex());
        for a in self.accounts.list.iter().filter(|a| a.can_decrypt() && a.pubkey != me) {
            let Some(who) = a.pubkey.as_deref().and_then(|h| PublicKey::from_hex(h).ok()) else { continue };
            let use_now = match s.traffic.iter().find(|t| t.whose == net::Lane::Mail(who)) {
                Some(t) if a.mail => format!("{}/{} Relays · {}", t.connected, t.relays, mb(t.down + t.up)),
                _ if a.mail => tr("connecting …", "verbindet …").into(),
                _ => tr("messages off", "Nachrichten aus").into(),
            };
            col = col.push(switch(format!("✉ {}", self.account_name(&who)), use_now, a.mail, Some(Message::MailAccount(who.to_hex(), !a.mail))));
        }

        col = col.push(heading(tr("NETWORK SINCE START", "NETZ SEIT DEM START")));
        for t in &s.traffic {
            let mut value = mb(t.down + t.up);
            if let Some(r) = self.traffic_rate(t, s.secs) {
                value = format!("{} · {value}", rate(r));
            }
            col = col.push(line(self.traffic_name(t.whose), value));
        }
        col = col.push(line(tr("Pictures", "Bilder").into(), mb(s.pictures_down)));

        col = col.push(heading(tr("REDRAWING THE WINDOW", "FENSTER NEU ZEICHNEN")));
        let mut busy: Vec<(Cause, Work)> = CAUSES.iter().copied().zip(s.work).filter(|(_, w)| w.redraws > 0).collect();
        busy.sort_by_key(|(_, w)| std::cmp::Reverse(w.redraws));
        if s.secs > 0.1 {
            for (c, w) in busy {
                col = col.push(line(c.label().into(), format!("{:.1}/s · {:.0} ms", w.redraws as f32 / s.secs, w.time.as_secs_f32() * 1000.0 / s.secs)));
            }
        }

        col = col.push(heading(tr("STORED", "GESPEICHERT")));
        col = col.push(line(tr("Pictures in memory", "Bilder im Speicher").into(), format!("{} · {}", stills.0, mb(stills.1))));
        col = col.push(line(tr("Pictures on disk", "Bilder auf der Platte").into(), format!("{} · {}", s.cache.0, mb(s.cache.1))));
        col = col.push(line(tr("Notes", "Notizen").into(), self.notes.len().to_string()));
        tile(col)
    }
}

fn tile(col: Column<'_, Message>) -> Element<'_, Message> {
    let card = container(kinetic::kinetic(vscroll(container(col).padding(iced::Padding { right: 8.0, ..iced::Padding::ZERO })))).padding(14).width(Length::Fill).style(style::dialog);
    container(card).padding(8).width(WIDTH).height(Length::Fill).style(style::main_bg).into()
}

fn heading(label: &str) -> Element<'_, Message> {
    container(text(label).size(11).font(style::MANROPE_BOLD).color(style::muted())).padding(iced::Padding { top: 4.0, ..iced::Padding::ZERO }).into()
}

fn line<'a>(label: String, value: String) -> Element<'a, Message> {
    row![container(text(label).size(12).wrapping(text::Wrapping::None)).width(Length::Fill).clip(true), text(value).size(12).color(style::soft()).wrapping(text::Wrapping::None)]
        .spacing(8)
        .into()
}

fn switch<'a>(label: String, now: String, on: bool, press: Option<Message>) -> Element<'a, Message> {
    let names = column![text(label).size(13).wrapping(text::Wrapping::None), text(now).size(11).color(style::muted()).wrapping(text::Wrapping::None)];
    row![container(names).width(Length::Fill).clip(true), toggler(on).size(18).on_toggle_maybe(press.map(|m| move |_| m.clone()))].spacing(8).align_y(Alignment::Center).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn work_is_counted_per_cause() {
        let _ = take_work();
        note_update(Cause::Gifs, Duration::from_millis(2));
        note_view(Duration::from_millis(3));
        note_update(Cause::Relays, Duration::from_millis(1));
        let (_, work) = take_work();
        // Other tests may add to it at the same time, never take away.
        assert!(work[Cause::Gifs as usize].redraws >= 1 && work[Cause::Gifs as usize].time >= Duration::from_millis(5));
        assert!(work[Cause::Relays as usize].time >= Duration::from_millis(1));
        assert_eq!(CAUSES.map(|c| c as usize), [0, 1, 2, 3, 4, 5, 6]);
    }

    #[test]
    fn sizes_and_threads() {
        assert_eq!((mb(51_200).as_str(), mb(1_572_864).as_str(), mb(52_428_800).as_str(), mb(1_610_612_736).as_str()), ("50 kB", "1.5 MB", "50 MB", "1.5 GB"));
        assert_eq!((rate(512.0).as_str(), rate(2_097_152.0).as_str()), ("0.5 kB/s", "2.0 MB/s"));
        assert_eq!(picture_bytes(&image::Handle::from_rgba(10, 5, vec![0; 200])), 200);
        assert!(is_media_thread("multiqueue0:src") && is_media_thread("avdec_h264-0:s"));
        assert!(!is_media_thread("tokio-runtime-w") && !is_media_thread("fujin-air-deskt"));
    }

    #[test]
    fn measures_this_process() {
        let _ = process();
        assert!(process().memory > 1_000_000);
    }
}
