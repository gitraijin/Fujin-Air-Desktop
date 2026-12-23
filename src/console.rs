//! Geek mode: a console with live logs and a command line.
//!
//! Every log line of the app and its libraries (nostr-sdk via `tracing`,
//! iced/wgpu via `log`) lands in a ring buffer of 5000 lines. The console page
//! shows it live, filtered by level and text, and takes commands (`help`).

use std::collections::VecDeque;
use std::sync::{Mutex, OnceLock};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use iced::widget::{button, column, container, mouse_area, row, space, text, text_input, Column};
use iced::{Alignment, Color, Element, Font, Length, Task, Theme};

use crate::icons;
use crate::ui::page_header;
use crate::{i18n, kinetic, net, store, style, tr, vscroll, App, Message, Section};

/// How many lines the buffer keeps.
const KEEP: usize = 5000;
/// How many (filtered) lines the page shows at most.
const SHOW: usize = 600;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Error = 1,
    Warn = 2,
    Info = 3,
    Debug = 4,
    Trace = 5,
    /// A command typed into the console.
    Cmd = 8,
    /// What a command answered.
    Out = 9,
}

impl Level {
    fn label(self) -> &'static str {
        match self {
            Level::Error => "ERR",
            Level::Warn => "WRN",
            Level::Info => "INF",
            Level::Debug => "DBG",
            Level::Trace => "TRC",
            Level::Cmd => ">",
            Level::Out => "",
        }
    }

    fn color(self) -> Color {
        match self {
            // Light themes get a light console: darker colours on paper.
            Level::Error if light() => Color::from_rgb8(0xC6, 0x28, 0x28),
            Level::Warn if light() => Color::from_rgb8(0xA8, 0x5F, 0x00),
            Level::Info if light() => Color::from_rgb8(0x1B, 0x7F, 0x3A),
            Level::Debug if light() => Color::from_rgb8(0x15, 0x5F, 0xB8),
            Level::Trace if light() => Color::from_rgb8(0x6B, 0x5F, 0x8A),
            Level::Cmd if light() => Color::from_rgb8(0x7B, 0x3F, 0xC4),
            Level::Out if light() => Color::from_rgb8(0x2A, 0x24, 0x38),
            Level::Error => Color::from_rgb8(0xFF, 0x5C, 0x6C),
            Level::Warn => Color::from_rgb8(0xFF, 0xC1, 0x4D),
            Level::Info => Color::from_rgb8(0x6E, 0xE7, 0x9C),
            Level::Debug => Color::from_rgb8(0x7A, 0xB8, 0xFF),
            Level::Trace => Color::from_rgb8(0x9A, 0x8F, 0xB8),
            Level::Cmd => Color::from_rgb8(0xC9, 0x9C, 0xFF),
            Level::Out => Color::from_rgb8(0xE6, 0xE1, 0xF0),
        }
    }

    fn parse(word: &str) -> Option<Level> {
        Some(match word {
            "error" | "err" | "e" => Level::Error,
            "warn" | "warning" | "w" => Level::Warn,
            "info" | "i" => Level::Info,
            "debug" | "d" => Level::Debug,
            "trace" | "t" => Level::Trace,
            _ => return None,
        })
    }

    fn from_u8(n: u8) -> Level {
        match n {
            1 => Level::Error,
            2 => Level::Warn,
            4 => Level::Debug,
            5 => Level::Trace,
            _ => Level::Info,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Line {
    /// Milliseconds since 1970.
    at: u64,
    level: Level,
    target: String,
    text: String,
}

static BUF: Mutex<VecDeque<Line>> = Mutex::new(VecDeque::new());
/// Counts every line ever added: the page redraws only when it moved.
static SEQ: AtomicU64 = AtomicU64::new(0);
/// The most detailed level that is kept (Info by default).
static CAPTURE: AtomicU8 = AtomicU8::new(Level::Info as u8);
/// Also keep the chatty libraries (wgpu, winit, fonts …) below Warn.
static ALL_LIBS: AtomicBool = AtomicBool::new(false);

/// Libraries that write a lot about drawing and windows: only warnings
/// and errors, unless `libs on`.
const NOISY: [&str; 12] = ["wgpu", "naga", "iced_wgpu", "iced_winit", "iced_graphics", "winit", "cosmic_text", "sctk", "smithay", "calloop", "zbus", "tracing"];

fn keep(level: u8, target: &str) -> bool {
    if level > CAPTURE.load(Ordering::Relaxed) {
        return false;
    }
    level <= Level::Warn as u8 || ALL_LIBS.load(Ordering::Relaxed) || !NOISY.iter().any(|n| target.starts_with(n))
}

/// Is a line of this level kept at all? (Skip formatting expensive lines.)
pub fn enabled(level: Level) -> bool {
    level as u8 <= CAPTURE.load(Ordering::Relaxed)
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// FUJIN_LOG_FILE=<path>: every console line is also appended there (for
/// looking at a machine from afar, e.g. a Windows test box).
fn log_file() -> Option<&'static Mutex<std::fs::File>> {
    static FILE: OnceLock<Option<Mutex<std::fs::File>>> = OnceLock::new();
    FILE.get_or_init(|| {
        let path = std::env::var_os("FUJIN_LOG_FILE")?;
        std::fs::OpenOptions::new().create(true).append(true).open(path).ok().map(Mutex::new)
    })
    .as_ref()
}

fn push(level: Level, target: &str, text: String) {
    if let Some(f) = log_file()
        && let Ok(mut f) = f.lock()
    {
        use std::io::Write;
        let _ = writeln!(f, "{} {:?} {target} {text}", now_ms(), level);
    }
    let line = Line { at: now_ms(), level, target: target.to_string(), text };
    if let Ok(mut buf) = BUF.lock() {
        buf.push_back(line);
        while buf.len() > KEEP {
            buf.pop_front();
        }
    }
    SEQ.fetch_add(1, Ordering::Relaxed);
}

/// A line from the app itself ("app::net", "app::player" …).
pub fn log(level: Level, target: &str, text: impl Into<String>) {
    if keep(level as u8, target) {
        push(level, &format!("app::{target}"), text.into());
    }
}

pub fn info(target: &str, text: impl Into<String>) {
    log(Level::Info, target, text)
}

pub fn warn(target: &str, text: impl Into<String>) {
    log(Level::Warn, target, text)
}

pub fn error(target: &str, text: impl Into<String>) {
    log(Level::Error, target, text)
}

pub fn debug(target: &str, text: impl Into<String>) {
    log(Level::Debug, target, text)
}

fn out(text: impl Into<String>) {
    push(Level::Out, "", text.into());
}

fn set_capture(level: Level) {
    CAPTURE.store(level as u8, Ordering::Relaxed);
    log::set_max_level(match level {
        Level::Error => log::LevelFilter::Error,
        Level::Warn => log::LevelFilter::Warn,
        Level::Info => log::LevelFilter::Info,
        Level::Debug => log::LevelFilter::Debug,
        _ => log::LevelFilter::Trace,
    });
    // tracing caches per call site whether it is wanted: ask again.
    tracing::callsite::rebuild_interest_cache();
}

// ---- Catching the libraries' logs -------------------------------------------

struct LogCatcher;

impl log::Log for LogCatcher {
    fn enabled(&self, meta: &log::Metadata) -> bool {
        keep(meta.level() as u8, meta.target())
    }

    fn log(&self, record: &log::Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        let text = record.args().to_string();
        let mut level = record.level() as u8;
        // iced warns about every frame of our own animations (they move the
        // layout on purpose): that is not worth a warning.
        if record.target().starts_with("iced_winit") && text.starts_with("More than 3 consecutive") {
            if !keep(Level::Debug as u8, "iced_winit") {
                return;
            }
            level = Level::Debug as u8;
        }
        push(Level::from_u8(level), record.target(), text);
    }

    fn flush(&self) {}
}

struct TraceCatcher;

fn trace_level(level: &tracing::Level) -> u8 {
    match *level {
        tracing::Level::ERROR => 1,
        tracing::Level::WARN => 2,
        tracing::Level::INFO => 3,
        tracing::Level::DEBUG => 4,
        tracing::Level::TRACE => 5,
    }
}

/// Collects the message and the other fields of a tracing event.
#[derive(Default)]
struct Fields(String, String);

impl tracing::field::Visit for Fields {
    fn record_debug(&mut self, field: &tracing::field::Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            self.0 = format!("{value:?}");
        } else {
            self.1.push_str(&format!(" {}={value:?}", field.name()));
        }
    }

    fn record_str(&mut self, field: &tracing::field::Field, value: &str) {
        if field.name() == "message" {
            self.0 = value.to_string();
        } else {
            self.1.push_str(&format!(" {}={value}", field.name()));
        }
    }
}

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for TraceCatcher {
    fn register_callsite(&self, _: &'static tracing::Metadata<'static>) -> tracing::subscriber::Interest {
        // The level can change at any time: decide per event.
        tracing::subscriber::Interest::sometimes()
    }

    fn enabled(&self, meta: &tracing::Metadata<'_>, _: tracing_subscriber::layer::Context<'_, S>) -> bool {
        keep(trace_level(meta.level()), meta.target())
    }

    fn on_event(&self, event: &tracing::Event<'_>, _: tracing_subscriber::layer::Context<'_, S>) {
        let meta = event.metadata();
        let mut fields = Fields::default();
        event.record(&mut fields);
        push(Level::from_u8(trace_level(meta.level())), meta.target(), format!("{}{}", fields.0, fields.1));
    }
}

/// Starts catching logs (call once, first thing in main).
pub fn init() {
    use tracing_subscriber::layer::SubscriberExt;
    let _ = log::set_boxed_logger(Box::new(LogCatcher));
    set_capture(Level::Info);
    let _ = tracing::subscriber::set_global_default(tracing_subscriber::registry().with(TraceCatcher));
    info("start", format!("Fujin Air {} ({}) started", env!("CARGO_PKG_VERSION"), std::env::consts::OS));
}

// ---- The page ---------------------------------------------------------------

#[derive(Debug, Default)]
pub struct ConsoleState {
    input: String,
    history: Vec<String>,
    /// Position while stepping through the history with ↑/↓.
    hist_pos: Option<usize>,
    /// New lines stop coming in (to read in peace).
    paused: bool,
    /// Show only lines containing this (case ignored).
    filter: String,
    /// The help column on the right.
    help_open: bool,
    /// Lines on screen, refreshed by the tick.
    lines: Vec<Line>,
    seen: u64,
    /// The help text came once already.
    greeted: bool,
    /// The newest version raijinhub.com told about.
    latest: Option<crate::update::Latest>,
    /// A NIP specification in the side panel: (number, markdown).
    nip: Option<(u32, String)>,
    /// A `nip` is still on its way.
    nip_loading: Option<u32>,
}

impl ConsoleState {
    /// Whether the NIP panel is open (Esc closes it before the console).
    pub fn nip_open(&self) -> bool {
        self.nip.is_some() || self.nip_loading.is_some()
    }

    pub fn close_nip(&mut self) {
        self.nip = None;
        self.nip_loading = None;
    }
}

#[derive(Debug, Clone)]
pub enum ConsoleMsg {
    Show,
    Input(String),
    Submit,
    /// ↑ (-1) or ↓ (+1) in the command line.
    History(i8),
    Tick,
    Pause(bool),
    Capture(u8),
    Filter(String),
    Clear,
    Copy,
    ToggleHelp,
    /// A command from the help list: put it into the command line.
    Insert(String),
    /// An answer that needed the network.
    Output(Vec<String>),
    /// A measurement for `resources`.
    Resources(Box<crate::resources::Sample>),
    /// The answer from raijinhub.com about the newest version; true = asked
    /// by the app itself (quiet unless there is something new).
    Updated(Result<crate::update::Latest, String>, bool),
    /// A fetched NIP specification (number, markdown or the error).
    Nip(u32, Result<String, String>),
    /// Close the NIP panel.
    NipClose,
}

/// The commands, for `help` and the help column: (command, what it does).
fn commands() -> [(&'static str, &'static str); 23] {
    [
        ("help", tr("this list", "diese Liste")),
        ("clear", tr("empty the console", "Konsole leeren")),
        ("logs <error|warn|info|debug|trace>", tr("how much is logged", "wie viel geloggt wird")),
        ("libs <on|off>", tr("also chatty libraries (wgpu, winit …)", "auch gesprächige Bibliotheken (wgpu, winit …)")),
        ("filter <text>", tr("only lines with this text (empty: all)", "nur Zeilen mit diesem Text (leer: alle)")),
        ("pause / go", tr("stop / continue the live log", "Live-Log anhalten / weiter")),
        ("relays", tr("every relay: state, ping, traffic", "alle Relays: Zustand, Ping, Datenmenge")),
        ("reconnect", tr("connect all relays again", "alle Relays neu verbinden")),
        ("stats", tr("what the app holds in memory", "was die App im Speicher hält")),
        ("whoami", tr("the logged-in account", "das angemeldete Konto")),
        ("accounts", tr("which account does what: feed, mailboxes, state", "welches Konto was macht: Feed, Postfächer, Zustand")),
        ("resources [on|off]", tr("what the app uses now (on/off: the tile)", "was die App gerade verbraucht (on/off: die Kachel)")),
        ("version", tr("app version and system", "App-Version und System")),
        ("settings", tr("settings.json (secrets hidden)", "settings.json (Geheimnisse verborgen)")),
        ("theme <name>", tr("change the look (themes: list)", "Aussehen wechseln (themes: Liste)")),
        ("lang <code>", tr("language: en de es fr it pt ja zh ru el", "Sprache: en de es fr it pt ja zh ru el")),
        ("zoom <percent>", tr("zoom, e.g. zoom 125", "Zoom, z. B. zoom 125")),
        ("cache", tr("size of the picture cache", "Größe des Bilder-Caches")),
        ("cache clear", tr("delete the picture cache", "Bilder-Cache löschen")),
        ("config", tr("open the settings folder", "Einstellungsordner öffnen")),
        ("copy / save", tr("copy the log / save it as a file", "Log kopieren / als Datei speichern")),
        ("update [open|auto on|off]", tr("look for a new version (open: download page)", "nach neuer Version schauen (open: Download-Seite)")),
        ("addons [on|off <id>]", tr("list add-ons, switch them on or off", "Add-ons zeigen, ein- oder ausschalten")),
    ]
}

impl App {
    pub fn update_console(&mut self, msg: ConsoleMsg) -> Task<Message> {
        match msg {
            ConsoleMsg::Show => {
                if self.section != Section::Console {
                    self.media.back = Some(self.section);
                }
                self.leave_dm();
                self.section = Section::Console;
                if !self.console.greeted {
                    self.console.greeted = true;
                    out(tr("Fujin Air console. Type help for the commands, ↑/↓ for earlier ones, F12 opens and closes the console.", "Fujin-Air-Konsole. help zeigt die Befehle, ↑/↓ holt frühere zurück, F12 öffnet und schließt die Konsole."));
                }
                self.refresh_console(true);
                return iced::widget::operation::focus("console_input");
            }
            ConsoleMsg::Input(s) => {
                self.console.input = s;
                self.console.hist_pos = None;
            }
            ConsoleMsg::History(step) => {
                let h = &self.console.history;
                if h.is_empty() {
                    return Task::none();
                }
                let pos = match (self.console.hist_pos, step) {
                    (None, -1) => Some(h.len() - 1),
                    (None, _) => None,
                    (Some(p), -1) => Some(p.saturating_sub(1)),
                    (Some(p), _) if p + 1 < h.len() => Some(p + 1),
                    (Some(_), _) => None,
                };
                self.console.hist_pos = pos;
                self.console.input = pos.map(|p| h[p].clone()).unwrap_or_default();
                return iced::widget::operation::move_cursor_to_end("console_input");
            }
            ConsoleMsg::Submit => {
                let line = std::mem::take(&mut self.console.input);
                let line = line.trim().to_string();
                self.console.hist_pos = None;
                if line.is_empty() {
                    return Task::none();
                }
                if self.console.history.last() != Some(&line) {
                    self.console.history.push(line.clone());
                }
                push(Level::Cmd, "", line.clone());
                let task = self.run_command(&line);
                self.refresh_console(true);
                return task;
            }
            ConsoleMsg::Updated(res, quiet) => {
                self.settings.update_checked = nostr_sdk::prelude::Timestamp::now().as_secs();
                store::save_settings(&self.settings);
                match res {
                    Ok(latest) if latest.is_newer() => {
                        let line = format!("{} {} → {}", tr("New version:", "Neue Version:"), env!("CARGO_PKG_VERSION"), latest.version);
                        info("update", line.clone());
                        if quiet {
                            self.toast = Some((format!("⬆ {line} · F12: update"), std::time::Instant::now()));
                        } else {
                            out(line);
                            if !latest.date.is_empty() {
                                out(format!("{} {}", tr("Released:", "Erschienen:"), latest.date));
                            }
                            for l in latest.notes.lines() {
                                out(format!("  {l}"));
                            }
                            match latest.download() {
                                Some(url) => {
                                    out(format!("{} {url}", tr("Download:", "Download:")));
                                    if let Some(sum) = latest.sha256.get(crate::update::platform()) {
                                        out(format!("SHA-256 {sum}"));
                                    }
                                }
                                None => out(format!("{} {}", tr("No download for this system yet, see", "Noch kein Download für dieses System, siehe"), crate::update::PAGE_URL)),
                            }
                            out(tr("update open → download page in the browser", "update open → Download-Seite im Browser"));
                        }
                        self.console.latest = Some(latest);
                    }
                    Ok(latest) => {
                        debug("update", format!("up to date ({})", latest.version));
                        if !quiet {
                            out(format!("{} {}", tr("Up to date:", "Aktuell:"), env!("CARGO_PKG_VERSION")));
                        }
                    }
                    Err(e) => {
                        debug("update", format!("no update info: {e}"));
                        if !quiet {
                            out(format!("{} ({e})", tr("No version information on raijinhub.com yet", "Noch keine Versionsangabe auf raijinhub.com")));
                        }
                    }
                }
                self.refresh_console(true);
            }
            ConsoleMsg::Output(lines) => {
                for l in lines {
                    out(l);
                }
                self.refresh_console(true);
            }
            ConsoleMsg::Resources(s) => {
                self.resource_lines(&s).into_iter().for_each(out);
                self.refresh_console(true);
            }
            ConsoleMsg::Tick => self.refresh_console(false),
            ConsoleMsg::Pause(on) => {
                self.console.paused = on;
                self.refresh_console(true);
            }
            ConsoleMsg::Capture(n) => {
                set_capture(Level::from_u8(n));
                self.refresh_console(true);
            }
            ConsoleMsg::Filter(s) => {
                self.console.filter = s;
                self.refresh_console(true);
            }
            ConsoleMsg::Clear => {
                if let Ok(mut b) = BUF.lock() {
                    b.clear();
                }
                SEQ.fetch_add(1, Ordering::Relaxed);
                self.refresh_console(true);
            }
            ConsoleMsg::Copy => return iced::clipboard::write(self.console_text()),
            ConsoleMsg::Nip(num, res) => {
                self.console.nip_loading = None;
                match res {
                    Ok(body) => {
                        self.console.nip = Some((num, body));
                        out(format!("NIP-{num}: {}", tr("in the side panel, Esc or ✕ closes it", "im Seitenpanel, Esc oder ✕ schließt es")));
                    }
                    Err(e) => out(format!("NIP-{num}: {e}")),
                }
                self.refresh_console(true);
            }
            ConsoleMsg::NipClose => {
                self.console.nip = None;
                self.console.nip_loading = None;
                self.refresh_console(true);
            }
            ConsoleMsg::ToggleHelp => self.console.help_open = !self.console.help_open,
            ConsoleMsg::Insert(cmd) => {
                // "theme <name>" → "theme ", ready to type the rest.
                let base = cmd.split(['<', '/']).next().unwrap_or("").trim_end().to_string();
                self.console.input = if cmd.contains('<') { format!("{base} ") } else { base };
                return Task::batch([iced::widget::operation::focus("console_input"), iced::widget::operation::move_cursor_to_end("console_input")]);
            }
        }
        Task::none()
    }

    /// Takes the newest lines from the buffer (only when something changed).
    fn refresh_console(&mut self, force: bool) {
        let seq = SEQ.load(Ordering::Relaxed);
        if !force && (self.console.paused || seq == self.console.seen) {
            return;
        }
        self.console.seen = seq;
        let needle = self.console.filter.trim().to_lowercase();
        let Ok(buf) = BUF.lock() else { return };
        let mut lines: Vec<Line> = buf
            .iter()
            .rev()
            .filter(|l| needle.is_empty() || l.level >= Level::Cmd || l.text.to_lowercase().contains(&needle) || l.target.to_lowercase().contains(&needle))
            .take(SHOW)
            .cloned()
            .collect();
        lines.reverse();
        self.console.lines = lines;
    }

    fn console_text(&self) -> String {
        let Ok(buf) = BUF.lock() else { return String::new() };
        buf.iter().map(format_line).collect::<Vec<_>>().join("\n")
    }

    /// Is the console page open and following the log?
    pub fn console_live(&self) -> bool {
        self.section == Section::Console && !self.console.paused
    }

    fn run_command(&mut self, line: &str) -> Task<Message> {
        let mut words = line.split_whitespace();
        let cmd = words.next().unwrap_or("").to_lowercase();
        let rest: Vec<&str> = words.collect();
        let arg = rest.join(" ");
        match cmd.as_str() {
            "help" | "?" | "hilfe" => {
                for (c, what) in commands() {
                    out(format!("  {c:<36} {what}"));
                }
                for a in crate::addons::all().into_iter().filter(|a| self.settings.addons.iter().any(|x| x == a.id)) {
                    out(format!("{} ({})", a.name, a.id));
                    for (c, what) in a.commands {
                        out(format!("  {c:<36} {what}"));
                    }
                }
                out(tr("Keys: ↑/↓ earlier commands · Enter run · F12 open/close · Esc back", "Tasten: ↑/↓ frühere Befehle · Enter ausführen · F12 öffnen/schließen · Esc zurück"));
            }
            "clear" | "cls" => return Task::done(Message::Console(ConsoleMsg::Clear)),
            "logs" | "log" | "level" => match Level::parse(&arg.to_lowercase()) {
                Some(l) => {
                    set_capture(l);
                    out(format!("{} {}", tr("Logging from now on:", "Ab jetzt geloggt:"), arg.to_lowercase()));
                }
                None => out(format!("{} {}", tr("Now:", "Jetzt:"), Level::from_u8(CAPTURE.load(Ordering::Relaxed)).label())),
            },
            "libs" => {
                let on = matches!(arg.as_str(), "on" | "an" | "1" | "true");
                ALL_LIBS.store(on, Ordering::Relaxed);
                tracing::callsite::rebuild_interest_cache();
                out(if on { tr("Chatty libraries are logged too.", "Gesprächige Bibliotheken werden mitgeloggt.") } else { tr("Chatty libraries: warnings and errors only.", "Gesprächige Bibliotheken: nur Warnungen und Fehler.") });
            }
            "filter" | "grep" => {
                self.console.filter = arg.clone();
                out(if arg.is_empty() { tr("Filter off.", "Filter aus.").to_string() } else { format!("{} \"{arg}\"", tr("Filter:", "Filter:")) });
            }
            "pause" | "stop" => self.console.paused = true,
            "go" | "follow" | "weiter" => self.console.paused = false,
            "relays" => return Task::perform(net::relay_report(), |l| Message::Console(ConsoleMsg::Output(l))),
            "reconnect" => {
                out(tr("Connecting all relays again …", "Alle Relays werden neu verbunden …"));
                return Task::perform(net::reconnect_all(), |l| Message::Console(ConsoleMsg::Output(l)));
            }
            "stats" => {
                let chats: usize = self.chats.values().map(Vec::len).sum();
                let dms: usize = self.dms.values().map(Vec::len).sum();
                out(format!("{}: {}", tr("Notes", "Notizen"), self.notes.len()));
                out(format!("{}: {} ({} {})", tr("Group messages", "Gruppen-Nachrichten"), chats, self.chats.len(), tr("groups", "Gruppen")));
                out(format!("{}: {} ({} {})", tr("Direct messages", "Direktnachrichten"), dms, self.dms.len(), tr("chats", "Chats")));
                out(format!("{}: {}", tr("Profiles", "Profile"), self.profiles.len()));
                out(format!("{}: {} · {}: {}", tr("Saved groups", "Gespeicherte Gruppen"), self.saved.len(), tr("Relays in the rail", "Relays in der Leiste"), self.rail.len()));
                if let Some(mb) = memory_mb() {
                    out(format!("{}: {mb:.0} MB", tr("Memory", "Arbeitsspeicher")));
                }
                out(format!("{}: {}", tr("Log lines", "Log-Zeilen"), BUF.lock().map(|b| b.len()).unwrap_or(0)));
            }
            "whoami" => match self.me() {
                Some(pk) => {
                    out(format!("{} ({})", self.name(&pk), nostr_sdk::prelude::ToBech32::to_bech32(&pk).unwrap_or_default()));
                    out(if !self.can_sign() { tr("read-only (npub)", "nur lesen (npub)") } else if net::is_remote() { tr("signs with a signer app (NIP-46)", "signiert mit einer Signer-App (NIP-46)") } else { tr("key on this computer", "Schlüssel auf diesem Computer") });
                }
                None => out(tr("Not logged in.", "Nicht angemeldet.")),
            },
            "accounts" | "konten" => self.account_lines().into_iter().for_each(out),
            "resources" | "ressourcen" | "res" => match arg.as_str() {
                "on" | "an" => return Task::done(Message::Resources(crate::resources::ResourceMsg::Show(true))),
                "off" | "aus" => return Task::done(Message::Resources(crate::resources::ResourceMsg::Show(false))),
                _ => return Task::perform(measure(), |s| Message::Console(ConsoleMsg::Resources(Box::new(s)))),
            },
            "version" | "ver" | "system" => {
                out(format!("Fujin Air Desktop {} · {} {}", env!("CARGO_PKG_VERSION"), std::env::consts::OS, std::env::consts::ARCH));
                out(format!("{}: {}", tr("Features", "Funktionen"), [("calls", crate::calls::AVAILABLE), ("media", cfg!(feature = "media"))].iter().filter(|(_, on)| *on).map(|(n, _)| *n).collect::<Vec<_>>().join(", ")));
                return iced::system::information().map(|i| Message::Console(ConsoleMsg::Output(system_lines(&i))));
            }
            "settings" => {
                let mut v = serde_json::to_value(&self.settings).unwrap_or_default();
                if let Some(o) = v.as_object_mut()
                    && o.get("translate_key").is_some_and(|k| !k.is_null())
                {
                    o.insert("translate_key".into(), "••••".into());
                }
                for l in serde_json::to_string_pretty(&v).unwrap_or_default().lines() {
                    out(l.to_string());
                }
            }
            "themes" => out(style::LOOKS.iter().map(|l| l.id).collect::<Vec<_>>().join(" ")),
            "theme" => match style::LOOKS.iter().find(|l| l.id == arg) {
                Some(l) => return Task::done(Message::SetTheme(l.id)),
                None => out(format!("{} {}", tr("Themes:", "Themen:"), style::LOOKS.iter().map(|l| l.id).collect::<Vec<_>>().join(" "))),
            },
            "lang" | "sprache" => match i18n::LANGS.iter().find(|(c, _)| *c == arg) {
                Some((code, _)) => return Task::done(Message::SetLanguage(Some(code))),
                None if arg == "auto" => return Task::done(Message::SetLanguage(None)),
                None => out(format!("{} auto {}", tr("Languages:", "Sprachen:"), i18n::LANGS.iter().map(|(c, _)| *c).collect::<Vec<_>>().join(" "))),
            },
            "zoom" => match arg.trim_end_matches('%').parse::<f32>() {
                Ok(p) if (60.0..=200.0).contains(&p) => {
                    self.settings.zoom = Some(p / 100.0);
                    store::save_settings(&self.settings);
                    out(format!("Zoom {p:.0} %"));
                }
                _ => out(tr("zoom 60 … 200, e.g. zoom 125", "zoom 60 … 200, z. B. zoom 125")),
            },
            "cache" => {
                let dir = cache_dir();
                if arg == "clear" {
                    let n = dir.as_ref().map(|d| clear_dir(&d.join("images"))).unwrap_or(0);
                    out(format!("{} {n} {}", tr("Deleted", "Gelöscht:"), tr("files.", "Dateien.")));
                } else {
                    let (n, bytes) = dir.as_ref().map(|d| dir_size(&d.join("images"))).unwrap_or((0, 0));
                    out(format!("{}: {n} {} · {:.1} MB", tr("Picture cache", "Bilder-Cache"), tr("files", "Dateien"), bytes as f64 / 1_048_576.0));
                    if let Some(d) = dir {
                        out(d.join("images").display().to_string());
                    }
                }
            }
            "config" => {
                if let Some(d) = directories::ProjectDirs::from("com", "raijin", "fujin-air") {
                    let path = d.config_dir().to_path_buf();
                    out(path.display().to_string());
                    open_path(&path);
                }
            }
            "copy" => {
                out(tr("Log copied.", "Log kopiert."));
                return iced::clipboard::write(self.console_text());
            }
            "save" => {
                let text = self.console_text();
                return Task::perform(save_log(text), |l| Message::Console(ConsoleMsg::Output(l)));
            }
            "update" => match rest.as_slice() {
                ["open"] => {
                    let url = self.console.latest.as_ref().and_then(|l| l.download().cloned()).unwrap_or_else(|| crate::update::PAGE_URL.to_string());
                    return Task::done(Message::OpenLink(url));
                }
                ["auto", on] => {
                    self.settings.update_check_off = !matches!(*on, "on" | "an" | "1");
                    store::save_settings(&self.settings);
                    out(if !self.settings.update_check_off { tr("Looks for new versions once a day.", "Schaut einmal am Tag nach neuen Versionen.") } else { tr("No automatic look for new versions.", "Kein automatisches Nachschauen nach neuen Versionen.") });
                }
                _ => {
                    out(format!("{} {} · {}", tr("This is version", "Das ist Version"), env!("CARGO_PKG_VERSION"), crate::update::LATEST_URL));
                    return Task::perform(crate::update::check(), |r| Message::Console(ConsoleMsg::Updated(r, false)));
                }
            },
            "addons" | "addon" | "plugins" => {
                let all = crate::addons::all();
                match rest.as_slice() {
                    [on @ ("on" | "off"), id] => match all.iter().find(|a| a.id == *id) {
                        Some(a) => {
                            self.settings.addons.retain(|x| x != id);
                            if *on == "on" {
                                self.settings.addons.push(id.to_string());
                            }
                            store::save_settings(&self.settings);
                            out(format!("{} {}", a.name, if *on == "on" { tr("is on.", "ist an.") } else { tr("is off.", "ist aus.") }));
                            if *on == "on" {
                                for (c, what) in &a.commands {
                                    out(format!("  {c:<36} {what}"));
                                }
                            }
                        }
                        None => out(format!("{} {id}", tr("No such add-on:", "Kein solches Add-on:"))),
                    },
                    _ => {
                        for a in &all {
                            let on = self.settings.addons.iter().any(|x| x == a.id);
                            out(format!("  [{}] {:<10} {} — {}", if on { "x" } else { " " }, a.id, a.name, a.about));
                        }
                        out(tr("addons on <id> / addons off <id>. Add-ons come only from RaijinHub; ideas as a pull request.", "addons on <id> / addons off <id>. Add-ons kommen nur von RaijinHub; Ideen als Pull-Request."));
                    }
                }
            }
            c if crate::addons::owner(c).is_some() => {
                let id = crate::addons::owner(c).unwrap_or_default();
                if !self.settings.addons.iter().any(|x| x == id) {
                    out(format!("{} addons on {id}", tr("This command comes with an add-on:", "Dieser Befehl gehört zu einem Add-on:")));
                    return Task::none();
                }
                match c {
                    "decode" => crate::addons::decode(&arg).into_iter().for_each(out),
                    "encode" => crate::addons::encode(&rest).into_iter().for_each(out),
                    "nip" => {
                        let num = arg.trim().parse::<u32>().unwrap_or(0);
                        if !(1..=99).contains(&num) {
                            out(format!("{} 1 … 99, e.g. nip 29", tr("Number:", "Nummer:")));
                            return Task::none();
                        }
                        if self.console.nip.as_ref().is_some_and(|(n, _)| *n == num) {
                            out(format!("NIP-{num} {}", tr("is already open in the side panel", "steht schon im Seitenpanel")));
                            return Task::none();
                        }
                        self.console.nip_loading = Some(num);
                        out(format!("{} NIP-{num} …", tr("Fetching", "Lade")));
                        return Task::perform(net::fetch_nip(num), move |r| Message::Console(ConsoleMsg::Nip(num, r)));
                    }
                    "nip05" => return self.nip05(&arg),
                    "publish" => {
                        let p = match crate::addons::parse_publish(&rest) {
                            Ok(p) => p,
                            Err(usage) => {
                                out(usage);
                                return Task::none();
                            }
                        };
                        if !self.can_sign() {
                            out(tr("Publishing needs a signing key (npub is read-only).", "Zum Senden braucht die App einen Signier-Schlüssel (npub liest nur)."));
                            return Task::none();
                        }
                        let kind = p.kind;
                        let content = p.content;
                        let tags = p.tags;
                        let dry = p.dry;
                        return Task::perform(async move {
                            let mut builder = nostr_sdk::prelude::EventBuilder::new(nostr_sdk::prelude::Kind::Custom(kind), content);
                            for (k, v) in tags {
                                builder = builder.tags([nostr_sdk::prelude::Tag::custom(k, [v])]);
                            }
                            if dry {
                                match net::sign_raw(builder).await {
                                    Ok(e) => {
                                        let mut lines = vec![format!("{} {}", tr("Signed (not sent):", "Signiert (nicht gesendet):"), nostr_sdk::prelude::ToBech32::to_bech32(&e.id).unwrap_or_default())];
                                        lines.extend(serde_json::to_string_pretty(&e).unwrap_or_default().lines().map(str::to_string));
                                        lines
                                    }
                                    Err(e) => vec![format!("{} {e}", tr("Signing failed:", "Signieren schlug fehl:"))],
                                }
                            } else {
                                match net::publish_raw(builder).await {
                                    Ok((e, relays)) => {
                                        let mut lines = vec![format!("{} {} {}", tr("Sent to", "Gesendet an"), relays.len(), tr("relays:", "Relays:"))];
                                        lines.extend(relays.iter().map(|r| format!("  {r}")));
                                        lines.push(format!("note {}", nostr_sdk::prelude::ToBech32::to_bech32(&e.id).unwrap_or_default()));
                                        lines
                                    }
                                    Err(e) => vec![format!("{} {e}", tr("Not sent:", "Nicht gesendet:"))],
                                }
                            }
                        }, |lines| Message::Console(ConsoleMsg::Output(lines)));
                    }
                    _ => match crate::addons::target(c, &arg) {
                        Ok((filter, mut relays)) => {
                            relays.extend(self.feed_relays());
                            relays.dedup();
                            out(tr("Asking the relays …", "Frage die Relays …"));
                            return Task::perform(net::fetch_general(vec![filter], relays), |evs| Message::Console(ConsoleMsg::Output(crate::addons::show(evs))));
                        }
                        Err(usage) => out(usage),
                    },
                }
            }
            "exit" | "quit" | "back" => return Task::done(Message::Media(crate::media_ui::MediaMsg::Back)),
            _ => out(format!("{} {cmd} — help", tr("Unknown command:", "Unbekannter Befehl:"))),
        }
        Task::none()
    }

    /// The NIP-05 identity file for a domain (the console's `nip05`).
    fn nip05(&self, address: &str) -> Task<Message> {
        let Some(me) = self.me() else {
            out(tr("Not logged in.", "Nicht angemeldet."));
            return Task::none();
        };
        let npub = nostr_sdk::prelude::ToBech32::to_bech32(&me).unwrap_or_default();
        let address = if address.is_empty() {
            self.profiles.get(&me).and_then(|m| m.nip05.clone()).unwrap_or_default()
        } else {
            address.to_string()
        };
        let Some((local, domain)) = address.split_once('@') else {
            out(tr("nip05 [user@domain.com]: an address with @ is needed (empty: the account's own NIP-05).", "nip05 [user@domain.com]: es braucht eine Adresse mit @ (leer: die eigene NIP-05 des Kontos)."));
            return Task::none();
        };
        if domain.is_empty() {
            out(tr("nip05 [user@domain.com]: the domain is empty.", "nip05 [user@domain.com]: die Domain ist leer."));
            return Task::none();
        }
        let local = if local.is_empty() { "_" } else { local };
        let json = serde_json::to_string_pretty(&serde_json::json!({ "names": { local: npub } })).unwrap_or_default();
        for line in json.lines() {
            out(line.to_string());
        }
        out(format!("https://{domain}/.well-known/nostr.json"));
        out(tr("Serve this file there (queried with ?name=user). Copied to the clipboard.", "Diese Datei dort ausliefern (Abfrage mit ?name=user). In die Zwischenablage kopiert."));
        iced::clipboard::write(json)
    }

    pub fn view_console(&self) -> Element<'_, Message> {
        let c = &self.console;
        let current = CAPTURE.load(Ordering::Relaxed);
        let chip = |label: &'static str, n: u8| -> Element<'_, Message> {
            button(text(label).size(12).font(Font::MONOSPACE).color(if current == n { if light() { Color::WHITE } else { Color::BLACK } } else { Level::from_u8(n).color() }))
                .padding([4, 9])
                .style(move |_: &Theme, status| {
                    let on = current == n;
                    let base = Level::from_u8(n).color();
                    button::Style {
                        background: Some(if on { base.into() } else { Color { a: if matches!(status, button::Status::Hovered) { 0.18 } else { 0.08 }, ..base }.into() }),
                        border: iced::Border { radius: 6.0.into(), width: 1.0, color: Color { a: 0.4, ..base } },
                        ..Default::default()
                    }
                })
                .on_press(Message::Console(ConsoleMsg::Capture(n)))
                .into()
        };
        let tool = |label: String, msg: ConsoleMsg, on: bool| -> Element<'_, Message> {
            button(icons::labelled(label, 12.0)).padding([5, 10]).style(style::tab(on)).on_press(Message::Console(msg)).into()
        };
        let bar = row![
            chip("ERR", 1),
            chip("WRN", 2),
            chip("INF", 3),
            chip("DBG", 4),
            chip("TRC", 5),
            space().width(8),
            text_input(tr("Filter …", "Filter …"), &c.filter).on_input(|s| Message::Console(ConsoleMsg::Filter(s))).size(13).padding([5, 8]).width(200).style(style::input),
            space().width(Length::Fill),
            tool(if c.paused { tr("▶ Live", "▶ Live").into() } else { tr("⏸ Pause", "⏸ Pause").into() }, ConsoleMsg::Pause(!c.paused), c.paused),
            tool(tr("📋 Copy", "📋 Kopieren").into(), ConsoleMsg::Copy, false),
            tool(tr("🗑 Clear", "🗑 Leeren").into(), ConsoleMsg::Clear, false),
            tool(tr("? Help", "? Hilfe").into(), ConsoleMsg::ToggleHelp, c.help_open),
        ]
        .spacing(4)
        .align_y(Alignment::Center);

        let mut log = Column::new().spacing(1).padding([10, 14]);
        if c.lines.is_empty() {
            log = log.push(text(tr("No lines yet.", "Noch keine Zeilen.")).font(Font::MONOSPACE).size(13).color(dim()));
        }
        for l in &c.lines {
            log = log.push(view_line(l));
        }
        let screen = container(kinetic::chat(vscroll(log).anchor_bottom().width(Length::Fill).height(Length::Fill)))
            .width(Length::Fill)
            .height(Length::Fill)
            .style(|_: &Theme| container::Style { background: Some(screen_bg().into()), border: iced::Border { radius: 10.0.into(), width: 1.0, color: edge() }, ..Default::default() });

        let prompt = container(
            row![
                text("fujin ❯").font(Font::MONOSPACE).size(14).color(Level::Cmd.color()),
                text_input(tr("command, e.g. help", "Befehl, z. B. help"), &c.input)
                    .id("console_input")
                    .on_input(|s| Message::Console(ConsoleMsg::Input(s)))
                    .on_submit(Message::Console(ConsoleMsg::Submit))
                    .font(Font::MONOSPACE)
                    .size(14)
                    .padding([6, 8])
                    .style(|_: &Theme, _| text_input::Style {
                        background: Color::TRANSPARENT.into(),
                        border: iced::Border::default(),
                        icon: Level::Out.color(),
                        placeholder: dim(),
                        value: Level::Out.color(),
                        selection: Color { a: 0.3, ..Level::Cmd.color() },
                    }),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        )
        .padding([4, 12])
        .style(|_: &Theme| container::Style { background: Some(prompt_bg().into()), border: iced::Border { radius: 10.0.into(), width: 1.0, color: Color { a: 0.35, ..Level::Cmd.color() } }, ..Default::default() });

        let main = column![bar, screen, prompt].spacing(10).padding([14, 18]).width(Length::Fill).height(Length::Fill);
        let mut body = row![main];
        if c.nip.is_some() || c.nip_loading.is_some() {
            body = body.push(self.console_nip());
        } else if c.help_open {
            body = body.push(self.console_help());
        }
        let state = text(if c.paused { tr("paused", "angehalten") } else { tr("● live", "● live") }).size(12).color(if c.paused { style::muted() } else { Level::Info.color() });
        // Who is signed in: the main account and how many mailboxes beside it.
        let mut right = row![].spacing(12).align_y(Alignment::Center);
        if let Some(me) = self.me() {
            let more = self.mail.extras.len();
            let who = if more == 0 { self.account_name(&me) } else { format!("{} + {more} {}", self.account_name(&me), tr("more for messages", "weitere für Nachrichten")) };
            right = right.push(button(text(who).size(12)).padding([3, 10]).style(style::ghost).on_press(Message::Console(ConsoleMsg::Insert("accounts".into()))));
        }
        let head = page_header(icons::Line::Console, tr("Console · Geek mode", "Konsole · Geek-Modus"), right.push(state).into());
        container(column![head, body]).width(Length::Fill).height(Length::Fill).style(style::main_bg).into()
    }

    /// A NIP specification in the side panel (the console's `nip`).
    fn console_nip(&self) -> Element<'_, Message> {
        let c = &self.console;
        let (head, md) = match (&c.nip, c.nip_loading) {
            (Some((num, body)), _) => (format!("NIP-{num}"), body.as_str()),
            (None, Some(num)) => (format!("NIP-{num} …"), ""),
            _ => (String::new(), ""),
        };
        let mut col = Column::new().spacing(8).padding([14, 16]);
        col = col.push(
            row![
                text(head).font(Font::MONOSPACE).size(14).color(Level::Cmd.color()),
                space().width(Length::Fill),
                button(icons::line(icons::Line::Close, 16.0)).style(style::ghost).on_press(Message::Console(ConsoleMsg::NipClose)),
            ]
            .align_y(Alignment::Center),
        );
        if md.is_empty() {
            col = col.push(text(tr("Fetching…", "Wird geladen …")).size(12).color(dim()));
        } else {
            let lines: Vec<Element<'_, Message>> = md.lines().map(|l| text(l).font(Font::MONOSPACE).size(12).color(body()).into()).collect();
            col = col.push(kinetic::kinetic(vscroll(Column::with_children(lines).spacing(1)).height(Length::Fill)));
        }
        container(col).width(640).height(Length::Fill).style(style::panel_bg).into()
    }

    /// The small help on the right: every command, a click puts it into the line.
    fn console_help(&self) -> Element<'_, Message> {
        let mut col = Column::new().spacing(2).padding([14, 12]);
        col = col.push(text(tr("COMMANDS", "BEFEHLE")).size(11).font(style::MANROPE_BOLD).color(style::muted()));
        col = col.push(space().height(4));
        for (c, what) in commands() {
            let item = column![text(c).font(Font::MONOSPACE).size(12).color(Level::Cmd.color()), text(what).size(11).color(style::soft())].spacing(1);
            col = col.push(mouse_area(container(item).padding([5, 8]).width(Length::Fill)).on_press(Message::Console(ConsoleMsg::Insert(c.to_string()))).interaction(iced::mouse::Interaction::Pointer));
        }
        // Commands of switched-on add-ons.
        for a in crate::addons::all().into_iter().filter(|a| self.settings.addons.iter().any(|x| x == a.id)) {
            col = col.push(space().height(6));
            col = col.push(text(a.name.to_uppercase()).size(11).font(style::MANROPE_BOLD).color(style::muted()));
            for (c, what) in a.commands {
                let item = column![text(c).font(Font::MONOSPACE).size(12).color(Level::Cmd.color()), text(what).size(11).color(style::soft())].spacing(1);
                col = col.push(mouse_area(container(item).padding([5, 8]).width(Length::Fill)).on_press(Message::Console(ConsoleMsg::Insert(c.to_string()))).interaction(iced::mouse::Interaction::Pointer));
            }
        }
        col = col.push(space().height(8));
        col = col.push(text(tr("↑/↓ earlier commands · F12 open/close", "↑/↓ frühere Befehle · F12 öffnen/schließen")).size(11).color(style::muted()));
        container(kinetic::kinetic(vscroll(col).height(Length::Fill))).width(300).height(Length::Fill).style(style::panel_bg).into()
    }
}

fn light() -> bool {
    style::look().light
}

fn screen_bg() -> Color {
    if light() { Color::from_rgb8(0xFB, 0xFA, 0xFD) } else { Color::from_rgb8(0x0C, 0x0A, 0x12) }
}

fn prompt_bg() -> Color {
    if light() { Color::from_rgb8(0xF3, 0xEF, 0xF8) } else { Color::from_rgb8(0x14, 0x11, 0x1C) }
}

fn edge() -> Color {
    if light() { Color::from_rgba8(0, 0, 0, 0.10) } else { Color::from_rgba8(255, 255, 255, 0.08) }
}

/// Times and other quiet parts of a line.
fn dim() -> Color {
    if light() { Color::from_rgb8(0x8E, 0x86, 0x9E) } else { Color::from_rgb8(0x6F, 0x67, 0x82) }
}

/// Where a line comes from (nostr_sdk::relay …).
fn origin() -> Color {
    if light() { Color::from_rgb8(0x6E, 0x65, 0x85) } else { Color::from_rgb8(0x8C, 0x82, 0xA8) }
}

/// The text of an ordinary line.
fn body() -> Color {
    if light() { Color::from_rgb8(0x2A, 0x24, 0x38) } else { Color::from_rgb8(0xD8, 0xD2, 0xE6) }
}

fn clock(ms: u64) -> String {
    // Local time of day (hh:mm:ss.mmm).
    let secs = (ms / 1000) as i64;
    let offset = chrono_offset();
    let day = (secs + offset).rem_euclid(86_400);
    format!("{:02}:{:02}:{:02}.{:03}", day / 3600, day / 60 % 60, day % 60, ms % 1000)
}

/// Seconds east of UTC, from the system (no time zone crate).
fn chrono_offset() -> i64 {
    use std::sync::OnceLock;
    static OFFSET: OnceLock<i64> = OnceLock::new();
    *OFFSET.get_or_init(|| {
        if cfg!(unix)
            && let Ok(out) = std::process::Command::new("date").arg("+%z").output()
        {
            let s = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if s.len() == 5 {
                let sign = if s.starts_with('-') { -1 } else { 1 };
                let h: i64 = s[1..3].parse().unwrap_or(0);
                let m: i64 = s[3..5].parse().unwrap_or(0);
                return sign * (h * 3600 + m * 60);
            }
        }
        0
    })
}

fn format_line(l: &Line) -> String {
    match l.level {
        Level::Cmd => format!("{} > {}", clock(l.at), l.text),
        Level::Out => format!("{}   {}", clock(l.at), l.text),
        _ => format!("{} {} {} {}", clock(l.at), l.level.label(), l.target, l.text),
    }
}

fn view_line(l: &Line) -> Element<'_, Message> {
    use iced::widget::span;
    let mono = Font::MONOSPACE;
    let spans = match l.level {
        Level::Cmd => vec![span(format!("{} ", clock(l.at))).color(dim()), span(format!("❯ {}", l.text)).color(Level::Cmd.color())],
        Level::Out => vec![span(format!("{}   ", clock(l.at))).color(dim()), span(l.text.clone()).color(Level::Out.color())],
        lv => vec![
            span(format!("{} ", clock(l.at))).color(dim()),
            span(format!("{} ", lv.label())).color(lv.color()),
            span(format!("{} ", l.target)).color(origin()),
            span(l.text.clone()).color(if lv <= Level::Warn { lv.color() } else { body() }),
        ],
    };
    iced::widget::rich_text(spans).on_link_click(iced::never).font(mono).size(12.5).wrapping(text::Wrapping::WordOrGlyph).into()
}

fn memory_mb() -> Option<f64> {
    // Linux: resident pages from /proc.
    let statm = std::fs::read_to_string("/proc/self/statm").ok()?;
    let pages: f64 = statm.split_whitespace().nth(1)?.parse().ok()?;
    Some(pages * 4096.0 / 1_048_576.0)
}

/// One second of measuring, for `resources` without the tile.
async fn measure() -> crate::resources::Sample {
    let _ = crate::resources::sample().await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    crate::resources::sample().await
}

/// Files and bytes of the picture cache.
pub fn picture_cache_size() -> (usize, u64) {
    cache_dir().map(|d| dir_size(&d.join("images"))).unwrap_or((0, 0))
}

fn cache_dir() -> Option<std::path::PathBuf> {
    directories::ProjectDirs::from("com", "raijin", "fujin-air").map(|d| d.cache_dir().to_path_buf())
}

fn dir_size(dir: &std::path::Path) -> (usize, u64) {
    let Ok(entries) = std::fs::read_dir(dir) else { return (0, 0) };
    entries.flatten().filter_map(|e| e.metadata().ok()).filter(|m| m.is_file()).fold((0, 0), |(n, b), m| (n + 1, b + m.len()))
}

fn clear_dir(dir: &std::path::Path) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else { return 0 };
    entries.flatten().filter(|e| e.path().is_file() && std::fs::remove_file(e.path()).is_ok()).count()
}

fn open_path(path: &std::path::Path) {
    let _ = if cfg!(windows) {
        std::process::Command::new("explorer").arg(path).spawn()
    } else if cfg!(target_os = "macos") {
        std::process::Command::new("open").arg(path).spawn()
    } else {
        std::process::Command::new("xdg-open").arg(path).spawn()
    };
}

/// Saves the log next to the other app files, in the cache folder.
async fn save_log(text: String) -> Vec<String> {
    let Some(dir) = cache_dir() else { return vec![tr("No folder to save into.", "Kein Ordner zum Speichern.").into()] };
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join(format!("fujin-air-log-{}.txt", now_ms() / 1000));
    match std::fs::write(&path, text) {
        Ok(()) => vec![format!("{} {}", tr("Saved:", "Gespeichert:"), path.display())],
        Err(e) => vec![format!("{} {e}", tr("Could not save:", "Speichern ging nicht:"))],
    }
}

/// Wait between two looks at the buffer while the console is open.
pub const TICK: Duration = Duration::from_millis(250);

/// Graphics and system details (renderer, adapter, OS) for `version`.
pub fn system_lines(i: &iced::system::Information) -> Vec<String> {
    vec![
        format!("{}: {} · {}", tr("Graphics", "Grafik"), i.graphics_backend, i.graphics_adapter),
        format!(
            "{}: {} {} · {} ({} {})",
            tr("System", "System"),
            i.system_name.clone().unwrap_or_default(),
            i.system_version.clone().unwrap_or_default(),
            i.cpu_brand,
            i.cpu_cores.unwrap_or(0),
            tr("cores", "Kerne")
        ),
    ]
}
