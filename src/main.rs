#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]
//! Fujin Air for the desktop: a Discord-like client for relay-based Nostr
//! groups (NIP-29). Four columns: relays, groups and channels of the chosen
//! relay, the chat, and its members.

mod anim;
mod call_ui;
mod screen_ui;
mod calls;
mod compose;
mod console;
mod inline_video;
mod addons;
mod zap;
mod update;
mod discover;
mod dm_route;
mod draft;
mod cursor;
mod feed;
mod fonts;
mod groups;
mod i18n;
mod icons;
mod people;
mod network_ui;
mod tray;
mod kinetic;
mod mascot;
mod red;
mod resources;
mod search;
mod mailbox;
mod marquee;
mod media;
mod media_ui;
mod net;
mod player;
mod snip;
mod snip_edit;
mod store;
mod style;
mod translate;
mod ui;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::OnceLock;
use std::time::Duration;

use icons::Line;
use iced::widget::{
    button, column, container, image, mouse_area, row, scrollable, space, svg, text, text_editor, text_input, Column, Row,
};
use iced::{Alignment, Element, Length, Subscription, Task, Theme};
use nostr_sdk::prelude::*;

use groups::{GroupMeta, GroupRef};
use compose::{Piece, Token};
use media::Fit;
use net::{AccountData, DeliveryReport, Dm, DmDraft, DmFile, DmState, EmojiSet, Hop, NetEvent, Outgoing, RelayInfo, Session};

const ICON_PNG: &[u8] = include_bytes!("../assets/images/icon.png");
const CHAT_LIMIT: usize = 200;
/// Unread counting looks back at most this far.
const UNREAD_WINDOW: u64 = 14 * 24 * 3600;
/// Quick picks in the emoji picker.
/// Zoom levels for Ctrl + / Ctrl -.
const ZOOM_STEPS: [f32; 11] = [0.6, 0.7, 0.8, 0.9, 1.0, 1.1, 1.25, 1.4, 1.6, 1.8, 2.0];
/// Notes longer than this (characters) are cut in feeds; "Read more" shows all.
const LONG_NOTE: usize = 700;
/// Width of the right-click menu.
const MENU_WIDTH: f32 = 250.0;
const QUICK_EMOJI: [&str; 16] = ["👍", "😍", "😂", "🔥", "🎉", "🙏", "😮", "😢", "👀", "🚀", "💯", "🤙", "😁", "🤔", "👏", "💜"];

pub fn main() -> iced::Result {
    #[cfg(all(windows, feature = "media"))]
    bundled_gstreamer();
    #[cfg(windows)]
    let software = software_renderer_if_no_gpu();
    // First: everything logged from here on shows in the console (F12).
    console::init();
    #[cfg(windows)]
    if let Some(adapter) = software {
        console::info("start", format!("no graphics card, only {adapter}: drawing with tiny-skia"));
    }
    fonts::use_bitmap_emoji();
    fonts::use_real_serif();
    fonts::use_variable_korean();
    // A daemon, not a one-window application: the window can close while
    // Fujin Air keeps running in the tray (Wayland cannot hide windows).
    iced::daemon(App::boot, App::step, App::view_window)
        .title(|app: &App, _: iced::window::Id| app.title())
        .subscription(App::subscription)
        .theme(|app: &App, _: iced::window::Id| app.theme())
        .scale_factor(|app: &App, _: iced::window::Id| app.scale_factor())
        .font(include_bytes!("../assets/fonts/Manrope_400Regular.ttf").as_slice())
        .font(include_bytes!("../assets/fonts/Manrope_600SemiBold.ttf").as_slice())
        // Bold (Markdown **bold** and titles in the reading view).
        .font(include_bytes!("../assets/fonts/Manrope_700Bold.ttf").as_slice())
        .default_font(style::MANROPE)
        .run()
}

/// The main window. Its app id matches fujin-air.desktop, so GNOME shows the
/// right icon and name in the dock.
fn window_settings(zoom: f32) -> iced::window::Settings {
    // Sizes count in zoomed units: keep the window the same on screen.
    iced::window::Settings {
        size: iced::Size::new(1280.0 / zoom, 800.0 / zoom),
        min_size: Some(iced::Size::new(900.0 / zoom, 560.0 / zoom)),
        icon: iced::window::icon::from_file_data(ICON_PNG, None).ok(),
        exit_on_close_request: false,
        #[cfg(target_os = "linux")]
        platform_specific: iced::window::settings::PlatformSpecific { application_id: "fujin-air".into(), ..Default::default() },
        ..iced::window::Settings::default()
    }
}

/* ------------------------------------------------------------------ */
/* Language: English, or German when the system speaks German          */
/* ------------------------------------------------------------------ */

use i18n::tr;

/* ------------------------------------------------------------------ */
/* State                                                               */
/* ------------------------------------------------------------------ */

/// Section, dialog, menu open, toast text, floating video, picker (see `App::scene`).
type Scene = (Section, Option<std::mem::Discriminant<Overlay>>, bool, Option<String>, bool, Option<std::mem::Discriminant<Picker>>);

/// Which envelope of a message an id is (for its route).
#[derive(Debug, Clone, Copy, PartialEq)]
enum Envelope {
    /// A message from the other person.
    Incoming,
    /// My own copy of my message.
    MyCopy,
    /// My message's envelope for the other person.
    ForPeer,
}

/// A file of a private message: being fetched, on disk, or failed.
#[derive(Debug, Clone)]
enum FileState {
    Loading,
    Ready(std::path::PathBuf),
    Failed(String),
}

#[derive(Default)]
struct App {
    session: Option<Session>,
    login_input: String,
    login_error: Option<String>,
    /// A freshly created key, shown once so it can be saved.
    new_key: bool,

    profile: Option<Metadata>,
    saved: Vec<GroupRef>,
    group_list: Option<Event>,
    account_loaded: bool,

    rail: Vec<String>,
    relay: Option<String>,
    relay_subs: HashMap<String, SubscriptionId>,
    relay_refused: HashSet<String>,
    adding: bool,
    add_input: String,
    add_error: Option<String>,

    metas: HashMap<GroupRef, GroupMeta>,
    group: Option<GroupRef>,
    group_sub: Option<SubscriptionId>,
    chat_loading: bool,
    refused: HashSet<GroupRef>,
    chats: HashMap<GroupRef, Vec<Event>>,
    seen: HashSet<EventId>,
    reactions: HashMap<EventId, BTreeMap<String, HashSet<PublicKey>>>,
    members: HashMap<GroupRef, (u64, Vec<PublicKey>)>,
    admins: HashMap<GroupRef, (u64, Vec<PublicKey>)>,
    pending_join: HashSet<GroupRef>,
    /// Role names per group (kind 39003), for "make admin".
    roles: HashMap<GroupRef, Vec<String>>,
    /// Join requests seen per group (kind 9021): who and when.
    join_requests: HashMap<GroupRef, Vec<(PublicKey, u64)>>,
    /// Messages an admin deleted (kind 9005): never shown again.
    deleted: HashSet<EventId>,
    /// Invite code typed for a closed group.
    join_code: String,
    /// Pairing with a signer app: the nostrconnect:// link and its QR code.
    pairing: Option<(net::RemoteLogin, iced::widget::qr_code::Data)>,
    /// Waiting for the signer app to answer.
    connecting: bool,
    /// The saved signer login, kept for "connect again" when it did not answer.
    saved_remote: Option<net::RemoteLogin>,
    /// A message whose 🗑 was clicked once (the second click deletes).
    confirm_delete: Option<EventId>,

    profiles: HashMap<PublicKey, Metadata>,
    people: people::PeopleState,
    search: search::SearchState,
    network: network_ui::NetState,
    /// The main window, while it is open.
    window: Option<iced::window::Id>,
    /// A tray icon is showing (a tray host answered).
    tray_ready: bool,
    /// What the tray shows now (sent again only when it changes).
    tray_shown: Option<tray::TrayState>,
    /// "Still running in the tray" was said once this run.
    tray_told: bool,
    /// Started with --hidden or "start in the tray": no window until asked.
    start_hidden: bool,
    wanted: HashSet<PublicKey>,
    asked: HashSet<PublicKey>,

    /// Pictures by (fit, url): profile pictures, group and relay icons, emoji.
    images: HashMap<(Fit, String), Img>,
    image_queue: Vec<(Fit, String)>,
    relay_info: HashMap<String, RelayInfo>,
    /// Custom emoji used in reactions: ":code:" → picture.
    reaction_emoji: HashMap<String, String>,

    /// Read markers: up to when (unix seconds) each saved group has been seen.
    read: HashMap<GroupRef, u64>,
    read_dirty: bool,
    /// Live chat of the saved groups (for unread counters): one subscription
    /// per relay, or one per group on relays that refused the combined one
    /// (a single private group makes a relay refuse all of it).
    saved_subs: HashMap<String, Vec<SubscriptionId>>,
    saved_split: HashSet<String>,
    /// "New" line in the open chat: where reading stopped last time.
    divider: Option<(GroupRef, u64)>,

    /// The account's emoji sets (kind 10030 / 30030).
    emoji_sets: Vec<EmojiSet>,
    /// Custom emoji others used in each group: offered too.
    seen_emoji: HashMap<GroupRef, Vec<(String, String)>>,
    picker: Option<Picker>,
    /// People picked from the @ suggestions: "@Name" becomes their npub when sending.
    picked: Vec<(String, PublicKey)>,

    /// Which part of the app is open: relay groups, direct messages or feeds.
    section: Section,
    feed_tab: feed::Tab,
    /// Notes and reposts by id; the feeds hold ids, newest first.
    notes: HashMap<EventId, Event>,
    feeds: HashMap<feed::Tab, FeedState>,
    feed_composer: draft::Draft,
    feed_posting: bool,
    show_replies: bool,
    /// The open thread: the note clicked, the thread's root, the replies (oldest first).
    thread_target: Option<EventId>,
    thread_root: Option<EventId>,
    thread_sub: Option<SubscriptionId>,
    thread_ids: Vec<EventId>,
    /// Newest pictures of the muted videos playing in the thread / reader.
    inline_frames: HashMap<String, (u64, image::Handle)>,
    /// Uploaded inline frames (kept until the next one is ready, see frame_alloc).
    inline_allocs: HashMap<String, iced::widget::image::Allocation>,
    inline_pending: HashSet<String>,
    /// Feed videos on screen now, in the order they came into view.
    feed_videos: Vec<String>,
    /// Title and channel of YouTube videos by id; None while asked or unknown.
    youtube: HashMap<String, Option<(String, String)>>,
    /// Where each list was scrolled to (absolute y), to come back to it after
    /// a profile, the reader or a thread: leaving a page drops iced's own state.
    feed_offsets: HashMap<feed::Tab, f32>,
    profile_offset: Option<(PublicKey, f32)>,
    chat_offsets: HashMap<GroupRef, f32>,
    page_offsets: HashMap<Section, f32>,
    /// Right after a page change a rebuilt list reports offset 0: ignored
    /// until then, or it would overwrite the place to go back to.
    scroll_hold: Option<std::time::Instant>,
    /// Notes quoted with nostr:note/nevent, fetched for their quote cards.
    quoted: HashMap<EventId, Event>,
    quote_asked: HashSet<EventId>,
    thread_composer: draft::Draft,
    thread_sending: bool,
    reposted: HashSet<EventId>,
    confirm_new_contacts: bool,
    /// Direct messages by conversation partner, oldest first.
    dms: HashMap<PublicKey, Vec<Dm>>,
    /// The resource tile's measurements.
    resources: resources::ResourceState,
    /// More accounts, signed in for messages only (mailbox.rs).
    mail: mailbox::Mail,
    /// Inner messages already shown (rumor ids; NIP-04 event ids).
    dm_seen: HashSet<EventId>,
    /// Gift wraps (and NIP-04 events) already being opened.
    dm_wraps: HashSet<EventId>,
    /// Own messages no relay has taken yet: the wraps and the tries so far.
    dm_outbox: HashMap<EventId, (Outgoing, u32)>,
    /// Reactions per message: (who, emoji, custom emoji picture).
    dm_reactions: HashMap<EventId, Vec<(PublicKey, String, Option<String>)>>,
    /// The way each message took (dm_route.rs), saved now and then.
    routes: HashMap<EventId, dm_route::Route>,
    routes_dirty: bool,
    /// Relays an envelope came from before it was opened, and which message an envelope holds.
    wrap_seen: HashMap<EventId, Vec<String>>,
    wrap_msg: HashMap<EventId, (EventId, Envelope)>,
    /// Messages whose route details are open / being checked.
    route_open: HashSet<EventId>,
    route_checking: HashSet<EventId>,
    /// Files of private messages on this computer, by link.
    dm_files: HashMap<String, FileState>,
    /// "My GIFs": keywords and "share publicly" for the next own GIF.
    gif_words: String,
    gif_share: bool,
    gif_adding: bool,
    /// The message the composer answers.
    dm_reply: Option<EventId>,
    dm_peer: Option<PublicKey>,
    /// Read markers per partner, and since when DMs count at all (first start).
    dm_read: HashMap<PublicKey, u64>,
    dm_since: u64,
    dm_sub: Option<SubscriptionId>,
    dm_loading: bool,
    dm_composer: draft::Draft,
    dm_new: String,
    dm_error: Option<String>,
    /// My last typing indicator: (partner, on/off, when sent).
    dm_last_typing: Option<(PublicKey, bool, std::time::Instant)>,
    /// The partner's typing indicator, until when (5 s after the last signal).
    dm_peer_typing: Option<(PublicKey, std::time::Instant)>,
    /// The account's relays: kind 10002 read/write and the DM inbox (10050).
    read_relays: Vec<String>,
    write_relays: Vec<String>,
    inbox: Vec<String>,

    /// Follow and mute lists of the account.
    contacts: Option<Event>,
    mutes: Option<Event>,
    muted: HashSet<PublicKey>,
    /// A card or dialog over everything: someone's profile, or my profile editor.
    overlay: Option<Overlay>,
    about_editor: text_editor::Content,
    settings: store::Settings,
    /// Built from the chosen look (rebuilding it every frame is wasteful).
    theme: Option<Theme>,
    /// Logical window size (before zoom), for the responsive layout.
    window_size: iced::Size,
    /// The room the page really has (zoomed pixels), measured while laying
    /// out. More reliable than window events: a maximised window or one made
    /// bigger by the desktop does not always tell us its new size.
    screen: std::cell::Cell<iced::Size>,
    /// When the zoom last changed: a small "110 %" shows for a moment.
    zoom_toast: Option<std::time::Instant>,
    /// A short message at the top for a few seconds (call ended, errors).
    toast: Option<(String, std::time::Instant)>,
    /// Videos being saved: how far (None: unknown) and the handle that stops it.
    video_saves: HashMap<String, (Option<f32>, iced::task::Handle)>,
    /// When the page, dialog, menu, toast and floating video last appeared
    /// (see anim.rs).
    anim_page: Option<std::time::Instant>,
    anim_overlay: Option<std::time::Instant>,
    anim_menu: Option<std::time::Instant>,
    anim_toast: Option<std::time::Instant>,
    anim_float: Option<std::time::Instant>,
    /// Messages translated (or being translated) into the app language.
    translations: HashMap<EventId, translate::Translation>,
    /// Clock for animations (ms since the first one loaded).
    anim_start: Option<std::time::Instant>,
    anim_ms: u64,
    picker_tab: PickerTab,
    gif_query: String,
    gif_results: Vec<net::GifHit>,
    gif_searching: bool,
    /// Files uploaded for the message being written: link → NIP-92 imeta tag.
    attachments: HashMap<String, Tag>,
    attaching: bool,
    /// My network for the spam filter: follows and the people they follow.
    wot: HashSet<PublicKey>,
    wot_loading: bool,
    /// Show what the spam filter hides, for now.
    show_filtered: bool,
    /// Desktop notifications waiting for the next tick: (title, text).
    notify_queue: Vec<(String, String)>,
    window_focused: bool,
    /// When the app started: older messages never notify.
    started_at: u64,
    /// The message under the pointer: its tools show.
    hovered: Option<EventId>,
    /// Right-click menu and where it opened (window coordinates after zoom).
    menu: Option<(Menu, iced::Point)>,
    /// Where a floating emoji picker (reacting to a note) opened.
    picker_at: iced::Point,
    /// My reactions to notes: note → (my kind 7 event id, glyph).
    my_reactions: HashMap<EventId, (EventId, String)>,
    /// Reactions being taken back (kind 5 on its way).
    unliking: HashSet<EventId>,
    /// The composer that emoji, GIFs and uploads go to is the thread reply.
    in_thread: bool,
    /// The open note or article, big: parsed Markdown of an article, and the
    /// text as a read-only editor for selecting and copying.
    reader_md: Option<iced::widget::markdown::Content>,
    reader_text: text_editor::Content,
    /// Saved accounts (switching between them).
    accounts: store::Accounts,
    /// "Add account": the login page with a way back.
    adding_account: bool,
    /// An account whose ✕ was clicked once (the second click removes it).
    confirm_remove: Option<String>,

    composer: draft::Draft,
    reply_to: Option<Event>,
    sending: bool,
    notice: Option<String>,
    /// The Nostrord-like shell: home, notifications, threads, switcher …
    ui: ui::UiState,
    /// The call (voice room or direct) and the voice settings page.
    call: call_ui::CallUi,
    /// Live, music, the player, profile pages, reading, statuses.
    media: media_ui::MediaUi,
    /// Geek mode: live logs and commands.
    console: console::ConsoleState,
    /// The snipping tool while it is open.
    snip: Option<snip::Snip>,
    /// People whose status (NIP-38) to look up with the next profile batch.
    status_wanted: Vec<PublicKey>,
    /// Settings > Keys: the nsec is shown.
    ui_reveal_key: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
enum Section {
    /// The home page: my groups and groups to discover.
    #[default]
    Home,
    Groups,
    Direct,
    Feed,
    Notifications,
    /// Live streams (NIP-53) and one stream with its chat.
    Live,
    Music,
    /// Someone's profile page.
    Profile,
    /// A saved note or article in the reading view.
    Reader,
    /// Search everything: people, notes, groups, messages.
    Search,
    /// The screen somebody shares in our call.
    Screen,
    /// Geek mode: live logs and a command line.
    Console,
}

#[derive(Debug, Default)]
struct FeedState {
    shown: Vec<EventId>,
    /// Newer notes that arrived after loading: shown on request, so nothing jumps.
    pending: Vec<EventId>,
    sub: Option<SubscriptionId>,
    loaded: bool,
    loading_older: bool,
    exhausted: bool,
}

#[derive(Debug, Clone)]
enum Overlay {
    User(PublicKey),
    EditProfile(ProfileForm),
    /// A picture big, with what one can do with it.
    Picture(String),
    Settings(SettingsTab),
    /// Create a group, or edit one as its admin.
    Group(GroupForm),
    /// A note or article big, its text selectable. `select` = text editor view.
    Reader { id: EventId, select: bool },
    GroupInfo(GroupRef),
    /// "Add group": join or create.
    AddGroup,
    JoinGroup,
    /// Ctrl+K.
    Switcher,
    /// Ctrl+/.
    Shortcuts,
    /// Someone is calling.
    IncomingCall,
    /// Choosing the screen or window to share.
    ShareScreen,
    /// Marking a part of the window (snipping tool).
    Snip,
    /// A zap (NIP-57): the recipient's lightning address, the amount and the
    /// invoice's payment (signer app, NWC, wallet app).
    Zap(ZapForm),
}

/// What a right click was on.
#[derive(Debug, Clone)]
enum Menu {
    User(PublicKey),
    /// A note in a feed or thread.
    Note(Box<Event>),
    /// A message in a group chat.
    Chat(Box<Event>),
    /// Switching between saved accounts.
    Accounts,
    /// Microphone and speakers.
    Audio,
    /// How texts are read: background, red light, size, serif.
    Reading,
    /// A group in the rail or on a card.
    Group(GroupRef),
    /// What can be attached to a message (true = the thread reply).
    Attach(bool),
}

#[derive(Debug, Clone, Default)]
struct GroupForm {
    /// The group being edited; None = a new group on `relay`.
    target: Option<GroupRef>,
    relay: String,
    edit: groups::MetaEdit,
    saving: bool,
    error: Option<String>,
    /// The invite code just created.
    invite: Option<String>,
    confirm_delete: bool,
    /// A custom id for a new group (empty = a made-up one).
    custom_id: String,
    show_id: bool,
    /// Keep the new group privately on my list.
    private_list: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GroupField {
    Name,
    About,
    Picture,
    Private,
    Closed,
    Restricted,
    Hidden,
    CustomId,
    Relay,
    PrivateList,
}

/// A list whose scroll position is kept (see `App::feed_offsets`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScrollSpot {
    Feed(feed::Tab),
    Profile(PublicKey),
    Chat,
    /// Pages with one list of their own (search, live, music, ...).
    Page(Section),
}

/// The zap dialog (a profile's lightning address): amount, comment, status.
#[derive(Debug, Clone)]
struct ZapForm {
    /// Who gets the zap.
    to: PublicKey,
    /// The recipient's display name (dialog title).
    name: String,
    /// The recipient's lightning address and LNURL (the endpoint source).
    lud16: Option<String>,
    lud06: Option<String>,
    /// The amount in sats, as typed (empty = not set yet).
    amount: String,
    comment: String,
    busy: bool,
    /// (paid / ok, what happened): shown instead of the "Zap" button.
    status: Option<(bool, String)>,
}

/// Switches on the "Tray & start" settings page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TraySetting {
    Icon,
    CloseToTray,
    StartHidden,
    Autostart,
}

/// Pages of the settings window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SettingsTab {
    Profile,
    Look,
    Notifications,
    Filter,
    Pictures,
    Account,
    /// Microphone, speakers, noise suppression.
    Voice,
    /// Muted people and groups.
    Muted,
    /// App language and translating messages.
    Language,
    /// My keys: npub, nsec backup.
    Keys,
    /// Tray icon, closing to the tray, starting with the computer.
    Desktop,
    /// My relays, start relays, Tor.
    Network,
}

/// Fields of the profile editor (the long "about" text lives in `App::about_editor`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field {
    Name,
    DisplayName,
    Picture,
    Banner,
    Nip05,
    Lud16,
    Website,
}

#[derive(Debug, Clone, Default)]
struct ProfileForm {
    name: String,
    display_name: String,
    picture: String,
    banner: String,
    nip05: String,
    lud16: String,
    website: String,
    uploading: Option<Field>,
    saving: bool,
    error: Option<String>,
}

impl ProfileForm {
    fn get(&self, field: Field) -> &str {
        match field {
            Field::Name => &self.name,
            Field::DisplayName => &self.display_name,
            Field::Picture => &self.picture,
            Field::Banner => &self.banner,
            Field::Nip05 => &self.nip05,
            Field::Lud16 => &self.lud16,
            Field::Website => &self.website,
        }
    }

    fn set(&mut self, field: Field, value: String) {
        *match field {
            Field::Name => &mut self.name,
            Field::DisplayName => &mut self.display_name,
            Field::Picture => &mut self.picture,
            Field::Banner => &mut self.banner,
            Field::Nip05 => &mut self.nip05,
            Field::Lud16 => &mut self.lud16,
            Field::Website => &mut self.website,
        } = value;
    }
}

/// Which account list a change went to.
#[derive(Debug, Clone, Copy)]
enum ListKind {
    Follows,
    Mutes,
}

#[derive(Debug, Clone)]
enum Picker {
    Composer,
    /// Emoji and GIFs for the thread reply.
    Thread,
    /// Reacting to a note in a feed or thread (floats where the click was).
    Like(Box<Event>),
    React(Box<Event>),
    /// A reaction to a direct message (its inner id).
    DmReact(EventId),
    /// Emoji and GIFs for the live chat of a stream.
    Live,
}

/// A suggestion while typing @name or :emoji.
#[derive(Debug, Clone)]
enum Suggestion {
    Person(String, PublicKey),
    Emoji(String, String),
}

enum Img {
    Loading,
    Ready(image::Handle),
    /// Frames of a GIF/WebP and how long each shows; `total` = one round in ms.
    Animated { frames: Vec<image::Handle>, delays: Vec<u32>, total: u32 },
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum PickerTab {
    #[default]
    Emoji,
    MyGifs,
    SearchGifs,
}

#[derive(Debug, Clone)]
enum Message {
    LoginInput(String),
    Login,
    CreateKey,
    CopyNewKey,
    Logout,
    StartPairing,
    CancelPairing,
    ReconnectSigner,
    RemoteLoggedIn(Result<(Session, net::RemoteLogin), String>),
    AccountLoaded(PublicKey, Box<AccountData>),
    Net(NetEvent),
    RelayWatched(String, Result<SubscriptionId, String>),
    GroupWatched(GroupRef, Result<SubscriptionId, String>),
    AddInput(String),
    AddSubmit,
    OpenGroup(GroupRef),
    OpenGroupForm(Option<GroupRef>),
    GroupFormInput(GroupField, String),
    GroupFormToggle(GroupField, bool),
    SaveGroupForm,
    GroupCreated(Result<GroupRef, String>),
    GroupEdited(GroupRef, Result<Event, String>),
    CreateInvite,
    InviteCreated(Result<Event, String>),
    DeleteGroup,
    GroupDeleted(GroupRef, Result<Event, String>),
    DeleteMessage(Box<Event>),
    MessageDeleted(Box<Event>, Result<Event, String>),
    PutUser(PublicKey, Vec<String>),
    RemoveUser(PublicKey),
    Moderated(Result<Event, String>),
    JoinCode(String),
    Composer(iced::widget::text_editor::Action),
    Send,
    Sent(Result<Event, String>),
    Reply(Box<Event>),
    CancelReply,
    /// Target, glyph (unicode or ":code:"), picture of a custom emoji.
    React(Box<Event>, String, Option<String>),
    Reacted(Result<Event, String>),
    Join,
    Joined(GroupRef, Result<Event, String>),
    Leave,
    Left(GroupRef, Result<Event, String>),
    ToggleSaved,
    ListSaved(Result<Event, String>),
    CopyCode,
    ProfilesTick,
    Profiles(Vec<(PublicKey, Metadata)>),
    ImagesTick,
    ImageLoaded(Fit, String, Result<media::Picture, String>),
    RelayInfo(String, Result<RelayInfo, String>),
    SavedWatched(String, Vec<Result<SubscriptionId, String>>),
    OpenPicker(Picker),
    ClosePicker,
    PickEmoji(String, Option<String>),
    Suggest(Suggestion),
    Tab,
    Escape,
    Hover(EventId),
    HoverOut(EventId),
    OpenUser(PublicKey),
    CloseOverlay,
    CopyText(String),
    OpenLink(String),
    MentionUser(PublicKey),
    ToggleFollow(PublicKey),
    ToggleMute(PublicKey),
    ListPublished(ListKind, Result<Event, String>),
    EditProfile,
    ProfileField(Field, String),
    AboutEdit(text_editor::Action),
    ChooseFile(Field),
    FileChosen(Field, Option<std::path::PathBuf>),
    FileDropped(std::path::PathBuf),
    Uploaded(Field, Result<String, String>),
    SaveProfile,
    ProfileSaved(Result<Event, String>),
    BlossomServer(String),
    ShowDirect,
    OpenDm(PublicKey),
    DmOpened(Result<Dm, String>),
    DmWatched(Result<SubscriptionId, String>),
    DmComposer(iced::widget::text_editor::Action),
    SendDm,
    DmDelivered(EventId, Box<Outgoing>, Box<DeliveryReport>, Result<(), String>),
    RouteToggle(EventId),
    RouteCheck(EventId),
    RouteChecked(EventId, Vec<Hop>),
    DmFileLoad(DmFile),
    DmFileLoaded(String, bool, Result<std::path::PathBuf, String>),
    DmFileSave(DmFile),
    DmFileSaved(Result<String, String>),
    DmFilePrepared(PublicKey, Result<(String, Vec<Tag>, DmFile), String>),
    AddOwnGif,
    OwnGifChosen(Option<std::path::PathBuf>),
    OwnGifUploaded(Result<(String, Option<(u32, u32)>, String), String>),
    GifWords(String),
    GifShareToggle(bool),
    GifShared(Result<(), String>),
    /// The wrap ids of a sent typing indicator (skipped when they come back).
    DmTypingSent(Result<Vec<EventId>, String>),
    RetryDm(EventId),
    DmReact(EventId, String, Option<String>),
    DmReply(EventId),
    DmCancelReply,
    DmNewInput(String),
    DmNewSubmit,
    SetupInbox,
    InboxSaved(Result<Event, String>),
    FeedTab(feed::Tab),
    FeedWatched(feed::Tab, Result<SubscriptionId, String>),
    ShowPending,
    LoadOlder,
    OlderLoaded(feed::Tab, Vec<Event>),
    FeedComposer(iced::widget::text_editor::Action),
    PostNote,
    NotePosted(Result<Event, String>),
    Like(Box<Event>),
    /// Target, glyph, custom emoji picture.
    LikeWith(Box<Event>, String, Option<String>),
    Liked(EventId, Result<Event, String>),
    Unlike(EventId),
    Unliked(EventId, Result<Event, String>),
    MyReactions(Vec<Event>),
    Context(Menu),
    CloseMenu,
    /// Enter sends ⇄ Enter makes a new line.
    ToggleEnter,
    /// A menu entry: closes the menu, then does the message.
    MenuPick(Box<Message>),
    OpenReader(EventId, bool),
    OpenThreadFromReader(EventId),
    OpenSettingsTab(SettingsTab),
    /// The account menu, opened above the footer.
    OpenAccountMenu,
    ReaderAction(text_editor::Action),
    CopyNote(EventId),
    ThreadAttach,
    OpenVideo(String),
    SwitchAccount(String),
    AccountSwitched(String),
    AddAccount,
    CancelAddAccount,
    Resources(resources::ResourceMsg),
    /// Add an account for messages only: the main one stays.
    AddMailAccount,
    /// Fetch this saved account's messages too (its key, hex).
    MailAccount(String, bool),
    MailOpened(PublicKey, Result<net::MailInfo, String>),
    /// Show this mailbox (None = the main account's).
    Mailbox(mailbox::Who),
    OpenDmIn(mailbox::Who, PublicKey),
    /// An answer for one mailbox, whichever is on screen.
    For(mailbox::Who, Box<Message>),
    RemoveAccount(String),
    Repost(Box<Event>),
    Reposted(EventId, Result<Event, String>),
    OpenThread(EventId),
    /// Scroll the thread to the reply it was opened from.
    ThreadJump,
    ThreadWatched(Result<SubscriptionId, String>),
    CloseThread,
    ThreadComposer(iced::widget::text_editor::Action),
    SendThreadReply,
    ThreadReplied(Result<Event, String>),
    AskNewContacts(bool),
    CreateContacts,
    AnimTick,
    ViewPicture(String),
    AttachFile,
    AttachChosen(Option<std::path::PathBuf>),
    Attached(Result<net::Uploaded, String>),
    PickerTab(PickerTab),
    GifQuery(String),
    SearchGifs,
    GifsFound(Result<Vec<net::GifHit>, String>),
    PickGif(String),
    ToggleGifSaved(String),
    OpenSettings,
    SettingsTab(SettingsTab),
    SetTheme(&'static str),
    SetAccent(Option<&'static str>),
    /// App language; None = as the system.
    SetLanguage(Option<&'static str>),
    ToggleAnimations,
    TranslateServer(String),
    TranslateKey(String),
    /// Translate this text (of this message) into the app language.
    Translate(EventId, String),
    Translated(EventId, Result<(String, Option<String>), String>),
    HideTranslation(EventId),
    /// +1 bigger, -1 smaller, 0 back to 100 %.
    Zoom(i8),
    WindowSize(iced::Size),
    ToastTick,
    SetSpam(store::SpamFilter),
    SetStartArea(store::StartArea),
    WotLoaded(HashSet<PublicKey>),
    ShowFiltered(bool),
    SetNotifications(bool),
    SetNotificationText(bool),
    SetGifsMove(bool),
    WindowFocus(bool),
    Ui(ui::UiMsg),
    People(people::PeopleMsg),
    Search(search::SearchMsg),
    Network(network_ui::NetMsg),
    Tray(tray::TrayEvent),
    WindowOpened(iced::window::Id),
    CloseRequested(iced::window::Id),
    WindowClosed(iced::window::Id),
    SetTray(TraySetting, bool),
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    MenuEntry,
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    MenuEntryDone(Result<bool, String>),
    Call(call_ui::CallMsg),
    Media(media_ui::MediaMsg),
    Console(console::ConsoleMsg),
    /// Time to fetch new pictures of the muted inline videos.
    InlineTick,
    InlineReady(String, u64, Option<iced::widget::image::Allocation>),
    /// A video card scrolled into view (true) or out of it.
    VideoSeen(String, bool),
    SetFeedVideos(bool),
    SetYouTube(bool),
    YouTubeTitle(String, Option<(String, String)>),
    Scrolled(ScrollSpot, f32),
    RestoreScroll,
    Quoted(Vec<Event>),
    Snip(snip::SnipMsg),
    NotifWatched(Option<SubscriptionId>),
    /// A key pressed (true) or released somewhere: shortcuts, push to talk.
    Key(iced::keyboard::key::Physical, iced::keyboard::Modifiers, bool),
    /// Show / hide my nsec in Settings > Keys.
    RevealKey(bool),
    /// Save a picture or GIF as a file (asks where).
    SavePicture(String),
    PictureSaved(Result<Option<String>, String>),
    /// Save a video as a file (asks where); stops it while it runs.
    SaveVideo(String),
    VideoSave(String, media::VideoSave),
    /// Opens the zap dialog for a profile with a lightning address.
    Zap(PublicKey),
    ZapAmount(String),
    ZapComment(String),
    ZapSubmit,
    ZapDone(Result<zap::PayOutcome, String>),
    /// The NWC string of the zap payment (Settings > Account).
    ZapNwc(String),
}

impl App {
    fn boot() -> (Self, Task<Message>) {
        let settings = store::load_settings();
        // Before the first relay connection: Tor and the start relays.
        net::set_tor(settings.tor_addr().map(|a| (a, settings.tor == store::TorMode::All)));
        net::set_start_relays(&settings.start_relays);
        i18n::set(settings.language.as_deref());
        draft::set_enter_sends(!settings.enter_newline);
        anim::set_enabled(!settings.animations_off);
        style::set_look(settings.theme.as_deref().unwrap_or("fujin"), settings.accent.as_deref());
        let mut app = App {
            window_size: iced::Size::new(1280.0, 800.0),
            screen: std::cell::Cell::new(iced::Size::ZERO),
            settings,
            window_focused: true,
            started_at: Timestamp::now().as_secs(),
            ..App::default()
        };
        app.apply_reading();
        app.accounts = store::load_accounts();
        // Accounts of older versions carry no public key yet.
        let mut changed = false;
        for a in app.accounts.list.iter_mut().filter(|a| a.pubkey.is_none() && a.bunker.is_none()) {
            if let Ok(session) = net::login(a.nsec.as_deref(), a.npub.as_deref()) {
                a.pubkey = Some(session.pubkey.to_hex());
                changed = true;
            }
        }
        net::logout();
        if changed {
            store::save_accounts(&app.accounts);
        }
        let task = match app.accounts.active().cloned() {
            Some(saved) => app.login_saved(saved),
            None => Task::none(),
        };
        // The window, unless we start in the tray. The tray decides later
        // whether hiding works at all (Ready(false) opens the window).
        app.start_hidden = !app.settings.tray_off && (app.settings.start_hidden || std::env::args().any(|a| a == tray::HIDDEN_FLAG));
        let size = if app.start_hidden { Task::none() } else { app.open_window() };
        if !app.settings.tray_off {
            tray::start(app.tray_state());
        }
        #[cfg(all(target_os = "linux", not(debug_assertions)))]
        std::thread::spawn(|| {
            if let Err(e) = tray::ensure_menu_entry(false) {
                console::warn("desktop", format!("menu entry: {e}"));
            }
        });
        // Test hook: play this file or link at start (floating video tests).
        let play = match std::env::var("FUJIN_PLAY") {
            Ok(url) => Task::done(Message::Media(media_ui::MediaMsg::Play(player::Track { url, title: "Test video".into(), artist: None, artwork: None, live: None }))),
            Err(_) => Task::none(),
        };
        // A new version on raijinhub.com? At most once a day, quietly.
        let now = Timestamp::now().as_secs();
        let look = if !app.settings.update_check_off && now.saturating_sub(app.settings.update_checked) >= update::EVERY_SECS {
            Task::perform(update::check(), |r| Message::Console(console::ConsoleMsg::Updated(r, true)))
        } else {
            Task::none()
        };
        (app, Task::batch([task, size, play, look]))
    }

    /* -------------------------------------------------------------- */
    /* Window and tray                                                 */
    /* -------------------------------------------------------------- */

    /// Opens the main window (again); its size arrives with "opened".
    fn open_window(&mut self) -> Task<Message> {
        if let Some(id) = self.window {
            return Task::batch([iced::window::minimize(id, false), iced::window::gain_focus(id)]);
        }
        let (id, open) = iced::window::open(window_settings(self.zoom()));
        self.window = Some(id);
        self.window_focused = true;
        open.map(Message::WindowOpened)
    }

    /// Ends the app (tray and calls too).
    fn quit(&mut self) -> Task<Message> {
        tray::stop();
        player::stop();
        iced::exit()
    }

    /// What the tray menu shows now.
    fn tray_state(&self) -> tray::TrayState {
        let unread = if self.session.is_some() {
            self.saved.iter().map(|g| self.unread(g).0).sum::<usize>() + self.dm_unread_total()
        } else {
            0
        };
        let tooltip = match unread {
            0 => "Fujin Air".to_string(),
            n => format!("Fujin Air · {n} {}", tr("unread", "ungelesen")),
        };
        tray::TrayState {
            window_open: self.window.is_some(),
            unread,
            tooltip,
            presence: self.settings.presence.clone(),
            can_sign: self.can_sign(),
            notifications: !self.settings.notifications_off,
            labels: tray::Labels {
                show: tr("Open Fujin Air", "Fujin Air öffnen").into(),
                hide: tr("Hide window", "Fenster ausblenden").into(),
                status: tr("Status", "Status").into(),
                presences: tray::PRESENCES.map(|p| format!("{} {}", media_ui::presence_dot(Some(p)), media_ui::presence_label(Some(p)))),
                notifications: tr("Notifications", "Benachrichtigungen").into(),
                settings: tr("Settings…", "Einstellungen …").into(),
                quit: tr("Quit Fujin Air", "Fujin Air beenden").into(),
            },
        }
    }

    /// Sends the tray what changed.
    fn sync_tray(&mut self) {
        if !self.tray_ready {
            return;
        }
        let st = self.tray_state();
        if self.tray_shown.as_ref() != Some(&st) {
            tray::set(st.clone());
            self.tray_shown = Some(st);
        }
    }

    fn on_tray(&mut self, e: tray::TrayEvent) -> Task<Message> {
        use tray::TrayEvent as T;
        match e {
            T::Ready(ok) => {
                self.tray_ready = ok && !self.settings.tray_off;
                self.tray_shown = None;
                // Without a tray there is no way back to a hidden window.
                if !ok && self.window.is_none() {
                    self.start_hidden = false;
                    return self.open_window();
                }
            }
            T::Toggle => match self.window {
                Some(id) if self.window_focused || !cfg!(windows) => {
                    self.window = None;
                    self.window_focused = false;
                    return iced::window::close(id);
                }
                _ => return self.open_window(),
            },
            T::Show => return self.open_window(),
            T::Settings => {
                let open = self.open_window();
                let page = if self.session.is_some() {
                    let open = self.update(Message::OpenSettings);
                    Task::batch([open, self.update(Message::SettingsTab(SettingsTab::Desktop))])
                } else {
                    Task::none()
                };
                return Task::batch([open, page]);
            }
            T::Presence(p) => return self.update(Message::Media(media_ui::MediaMsg::SetPresence(p))),
            T::Notifications(on) => return self.update(Message::SetNotifications(on)),
            T::Quit => return self.quit(),
        }
        Task::none()
    }

    fn set_tray(&mut self, what: TraySetting, on: bool) -> Task<Message> {
        match what {
            TraySetting::Icon => {
                self.settings.tray_off = !on;
                if on {
                    tray::start(self.tray_state());
                } else {
                    tray::stop();
                    self.tray_ready = false;
                    self.tray_shown = None;
                }
            }
            TraySetting::CloseToTray => self.settings.close_quits = !on,
            TraySetting::StartHidden => self.settings.start_hidden = on,
            TraySetting::Autostart => {
                if let Err(e) = tray::set_autostart(on) {
                    self.toast = Some((e, std::time::Instant::now()));
                }
            }
        }
        store::save_settings(&self.settings);
        Task::none()
    }

    /// Logs in with a saved account (nsec/npub at once, a signer app by asking it).
    fn login_saved(&mut self, saved: store::SavedAccount) -> Task<Message> {
        match saved {
            store::SavedAccount { bunker: Some(uri), client_secret: Some(client_secret), .. } => {
                let login = net::RemoteLogin { uri, client_secret };
                self.saved_remote = Some(login.clone());
                self.connecting = true;
                Task::perform(net::login_remote(login, Duration::from_secs(45)), Message::RemoteLoggedIn)
            }
            saved => match net::login(saved.nsec.as_deref(), saved.npub.as_deref()) {
                Ok(session) => self.start(session),
                Err(_) => Task::none(),
            },
        }
    }

    /// Back to a clean app (no account), keeping settings, window and the account list.
    /// Puts the reading options into effect: background of the whole app, red
    /// light, size and shape of texts.
    fn apply_reading(&mut self) {
        let r = &self.settings.reader;
        style::set_reading(&r.mode);
        style::set_text(r.size, r.serif, r.wide);
        red::set((r.mode == "red").then_some(r.red_level));
        self.theme = Some(style::theme());
    }

    fn reset_app(&mut self) {
        player::stop();
        // The status belongs to the account (kept in account_status since it
        // was set): the next account starts without it until its own loads.
        let mut settings = std::mem::take(&mut self.settings);
        settings.presence = None;
        settings.status_text.clear();
        let accounts = std::mem::take(&mut self.accounts);
        let size = self.window_size;
        let focused = self.window_focused;
        // The console keeps its history and filter across accounts.
        let console = std::mem::take(&mut self.console);
        *self = App {
            theme: Some(style::theme()),
            window_size: size,
            screen: std::cell::Cell::new(self.screen.get()),
            settings,
            accounts,
            window_focused: focused,
            started_at: Timestamp::now().as_secs(),
            console,
            ..App::default()
        };
    }

    fn theme(&self) -> Theme {
        self.theme.clone().unwrap_or_else(style::theme)
    }

    fn zoom(&self) -> f32 {
        self.settings.zoom.unwrap_or(1.0).clamp(ZOOM_STEPS[0], ZOOM_STEPS[ZOOM_STEPS.len() - 1])
    }

    fn scale_factor(&self) -> f32 {
        self.zoom()
    }

    /// Width the layout has, in zoomed pixels.
    /// Room for the page: the window without the resource tile.
    fn layout_width(&self) -> f32 {
        self.full_width() - if self.resources_shown() { resources::WIDTH } else { 0.0 }
    }

    fn full_width(&self) -> f32 {
        match self.screen.get() {
            s if s.width > 1.0 => s.width,
            _ => self.window_size.width / self.zoom(),
        }
    }

    fn layout_height(&self) -> f32 {
        match self.screen.get() {
            s if s.height > 1.0 => s.height,
            _ => self.window_size.height / self.zoom(),
        }
    }

    fn subscription(&self) -> Subscription<Message> {
        // Zoom and window size work everywhere, also before login.
        let always = iced::event::listen_with(|event, _, _| {
            use iced::keyboard::{Event as Key, Key as K};
            match event {
                iced::Event::Keyboard(Key::KeyPressed { key, modifiers, physical_key, .. }) if modifiers.command() => {
                    let code = match physical_key {
                        iced::keyboard::key::Physical::Code(c) => Some(c),
                        _ => None,
                    };
                    use iced::keyboard::key::Code;
                    match (key.as_ref(), code) {
                        (K::Character("+" | "="), _) | (_, Some(Code::NumpadAdd)) => Some(Message::Zoom(1)),
                        (K::Character("-"), _) | (_, Some(Code::NumpadSubtract | Code::Minus)) => Some(Message::Zoom(-1)),
                        (K::Character("0"), _) | (_, Some(Code::Numpad0 | Code::Digit0)) => Some(Message::Zoom(0)),
                        (_, Some(Code::BracketRight | Code::Equal)) => Some(Message::Zoom(1)),
                        _ => None,
                    }
                }
                iced::Event::Window(iced::window::Event::Resized(size)) => Some(Message::WindowSize(size)),
                iced::Event::Window(iced::window::Event::Opened { size, .. }) => Some(Message::WindowSize(size)),
                _ => None,
            }
        });
        let always = Subscription::batch([
            always,
            Subscription::run(tray::events).map(Message::Tray),
            iced::window::close_requests().map(Message::CloseRequested),
            iced::window::close_events().map(Message::WindowClosed),
        ]);
        let always = if self.zoom_toast.is_some() || self.toast.is_some() {
            Subscription::batch([always, iced::time::every(Duration::from_millis(300)).map(|_| Message::ToastTick)])
        } else {
            always
        };
        if self.session.is_none() {
            return always;
        }
        let mut subs = vec![
            always,
            Subscription::run(net::events).map(Message::Net),
            iced::time::every(Duration::from_millis(800)).map(|_| Message::ProfilesTick),
            iced::event::listen_with(|event, _, _| {
                use iced::keyboard::{Event as Key, key::Named};
                match event {
                    iced::Event::Keyboard(Key::KeyPressed { key: iced::keyboard::Key::Named(Named::Tab), .. }) => Some(Message::Tab),
                    iced::Event::Keyboard(Key::KeyPressed { key: iced::keyboard::Key::Named(Named::Escape), .. }) => Some(Message::Escape),
                    iced::Event::Window(iced::window::Event::FileDropped(path)) => Some(Message::FileDropped(path)),
                    iced::Event::Window(iced::window::Event::Focused) => Some(Message::WindowFocus(true)),
                    iced::Event::Window(iced::window::Event::Unfocused) => Some(Message::WindowFocus(false)),
                    _ => None,
                }
            }),
        ];
        subs.push(Subscription::run(calls::events).map(|e| Message::Call(call_ui::CallMsg::Event(e))));
        subs.push(iced::event::listen_with(|event, _, _| {
            use iced::keyboard::Event as Key;
            match event {
                iced::Event::Keyboard(Key::KeyPressed { physical_key, modifiers, .. }) => Some(Message::Key(physical_key, modifiers, true)),
                iced::Event::Keyboard(Key::KeyReleased { physical_key, modifiers, .. }) => Some(Message::Key(physical_key, modifiers, false)),
                _ => None,
            }
        }));
        // Muted videos in the thread: new pictures ~15 times a second; one
        // more tick after they left the screen stops them.
        subs.extend(self.resources_subscription());
        if let Some(sub) = self.network_subscription() {
            subs.push(sub);
        }
        if !self.inline_wanted().is_empty() || inline_video::count() > 0 {
            subs.push(iced::time::every(Duration::from_millis(66)).map(|_| Message::InlineTick));
        }
        if self.console_live() {
            subs.push(iced::time::every(console::TICK).map(|_| Message::Console(console::ConsoleMsg::Tick)));
        }
        if self.ui.flash.is_some() {
            subs.push(iced::time::every(Duration::from_millis(400)).map(|_| Message::Ui(ui::UiMsg::FlashTick)));
        }
        if self.media.drag.is_some() || self.media.chat_resizing || self.media.thread_resizing {
            subs.push(iced::event::listen_with(|event, _, _| match event {
                iced::Event::Mouse(iced::mouse::Event::CursorMoved { position }) => Some(Message::Media(media_ui::MediaMsg::DragMove(position))),
                iced::Event::Mouse(iced::mouse::Event::ButtonReleased(iced::mouse::Button::Left)) => Some(Message::Media(media_ui::MediaMsg::DragEnd)),
                _ => None,
            }));
        }
        if self.media.now.is_some() {
            subs.push(iced::time::every(Duration::from_millis(500)).map(|_| Message::Media(media_ui::MediaMsg::Tick)));
        }
        if self.video_visible() {
            subs.push(iced::time::every(Duration::from_millis(66)).map(|_| Message::Media(media_ui::MediaMsg::FrameTick)));
        }
        if self.screen_visible() {
            subs.push(iced::time::every(Duration::from_millis(66)).map(|_| Message::Call(call_ui::CallMsg::Screen(screen_ui::ScreenMsg::FrameTick))));
        }
        if self.settings.presence.as_deref().is_some_and(|p| p != "offline") {
            subs.push(iced::time::every(Duration::from_secs(3000)).map(|_| Message::Media(media_ui::MediaMsg::RefreshPresence)));
        }
        if self.call.since.is_some() {
            subs.push(iced::time::every(Duration::from_secs(1)).map(|_| Message::Call(call_ui::CallMsg::Tick)));
        }
        if !self.image_queue.is_empty() {
            subs.push(iced::time::every(Duration::from_millis(120)).map(|_| Message::ImagesTick));
        }
        // Redrawing costs: tick only while something animated is on screen.
        if (self.anim_start.is_some() || self.section == Section::Direct) && self.animation_visible() {
            subs.push(iced::time::every(Duration::from_millis(80)).map(|_| Message::AnimTick));
        }
        Subscription::batch(subs)
    }

    /// After login: load the account, watch the suggested relays.
    fn start(&mut self, session: Session) -> Task<Message> {
        let pubkey = session.pubkey;
        self.session = Some(session);
        if self.accounts.active.as_deref() != Some(pubkey.to_hex().as_str()) && self.accounts.get(&pubkey.to_hex()).is_some() {
            self.accounts.active = Some(pubkey.to_hex());
            store::save_accounts(&self.accounts);
        }
        self.rail = groups::SUGGESTED_RELAYS.iter().map(|s| s.to_string()).collect();
        self.relay = self.rail.first().cloned();
        for url in self.accounts.list.iter().filter_map(|a| a.picture.clone()).collect::<Vec<_>>() {
            self.want_image(Fit::Square, &url);
        }
        let mail = self.open_mailboxes();
        let mut tasks = vec![mail, Task::perform(net::load_account(pubkey), move |d| Message::AccountLoaded(pubkey, Box::new(d)))];
        tasks.extend(self.rail.clone().into_iter().map(|r| self.watch_relay(r)));
        // Open the configured start area (default: "Mein Kreis"), not the
        // groups home. The feed loads in AccountLoaded (the lists are there).
        match self.settings.start_area {
            store::StartArea::Groups => {}
            store::StartArea::Everyone => {
                self.section = Section::Feed;
                self.feed_tab = feed::Tab::All;
            }
            store::StartArea::Circle => {
                self.section = Section::Feed;
                self.feed_tab = feed::Tab::Circle;
            }
            store::StartArea::Live => tasks.push(Task::done(Message::Media(media_ui::MediaMsg::ShowLive))),
            store::StartArea::Music => tasks.push(Task::done(Message::Media(media_ui::MediaMsg::ShowMusic(self.media.audio_tab)))),
        }
        Task::batch(tasks)
    }

    fn watch_relay(&mut self, relay: String) -> Task<Message> {
        if self.relay_subs.contains_key(&relay) {
            return Task::none();
        }
        // Placeholder until the subscription id comes back: no double REQs.
        self.relay_subs.insert(relay.clone(), SubscriptionId::new("pending"));
        let r = relay.clone();
        let watch = Task::perform(net::watch_relay(relay.clone()), move |res| Message::RelayWatched(r.clone(), res));
        let r = relay.clone();
        let info = Task::perform(net::relay_info(relay), move |res| Message::RelayInfo(r.clone(), res));
        Task::batch([watch, info])
    }

    /// Queues a picture; the image tick downloads it.
    fn want_image(&mut self, fit: Fit, url: &str) {
        let url = url.trim();
        if !media::usable(url) {
            return;
        }
        let key = (fit, url.to_string());
        if !self.images.contains_key(&key) {
            self.images.insert(key.clone(), Img::Loading);
            self.image_queue.push(key);
        }
    }

    /// Picture and title of a YouTube link whose card is on screen (once per
    /// video, and only if the setting allows asking Google).
    fn want_youtube(&mut self, url: &str) -> Task<Message> {
        let Some(id) = feed::youtube_id(url).filter(|_| !self.settings.youtube_plain).map(str::to_string) else {
            return Task::none();
        };
        self.want_image(Fit::Inline, &feed::youtube_picture(&id));
        if self.youtube.contains_key(&id) {
            return Task::none();
        }
        self.youtube.insert(id.clone(), None);
        Task::perform(feed::youtube_title(id.clone()), move |title| Message::YouTubeTitle(id.clone(), title))
    }

    /// The picture to draw now: for an animation, the frame for this moment.
    fn picture(&self, fit: Fit, url: &str) -> Option<&image::Handle> {
        match self.images.get(&(fit, url.trim().to_string())) {
            Some(Img::Ready(handle)) => Some(handle),
            Some(Img::Animated { frames, delays, total }) => {
                let mut t = (self.anim_ms % *total as u64) as u32;
                for (frame, delay) in frames.iter().zip(delays) {
                    if t < *delay {
                        return Some(frame);
                    }
                    t -= delay;
                }
                frames.last()
            }
            _ => None,
        }
    }

    fn want_profile_picture(&mut self, metadata: &Metadata) {
        if let Some(url) = metadata.picture.clone() {
            self.want_image(Fit::Square, &url);
        }
    }

    /// "Fujin Air", with unread messages and mentions in brackets.
    fn title(&self) -> String {
        let (unread, mentions) = self.saved.iter().map(|g| self.unread(g)).fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1));
        // A direct message is meant for me, like a mention.
        let direct = self.dm_unread_total();
        let (unread, mentions) = (unread + direct, mentions + direct);
        match (unread, mentions) {
            (0, _) => "Fujin Air".into(),
            (n, 0) => format!("Fujin Air ({n})"),
            (n, m) => format!("Fujin Air (@{m} · {n})"),
        }
    }

    /// Unread messages and mentions of me in a group with a read marker.
    /// The open group has none: it is being read.
    fn unread(&self, group: &GroupRef) -> (usize, usize) {
        if self.group.as_ref() == Some(group) {
            return (0, 0);
        }
        let (Some(since), Some(me), Some(chat)) = (self.read.get(group), self.me(), self.chats.get(group)) else { return (0, 0) };
        chat.iter()
            .rev()
            .take_while(|e| e.created_at.as_secs() > *since)
            .filter(|e| e.pubkey != me && !self.muted.contains(&e.pubkey))
            .fold((0, 0), |(n, m), e| (n + 1, m + usize::from(compose::mentions_me(e, &me))))
    }

    fn mark_read(&mut self, group: &GroupRef) {
        self.read.insert(group.clone(), Timestamp::now().as_secs());
        self.read_dirty = true;
    }

    fn save_read(&mut self) {
        let Some(me) = self.me() else { return };
        if !self.read_dirty {
            return;
        }
        self.read_dirty = false;
        let mut markers: HashMap<String, u64> = self.read.iter().map(|(g, t)| (g.code(), *t)).collect();
        markers.extend(self.main_markers());
        markers.insert("notif:*".into(), self.ui.notif_read);
        store::save_read(&me.to_hex(), &markers);
        self.save_extra_markers();
    }

    /// (Re)subscribes to the chat of the saved groups on one relay.
    fn watch_saved(&mut self, relay: String) -> Task<Message> {
        let old = self.saved_subs.remove(&relay).unwrap_or_default();
        let unwatch = Task::batch(old.into_iter().map(|id| Task::future(net::unwatch(id)).discard()));
        let groups: Vec<&GroupRef> = self.saved.iter().filter(|g| g.relay == relay && !self.refused.contains(g)).collect();
        if groups.is_empty() {
            return unwatch;
        }
        let floor = Timestamp::now().as_secs().saturating_sub(UNREAD_WINDOW);
        let since = |gs: &[&GroupRef]| Timestamp::from(gs.iter().filter_map(|g| self.read.get(*g)).min().copied().unwrap_or(floor).max(floor));
        let batches: Vec<(Vec<String>, Timestamp)> = if self.saved_split.contains(&relay) {
            groups.iter().map(|g| (vec![g.id.clone()], since(&[*g]))).collect()
        } else {
            vec![(groups.iter().map(|g| g.id.clone()).collect(), since(&groups))]
        };
        let r = relay.clone();
        let watch = Task::perform(
            async move {
                let mut out = Vec::new();
                for (ids, since) in batches {
                    out.push(net::watch_saved(relay.clone(), ids, since).await);
                }
                out
            },
            move |res| Message::SavedWatched(r.clone(), res),
        );
        Task::batch([unwatch, watch])
    }

    /// All custom emoji on offer here: my sets, then what others used in this group.
    fn known_emoji(&self) -> Vec<(&str, &str)> {
        let mut out: Vec<(&str, &str)> = Vec::new();
        let seen = self.group.as_ref().and_then(|g| self.seen_emoji.get(g));
        for (code, url) in self.emoji_sets.iter().flat_map(|s| s.emoji.iter()).chain(seen.into_iter().flatten()) {
            if !out.iter().any(|(c, _)| c == code) {
                out.push((code, url));
            }
        }
        out
    }

    /// Suggestions for the word being typed: people for @, emoji for :.
    fn suggestions(&self) -> Vec<Suggestion> {
        let Some((_, token)) = compose::token_at_end(&self.composer) else { return Vec::new() };
        match token {
            Token::Mention(query) => {
                let Some(group) = &self.group else { return Vec::new() };
                let query = query.to_lowercase();
                // Recent writers first, then admins and members.
                let mut people: Vec<PublicKey> = Vec::new();
                let chat = self.chats.get(group).map(|c| c.iter().rev().map(|e| e.pubkey).collect::<Vec<_>>()).unwrap_or_default();
                let lists = [&self.admins, &self.members].into_iter().filter_map(|m| m.get(group)).flat_map(|(_, l)| l.iter().copied());
                for p in chat.into_iter().chain(lists) {
                    if Some(p) != self.me() && !people.contains(&p) {
                        people.push(p);
                    }
                }
                people
                    .into_iter()
                    .map(|p| (self.name(&p), p))
                    .filter(|(name, _)| name.to_lowercase().contains(&query))
                    .take(8)
                    .map(|(name, p)| Suggestion::Person(name, p))
                    .collect()
            }
            Token::Emoji(query) => {
                let query = query.to_lowercase();
                self.known_emoji()
                    .into_iter()
                    .filter(|(code, _)| code.to_lowercase().contains(&query))
                    .take(12)
                    .map(|(c, u)| Suggestion::Emoji(c.to_string(), u.to_string()))
                    .collect()
            }
        }
    }

    /// Where feeds are read: bootstrap and my read relays.
    fn feed_relays(&self) -> Vec<String> {
        let mut out = net::bootstrap();
        for r in &self.read_relays {
            if !out.contains(r) {
                out.push(r.clone());
            }
        }
        out
    }

    fn feed_of(&self, sub: &SubscriptionId) -> Option<feed::Tab> {
        self.feeds.iter().find(|(_, f)| f.sub.as_ref() == Some(sub)).map(|(t, _)| *t)
    }

    /// Starts a feed's live subscription (once).
    fn start_feed(&mut self, tab: feed::Tab) -> Task<Message> {
        if self.feeds.get(&tab).is_some_and(|f| f.sub.is_some()) {
            return Task::none();
        }
        let filters = match tab {
            feed::Tab::All => feed::all_filters(60),
            feed::Tab::Circle => {
                let Some(contacts) = &self.contacts else { return Task::none() };
                let mut authors = groups::parse_people(contacts);
                authors.extend(self.me());
                feed::circle_filters(&authors, 100)
            }
        };
        // The id is set before asking (no second REQ while the first is on its
        // way, and a fast relay's first answers are not dropped).
        let sub = SubscriptionId::generate();
        self.feeds.entry(tab).or_default().sub = Some(sub.clone());
        // nostr-sdk hands every event out once per run: what another feed (or
        // a profile, a thread) already got never comes to this REQ. Take it
        // from what is here.
        let kinds = [Kind::TextNote, Kind::Repost, Kind::LongFormTextNote, Kind::Custom(21), Kind::Custom(22)];
        let known: Vec<Event> = match tab {
            feed::Tab::Circle => {
                let mut authors: HashSet<PublicKey> = self.contacts.as_ref().map(groups::parse_people).unwrap_or_default().into_iter().collect();
                authors.extend(self.me());
                self.notes.values().filter(|e| kinds.contains(&e.kind) && authors.contains(&e.pubkey)).cloned().collect()
            }
            feed::Tab::All => {
                let other: Vec<EventId> = self.feeds.get(&feed::Tab::Circle).map(|f| f.shown.clone()).unwrap_or_default();
                other.iter().filter_map(|id| self.notes.get(id)).cloned().collect()
            }
        };
        for e in known {
            self.add_note(tab, e);
        }
        Task::perform(net::watch_general_as(sub, filters, self.feed_relays()), move |r| Message::FeedWatched(tab, r))
    }

    /// The time a feed entry is sorted by (a repost: when it was reposted).
    fn note_time(&self, id: &EventId) -> Timestamp {
        self.notes.get(id).map(|e| e.created_at).unwrap_or(Timestamp::from(0))
    }

    fn is_animated(&self, url: &str) -> bool {
        [Fit::Emoji, Fit::Inline, Fit::Thumb, Fit::Full]
            .iter()
            .any(|fit| matches!(self.images.get(&(*fit, url.trim().to_string())), Some(Img::Animated { .. })))
    }

    /// Is anything animated in what is shown right now?
    fn animation_visible(&self) -> bool {
        let in_text = |content: &str, emoji: &mut dyn Iterator<Item = &str>| {
            for url in emoji {
                if self.is_animated(url) {
                    return true;
                }
            }
            media::split_pictures(content).1.iter().any(|u| self.is_animated(u))
        };
        if let Some(Overlay::Picture(url)) = &self.overlay {
            return self.is_animated(url);
        }
        if self.picker.is_some() {
            return true;
        }
        if self.settings.gifs_still {
            // Only the message under the pointer.
            let hovered = self.hovered.and_then(|id| self.group.as_ref().and_then(|g| self.chats.get(g)).and_then(|c| c.iter().rev().find(|e| e.id == id)));
            return hovered.is_some_and(|e| {
                in_text(&e.content, &mut media::emoji_tags(e).into_iter().map(|(_, u)| u))
                    || self.reactions.get(&e.id).is_some_and(|r| r.keys().any(|g| self.reaction_emoji.get(g).is_some_and(|u| self.is_animated(u))))
            });
        }
        match self.section {
            Section::Groups => {
                let Some(chat) = self.group.as_ref().and_then(|g| self.chats.get(g)) else { return false };
                chat.iter().rev().take(80).any(|e| {
                    in_text(&e.content, &mut media::emoji_tags(e).into_iter().map(|(_, u)| u))
                        || self.reactions.get(&e.id).is_some_and(|r| r.keys().any(|g| self.reaction_emoji.get(g).is_some_and(|u| self.is_animated(u))))
                })
            }
            // Big emojis move, and the arrows of a message on its way run.
            Section::Direct => self.dm_peer.and_then(|p| self.dms.get(&p)).is_some_and(|l| {
                l.iter().rev().take(80).any(|m| {
                    in_text(&m.text, &mut m.emoji.iter().map(|(_, u)| u.as_str()))
                        || m.state == DmState::Sending
                        || (m.file.is_none() && m.emoji.is_empty() && dm_route::emoji_only(&m.text).is_some())
                })
            }),
            Section::Home | Section::Notifications | Section::Live | Section::Music | Section::Profile | Section::Search | Section::Reader | Section::Screen | Section::Console => false,
            Section::Feed => {
                let shown = self.feeds.get(&self.feed_tab).map(|f| f.shown.iter().take(60).collect::<Vec<_>>()).unwrap_or_default();
                shown.into_iter().chain(self.thread_ids.iter()).filter_map(|id| self.notes.get(id)).any(|e| {
                    let inner = feed::reposted(e);
                    let note = inner.as_ref().unwrap_or(e);
                    in_text(&note.content, &mut media::emoji_tags(note).into_iter().map(|(_, u)| u))
                })
            }
        }
    }

    /// Queues a desktop notification (sent on the next tick, several at once
    /// become one).
    fn queue_notification(&mut self, title: String, body: &str) {
        if self.settings.notifications_off {
            return;
        }
        let body = if self.settings.notification_hide_text { String::new() } else { excerpt(&self.plain_text(body), 120) };
        self.notify_queue.push((title, body));
    }

    /// Does a note pass the spam filter? (Used for "All" and thread replies.)
    fn passes_filter(&self, note: &Event) -> bool {
        if self.show_filtered || self.me() == Some(note.pubkey) || self.follows(&note.pubkey) {
            return true;
        }
        match self.settings.spam {
            store::SpamFilter::Off => true,
            store::SpamFilter::Basic => {
                // No profile: looked up, nothing found.
                let no_profile = self.asked.contains(&note.pubkey) && !self.profiles.contains_key(&note.pubkey);
                !feed::looks_like_junk(&note.content) && !no_profile
            }
            // Until the network is loaded, fall back to the basic rules.
            store::SpamFilter::Network if self.wot.is_empty() => !feed::looks_like_junk(&note.content),
            store::SpamFilter::Network => self.wot.contains(&note.pubkey),
        }
    }

    /// Loads my network (the follow lists of the people I follow), once.
    fn load_wot(&mut self) -> Task<Message> {
        if self.settings.spam != store::SpamFilter::Network || self.wot_loading || !self.wot.is_empty() {
            return Task::none();
        }
        let Some(contacts) = &self.contacts else { return Task::none() };
        let follows = groups::parse_people(contacts);
        if follows.is_empty() {
            return Task::none();
        }
        self.wot_loading = true;
        let filters: Vec<Filter> = follows.chunks(300).map(|c| Filter::new().kind(Kind::ContactList).authors(c.to_vec())).collect();
        let relays = self.feed_relays();
        Task::perform(
            async move {
                let mut wot: HashSet<PublicKey> = follows.iter().copied().collect();
                for list in net::fetch_general(filters, relays).await {
                    wot.extend(groups::parse_people(&list));
                }
                wot
            },
            Message::WotLoaded,
        )
    }

    /// File dialog for a picture, GIF or video to attach.
    /// A private envelope came from `relay`: into its message's route, or kept
    /// until the envelope is opened.
    fn envelope_seen(&mut self, wrap: EventId, relay: String) {
        match self.wrap_msg.get(&wrap).copied() {
            Some((msg, kind)) => self.route_seen(msg, kind, relay),
            None => {
                if self.wrap_seen.len() > 20_000 {
                    self.wrap_seen.clear();
                }
                let list = self.wrap_seen.entry(wrap).or_default();
                if !list.contains(&relay) {
                    list.push(relay);
                }
            }
        }
    }

    fn route_seen(&mut self, msg: EventId, kind: Envelope, relay: String) {
        let Some(route) = self.routes.get_mut(&msg) else { return };
        let relay = groups::normalize_relay(&relay).unwrap_or(relay);
        match kind {
            Envelope::Incoming => {
                if route.seen_on.contains(&relay) {
                    return;
                }
                route.seen_on.push(relay);
                route.seen_on.sort();
            }
            Envelope::MyCopy | Envelope::ForPeer => {
                let list = if kind == Envelope::MyCopy { &mut route.to_me } else { &mut route.to_peer };
                if list.iter().any(|h| h.relay == relay && h.present == Some(true)) {
                    return;
                }
                *list = dm_route::merge(list, &[Hop { relay, present: Some(true), ..Default::default() }]);
            }
        }
        self.routes_dirty = true;
    }

    /// An opened message: its envelope belongs to it from now on (also for
    /// the relays that brought it before).
    fn link_envelope(&mut self, wrap: EventId, dm: &Dm) {
        let kind = if dm.from_me { Envelope::MyCopy } else { Envelope::Incoming };
        self.wrap_msg.entry(wrap).or_insert((dm.id, kind));
        let now = Timestamp::now().as_secs();
        self.routes.entry(dm.id).or_insert_with(|| dm_route::Route {
            out: dm.from_me,
            legacy: dm.legacy,
            wrap: (!dm.from_me).then(|| wrap.to_hex()),
            own_wrap: dm.from_me.then(|| wrap.to_hex()),
            // Old messages loading now: their own time, not "now".
            at: if now.saturating_sub(dm.at.as_secs()) < 600 { now } else { dm.at.as_secs() },
            ..Default::default()
        });
        let (msg, kind) = self.wrap_msg[&wrap];
        for relay in self.wrap_seen.remove(&wrap).unwrap_or_default() {
            self.route_seen(msg, kind, relay);
        }
    }

    fn pick_attachment(&self) -> Task<Message> {
        if self.section == Section::Direct && !self.in_thread {
            // Private chat: any file (PDF, …), sent encrypted.
            return Task::perform(async { rfd::AsyncFileDialog::new().pick_file().await.map(|f| f.path().to_path_buf()) }, Message::AttachChosen);
        }
        Task::perform(
            async {
                rfd::AsyncFileDialog::new()
                    .add_filter(tr("Pictures, GIFs and videos", "Bilder, GIFs und Videos"), &["png", "jpg", "jpeg", "gif", "webp", "mp4", "webm", "mov"])
                    .pick_file()
                    .await
                    .map(|f| f.path().to_path_buf())
            },
            Message::AttachChosen,
        )
    }

    /// The composer of the open section and its widget id.
    fn active_composer(&mut self) -> (&mut draft::Draft, &'static str) {
        if self.in_thread && matches!(self.section, Section::Feed | Section::Profile | Section::Search) && self.thread_root.is_some() {
            return (&mut self.thread_composer, "thread_composer");
        }
        match self.section {
            Section::Live => (&mut self.media.chat_input, "live_chat"),
            Section::Direct => (&mut self.dm_composer, "dm_composer"),
            Section::Feed => (&mut self.feed_composer, "feed_composer"),
            _ => (&mut self.composer, "composer"),
        }
    }

    /// Puts text at the end of the open composer and focuses it.
    fn insert_into_composer(&mut self, insert: &str) -> Task<Message> {
        let (target, id) = self.active_composer();
        if !target.is_empty() && !target.ends_with(' ') {
            target.push(' ');
        }
        target.push_str(insert);
        target.push(' ');
        iced::widget::operation::focus(id)
    }

    /// NIP-92 tags for uploaded files whose link is in the text.
    fn imeta_for(&self, text: &str) -> Vec<Tag> {
        self.attachments.iter().filter(|(url, _)| text.contains(url.as_str())).map(|(_, tag)| tag.clone()).collect()
    }

    /// Pictures linked in a text get loaded for the message view.
    fn want_pictures(&mut self, text: &str) {
        for url in media::split_pictures(text).1 {
            self.want_image(Fit::Inline, &url);
        }
    }

    /// Profiles of people mentioned in a text, for their names.
    fn want_mentioned(&mut self, content: &str) {
        let people: Vec<PublicKey> = compose::pieces(content, &[]).into_iter().filter_map(|p| if let Piece::Mention(p) = p { Some(p) } else { None }).collect();
        for p in people {
            self.want(p);
        }
    }

    fn add_note(&mut self, tab: feed::Tab, event: Event) {
        let shown_note = feed::reposted(&event).unwrap_or_else(|| event.clone());
        if event.kind == Kind::Repost && shown_note.id == event.id {
            return; // a repost we cannot show
        }
        if self.muted.contains(&event.pubkey) || self.muted.contains(&shown_note.pubkey) {
            return;
        }
        let id = event.id;
        let at = event.created_at;
        self.want(event.pubkey);
        self.want(shown_note.pubkey);
        self.want_mentioned(&shown_note.content);
        self.want_pictures(&shown_note.content);
        for (_, url) in media::emoji_tags(&shown_note) {
            self.want_image(Fit::Emoji, url);
        }
        if let Some(url) = feed::article_image(&shown_note) {
            self.want_image(Fit::Inline, &url);
        }
        for video in feed::event_videos(&shown_note) {
            if let Some(url) = feed::video_preview(&shown_note, &video) {
                self.want_image(Fit::Inline, &url);
            }
        }
        // The reposted note by its own id too: thread, reader and menu find it.
        if shown_note.id != id {
            self.notes.entry(shown_note.id).or_insert(shown_note);
        }
        self.notes.entry(id).or_insert(event);
        let newest = self.feeds.get(&tab).and_then(|f| f.shown.first()).map(|i| self.note_time(i));
        let notes = &self.notes;
        let feed = self.feeds.entry(tab).or_default();
        if feed.shown.contains(&id) || feed.pending.contains(&id) {
            return;
        }
        // Late answers from slow relays slot in silently; really new ones wait.
        if feed.loaded && newest.is_some_and(|n| at > n) {
            feed.pending.push(id);
        } else {
            let pos = feed.shown.partition_point(|i| notes.get(i).is_some_and(|e| e.created_at > at));
            feed.shown.insert(pos, id);
            feed.shown.truncate(2000);
        }
    }

    fn add_thread_note(&mut self, event: Event) {
        if event.kind != Kind::TextNote || self.muted.contains(&event.pubkey) {
            return;
        }
        self.want(event.pubkey);
        self.want_mentioned(&event.content);
        self.want_pictures(&event.content);
        let id = event.id;
        let at = event.created_at;
        self.notes.entry(id).or_insert(event);
        if Some(id) == self.thread_root || self.thread_ids.contains(&id) {
            return;
        }
        let notes = &self.notes;
        let pos = self.thread_ids.partition_point(|i| notes.get(i).is_some_and(|e| e.created_at <= at));
        self.thread_ids.insert(pos, id);
    }

    /// Keeps a built message for retries and sends it.
    /// The account just added is for messages only: back to the main one,
    /// which signs it in beside itself.
    fn added_for_mail(&mut self, added: PublicKey) -> Option<Task<Message>> {
        let main = self.mail.adding_for.take()?;
        let added = added.to_hex();
        if added != main
            && let Some(a) = self.accounts.list.iter_mut().find(|a| a.pubkey.as_deref() == Some(&added))
        {
            a.mail = a.can_decrypt();
            if !a.mail {
                self.toast = Some((tr("An npub can only read public posts: private messages need the nsec or a signer app.", "Ein npub liest nur Öffentliches: private Nachrichten brauchen den nsec oder eine Signer-App.").into(), std::time::Instant::now()));
            }
        }
        self.accounts.active = Some(main.clone());
        store::save_accounts(&self.accounts);
        self.adding_account = false;
        self.saved_remote = None;
        self.login_input.clear();
        self.new_key = false;
        Some(Task::perform(net::reset(), move |_| Message::AccountSwitched(main.clone())))
    }

    fn deliver_dm(&mut self, id: EventId, out: Outgoing) -> Task<Message> {
        self.dm_outbox.entry(id).or_insert((out.clone(), 1));
        Task::perform(net::deliver_dm(self.mailbox(), out, self.dm_relays()), move |(out, report, r)| Message::DmDelivered(id, Box::new(out), Box::new(report), r))
    }

    fn set_dm_state(&mut self, id: EventId, state: DmState) {
        if let Some(m) = self.dms.values_mut().flat_map(|l| l.iter_mut()).find(|m| m.id == id) {
            m.state = state;
        } else if let DmState::Failed(e) = state {
            // A reaction has no line of its own: say it here.
            self.dm_error = Some(format!("{}: {e}", tr("Reaction not sent", "Reaktion nicht gesendet")));
        }
    }

    /// Where the main account's DMs are read (calls go there too).
    fn main_dm_relays(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for r in self.inbox.iter().chain(self.read_relays.iter()).cloned().chain(net::bootstrap()) {
            if !out.contains(&r) {
                out.push(r);
            }
        }
        out
    }

    /// Where the DMs of this mailbox are read: inbox, read relays, bootstrap.
    fn dm_relays(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let (inbox, read) = self.mail_relays();
        for r in inbox.iter().chain(read.iter()).cloned().chain(net::bootstrap()) {
            if !out.contains(&r) {
                out.push(r);
            }
        }
        out
    }

    /// A "stopped typing" signal, so the partner's indicator is gone at once.
    fn typing_idle(&self, peer: PublicKey) -> Task<Message> {
        if self.mail_can_sign() && self.dm_last_typing.is_some_and(|(p, on, _)| p == peer && on) {
            let relays = self.dm_relays();
            return Task::perform(net::send_typing(self.mailbox(), peer, false, relays), |r| Message::DmTypingSent(r));
        }
        Task::none()
    }

    fn dm_unread(&self, peer: &PublicKey) -> usize {
        if self.section == Section::Direct && self.mailbox_visible() && self.dm_peer.as_ref() == Some(peer) {
            return 0;
        }
        if self.muted.contains(peer) {
            return 0;
        }
        let since = self.dm_read.get(peer).copied().unwrap_or(0).max(self.dm_since);
        self.dms.get(peer).map(|l| l.iter().filter(|m| !m.from_me && m.at.as_secs() > since).count()).unwrap_or(0)
    }

    fn dm_unread_total(&self) -> usize {
        self.mailbox_unread(None) + self.mail.extras.iter().map(|(p, _)| self.mailbox_unread(Some(*p))).sum::<usize>()
    }

    /// Marks the open conversation as read when leaving it.
    fn leave_dm(&mut self) {
        if let (Section::Direct, Some(peer)) = (self.section, self.dm_peer) {
            self.dm_read.insert(peer, Timestamp::now().as_secs());
            self.read_dirty = true;
            self.save_read();
        }
    }

    /// The upload server: the user's choice or the default.
    fn blossom(&self) -> String {
        self.settings.blossom.clone().unwrap_or_else(|| net::BLOSSOM.to_string())
    }

    fn set_mutes(&mut self, mutes: Option<Event>) {
        self.muted = mutes.as_ref().map(|e| groups::parse_people(e).into_iter().collect()).unwrap_or_default();
        self.mutes = mutes;
    }

    fn follows(&self, pubkey: &PublicKey) -> bool {
        self.contacts.as_ref().is_some_and(|c| groups::parse_people(c).contains(pubkey))
    }

    fn remember_emoji(&mut self, group: GroupRef, event: &Event) {
        let found: Vec<(String, String)> = media::emoji_tags(event).into_iter().map(|(c, u)| (c.to_string(), u.to_string())).collect();
        if found.is_empty() {
            return;
        }
        for (_, url) in &found {
            self.want_image(Fit::Emoji, url);
        }
        let list = self.seen_emoji.entry(group).or_default();
        for (code, url) in found {
            if !list.iter().any(|(c, _)| *c == code) {
                list.push((code, url));
            }
        }
    }

    fn add_to_rail(&mut self, relay: &str) {
        if !self.rail.iter().any(|r| r == relay) {
            self.rail.push(relay.to_string());
        }
    }

    fn me(&self) -> Option<PublicKey> {
        self.session.as_ref().map(|s| s.pubkey)
    }

    /// Quoted notes of what is on screen (feed, thread, profile) that are not
    /// here yet: one request for all, on the start relays and the hints.
    fn fetch_quotes(&mut self) -> Task<Message> {
        let mut ids: Vec<EventId> = Vec::new();
        let mut relays: Vec<String> = net::bootstrap();
        let mut shown: Vec<EventId> = Vec::new();
        match self.section {
            Section::Feed => {
                shown.extend(self.feeds.get(&self.feed_tab).map(|f| f.shown.iter().take(80).copied().collect::<Vec<_>>()).unwrap_or_default());
                shown.extend(self.thread_ids.iter().copied());
                shown.extend(self.thread_root);
            }
            Section::Profile => {
                shown.extend(self.media.profile_notes.iter().take(80).copied());
                shown.extend(self.thread_ids.iter().copied());
                shown.extend(self.thread_root);
            }
            Section::Search => {
                shown.extend(self.search.notes.iter().take(80).copied());
                shown.extend(self.thread_ids.iter().copied());
                shown.extend(self.thread_root);
            }
            _ => return Task::none(),
        }
        for id in shown {
            let Some(e) = self.notes.get(&id) else { continue };
            let note = feed::reposted(e).unwrap_or_else(|| e.clone());
            for (q, hints) in feed::quoted_refs(&note.content) {
                if self.notes.contains_key(&q) || self.quoted.contains_key(&q) || !self.quote_asked.insert(q) {
                    continue;
                }
                ids.push(q);
                for h in hints.into_iter().filter_map(|h| groups::normalize_relay(&h)).take(2) {
                    if !relays.contains(&h) && relays.len() < 12 {
                        relays.push(h);
                    }
                }
            }
        }
        if ids.is_empty() {
            return Task::none();
        }
        Task::perform(net::fetch_general(vec![Filter::new().ids(ids)], relays), Message::Quoted)
    }

    fn can_sign(&self) -> bool {
        self.session.as_ref().is_some_and(|s| s.can_sign)
    }

    fn want(&mut self, pubkey: PublicKey) {
        if !self.profiles.contains_key(&pubkey) && !self.asked.contains(&pubkey) {
            self.wanted.insert(pubkey);
        }
    }

    fn name(&self, pubkey: &PublicKey) -> String {
        self.profiles
            .get(pubkey)
            .and_then(|m| m.display_name.clone().filter(|n| !n.trim().is_empty()).or_else(|| m.name.clone()))
            .filter(|n| !n.trim().is_empty())
            .unwrap_or_else(|| short_npub(pubkey))
    }

    fn is_admin(&self, group: &GroupRef) -> bool {
        let Some(me) = self.me() else { return false };
        self.admins.get(group).is_some_and(|(_, l)| l.contains(&me))
    }

    /// Join requests from people who are not in the group (yet).
    fn waiting_requests(&self, group: &GroupRef) -> Vec<(PublicKey, u64)> {
        let inside = |p: &PublicKey| [&self.members, &self.admins].iter().any(|m| m.get(group).is_some_and(|(_, l)| l.contains(p)));
        self.join_requests.get(group).map(|l| l.iter().filter(|(p, _)| !inside(p)).copied().collect()).unwrap_or_default()
    }

    /// The relay's role for admins: one named like "admin", else "admin".
    fn admin_role(&self, group: &GroupRef) -> String {
        self.roles.get(group).and_then(|r| r.iter().find(|n| n.to_lowercase().contains("admin")).cloned()).unwrap_or_else(|| "admin".into())
    }

    fn group_form_error(&mut self, e: String) {
        if let Some(Overlay::Group(form)) = &mut self.overlay {
            form.saving = false;
            form.error = Some(e);
        } else {
            self.notice = Some(e);
        }
    }

    /// Takes a deleted message out of every chat.
    fn forget_message(&mut self, id: EventId) {
        self.deleted.insert(id);
        for chat in self.chats.values_mut() {
            chat.retain(|e| e.id != id);
        }
    }

    fn is_member(&self, group: &GroupRef) -> bool {
        let Some(me) = self.me() else { return false };
        let has = |m: &HashMap<GroupRef, (u64, Vec<PublicKey>)>| m.get(group).is_some_and(|(_, l)| l.contains(&me));
        has(&self.members) || has(&self.admins)
    }

    /// What is on screen, roughly: a change starts an animation.
    fn scene(&self) -> Scene {
        (
            self.section,
            self.overlay.as_ref().map(std::mem::discriminant),
            self.menu.is_some(),
            self.toast.as_ref().map(|(t, _)| t.clone()).or_else(|| self.zoom_toast.map(|_| "zoom".into())),
            self.float_shown(),
            self.picker.as_ref().map(std::mem::discriminant),
        )
    }

    /// One step of the app: the update, then the tray catches up.
    fn step(&mut self, message: Message) -> Task<Message> {
        let before = self.page_key();
        let task = self.update(message);
        self.sync_tray();
        // Back on a list (feed tab, profile, chat): where it was scrolled to.
        if self.page_key() != before {
            self.scroll_hold = Some(std::time::Instant::now());
            // Twice: once the page is built, once more after late layout.
            let later = Task::batch([60u64, 250].map(|ms| Task::perform(tokio::time::sleep(Duration::from_millis(ms)), |_| Message::RestoreScroll)));
            return Task::batch([task, later]);
        }
        task
    }

    /// What page is shown: a change means a list may have to be scrolled back.
    fn page_key(&self) -> (Section, feed::Tab, Option<GroupRef>, Option<PublicKey>, Option<EventId>, bool) {
        (self.section, self.feed_tab, self.group.clone(), self.media.profile, self.media.reading, self.overlay.is_some())
    }

    /// Scrolls the list on screen back to where it was left.
    fn restore_scroll(&self) -> Task<Message> {
        use iced::widget::scrollable::AbsoluteOffset;
        match self.section {
            // Both tabs (and all profiles) share one scroll area: no position
            // known means the top, not where the other list was.
            Section::Feed => {
                let y = self.feed_offsets.get(&self.feed_tab).copied().unwrap_or(0.0);
                iced::widget::operation::scroll_to("feed", AbsoluteOffset { x: 0.0, y })
            }
            Section::Profile => {
                let y = match (self.profile_offset, self.media.profile) {
                    (Some((pk, y)), Some(now)) if pk == now => y,
                    _ => 0.0,
                };
                iced::widget::operation::scroll_to("profile_scroll", AbsoluteOffset { x: 0.0, y })
            }
            // No group open: the home page is shown.
            Section::Groups if self.group.is_none() => {
                let y = self.page_offsets.get(&Section::Home).copied().unwrap_or(0.0);
                iced::widget::operation::scroll_to(PAGE_SCROLL, AbsoluteOffset { x: 0.0, y })
            }
            Section::Groups => match self.group.as_ref().and_then(|g| self.chat_offsets.get(g)) {
                Some(&y) if y > 0.0 => iced::widget::operation::scroll_to("chat_scroll", AbsoluteOffset { x: 0.0, y }),
                _ => Task::none(),
            },
            // iced hands the old page's position to the new one (same place in
            // the widget tree), so these go to their own, or to the top.
            Section::Reader => iced::widget::operation::snap_to("reader_scroll", scrollable::RelativeOffset { x: 0.0, y: self.media.reader_y }),
            section => {
                let y = self.page_offsets.get(&section).copied().unwrap_or(0.0);
                iced::widget::operation::scroll_to(PAGE_SCROLL, AbsoluteOffset { x: 0.0, y })
            }
        }
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        let (cause, started) = (resources::Cause::of(&message), std::time::Instant::now());
        let (target, message) = mailbox::target(message);
        let (was_in, was_shown) = (self.mailbox(), self.mail.shown);
        if let Some(who) = target {
            if !mailbox::known(self, who) {
                return Task::none();
            }
            self.swap_mailbox(who);
        }
        let before = self.scene();
        let task = self.update_inner(message);
        let after = self.scene();
        // What this starts belongs to the mailbox it was started in.
        let task = if self.mail.extras.is_empty() {
            task
        } else {
            let who = self.mailbox();
            task.map(move |m| if mailbox::is_answer(&m) { Message::For(who, Box::new(m)) } else { m })
        };
        if target.is_some() {
            // Back to where we were: an update can be called from within one.
            self.swap_mailbox(if self.mail.shown == was_shown { was_in } else { self.mail.shown });
        }
        resources::note_update(cause, started.elapsed());
        if before != after {
            let now = Some(std::time::Instant::now());
            if before.0 != after.0 {
                self.anim_page = now;
            }
            if before.1 != after.1 && after.1.is_some() {
                self.anim_overlay = now;
            }
            if (before.2 != after.2 && after.2) || (before.5 != after.5 && after.5.is_some()) {
                self.anim_menu = now;
            }
            if before.3 != after.3 && after.3.is_some() && before.3.is_none() {
                self.anim_toast = now;
            }
            if before.4 != after.4 && after.4 {
                self.anim_float = now;
            }
        }
        task
    }

    fn update_inner(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::LoginInput(s) => {
                self.login_input = s;
                self.login_error = None;
                self.new_key = false;
            }
            Message::CreateKey => {
                let keys = Keys::generate();
                self.login_input = keys.secret_key().to_bech32().unwrap_or_default();
                self.new_key = true;
            }
            Message::CopyNewKey => return iced::clipboard::write(self.login_input.clone()),
            Message::Login => {
                let input = self.login_input.trim().to_string();
                if input.starts_with("bunker://") {
                    let client = Keys::generate();
                    let login = net::RemoteLogin { uri: input, client_secret: client.secret_key().to_secret_hex() };
                    self.connecting = true;
                    self.login_error = None;
                    return Task::perform(net::login_remote(login, Duration::from_secs(120)), Message::RemoteLoggedIn);
                }
                let (nsec, npub) = if input.starts_with("nsec") || input.len() == 64 {
                    (Some(input.as_str()), None)
                } else {
                    (None, Some(input.as_str()))
                };
                match net::login(nsec, npub) {
                    Ok(session) => {
                        let saved = store::SavedAccount {
                            nsec: nsec.map(str::to_string),
                            npub: npub.map(str::to_string),
                            pubkey: Some(session.pubkey.to_hex()),
                            ..Default::default()
                        };
                        self.accounts.upsert(saved);
                        if let Some(back) = self.added_for_mail(session.pubkey) {
                            return back;
                        }
                        store::save_accounts(&self.accounts);
                        self.adding_account = false;
                        self.login_input.clear();
                        return self.start(session);
                    }
                    Err(_) => self.login_error = Some(tr("That is not a valid nsec, npub or bunker:// link.", "Das ist kein gültiger nsec, npub oder bunker://-Link.").into()),
                }
            }
            Message::StartPairing => {
                let login = net::new_pairing();
                // Test hook: the link on stderr, for examples/test_bunker to play the phone.
                if std::env::var("FUJIN_PRINT_PAIRING").is_ok() {
                    eprintln!("PAIRING {}", login.uri);
                }
                let Ok(qr) = iced::widget::qr_code::Data::new(login.uri.as_bytes()) else { return Task::none() };
                self.pairing = Some((login.clone(), qr));
                self.connecting = true;
                self.login_error = None;
                // The user scans, checks and approves on the phone: give it time.
                return Task::perform(net::login_remote(login, Duration::from_secs(300)), Message::RemoteLoggedIn);
            }
            Message::CancelPairing => {
                self.pairing = None;
                self.connecting = false;
            }
            Message::ReconnectSigner => {
                let Some(login) = self.saved_remote.clone() else { return Task::none() };
                self.connecting = true;
                self.login_error = None;
                return Task::perform(net::login_remote(login, Duration::from_secs(60)), Message::RemoteLoggedIn);
            }
            Message::RemoteLoggedIn(res) => {
                self.connecting = false;
                // A late answer to a pairing that was cancelled in the meantime counts too.
                self.pairing = None;
                match res {
                    Ok((session, login)) => {
                        let saved = store::SavedAccount {
                            bunker: Some(login.uri.clone()),
                            client_secret: Some(login.client_secret.clone()),
                            pubkey: Some(session.pubkey.to_hex()),
                            ..Default::default()
                        };
                        // A signer login saved by an older version has no key yet: drop that entry.
                        self.accounts.list.retain(|a| !(a.pubkey.is_none() && a.bunker.is_some()));
                        self.accounts.upsert(saved);
                        if let Some(back) = self.added_for_mail(session.pubkey) {
                            return back;
                        }
                        store::save_accounts(&self.accounts);
                        self.adding_account = false;
                        self.saved_remote = None;
                        self.login_input.clear();
                        return self.start(session);
                    }
                    Err(e) => {
                        self.login_error = Some(format!("{}: {e}", tr("The signer app did not answer", "Die Signer-App hat nicht geantwortet")));
                    }
                }
            }
            Message::Logout => {
                // Logging out removes this account; another saved one takes over.
                if let Some(me) = self.me() {
                    self.accounts.remove(&me.to_hex());
                } else if let Some(active) = self.accounts.active.clone() {
                    self.accounts.remove(&active);
                }
                store::save_accounts(&self.accounts);
                let next = self.accounts.active().and_then(|a| a.pubkey.clone());
                self.reset_app();
                return Task::perform(net::reset(), move |_| match next.clone() {
                    Some(p) => Message::AccountSwitched(p),
                    None => Message::CloseMenu,
                });
            }
            Message::SwitchAccount(pubkey) => {
                if self.me().is_some_and(|me| me.to_hex() == pubkey) && !self.adding_account {
                    return Task::none();
                }
                self.save_read();
                self.reset_app();
                return Task::perform(net::reset(), move |_| Message::AccountSwitched(pubkey.clone()));
            }
            Message::AccountSwitched(pubkey) => {
                let Some(saved) = self.accounts.get(&pubkey).cloned() else { return Task::none() };
                console::info("account", format!("switched to {}", saved.name.clone().unwrap_or_else(|| pubkey.get(..12).unwrap_or("").to_string())));
                self.accounts.active = Some(pubkey);
                store::save_accounts(&self.accounts);
                return self.login_saved(saved);
            }
            Message::AddAccount => {
                self.save_read();
                self.reset_app();
                self.adding_account = true;
                return Task::future(net::reset()).discard();
            }
            Message::AddMailAccount => {
                let main = self.me().map(|p| p.to_hex());
                let task = self.update(Message::AddAccount);
                self.mail.adding_for = main;
                return task;
            }
            Message::CancelAddAccount => {
                self.mail.adding_for = None;
                self.adding_account = false;
                self.login_input.clear();
                self.login_error = None;
                self.pairing = None;
                let Some(saved) = self.accounts.active().cloned() else { return Task::none() };
                return self.login_saved(saved);
            }
            Message::RemoveAccount(pubkey) => {
                if self.me().is_some_and(|me| me.to_hex() == pubkey) {
                    return Task::none();
                }
                // First click asks: an nsec removed here is gone from this computer.
                if self.confirm_remove.as_deref() != Some(pubkey.as_str()) {
                    self.confirm_remove = Some(pubkey);
                    return Task::none();
                }
                self.confirm_remove = None;
                let active = self.accounts.active.clone();
                let mail = self.set_mail_account(pubkey.clone(), false);
                self.accounts.remove(&pubkey);
                self.accounts.active = active;
                store::save_accounts(&self.accounts);
                return mail;
            }
            Message::AccountLoaded(owner, data) => {
                if self.me() != Some(owner) {
                    return Task::none(); // a late answer for the account before a switch
                }
                self.account_loaded = true;
                // Name and picture for the account list.
                // Only a found profile changes them (a relay hiccup must not erase the name).
                if let Some(entry) = self.accounts.list.iter_mut().filter(|_| data.profile.is_some()).find(|a| a.pubkey.as_deref() == Some(owner.to_hex().as_str())) {
                    let name = data.profile.as_ref().and_then(|m| m.display_name.clone().filter(|n| !n.trim().is_empty()).or(m.name.clone()));
                    let picture = data.profile.as_ref().and_then(|m| m.picture.clone());
                    if entry.name != name || entry.picture != picture {
                        entry.name = name;
                        entry.picture = picture;
                        store::save_accounts(&self.accounts);
                    }
                }
                if let (Some(me), Some(profile)) = (self.me(), data.profile.clone()) {
                    self.want_profile_picture(&profile);
                    self.profiles.insert(me, profile);
                }
                self.profile = data.profile;
                self.group_list = data.group_list;
                self.saved = data.groups;
                // Private entries of the list belong to my groups too.
                for g in &data.private_groups {
                    if !self.saved.contains(g) {
                        self.saved.push(g.clone());
                    }
                }
                self.ui.private_groups = data.private_groups.clone();
                self.ui.bookmark_ids = data
                    .bookmarks
                    .as_ref()
                    .map(|e| e.tags.iter().map(|t| t.as_slice()).filter(|t| t.len() >= 2 && t[0] == "e").filter_map(|t| EventId::from_hex(&t[1]).ok()).rev().collect())
                    .unwrap_or_default();
                self.ui.bookmarks = data.bookmarks.clone();
                self.emoji_sets = data.emoji;
                self.contacts = data.contacts;
                self.set_mutes(data.mutes);
                // Read markers; groups seen for the first time start as read.
                if let Some(me) = self.me() {
                    self.routes = dm_route::load(&me);
                    let markers = store::load_read(&me.to_hex());
                    self.read = markers.iter().filter_map(|(code, t)| groups::parse_group_code(code).map(|g| (g, *t))).collect();
                    self.dm_read = markers
                        .iter()
                        .filter_map(|(code, t)| code.strip_prefix("dm:").and_then(|h| PublicKey::from_hex(h).ok()).map(|p| (p, *t)))
                        .collect();
                    // DMs from before the first start do not count as unread.
                    self.dm_since = markers.get("dm:*").copied().unwrap_or_else(|| Timestamp::now().as_secs());
                    self.ui.notif_read = markers.get("notif:*").copied().unwrap_or_else(|| Timestamp::now().as_secs());
                    self.read_dirty = true;
                }
                self.read_relays = data.read_relays.clone();
                self.write_relays = data.write_relays.clone();
                self.inbox = data.inbox.clone();
                for g in self.saved.clone() {
                    if !self.read.contains_key(&g) {
                        self.mark_read(&g);
                    }
                }
                self.save_read();
                // Relays of my groups first, then the suggested ones.
                let mut rail: Vec<String> = Vec::new();
                for g in &self.saved {
                    if !rail.contains(&g.relay) {
                        rail.push(g.relay.clone());
                    }
                }
                for r in std::mem::take(&mut self.rail) {
                    if !rail.contains(&r) {
                        rail.push(r);
                    }
                }
                self.rail = rail;
                if let Some(first) = self.saved.first() {
                    self.relay = Some(first.relay.clone());
                }
                let relays = self.rail.clone();
                let mut tasks: Vec<Task<Message>> = relays.into_iter().map(|r| self.watch_relay(r)).collect();
                let saved_relays: HashSet<String> = self.saved.iter().map(|g| g.relay.clone()).collect();
                tasks.extend(saved_relays.into_iter().map(|r| self.watch_saved(r)));
                tasks.push(self.load_wot());
                tasks.push(self.watch_notifs());
                tasks.push(self.watch_statuses());
                self.load_account_status();
                if self.can_sign() && self.settings.presence.as_deref().is_some_and(|p| p != "offline") {
                    tasks.push(self.publish_status());
                }
                self.media.status_input = self.settings.status_text.clone();
                // Saved notes: load them for the "Saved" list.
                if !self.ui.bookmark_ids.is_empty() {
                    let filters = vec![Filter::new().ids(self.ui.bookmark_ids.iter().copied().take(200))];
                    tasks.push(Task::perform(net::fetch_general(filters, self.feed_relays()), |e| Message::Ui(ui::UiMsg::BookmarkedNotes(e))));
                }
                // Names for the friends list and faces for my group cards.
                for p in self.contacts.as_ref().map(groups::parse_people).unwrap_or_default().into_iter().take(150) {
                    self.want(p);
                }
                self.call.devices = calls::devices();
                if let (true, Some(me)) = (self.can_sign(), self.me()) {
                    self.dm_loading = true;
                    tasks.push(Task::perform(net::watch_dms(self.mailbox(), self.dm_relays(), me), Message::DmWatched));
                }
                // My reactions to notes (and their deletions): shown as mine, can be taken back.
                if let Some(me) = self.me() {
                    let filters = vec![Filter::new().author(me).kinds([Kind::Reaction, Kind::EventDeletion]).limit(500)];
                    let mut relays = self.feed_relays();
                    relays.extend(self.write_relays.iter().filter(|r| !relays.contains(r)).cloned().collect::<Vec<_>>());
                    tasks.push(Task::perform(net::fetch_general(filters, relays), Message::MyReactions));
                }
                // The start area is a feed: load it now that lists and relays are known.
                if self.section == Section::Feed {
                    tasks.push(self.start_feed(self.feed_tab));
                }
                return Task::batch(tasks);
            }
            Message::RelayWatched(relay, res) => match res {
                Ok(id) => {
                    self.relay_subs.insert(relay, id);
                }
                Err(e) => {
                    console::warn("relay", format!("{relay}: {e}"));
                    self.relay_subs.remove(&relay);
                }
            },
            Message::GroupWatched(group, res) => {
                if self.group.as_ref() != Some(&group) {
                    // Switched away meanwhile.
                    if let Ok(id) = res {
                        return Task::future(net::unwatch(id)).discard();
                    }
                    return Task::none();
                }
                match res {
                    Ok(id) => self.group_sub = Some(id),
                    Err(e) => {
                        self.chat_loading = false;
                        self.notice = Some(e);
                    }
                }
            }
            Message::Net(event) => return self.on_net(event),
            Message::AddInput(s) => {
                self.add_input = s;
                self.add_error = None;
            }
            Message::AddSubmit => {
                let input = self.add_input.trim().to_string();
                if let Some(group) = groups::parse_group_code(&input) {
                    self.add_to_rail(&group.relay);
                    self.relay = Some(group.relay.clone());
                    self.adding = false;
                    self.add_input.clear();
                    let watch = self.watch_relay(group.relay.clone());
                    return Task::batch([watch, self.open_group(group)]);
                }
                let url = if input.contains("://") { input.clone() } else { format!("wss://{input}") };
                match groups::normalize_relay(&url) {
                    Some(relay) => {
                        self.add_to_rail(&relay);
                        self.relay = Some(relay.clone());
                        self.adding = false;
                        self.add_input.clear();
                        return self.watch_relay(relay);
                    }
                    None => {
                        self.add_error = Some(tr("Enter a group code (host'id) or a relay.", "Gib einen Gruppen-Code (host'id) oder ein Relay ein.").into())
                    }
                }
            }
            Message::OpenGroup(group) => {
                self.leave_dm();
                self.section = Section::Groups;
                self.menu = None;
                if self.group.as_ref() != Some(&group) {
                    self.ui.page = ui::GroupPage::Chat;
                    self.ui.search = None;
                    self.ui.open_thread = None;
                }
                let watch = self.watch_relay(group.relay.clone());
                return Task::batch([watch, self.open_group(group)]);
            }
            Message::JoinCode(code) => self.join_code = code,
            Message::OpenGroupForm(target) => {
                let Some(relay) = target.as_ref().map(|g| g.relay.clone()).or_else(|| self.relay.clone()).or_else(|| self.rail.first().cloned()) else { return Task::none() };
                let edit = target
                    .as_ref()
                    .and_then(|g| self.metas.get(g))
                    .map(|m| groups::MetaEdit {
                        name: m.name.clone(),
                        about: m.about.clone().unwrap_or_default(),
                        picture: m.picture.clone().unwrap_or_default(),
                        is_private: m.is_private,
                        is_closed: m.is_closed,
                        restricted: m.restricted,
                        hidden: m.hidden,
                    })
                    .unwrap_or_default();
                // A new group: on a relay I know, the open group's first.
                let relay = if target.is_none() { self.group.as_ref().map(|g| g.relay.clone()).or_else(|| self.rail.first().cloned()).unwrap_or(relay) } else { relay };
                self.overlay = Some(Overlay::Group(GroupForm { target, relay, edit, ..GroupForm::default() }));
                return iced::widget::operation::focus("group_name");
            }
            Message::GroupFormInput(field, value) => {
                if field == GroupField::Picture && media::usable(&value) {
                    self.want_image(Fit::Square, &value);
                }
                if let Some(Overlay::Group(form)) = &mut self.overlay {
                    match field {
                        GroupField::Name => form.edit.name = value,
                        GroupField::About => form.edit.about = value,
                        GroupField::Picture => form.edit.picture = value,
                        GroupField::CustomId => form.custom_id = value.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').collect(),
                        GroupField::Relay => form.relay = value,
                        _ => {}
                    }
                    form.error = None;
                }
            }
            Message::GroupFormToggle(field, on) => {
                if let Some(Overlay::Group(form)) = &mut self.overlay {
                    match field {
                        GroupField::Private => form.edit.is_private = on,
                        GroupField::Closed => form.edit.is_closed = on,
                        GroupField::Restricted => form.edit.restricted = on,
                        GroupField::Hidden => form.edit.hidden = on,
                        GroupField::PrivateList => form.private_list = on,
                        GroupField::CustomId => form.show_id = on,
                        _ => {}
                    }
                }
            }
            Message::SaveGroupForm => {
                let Some(Overlay::Group(form)) = &mut self.overlay else { return Task::none() };
                if form.saving {
                    return Task::none();
                }
                if form.edit.name.trim().is_empty() {
                    form.error = Some(tr("The group needs a name.", "Die Gruppe braucht einen Namen.").into());
                    return Task::none();
                }
                form.saving = true;
                let edit = form.edit.clone();
                return match form.target.clone() {
                    None => Task::perform(net::create_group(form.relay.clone(), edit, Some(form.custom_id.clone())), Message::GroupCreated),
                    Some(group) => {
                        let g = group.clone();
                        Task::perform(net::publish(group.relay.clone(), groups::edit_meta_builder(&group, &edit)), move |r| Message::GroupEdited(g.clone(), r))
                    }
                };
            }
            Message::GroupCreated(res) => match res {
                Ok(group) => {
                    // Name and settings at once; the relay's own 39000 replaces this (created_at 0).
                    if let (Some(Overlay::Group(form)), Some(me)) = (self.overlay.take(), self.me()) {
                        if form.private_list && !self.ui.private_groups.contains(&group) {
                            self.ui.private_groups.push(group.clone());
                        }
                        let e = form.edit;
                        self.metas.entry(group.clone()).or_insert(groups::GroupMeta {
                            id: group.id.clone(),
                            name: e.name.trim().to_string(),
                            picture: Some(e.picture.trim().to_string()).filter(|p| !p.is_empty()),
                            about: Some(e.about.trim().to_string()).filter(|a| !a.is_empty()),
                            is_private: e.is_private,
                            is_closed: e.is_closed,
                            restricted: e.restricted,
                            hidden: e.hidden,
                            parent: None,
                            children: Vec::new(),
                            created_at: 0,
                            signer: me,
                        });
                        self.admins.entry(group.clone()).or_insert((0, vec![me]));
                    }
                    self.overlay = None;
                    self.notice = Some(tr("Group created. You are its admin.", "Gruppe angelegt. Du bist ihr Admin.").into());
                    let open = self.open_group(group.clone());
                    // Into "my groups", like joining.
                    let save = if self.saved.contains(&group) { Task::none() } else { self.update(Message::ToggleSaved) };
                    return Task::batch([open, save]);
                }
                Err(e) => self.group_form_error(e),
            },
            Message::GroupEdited(group, res) => match res {
                Ok(_) => {
                    self.overlay = None;
                    self.notice = Some(tr("Group settings saved.", "Gruppeneinstellungen gespeichert.").into());
                    // The relay answers with a new 39000; ask again in case it is slow to push it.
                    return self.watch_relay(group.relay);
                }
                Err(e) => self.group_form_error(e),
            },
            Message::CreateInvite => {
                let Some(Overlay::Group(form)) = &self.overlay else { return Task::none() };
                let Some(group) = form.target.clone() else { return Task::none() };
                let code = groups::random_word(4);
                return Task::perform(net::publish(group.relay.clone(), groups::create_invite_builder(&group, &code)), Message::InviteCreated);
            }
            Message::InviteCreated(res) => {
                if let Some(Overlay::Group(form)) = &mut self.overlay {
                    match res {
                        Ok(event) => form.invite = event.tags.iter().map(|t| t.as_slice()).find(|t| t.len() >= 2 && t[0] == "code").map(|t| t[1].clone()),
                        Err(e) => form.error = Some(e),
                    }
                }
            }
            Message::DeleteGroup => {
                let Some(Overlay::Group(form)) = &mut self.overlay else { return Task::none() };
                let Some(group) = form.target.clone() else { return Task::none() };
                if !form.confirm_delete {
                    form.confirm_delete = true;
                    return Task::none();
                }
                form.saving = true;
                let g = group.clone();
                return Task::perform(net::publish(group.relay.clone(), groups::delete_group_builder(&group)), move |r| Message::GroupDeleted(g.clone(), r));
            }
            Message::GroupDeleted(group, res) => match res {
                Ok(_) => {
                    self.overlay = None;
                    self.metas.remove(&group);
                    self.notice = Some(tr("Group deleted.", "Gruppe gelöscht.").into());
                    let unsave = if self.saved.contains(&group) && self.group.as_ref() == Some(&group) { self.update(Message::ToggleSaved) } else { Task::none() };
                    if self.group.as_ref() == Some(&group) {
                        self.group = None;
                    }
                    return unsave;
                }
                Err(e) => self.group_form_error(e),
            },
            Message::DeleteMessage(event) => {
                let Some(group) = self.group.clone() else { return Task::none() };
                if self.confirm_delete != Some(event.id) {
                    self.confirm_delete = Some(event.id);
                    return Task::none();
                }
                self.confirm_delete = None;
                // Admins delete for everyone (9005); my own message otherwise as a NIP-09 request.
                let builder = if self.is_admin(&group) {
                    groups::delete_event_builder(&group, &event.id)
                } else {
                    EventBuilder::new(Kind::EventDeletion, "")
                        .tag(Tag::custom("e", [event.id.to_hex()]))
                        .tag(Tag::custom("k", [event.kind.as_u16().to_string()]))
                        .tag(Tag::custom("h", [group.id.clone()]))
                };
                return Task::perform(net::publish(group.relay.clone(), builder), move |r| Message::MessageDeleted(event.clone(), r));
            }
            Message::MessageDeleted(event, res) => match res {
                Ok(_) => self.forget_message(event.id),
                Err(e) => self.notice = Some(format!("{}: {e}", tr("Not deleted", "Nicht gelöscht"))),
            },
            Message::PutUser(who, roles) => {
                let Some(group) = self.group.clone() else { return Task::none() };
                return Task::perform(net::publish(group.relay.clone(), groups::put_user_builder(&group, &who, &roles)), Message::Moderated);
            }
            Message::RemoveUser(who) => {
                let Some(group) = self.group.clone() else { return Task::none() };
                return Task::perform(net::publish(group.relay.clone(), groups::remove_user_builder(&group, &who)), Message::Moderated);
            }
            Message::Moderated(res) => match res {
                Ok(event) => {
                    self.notice = Some(tr("Done. The relay updates the member list.", "Erledigt. Das Relay aktualisiert die Mitgliederliste.").into());
                    if let Some(group) = self.group.clone() {
                        // Who was let in is no longer waiting.
                        if event.kind == Kind::Custom(groups::PUT_USER) {
                            let added = groups::parse_people(&event);
                            if let Some(list) = self.join_requests.get_mut(&group) {
                                list.retain(|(p, _)| !added.contains(p));
                            }
                        }
                    }
                }
                Err(e) => self.notice = Some(format!("{}: {e}", tr("Refused by the relay", "Vom Relay abgelehnt"))),
            },
            Message::Composer(a) => self.composer.perform(a),
            Message::Send => {
                let text = self.composer.trim().to_string();
                let (Some(group), Some(me)) = (self.group.clone(), self.me()) else { return Task::none() };
                if text.is_empty() || self.sending || !self.can_sign() {
                    return Task::none();
                }
                let (text, people) = compose::apply_mentions(&text, &self.picked);
                let mut extra: Vec<Tag> = people.iter().map(|p| Tag::custom("p", [p.to_hex()])).collect();
                for (code, url) in compose::used_emoji(&text, self.known_emoji().into_iter()) {
                    extra.push(Tag::custom("emoji", [code, url]));
                }
                extra.extend(self.imeta_for(&text));
                let recent = self.chats.get(&group).map(|c| c.iter().rev().collect::<Vec<_>>()).unwrap_or_default();
                let builder = groups::chat_builder(&group, &text, recent.into_iter(), &me, self.reply_to.as_ref(), extra);
                self.sending = true;
                return Task::perform(net::publish(group.relay.clone(), builder), Message::Sent);
            }
            Message::Sent(res) => {
                self.sending = false;
                match res {
                    Ok(event) => {
                        self.composer.clear();
                        self.picked.clear();
                        self.attachments.clear();
                        self.reply_to = None;
                        self.notice = None;
                        let relay = self.group.as_ref().map(|g| g.relay.clone()).unwrap_or_default();
                        self.on_event(relay, event);
                    }
                    Err(e) => self.notice = Some(format!("{}: {e}", tr("Not sent", "Nicht gesendet"))),
                }
            }
            Message::Reply(event) => {
                self.reply_to = Some(*event);
                return iced::widget::operation::focus("composer");
            }
            Message::CancelReply => self.reply_to = None,
            Message::React(target, emoji, custom) => {
                // The hover bar offers the last ones used.
                self.settings.recent_reactions.retain(|e| *e != emoji);
                self.settings.recent_reactions.insert(0, emoji.clone());
                self.settings.recent_reactions.truncate(8);
                store::save_settings(&self.settings);
                let Some(group) = self.group.clone() else { return Task::none() };
                if !self.can_sign() {
                    return Task::none();
                }
                let builder = groups::reaction_builder(&group, &target, &emoji, custom.as_deref());
                return Task::perform(net::publish(group.relay.clone(), builder), Message::Reacted);
            }
            Message::Reacted(res) => match res {
                Ok(event) => {
                    let relay = self.group.as_ref().map(|g| g.relay.clone()).unwrap_or_default();
                    self.on_event(relay, event);
                }
                Err(e) => self.notice = Some(e),
            },
            Message::Join => {
                let Some(group) = self.group.clone() else { return Task::none() };
                let g = group.clone();
                let code = Some(self.join_code.clone()).filter(|c| !c.trim().is_empty());
                return Task::perform(net::publish(group.relay.clone(), groups::join_builder(&group, code.as_deref())), move |r| {
                    Message::Joined(g.clone(), r)
                });
            }
            Message::Joined(group, res) => {
                let outcome = match res {
                    Ok(_) => groups::JoinOutcome::Member,
                    Err(e) => groups::join_outcome(&e),
                };
                match outcome {
                    groups::JoinOutcome::Member => {
                        self.pending_join.remove(&group);
                        self.notice = Some(tr("Joined.", "Beigetreten.").into());
                        if !self.saved.contains(&group) {
                            return self.update(Message::ToggleSaved);
                        }
                    }
                    groups::JoinOutcome::Pending => {
                        self.pending_join.insert(group);
                        self.notice = Some(tr("Request sent: an admin has to let you in.", "Anfrage gesendet: ein Admin muss dich aufnehmen.").into());
                    }
                    groups::JoinOutcome::Failed(e) => self.notice = Some(e),
                }
            }
            Message::Leave => {
                let Some(group) = self.group.clone() else { return Task::none() };
                let g = group.clone();
                return Task::perform(net::publish(group.relay.clone(), groups::leave_builder(&group)), move |r| {
                    Message::Left(g.clone(), r)
                });
            }
            Message::Left(group, res) => match res {
                Ok(_) => {
                    self.notice = Some(tr("You left the group.", "Du hast die Gruppe verlassen.").into());
                    if self.saved.contains(&group) && self.group.as_ref() == Some(&group) {
                        return self.update(Message::ToggleSaved);
                    }
                }
                Err(e) => self.notice = Some(e),
            },
            Message::ToggleSaved => {
                let Some(group) = self.group.clone() else { return Task::none() };
                if !self.can_sign() || !self.account_loaded {
                    return Task::none();
                }
                let mut list = self.saved.clone();
                if let Some(i) = list.iter().position(|g| g == &group) {
                    list.remove(i);
                } else {
                    list.push(group.clone());
                }
                self.saved = list.clone();
                if !self.read.contains_key(&group) {
                    self.mark_read(&group);
                }
                self.ui.private_groups.retain(|g| self.saved.contains(g));
                let resubscribe = self.watch_saved(group.relay.clone());
                return Task::batch([self.save_group_list(), resubscribe]);
            }
            Message::ListSaved(res) => match res {
                Ok(event) => self.group_list = Some(event),
                Err(e) => self.notice = Some(format!("{}: {e}", tr("List not saved", "Liste nicht gespeichert"))),
            },
            Message::CopyCode => {
                if let Some(group) = &self.group {
                    self.notice = Some(tr("Group code copied.", "Gruppen-Code kopiert.").into());
                    return iced::clipboard::write(group.code());
                }
            }
            Message::ProfilesTick => {
                self.save_routes();
                // A partner's typing indicator is only a hint: it fades of itself.
                if let Some((_, until)) = self.dm_peer_typing
                    && std::time::Instant::now() >= until
                {
                    self.dm_peer_typing = None;
                }
                let mut tasks = Vec::new();
                match self.notify_queue.len() {
                    0 => {}
                    1 => {
                        let (title, body) = self.notify_queue.remove(0);
                        tasks.push(Task::future(media::notify(title, body)).discard());
                    }
                    n => {
                        self.notify_queue.clear();
                        let title = format!("Fujin Air: {n} {}", tr("new messages", "neue Nachrichten"));
                        tasks.push(Task::future(media::notify(title, String::new())).discard());
                    }
                }
                if !tasks.is_empty() {
                    let rest = self.update(Message::ProfilesTick);
                    tasks.push(rest);
                    return Task::batch(tasks);
                }
                if let Some(g) = self.group.clone().filter(|g| self.read.contains_key(g)) {
                    // Only when something new arrived (the marker is behind the chat).
                    let newest = self.chats.get(&g).and_then(|c| c.last()).map(|e| e.created_at.as_secs()).unwrap_or(0);
                    if self.read.get(&g).is_some_and(|t| *t < newest) {
                        self.mark_read(&g);
                    }
                }
                if let (Section::Direct, Some(peer)) = (self.section, self.dm_peer) {
                    let newest = self.dms.get(&peer).and_then(|l| l.last()).map(|m| m.at.as_secs()).unwrap_or(0);
                    if self.dm_read.get(&peer).is_none_or(|t| *t < newest) {
                        self.dm_read.insert(peer, Timestamp::now().as_secs());
                        self.read_dirty = true;
                    }
                }
                self.save_read();
                let wanted_status = std::mem::take(&mut self.status_wanted);
                let statuses = if wanted_status.is_empty() { Task::none() } else { self.fetch_statuses(wanted_status) };
                let statuses = Task::batch([statuses, self.fetch_quotes()]);
                if self.wanted.is_empty() {
                    return statuses;
                }
                let batch: Vec<PublicKey> = self.wanted.drain().take(200).collect();
                self.asked.extend(batch.iter().copied());
                return Task::batch([statuses, Task::perform(net::fetch_profiles(batch), Message::Profiles)]);
            }
            Message::Profiles(list) => {
                for (_, metadata) in &list {
                    self.want_profile_picture(metadata);
                }
                self.profiles.extend(list);
            }
            Message::ImagesTick => {
                // The downloads wait for a free slot in media; hand them all over.
                let batch: Vec<(Fit, String)> = std::mem::take(&mut self.image_queue);
                return Task::batch(batch.into_iter().map(|(fit, url)| {
                    let u = url.clone();
                    Task::perform(media::load(url, fit), move |res| Message::ImageLoaded(fit, u.clone(), res))
                }));
            }
            Message::ImageLoaded(fit, url, res) => {
                let state = match res {
                    Ok(media::Picture::Still(handle)) => Img::Ready(handle),
                    Ok(media::Picture::Animated { frames, delays_ms }) => {
                        self.anim_start.get_or_insert_with(std::time::Instant::now);
                        let total = delays_ms.iter().sum::<u32>().max(1);
                        Img::Animated { frames, delays: delays_ms, total }
                    }
                    Err(e) => {
                        console::debug("media", format!("picture {url}: {e}"));
                        Img::Failed
                    }
                };
                self.images.insert((fit, url), state);
            }
            Message::RelayInfo(relay, res) => match res {
                Ok(info) => {
                    if let Some(icon) = info.icon.clone() {
                        self.want_image(Fit::Square, &icon);
                    }
                    // Group metadata signed by anyone but the relay itself is forged.
                    if let Some(signer) = info.signer {
                        self.metas.retain(|g, m| g.relay != relay || m.signer == signer);
                    }
                    self.relay_info.insert(relay, info);
                }
                Err(e) => console::warn("relay", format!("{relay}: no relay information: {e}")),
            },
            Message::SavedWatched(relay, results) => {
                let mut ids = Vec::new();
                for res in results {
                    match res {
                        Ok(id) => ids.push(id),
                        Err(e) => console::warn("relay", format!("{relay}: saved groups not watched: {e}")),
                    }
                }
                let old = std::mem::replace(self.saved_subs.entry(relay).or_default(), ids);
                return Task::batch(old.into_iter().map(|id| Task::future(net::unwatch(id)).discard()));
            }
            Message::OpenPicker(target) => {
                let urls: Vec<String> = self.known_emoji().iter().map(|(_, u)| u.to_string()).collect();
                for url in urls {
                    self.want_image(Fit::Emoji, &url);
                }
                if matches!(target, Picker::React(_) | Picker::DmReact(_) | Picker::Like(_)) {
                    self.picker_tab = PickerTab::Emoji;
                }
                match target {
                    Picker::Thread => self.in_thread = true,
                    Picker::Composer => self.in_thread = false,
                    _ => {}
                }
                self.menu = None;
                self.picker = Some(target);
            }
            Message::ClosePicker => self.picker = None,
            Message::Escape => {
                if self.menu.is_some() {
                    return self.update(Message::CloseMenu);
                } else if self.media.fullscreen {
                    return self.update(Message::Media(media_ui::MediaMsg::ToggleFullscreen));
                } else if self.call.screen.full && self.overlay.is_none() {
                    return self.update_screen(screen_ui::ScreenMsg::Fullscreen);
                } else if matches!(self.overlay, Some(Overlay::IncomingCall)) {
                    // Esc does not decline a call by accident; the card stays.
                } else if self.snip.as_ref().is_some_and(|s| s.typing()) {
                    // Esc drops the text being typed on a snip, not the snip.
                    return self.update(Message::Snip(snip::SnipMsg::TextCancel));
                } else if self.overlay.is_some() {
                    self.overlay = None;
                    self.snip = None;
                } else if self.picker.is_some() {
                    self.picker = None;
                } else if self.ui.search.is_some() {
                    self.ui.search = None;
                } else if self.reply_to.is_some() {
                    self.reply_to = None;
                } else if self.console.nip_open() {
                    // Esc closes the NIP panel, not the whole console.
                    self.console.close_nip();
                } else if matches!(self.section, Section::Console | Section::Screen) {
                    return self.update(Message::Media(media_ui::MediaMsg::Back));
                } else if let Some(g) = self.group.clone().filter(|_| self.section == Section::Groups) {
                    // Discord: Esc marks the channel read.
                    if self.read.contains_key(&g) {
                        self.mark_read(&g);
                        self.divider = None;
                        self.save_read();
                    }
                }
            }
            Message::Ui(m) => return self.update_ui(m),
            Message::People(m) => return self.update_people(m),
            Message::Network(m) => return self.update_network(m),
            Message::Call(m) => return self.update_call(m),
            Message::Media(m) => return self.update_media(m),
            Message::Console(m) => return self.update_console(m),
            Message::Quoted(events) => {
                for e in events {
                    if e.verify().is_ok() {
                        self.want(e.pubkey);
                        self.quoted.insert(e.id, e);
                    }
                }
            }
            Message::Scrolled(..) if self.scroll_hold.is_some_and(|t| t.elapsed() < Duration::from_millis(400)) => {}
            Message::Scrolled(spot, y) => match spot {
                ScrollSpot::Feed(tab) => {
                    self.feed_offsets.insert(tab, y);
                }
                ScrollSpot::Profile(pk) => self.profile_offset = Some((pk, y)),
                ScrollSpot::Page(section) => {
                    self.page_offsets.insert(section, y);
                }
                ScrollSpot::Chat => {
                    if let Some(g) = self.group.clone() {
                        self.chat_offsets.insert(g, y);
                    }
                }
            },
            Message::RestoreScroll => return self.restore_scroll(),
            Message::SetFeedVideos(on) => {
                self.settings.feed_videos_still = !on;
                store::save_settings(&self.settings);
            }
            Message::SetYouTube(on) => {
                self.settings.youtube_plain = !on;
                store::save_settings(&self.settings);
                let seen = self.feed_videos.clone();
                return Task::batch(seen.iter().map(|url| self.want_youtube(url)));
            }
            Message::YouTubeTitle(id, title) => {
                self.youtube.insert(id, title);
            }
            Message::VideoSeen(url, on) => {
                self.feed_videos.retain(|u| *u != url);
                if on {
                    self.feed_videos.push(url.clone());
                }
                // Old entries of other lists (see inline_wanted) need no keeping.
                if self.feed_videos.len() > 40 {
                    self.feed_videos.drain(..self.feed_videos.len() - 40);
                }
                if on {
                    return self.want_youtube(&url);
                }
            }
            Message::InlineTick => {
                let wanted = self.inline_wanted();
                inline_video::sync(&wanted);
                self.inline_frames.retain(|u, _| wanted.contains(u));
                self.inline_allocs.retain(|u, _| wanted.contains(u));
                let mut tasks = Vec::new();
                for url in &wanted {
                    if self.inline_pending.contains(url) {
                        continue;
                    }
                    let seen = self.inline_frames.get(url).map(|(s, _)| *s).unwrap_or(0);
                    if let Some((w, h, rgba, seq)) = inline_video::frame(url, seen) {
                        // Shown only once uploaded: no black flicker.
                        self.inline_pending.insert(url.clone());
                        let u = url.clone();
                        tasks.push(iced::widget::image::allocate(image::Handle::from_rgba(w, h, rgba)).map(move |r| Message::InlineReady(u.clone(), seq, r.ok())));
                    }
                }
                return Task::batch(tasks);
            }
            Message::InlineReady(url, seq, alloc) => {
                self.inline_pending.remove(&url);
                if let Some(a) = alloc.filter(|_| self.inline_wanted().contains(&url)) {
                    self.inline_frames.insert(url.clone(), (seq, a.handle().clone()));
                    self.inline_allocs.insert(url, a);
                }
            }
            Message::Snip(m) => return self.update_snip(m),
            Message::NotifWatched(id) => self.ui.notif_sub = id,
            Message::RevealKey(on) => self.ui_reveal_key = on,
            Message::SavePicture(url) => return Task::perform(media::save_picture(url), Message::PictureSaved),
            Message::SaveVideo(url) => {
                if let Some((_, handle)) = self.video_saves.remove(&url) {
                    handle.abort();
                    self.toast = Some((tr("Saving stopped.", "Speichern abgebrochen.").into(), std::time::Instant::now()));
                    return Task::none();
                }
                let key = url.clone();
                let (task, handle) = Task::run(media::save_video(player::demo_url(&url)), move |step| Message::VideoSave(key.clone(), step)).abortable();
                self.video_saves.insert(url, (None, handle));
                return task;
            }
            Message::VideoSave(url, media::VideoSave::Progress(p)) => {
                if let Some(save) = self.video_saves.get_mut(&url) {
                    save.0 = p;
                }
            }
            Message::VideoSave(url, media::VideoSave::Done(res)) => {
                self.video_saves.remove(&url);
                return Task::done(Message::PictureSaved(res));
            }
            Message::PictureSaved(res) => {
                let msg = match res {
                    Ok(Some(path)) => format!("💾 {} {path}", tr("Saved to", "Gespeichert unter")),
                    Ok(None) => return Task::none(),
                    Err(e) => format!("⚠ {e}"),
                };
                self.toast = Some((msg, std::time::Instant::now()));
            }
            Message::Zap(pk) => {
                let found = self.profiles.get(&pk).map(|m| {
                    (
                        m.lud16.clone().filter(|w| !w.trim().is_empty()),
                        m.lud06.clone().filter(|w| !w.trim().is_empty()),
                    )
                });
                let Some((lud16, lud06)) = found else { return Task::none() };
                self.overlay = Some(Overlay::Zap(ZapForm {
                    to: pk,
                    name: self.name(&pk),
                    lud16,
                    lud06,
                    amount: "21".into(),
                    comment: String::new(),
                    busy: false,
                    status: None,
                }));
            }
            Message::ZapAmount(s) => {
                if let Some(Overlay::Zap(f)) = &mut self.overlay {
                    f.amount = s;
                    f.status = None;
                }
            }
            Message::ZapComment(s) => {
                if let Some(Overlay::Zap(f)) = &mut self.overlay {
                    f.comment = s;
                    f.status = None;
                }
            }
            Message::ZapSubmit => {
                let Some(Overlay::Zap(form)) = &mut self.overlay else { return Task::none() };
                if form.busy {
                    return Task::none();
                }
                let sats = match form.amount.trim().parse::<u64>() {
                    Ok(s) if s > 0 => s,
                    _ => {
                        form.status = Some((false, tr("Enter the amount in sats.", "Betrag in Sats eingeben.").into()));
                        return Task::none();
                    }
                };
                // Everything the task needs (the form's fields, the account's
                // state) gathered before the form's borrow ends.
                let signer = net::signer_opt();
                let Some(signer) = signer else {
                    form.busy = false;
                    form.status = Some((false, tr("Read-only account: cannot send zaps.", "Nur-Lesen-Konto: kann keine Zaps senden.").into()));
                    return Task::none();
                };
                let (to, comment, name, lud16, lud06) = (form.to, form.comment.trim().to_string(), form.name.clone(), form.lud16.clone(), form.lud06.clone());
                form.busy = true;
                form.status = None;
                let me = self.me();
                // The 9735 receipt goes to the account's own relays, at most
                // six (the recipient's server announces them in the request).
                let mut relays: Vec<String> = self.read_relays.iter().chain(self.write_relays.iter()).cloned().collect();
                relays.dedup();
                if relays.is_empty() {
                    relays = net::bootstrap();
                }
                let nwc = self.settings.zap_nwc.clone();
                let mut meta = Metadata { name: Some(name), ..Default::default() };
                meta.lud16 = lud16;
                meta.lud06 = lud06;
                return Task::perform(
                    async move {
                        let Some(me) = me else { return Err(tr("Read-only account: cannot send zaps.", "Nur-Lesen-Konto: kann keine Zaps senden.").into()) };
                        let endpoint = zap::zap_endpoint(&meta).await?;
                        // A Lightning address belongs to its operator
                        // (the endpoint's nostrPubkey), which the 9734's
                        // "p" tag must name (NIP-57).
                        let to = zap::recipient(&endpoint, to);
                        let inv = zap::ZapInvoice { to, sats, comment, relays, signer: signer.clone(), me, endpoint };
                        let invoice = zap::zap_invoice(&inv).await?;
                        Ok(zap::pay(Some(&signer), &nwc, &invoice, sats * 1000).await)
                    },
                    Message::ZapDone,
                );
            }
            Message::ZapDone(res) => {
                let Some(Overlay::Zap(form)) = &mut self.overlay else { return Task::none() };
                form.busy = false;
                let Ok(outcome) = res else {
                    form.status = Some((false, res.unwrap_err()));
                    return Task::none();
                };
                match outcome {
                    zap::PayOutcome::Paid(via) => {
                        form.status = Some((
                            true,
                            if via == "signer" {
                                tr("Paid by your signer app's wallet.", "Von der Wallet deiner Signer-App bezahlt.").into()
                            } else {
                                tr("Paid through the wallet connection.", "Über die Wallet-Verbindung bezahlt.").into()
                            },
                        ));
                    }
                    zap::PayOutcome::External(invoice) => {
                        form.status = Some((
                            true,
                            tr("Invoice opened in your wallet app. Pay it there.", "Rechnung wurde in deiner Wallet-App geöffnet. Bezahl sie dort.").into(),
                        ));
                        open_scheme(&format!("lightning:{invoice}"));
                    }
                    zap::PayOutcome::Stopped(msg) => form.status = Some((false, msg)),
                }
            }
            Message::ZapNwc(s) => {
                self.settings.zap_nwc = s;
                store::save_settings(&self.settings);
            }
            Message::Key(code, mods, down) => {
                use iced::keyboard::key::{Code, Physical};
                let v = &self.settings.voice;
                if v.push_to_talk && call_ui::is_ptt_key(&code, &v.ptt_key) {
                    return self.update_call(call_ui::CallMsg::PushToTalk(down));
                }
                if !down {
                    return Task::none();
                }
                let Physical::Code(code) = code else { return Task::none() };
                let msg = match code {
                    Code::KeyK if mods.command() => Some(Message::Ui(ui::UiMsg::Switcher)),
                    Code::Slash if mods.command() => Some(Message::Ui(ui::UiMsg::Shortcuts)),
                    Code::KeyF if mods.command() && (mods.shift() || !(self.section == Section::Groups && self.group.is_some())) => Some(Message::Search(search::SearchMsg::Show)),
                    Code::KeyB if mods.command() && !mods.shift() => Some(Message::Ui(ui::UiMsg::ToggleSide)),
                    Code::KeyR if mods.command() && mods.shift() => Some(Message::Media(media_ui::MediaMsg::Reader(media_ui::ReaderEdit::Red(self.settings.reader.mode != "red")))),
                    Code::KeyF if mods.command() && self.section == Section::Groups && self.group.is_some() => Some(Message::Ui(ui::UiMsg::Search(Some(String::new())))),
                    Code::ArrowUp if mods.alt() => Some(Message::Ui(ui::UiMsg::StepGroup(-1))),
                    Code::ArrowDown if mods.alt() => Some(Message::Ui(ui::UiMsg::StepGroup(1))),
                    Code::KeyM if mods.command() && mods.shift() && self.in_call() => Some(Message::Call(call_ui::CallMsg::ToggleMute)),
                    Code::KeyD if mods.command() && mods.shift() && self.in_call() => Some(Message::Call(call_ui::CallMsg::ToggleDeafen)),
                    Code::KeyS if mods.command() && mods.shift() && self.snip.is_none() => Some(Message::Snip(snip::SnipMsg::Start)),
                    // F11: the playing video goes fullscreen (and back).
                    Code::F11 if self.section == Section::Screen => Some(Message::Call(call_ui::CallMsg::Screen(screen_ui::ScreenMsg::Fullscreen))),
                    Code::F11 => Some(Message::Media(media_ui::MediaMsg::ToggleFullscreen)),
                    // F12: the console (geek mode) opens and closes.
                    Code::F12 if self.session.is_some() => Some(if self.section == Section::Console { Message::Media(media_ui::MediaMsg::Back) } else { Message::Console(console::ConsoleMsg::Show) }),
                    Code::ArrowUp if self.section == Section::Console && !mods.alt() => Some(Message::Console(console::ConsoleMsg::History(-1))),
                    Code::ArrowDown if self.section == Section::Console && !mods.alt() => Some(Message::Console(console::ConsoleMsg::History(1))),
                    _ => None,
                };
                if let Some(m) = msg {
                    return self.update(m);
                }
            }
            Message::PickEmoji(glyph, custom) => match self.picker.take() {
                Some(Picker::React(target)) => return self.update(Message::React(target, glyph, custom)),
                Some(Picker::DmReact(target)) => return self.update(Message::DmReact(target, glyph, custom)),
                Some(Picker::Like(target)) => return self.update(Message::LikeWith(target, glyph, custom)),
                _ => return self.insert_into_composer(&glyph),
            },
            Message::Suggest(suggestion) => {
                let Some((start, _)) = compose::token_at_end(&self.composer) else { return Task::none() };
                let insert = match suggestion {
                    Suggestion::Person(name, pubkey) => {
                        if !self.picked.iter().any(|(n, _)| *n == name) {
                            self.picked.push((name.clone(), pubkey));
                        }
                        format!("@{name}")
                    }
                    Suggestion::Emoji(code, _) => format!(":{code}:"),
                };
                let replaced = compose::replace_token(&self.composer, start, &insert);
                self.composer.set(replaced);
                return iced::widget::operation::focus("composer");
            }
            Message::Hover(id) => self.hovered = Some(id),
            Message::HoverOut(id) => {
                if self.hovered == Some(id) {
                    self.hovered = None;
                }
            }
            Message::OpenUser(pubkey) => {
                self.want(pubkey);
                if let Some(url) = self.profiles.get(&pubkey).and_then(|m| m.banner.clone()) {
                    self.want_image(Fit::Banner, &url);
                }
                self.overlay = Some(Overlay::User(pubkey));
            }
            Message::CloseOverlay => self.overlay = None,
            Message::CopyText(value) => {
                self.notice = Some(tr("Copied.", "Kopiert.").into());
                self.toast = Some((format!("📋 {}", tr("Copied", "Kopiert")), std::time::Instant::now()));
                return iced::clipboard::write(value);
            }
            Message::OpenLink(url) => open_url(&url),
            Message::MentionUser(pubkey) => {
                let name = self.name(&pubkey);
                if !self.picked.iter().any(|(n, _)| *n == name) {
                    self.picked.push((name.clone(), pubkey));
                }
                if !self.composer.is_empty() && !self.composer.ends_with(' ') {
                    self.composer.push(' ');
                }
                self.composer.push_str(&format!("@{name} "));
                self.overlay = None;
                return iced::widget::operation::focus("composer");
            }
            Message::ToggleFollow(pubkey) => {
                // Without the old list a new one would wipe all follows: only edit a list we have.
                let Some(base) = self.contacts.clone() else { return Task::none() };
                let add = !self.follows(&pubkey);
                let builder = groups::toggle_person(Some(&base), Kind::ContactList, &pubkey, add);
                return Task::perform(net::publish_general(builder), |r| Message::ListPublished(ListKind::Follows, r));
            }
            Message::ToggleMute(pubkey) => {
                if !self.account_loaded {
                    return Task::none();
                }
                let add = !self.muted.contains(&pubkey);
                let builder = groups::toggle_person(self.mutes.as_ref(), Kind::MuteList, &pubkey, add);
                return Task::perform(net::publish_general(builder), |r| Message::ListPublished(ListKind::Mutes, r));
            }
            Message::ListPublished(kind, res) => match (kind, res) {
                (ListKind::Follows, Ok(event)) => {
                    self.contacts = Some(event);
                    // The circle follows the new list.
                    let old = self.feeds.get_mut(&feed::Tab::Circle).and_then(|f| f.sub.take());
                    let unwatch = old.map(|s| Task::future(net::unwatch_general(s)).discard()).unwrap_or_else(Task::none);
                    if let Some(f) = self.feeds.get_mut(&feed::Tab::Circle) {
                        f.loaded = false;
                    }
                    let start = if self.section == Section::Feed { self.start_feed(feed::Tab::Circle) } else { Task::none() };
                    return Task::batch([unwatch, start]);
                }
                (ListKind::Mutes, Ok(event)) => self.set_mutes(Some(event)),
                (_, Err(e)) => self.notice = Some(format!("{}: {e}", tr("Not saved", "Nicht gespeichert"))),
            },
            Message::EditProfile => {
                let m = self.profile.clone().unwrap_or_default();
                let text = |v: &Option<String>| v.clone().unwrap_or_default();
                let form = ProfileForm {
                    name: text(&m.name),
                    display_name: text(&m.display_name),
                    picture: text(&m.picture),
                    banner: text(&m.banner),
                    nip05: text(&m.nip05),
                    lud16: text(&m.lud16),
                    website: text(&m.website),
                    ..ProfileForm::default()
                };
                self.about_editor = text_editor::Content::with_text(&text(&m.about));
                self.overlay = Some(Overlay::EditProfile(form));
            }
            Message::ProfileField(field, value) => {
                if let Some(Overlay::EditProfile(form)) = &mut self.overlay {
                    form.set(field, value);
                    form.error = None;
                }
            }
            Message::AboutEdit(action) => self.about_editor.perform(action),
            Message::ChooseFile(field) => {
                return Task::perform(
                    async {
                        rfd::AsyncFileDialog::new()
                            .add_filter("Bilder", &["png", "jpg", "jpeg", "gif", "webp"])
                            .pick_file()
                            .await
                            .map(|f| f.path().to_path_buf())
                    },
                    move |path| Message::FileChosen(field, path),
                );
            }
            Message::FileDropped(path) => {
                // On the profile editor: the profile picture. Elsewhere: attached to the message.
                if matches!(self.overlay, Some(Overlay::EditProfile(_))) {
                    return self.update(Message::FileChosen(Field::Picture, Some(path)));
                }
                if self.overlay.is_none() && self.can_sign() {
                    return self.update(Message::AttachChosen(Some(path)));
                }
            }
            Message::FileChosen(field, path) => {
                if let (Some(path), Some(Overlay::Group(form))) = (path.clone(), &mut self.overlay) {
                    form.saving = true;
                    return Task::perform(net::upload(self.blossom(), path), move |r| Message::Uploaded(field, r));
                }
                let (Some(path), Some(Overlay::EditProfile(form))) = (path, &mut self.overlay) else { return Task::none() };
                form.uploading = Some(field);
                form.error = None;
                return Task::perform(net::upload(self.blossom(), path), move |r| Message::Uploaded(field, r));
            }
            Message::Uploaded(field, res) => {
                if let Some(Overlay::Group(form)) = &mut self.overlay {
                    form.saving = false;
                    match res {
                        Ok(url) => {
                            form.edit.picture = url.clone();
                            self.want_image(Fit::Square, &url);
                        }
                        Err(e) => form.error = Some(format!("{}: {e}", tr("Upload failed", "Hochladen fehlgeschlagen"))),
                    }
                    return Task::none();
                }
                if let Some(Overlay::EditProfile(form)) = &mut self.overlay {
                    form.uploading = None;
                    match res {
                        Ok(url) => {
                            form.set(field, url.clone());
                            let fit = if field == Field::Banner { Fit::Banner } else { Fit::Square };
                            self.want_image(fit, &url);
                        }
                        Err(e) => form.error = Some(format!("{}: {e}", tr("Upload failed", "Hochladen fehlgeschlagen"))),
                    }
                }
            }
            Message::SaveProfile => {
                let Some(Overlay::EditProfile(form)) = &mut self.overlay else { return Task::none() };
                // Start from the profile as loaded: fields this editor does not know stay.
                let mut m = self.profile.clone().unwrap_or_default();
                let opt = |v: &str| Some(v.trim().to_string()).filter(|v| !v.is_empty());
                m.name = opt(&form.name);
                m.display_name = opt(&form.display_name);
                m.picture = opt(&form.picture);
                m.banner = opt(&form.banner);
                m.nip05 = opt(&form.nip05);
                m.lud16 = opt(&form.lud16);
                m.website = opt(&form.website);
                m.about = opt(&self.about_editor.text());
                form.saving = true;
                return Task::perform(net::publish_general(EventBuilder::new(Kind::Metadata, m.as_json())), Message::ProfileSaved);
            }
            Message::ProfileSaved(res) => match res {
                Ok(event) => {
                    if let (Ok(m), Some(me)) = (Metadata::from_json(&event.content), self.me()) {
                        self.want_profile_picture(&m);
                        self.profiles.insert(me, m.clone());
                        self.profile = Some(m);
                    }
                    self.overlay = None;
                    self.notice = Some(tr("Profile saved.", "Profil gespeichert.").into());
                }
                Err(e) => {
                    if let Some(Overlay::EditProfile(form)) = &mut self.overlay {
                        form.saving = false;
                        form.error = Some(e);
                    }
                }
            },
            Message::ShowDirect => {
                self.leave_dm();
                self.section = Section::Direct;
                self.picker = None;
            }
            Message::OpenDmIn(who, peer) => {
                self.show_mailbox(who);
                self.section = Section::Direct;
                return self.update(Message::OpenDm(peer));
            }
            Message::Resources(m) => return self.update_resources(m),
            Message::Mailbox(who) => self.show_mailbox(who),
            Message::MailAccount(pubkey, on) => return self.set_mail_account(pubkey, on),
            Message::MailOpened(who, res) => return self.on_mail_opened(who, res),
            // Unpacked in `mailbox::target`.
            Message::For(..) => {}
            Message::OpenDm(peer) => {
                // From a profile or the search: as the main account.
                if mailbox::from_elsewhere(self) {
                    self.show_mailbox(None);
                }
                self.leave_dm();
                self.section = Section::Direct;
                self.dm_peer = Some(peer);
                self.dm_read.insert(peer, Timestamp::now().as_secs());
                self.read_dirty = true;
                self.save_read();
                self.overlay = None;
                self.picker = None;
                self.dm_error = None;
                self.want(peer);
                return iced::widget::operation::focus("dm_composer");
            }
            Message::DmWatched(res) => match res {
                Ok(id) => self.dm_sub = Some(id),
                Err(e) => {
                    self.dm_loading = false;
                    self.dm_error = Some(e);
                }
            },
            Message::DmOpened(res) => {
                let Ok(dm) = res else { return Task::none() };
                if dm.typing {
                    // The partner's typing indicator: shown for 5 s. My own
                    // copy (for me) is skipped.
                    if !dm.from_me {
                        if dm.text == "typing" {
                            self.dm_peer_typing = Some((dm.peer, std::time::Instant::now() + Duration::from_secs(5)));
                        } else if self.dm_peer_typing.as_ref().is_some_and(|(p, _)| *p == dm.peer) {
                            self.dm_peer_typing = None;
                        }
                    }
                    return Task::none();
                }
                if let Some(w) = dm.wrap {
                    if dm.react_to.is_some() {
                        self.wrap_seen.remove(&w);
                    } else {
                        self.link_envelope(w, &dm);
                    }
                }
                if let Some(target) = dm.react_to {
                    if self.dm_seen.insert(dm.id) {
                        let author = if dm.from_me { self.mail_me().unwrap_or(dm.peer) } else { dm.peer };
                        for (_, url) in &dm.emoji {
                            self.want_image(Fit::Emoji, url);
                        }
                        let list = self.dm_reactions.entry(target).or_default();
                        if !list.iter().any(|(who, glyph, _)| *who == author && *glyph == dm.text) {
                            list.push((author, dm.text.clone(), dm.emoji.first().map(|(_, u)| u.clone())));
                        }
                    }
                    return Task::none();
                }
                if !self.dm_seen.insert(dm.id) {
                    // My own message coming back from a relay: it is out for sure.
                    if let Some(m) = self.dms.get_mut(&dm.peer).and_then(|l| l.iter_mut().find(|m| m.id == dm.id))
                        && m.state != DmState::Sent
                    {
                        m.state = DmState::Sent;
                        self.dm_outbox.remove(&dm.id);
                    }
                    return Task::none();
                }
                // For the console: which account, never who wrote or what.
                if console::enabled(console::Level::Debug)
                    && let Some(me) = self.mail_me()
                {
                    console::debug("dm", format!("{}: message {}", self.account_name(&me), if dm.from_me { "sent" } else { "received" }));
                }
                self.want(dm.peer);
                self.want_pictures(&dm.text);
                let open_here = self.window_focused && self.mailbox_visible() && self.section == Section::Direct && self.dm_peer == Some(dm.peer);
                if !dm.from_me && dm.at.as_secs() >= self.dm_since {
                    self.push_notif(ui::Notif {
                        id: dm.id,
                        at: dm.at.as_secs(),
                        kind: ui::NotifKind::Message,
                        from: dm.peer,
                        group: None,
                        text: dm.text.clone(),
                        target: None,
                        mailbox: self.mailbox(),
                    });
                }
                if !dm.from_me && dm.at.as_secs() + 30 >= self.started_at && !open_here && !self.muted.contains(&dm.peer) {
                    let title = match self.mailbox() {
                        None => format!("✉ {}", self.name(&dm.peer)),
                        Some(who) => format!("✉ {} → {}", self.name(&dm.peer), self.account_name(&who)),
                    };
                    self.queue_notification(title, &dm.text);
                }
                for (_, url) in &dm.emoji {
                    self.want_image(Fit::Emoji, url);
                }
                // Pictures load by themselves (bigger files on a click).
                let load = dm.file.clone().filter(|f| f.is_image() && f.size.unwrap_or(0) <= 8 * 1024 * 1024 && !self.dm_files.contains_key(&f.url));
                let list = self.dms.entry(dm.peer).or_default();
                let at = list.partition_point(|m| m.at <= dm.at);
                list.insert(at, dm);
                if let Some(f) = load {
                    return self.update(Message::DmFileLoad(f));
                }
            }
            Message::RouteToggle(id) => {
                if !self.route_open.remove(&id) {
                    self.route_open.insert(id);
                }
            }
            Message::RouteCheck(id) => {
                let Some(route) = self.routes.get(&id) else { return Task::none() };
                let Some(wrap) = route.wrap.as_deref().and_then(|h| EventId::from_hex(h).ok()) else { return Task::none() };
                let mut relays: Vec<String> = route.to_peer.iter().map(|h| h.relay.clone()).chain(route.peer_inbox.iter().cloned()).collect();
                relays.sort();
                relays.dedup();
                self.route_checking.insert(id);
                return Task::perform(net::check_delivery(wrap, relays), move |hops| Message::RouteChecked(id, hops));
            }
            Message::RouteChecked(id, hops) => {
                self.route_checking.remove(&id);
                if let Some(route) = self.routes.get_mut(&id) {
                    route.to_peer = dm_route::merge(&route.to_peer, &hops);
                    route.checked_at = Some(Timestamp::now().as_secs());
                    self.routes_dirty = true;
                }
            }
            Message::DmFileLoad(file) => {
                if matches!(self.dm_files.get(&file.url), Some(FileState::Loading | FileState::Ready(_))) {
                    return Task::none();
                }
                let url = file.url.clone();
                self.dm_files.insert(url.clone(), FileState::Loading);
                return Task::perform(net::open_dm_file(file), move |r| Message::DmFileLoaded(url, false, r));
            }
            Message::DmFileLoaded(url, open, res) => match res {
                Ok(path) => {
                    if open {
                        open_path(&path);
                    }
                    self.dm_files.insert(url, FileState::Ready(path));
                }
                Err(e) => {
                    self.dm_files.insert(url, FileState::Failed(e));
                }
            },
            Message::DmFileSave(file) => {
                let name = file.name.clone().unwrap_or_else(|| "file".into());
                return Task::perform(
                    async move {
                        let src = net::open_dm_file(file).await?;
                        let Some(dst) = rfd::AsyncFileDialog::new().set_file_name(&name).save_file().await else { return Err(String::new()) };
                        let dst = dst.path().to_path_buf();
                        tokio::fs::copy(&src, &dst).await.map_err(|e| e.to_string())?;
                        Ok(dst.display().to_string())
                    },
                    Message::DmFileSaved,
                );
            }
            Message::DmFileSaved(res) => match res {
                Ok(path) => self.notice = Some(format!("{} {path}", tr("Saved:", "Gespeichert:"))),
                Err(e) if e.is_empty() => {}
                Err(e) => self.dm_error = Some(e),
            },
            Message::DmFilePrepared(peer, res) => {
                self.attaching = false;
                self.notice = None;
                match res {
                    Ok((content, tags, file)) => match net::build_dm(self.mailbox(), peer, DmDraft::File { content, tags, file: file.clone() }) {
                        Ok((dm, out)) => {
                            self.dm_error = None;
                            let id = dm.id;
                            let task = self.deliver_dm(id, out);
                            let _ = self.update(Message::DmOpened(Ok(dm)));
                            return task;
                        }
                        Err(e) => self.dm_error = Some(format!("{}: {e}", tr("Not sent", "Nicht gesendet"))),
                    },
                    Err(e) => self.dm_error = Some(format!("{}: {e}", tr("Not sent", "Nicht gesendet"))),
                }
            }
            Message::AddOwnGif => {
                return Task::perform(
                    async {
                        rfd::AsyncFileDialog::new().add_filter("GIF", &["gif"]).pick_file().await.map(|f| f.path().to_path_buf())
                    },
                    Message::OwnGifChosen,
                );
            }
            Message::OwnGifChosen(path) => {
                let Some(path) = path else { return Task::none() };
                if self.gif_words.trim().is_empty() {
                    self.gif_words = path.file_stem().and_then(|s| s.to_str()).unwrap_or("").replace(['-', '_'], " ");
                }
                self.gif_adding = true;
                return Task::perform(net::upload_gif(self.blossom(), path), Message::OwnGifUploaded);
            }
            Message::OwnGifUploaded(res) => {
                self.gif_adding = false;
                match res {
                    Ok((url, dim, x)) => {
                        self.settings.gifs.retain(|u| *u != url);
                        self.settings.gifs.insert(0, url.clone());
                        store::save_settings(&self.settings);
                        self.want_image(Fit::Thumb, &url);
                        let words = std::mem::take(&mut self.gif_words);
                        if self.gif_share && self.can_sign() {
                            return Task::perform(net::share_gif(url, dim, Some(x), words), Message::GifShared);
                        }
                    }
                    Err(e) => self.notice = Some(e),
                }
            }
            Message::GifWords(s) => self.gif_words = s,
            Message::GifShareToggle(on) => self.gif_share = on,
            Message::GifShared(res) => {
                self.notice = Some(match res {
                    Ok(()) => tr("GIF shared on Nostr: others find it in their GIF search.", "GIF auf Nostr geteilt: andere finden es in ihrer GIF-Suche.").into(),
                    Err(e) => format!("{}: {e}", tr("Not shared", "Nicht geteilt")),
                });
            }
            Message::DmComposer(a) => {
                let edit = a.is_edit();
                self.dm_composer.perform(a);
                // The partner's typing indicator (ephemeral kind 10003 in a gift
                // wrap): at most one signal every 3 s while typing.
                if edit && self.mail_can_sign() {
                    let Some(peer) = self.dm_peer else { return Task::none(); };
                    let on = !self.dm_composer.is_empty();
                    let last = self.dm_last_typing.as_ref();
                    let fresh_ping = last.is_some_and(|(p, was, at)| *p == peer && *was && at.elapsed() < Duration::from_secs(3));
                    let want_ping = on && !fresh_ping;
                    let want_idle = !on && last.is_some_and(|(p, was, _)| *p == peer && *was);
                    if want_ping || want_idle {
                        let relays = self.dm_relays();
                        self.dm_last_typing = Some((peer, on, std::time::Instant::now()));
                        return Task::perform(net::send_typing(self.mailbox(), peer, on, relays), |r| Message::DmTypingSent(r));
                    }
                }
            }
            Message::DmTypingSent(res) => match res {
                // My own wraps come back from my inbox: skip them by their ids.
                Ok(ids) => self.dm_wraps.extend(ids),
                Err(e) => console::log(console::Level::Debug, "dm", format!("typing indicator: {e}")),
            },
            Message::SendDm => {
                let text = self.dm_composer.trim().to_string();
                let Some(peer) = self.dm_peer else { return Task::none() };
                if text.is_empty() || !self.mail_can_sign() {
                    return Task::none();
                }
                let emoji = compose::used_emoji(&text, self.known_emoji().into_iter());
                let reply_to = self.dm_reply.take();
                match net::build_dm(self.mailbox(), peer, DmDraft::Text { text, emoji, reply_to }) {
                    Ok((dm, out)) => {
                        // Shown at once, sent in the background, retried if no relay takes it.
                        self.dm_error = None;
                        self.dm_composer.clear();
                        let id = dm.id;
                        let task = self.deliver_dm(id, out);
                        let _ = self.update(Message::DmOpened(Ok(dm)));
                        // The partner's typing indicator disappears at once.
                        let idle = self.typing_idle(peer);
                        self.dm_last_typing = None;
                        return Task::batch([task, idle]);
                    }
                    Err(e) => self.dm_error = Some(format!("{}: {e}", tr("Not sent", "Nicht gesendet"))),
                }
            }
            Message::DmDelivered(id, out, report, res) => {
                // My own wraps come back from my inbox: nothing to open there
                // (with a signer app each one would be two requests to the phone).
                self.dm_wraps.extend(out.wrap_ids());
                // The route: each relay's answer (reactions have no line of their own).
                let is_message = self.dms.values().any(|l| l.iter().any(|m| m.id == id));
                if is_message {
                    for (w, kind) in [(report.wrap_id, Envelope::ForPeer), (report.own_wrap_id, Envelope::MyCopy)] {
                        if let Some(w) = w {
                            self.wrap_msg.insert(w, (id, kind));
                        }
                    }
                    let route = self.routes.entry(id).or_insert_with(|| dm_route::Route { out: true, at: Timestamp::now().as_secs(), ..Default::default() });
                    route.apply_report(&report);
                    self.routes_dirty = true;
                }
                // Keep the sealed wraps: a retry sends the same events.
                if let Some(entry) = self.dm_outbox.get_mut(&id) {
                    entry.0 = *out;
                }
                let tries = self.dm_outbox.get(&id).map(|(_, n)| *n).unwrap_or(0);
                let state = match res {
                    Ok(()) => {
                        self.dm_outbox.remove(&id);
                        DmState::Sent
                    }
                    // Up to three more tries by itself (after 5, 20 and 45 s), then a button.
                    Err(e) if tries < 4 => {
                        if let Some((out, _)) = self.dm_outbox.get(&id).cloned() {
                            let (who, relays) = (self.mailbox(), self.dm_relays());
                            let wait = Duration::from_secs(5 * u64::from(tries * tries));
                            let again = async move {
                                tokio::time::sleep(wait).await;
                                net::deliver_dm(who, out, relays).await
                            };
                            self.set_dm_state(id, DmState::Failed(format!("{e} · {}", tr("trying again …", "neuer Versuch …"))));
                            if let Some(entry) = self.dm_outbox.get_mut(&id) {
                                entry.1 += 1;
                            }
                            return Task::perform(again, move |(out, report, r)| Message::DmDelivered(id, Box::new(out), Box::new(report), r));
                        }
                        DmState::Failed(e)
                    }
                    Err(e) => DmState::Failed(e),
                };
                self.set_dm_state(id, state);
            }
            Message::RetryDm(id) => {
                if let Some((out, _)) = self.dm_outbox.get(&id).cloned() {
                    self.set_dm_state(id, DmState::Sending);
                    return self.deliver_dm(id, out);
                }
            }
            Message::DmReact(target, glyph, url) => {
                let Some(peer) = self.dm_peer else { return Task::none() };
                let Some(me) = self.mail_me() else { return Task::none() };
                if self.dm_reactions.get(&target).is_some_and(|l| l.iter().any(|(w, g, _)| *w == me && *g == glyph)) {
                    return Task::none();
                }
                match net::build_dm(self.mailbox(), peer, DmDraft::Reaction { target, glyph, emoji_url: url }) {
                    Ok((dm, out)) => {
                        let id = dm.id;
                        let task = self.deliver_dm(id, out);
                        let _ = self.update(Message::DmOpened(Ok(dm)));
                        return task;
                    }
                    Err(e) => self.dm_error = Some(e),
                }
            }
            Message::DmReply(id) => {
                self.dm_reply = Some(id);
                return iced::widget::operation::focus("dm_composer");
            }
            Message::DmCancelReply => self.dm_reply = None,
            Message::DmNewInput(s) => {
                self.dm_new = s;
                self.dm_error = None;
            }
            Message::DmNewSubmit => {
                let input = self.dm_new.trim().trim_start_matches("nostr:").to_string();
                let found = PublicKey::parse(&input).ok().or_else(|| Nip19Profile::from_bech32(&input).ok().map(|p| p.public_key)).or_else(|| {
                    // A name someone already showed up with (case ignored).
                    let lower = input.to_lowercase();
                    self.profiles.keys().find(|p| self.name(p).to_lowercase() == lower).copied()
                });
                match found {
                    Some(peer) => {
                        self.dm_new.clear();
                        return self.update(Message::OpenDm(peer));
                    }
                    None => self.dm_error = Some(tr("Enter an npub (or the exact name of someone you have seen).", "Gib einen npub ein (oder den genauen Namen von jemandem, den du schon gesehen hast).").into()),
                }
            }
            Message::SetupInbox => {
                let mut relays: Vec<String> = self.mail_relays().1.iter().take(3).cloned().collect();
                if relays.is_empty() {
                    relays = net::bootstrap().into_iter().take(2).collect();
                }
                return Task::perform(net::setup_inbox(self.mailbox(), relays), Message::InboxSaved);
            }
            Message::InboxSaved(res) => match res {
                Ok(event) => {
                    self.set_mail_inbox(event.tags.iter().map(|t| t.as_slice()).filter(|t| t.first().is_some_and(|n| n == "relay")).filter_map(|t| t.get(1).cloned()).collect());
                    self.notice = Some(tr("DM inbox set up.", "DM-Postfach eingerichtet.").into());
                    // Listen on the new inbox too.
                    if let Some(me) = self.mail_me() {
                        let old = self.dm_sub.take();
                        let watch = Task::perform(net::watch_dms(self.mailbox(), self.dm_relays(), me), Message::DmWatched);
                        return match old {
                            Some(id) => Task::batch([Task::future(net::unwatch_dms(self.mailbox(), id)).discard(), watch]),
                            None => watch,
                        };
                    }
                }
                Err(e) => self.dm_error = Some(e),
            },
            Message::FeedTab(tab) => {
                // The tab that is open already: back to the top.
                if self.section == Section::Feed && self.feed_tab == tab {
                    self.feed_offsets.remove(&tab);
                    return Task::batch([self.start_feed(tab), iced::widget::operation::snap_to("feed", scrollable::RelativeOffset::START)]);
                }
                self.leave_dm();
                self.section = Section::Feed;
                self.feed_tab = tab;
                return self.start_feed(tab);
            }
            Message::FeedWatched(tab, res) => match res {
                Ok(id) => self.feeds.entry(tab).or_default().sub = Some(id),
                Err(e) => {
                    self.feeds.entry(tab).or_default().sub = None;
                    self.notice = Some(e);
                }
            },
            Message::ShowPending => {
                let tab = self.feed_tab;
                let pending = std::mem::take(&mut self.feeds.entry(tab).or_default().pending);
                let notes = &self.notes;
                let feed = self.feeds.entry(tab).or_default();
                for id in pending {
                    let at = notes.get(&id).map(|e| e.created_at).unwrap_or(Timestamp::from(0));
                    let pos = feed.shown.partition_point(|i| notes.get(i).is_some_and(|e| e.created_at > at));
                    feed.shown.insert(pos, id);
                }
                return iced::widget::operation::snap_to("feed", iced::widget::scrollable::RelativeOffset::START);
            }
            Message::LoadOlder => {
                let tab = self.feed_tab;
                let Some(oldest) = self.feeds.get(&tab).and_then(|f| f.shown.last()).map(|i| self.note_time(i)) else { return Task::none() };
                let until = Timestamp::from(oldest.as_secs().saturating_sub(1));
                let filters: Vec<Filter> = match tab {
                    feed::Tab::All => feed::all_filters(40),
                    feed::Tab::Circle => {
                        let mut authors = self.contacts.as_ref().map(groups::parse_people).unwrap_or_default();
                        authors.extend(self.me());
                        feed::circle_filters(&authors, 60)
                    }
                }
                .into_iter()
                .map(|f| f.until(until))
                .collect();
                self.feeds.entry(tab).or_default().loading_older = true;
                return Task::perform(net::fetch_general(filters, self.feed_relays()), move |events| Message::OlderLoaded(tab, events));
            }
            Message::OlderLoaded(tab, events) => {
                let feed = self.feeds.entry(tab).or_default();
                feed.loading_older = false;
                feed.exhausted = events.is_empty();
                // Older notes go below: insert as if still loading.
                let was = std::mem::replace(&mut self.feeds.entry(tab).or_default().loaded, false);
                for e in events {
                    self.add_note(tab, e);
                }
                self.feeds.entry(tab).or_default().loaded = was;
            }
            Message::FeedComposer(a) => self.feed_composer.perform(a),
            Message::PostNote => {
                let text = self.feed_composer.trim().to_string();
                if text.is_empty() || self.feed_posting || !self.can_sign() {
                    return Task::none();
                }
                let mut tags: Vec<Tag> = compose::used_emoji(&text, self.known_emoji().into_iter())
                    .into_iter()
                    .map(|(c, u)| Tag::custom("emoji", [c, u]))
                    .collect();
                tags.extend(self.imeta_for(&text));
                self.feed_posting = true;
                return Task::perform(net::publish_general(EventBuilder::new(Kind::TextNote, text).tags(tags)), Message::NotePosted);
            }
            Message::NotePosted(res) => {
                self.feed_posting = false;
                match res {
                    Ok(event) => {
                        self.feed_composer.clear();
                        self.attachments.clear();
                        // Straight to the top of my circle (and "All" if it is open).
                        let was = self.feeds.entry(feed::Tab::Circle).or_default().loaded;
                        self.feeds.entry(feed::Tab::Circle).or_default().loaded = false;
                        self.add_note(feed::Tab::Circle, event);
                        self.feeds.entry(feed::Tab::Circle).or_default().loaded = was;
                    }
                    Err(e) => self.notice = Some(format!("{}: {e}", tr("Not posted", "Nicht gepostet"))),
                }
            }
            Message::Like(target) => {
                // The emoji list pops up where the click was.
                self.picker_at = cursor::last();
                return self.update(Message::OpenPicker(Picker::Like(target)));
            }
            Message::LikeWith(target, glyph, custom) => {
                let id = target.id;
                if !self.can_sign() || self.my_reactions.contains_key(&id) {
                    return Task::none();
                }
                // Shown at once; taken back if no relay accepts it.
                self.my_reactions.insert(id, (EventId::from_byte_array([0; 32]), glyph.clone()));
                return Task::perform(net::publish_general(feed::like_builder(&target, &glyph, custom.as_deref())), move |r| Message::Liked(id, r));
            }
            Message::Liked(id, res) => match res {
                Ok(event) => {
                    self.my_reactions.insert(id, (event.id, event.content.clone()));
                }
                Err(e) => {
                    self.my_reactions.remove(&id);
                    self.notice = Some(e);
                }
            },
            Message::Unlike(note) => {
                let Some((reaction, _)) = self.my_reactions.get(&note).cloned() else { return Task::none() };
                if reaction == EventId::from_byte_array([0; 32]) || self.unliking.contains(&note) {
                    return Task::none();
                }
                self.unliking.insert(note);
                return Task::perform(net::publish_general(feed::unlike_builder(&reaction)), move |r| Message::Unliked(note, r));
            }
            Message::Unliked(note, res) => {
                self.unliking.remove(&note);
                match res {
                    Ok(_) => {
                        self.my_reactions.remove(&note);
                    }
                    Err(e) => self.notice = Some(format!("{}: {e}", tr("Could not take the reaction back", "Reaktion konnte nicht zurückgenommen werden"))),
                }
            }
            Message::MyReactions(events) => {
                // Newest per note wins; deleted ones (kind 5) stay out.
                let mut sorted = events;
                sorted.sort_by_key(|e| e.created_at);
                let deleted: HashSet<EventId> = sorted
                    .iter()
                    .filter(|e| e.kind == Kind::EventDeletion)
                    .flat_map(|e| e.tags.event_ids().collect::<Vec<_>>())
                    .collect();
                for e in sorted.iter().filter(|e| e.kind == Kind::Reaction && !deleted.contains(&e.id)) {
                    if let Some(target) = e.tags.event_ids().last() {
                        self.my_reactions.insert(target, (e.id, e.content.clone()));
                    }
                }
            }
            Message::Context(menu) => {
                if let Menu::User(p) = &menu {
                    self.want(*p);
                }
                self.picker = None;
                let audio = matches!(menu, Menu::Audio);
                self.menu = Some((menu, cursor::last()));
                // A headset plugged in a minute ago is in the list.
                if audio {
                    return self.update_call(call_ui::CallMsg::RefreshDevices);
                }
            }
            Message::CloseMenu => {
                let audio = matches!(self.menu, Some((Menu::Audio, _)));
                self.menu = None;
                if audio && self.call.mic_test {
                    return self.update_call(call_ui::CallMsg::MicTest(false));
                }
            }
            Message::ToggleEnter => {
                self.settings.enter_newline = !self.settings.enter_newline;
                draft::set_enter_sends(!self.settings.enter_newline);
                store::save_settings(&self.settings);
            }
            Message::MenuPick(inner) => {
                self.menu = None;
                return self.update(*inner);
            }
            Message::OpenReader(id, select) => {
                let Some(event) = self.notes.get(&id).cloned() else { return Task::none() };
                let event = feed::reposted(&event).unwrap_or(event);
                let body = if event.kind == Kind::LongFormTextNote { event.content.clone() } else { self.plain_text(&event.content) };
                self.reader_text = text_editor::Content::with_text(&body);
                self.reader_md = (event.kind == Kind::LongFormTextNote).then(|| iced::widget::markdown::Content::parse(&event.content));
                if let Some(url) = feed::article_image(&event) {
                    self.want_image(Fit::Inline, &url);
                }
                for url in media::split_pictures(&event.content).1 {
                    self.want_image(Fit::Full, &url);
                }
                self.notes.entry(event.id).or_insert_with(|| event.clone());
                self.overlay = Some(Overlay::Reader { id: event.id, select });
            }
            Message::ReaderAction(action) => {
                // Read-only: selecting, moving and copying, never changing.
                if !action.is_edit() {
                    self.reader_text.perform(action);
                }
            }
            Message::OpenThreadFromReader(id) => {
                self.overlay = None;
                return self.update(Message::OpenThread(id));
            }
            Message::OpenSettingsTab(tab) => self.overlay = Some(Overlay::Settings(tab)),
            Message::OpenAccountMenu => {
                self.picker = None;
                for url in self.accounts.list.iter().filter_map(|a| a.picture.clone()).collect::<Vec<_>>() {
                    self.want_image(Fit::Square, &url);
                }
                // Just above the footer, at its left edge (it flips up there anyway).
                self.menu = Some((Menu::Accounts, iced::Point::new(FOOT_MENU_X, self.layout_height() - 64.0)));
            }
            Message::Search(m) => return self.update_search(m),
            Message::CopyNote(id) => {
                let Some(event) = self.notes.get(&id) else { return Task::none() };
                let event = feed::reposted(event).unwrap_or_else(|| event.clone());
                return self.update(Message::CopyText(self.plain_text(&event.content)));
            }

            Message::Repost(target) => {
                let id = target.id;
                return Task::perform(net::publish_general(feed::repost_builder(&target, "")), move |r| Message::Reposted(id, r));
            }
            Message::Reposted(id, res) => match res {
                Ok(_) => {
                    self.reposted.insert(id);
                }
                Err(e) => self.notice = Some(e),
            },
            Message::OpenThread(id) => {
                // A quoted note becomes a known note when its thread opens.
                if !self.notes.contains_key(&id)
                    && let Some(q) = self.quoted.get(&id).cloned()
                {
                    self.notes.insert(id, q);
                }
                let Some(note) = self.notes.get(&id).cloned() else { return Task::none() };
                let root = feed::thread_refs(&note).0.unwrap_or(id);
                let old = self.thread_sub.take();
                self.thread_target = Some(id);
                self.thread_root = Some(root);
                self.thread_ids.clear();
                self.thread_composer.clear();
                let filters = vec![
                    Filter::new().id(root),
                    Filter::new().kind(Kind::TextNote).event(root).limit(300),
                ];
                // The id is known before asking: a fast relay answers before
                // subscribe() returns, and those replies would be dropped.
                let sub = SubscriptionId::generate();
                self.thread_sub = Some(sub.clone());
                let watch = Task::perform(net::watch_general_as(sub, filters, self.feed_relays()), Message::ThreadWatched);
                // The clicked note is known already; show it at once. So are
                // replies that came in through a feed: the relays will not
                // send those to the thread's REQ again (one delivery per run).
                if id != root {
                    self.add_thread_note(note);
                }
                let known: Vec<Event> = self.notes.values().filter(|n| n.kind == Kind::TextNote && feed::thread_refs(n).0 == Some(root)).cloned().collect();
                for n in known {
                    self.add_thread_note(n);
                }
                // Scroll to the clicked reply once the thread has filled up.
                let jump = if id != root {
                    Task::batch([500u64, 1500, 4000].map(|ms| Task::perform(tokio::time::sleep(Duration::from_millis(ms)), |_| Message::ThreadJump)))
                } else {
                    Task::none()
                };
                return match old {
                    Some(s) => Task::batch([Task::future(net::unwatch_general(s)).discard(), watch, jump]),
                    None => Task::batch([watch, jump]),
                };
            }
            Message::ThreadWatched(res) => match res {
                Ok(id) => self.thread_sub = Some(id),
                Err(e) => self.notice = Some(e),
            },
            Message::ThreadJump => {
                let (Some(target), Some(root)) = (self.thread_target, self.thread_root) else { return Task::none() };
                if target == root {
                    return Task::none();
                }
                let shown: Vec<EventId> = self.thread_ids.iter().copied().filter(|id| self.notes.get(id).is_some_and(|e| self.passes_filter(e))).collect();
                let Some(at) = shown.iter().position(|id| *id == target) else { return Task::none() };
                // The root card sits above the replies: count it as one more.
                let y = (at + 1) as f32 / shown.len().max(1) as f32;
                return iced::widget::operation::snap_to("thread_scroll", iced::widget::scrollable::RelativeOffset { x: 0.0, y: y.clamp(0.0, 1.0) });
            }
            Message::CloseThread => {
                self.thread_target = None;
                self.thread_root = None;
                self.thread_ids.clear();
                if let Some(s) = self.thread_sub.take() {
                    return Task::future(net::unwatch_general(s)).discard();
                }
            }
            Message::ThreadComposer(a) => self.thread_composer.perform(a),
            Message::SendThreadReply => {
                let text = self.thread_composer.trim().to_string();
                let Some(target) = self.thread_target.and_then(|id| self.notes.get(&id)).cloned() else { return Task::none() };
                if text.is_empty() || self.thread_sending || !self.can_sign() {
                    return Task::none();
                }
                let emoji: Vec<Tag> = compose::used_emoji(&text, self.known_emoji().into_iter())
                    .into_iter()
                    .map(|(c, u)| Tag::custom("emoji", [c, u]))
                    .collect();
                let mut extra = emoji;
                extra.extend(self.imeta_for(&text));
                self.thread_sending = true;
                self.picker = None;
                return Task::perform(net::publish_general(feed::reply_builder(&target, &text, "", extra)), Message::ThreadReplied);
            }
            Message::ThreadReplied(res) => {
                self.thread_sending = false;
                match res {
                    Ok(event) => {
                        self.thread_composer.clear();
                        self.add_thread_note(event);
                    }
                    Err(e) => self.notice = Some(format!("{}: {e}", tr("Not sent", "Nicht gesendet"))),
                }
            }
            Message::AskNewContacts(on) => self.confirm_new_contacts = on,
            Message::CreateContacts => {
                self.confirm_new_contacts = false;
                return Task::perform(net::publish_general(EventBuilder::new(Kind::ContactList, "")), |r| {
                    Message::ListPublished(ListKind::Follows, r)
                });
            }
            Message::AnimTick => {
                let start = *self.anim_start.get_or_insert_with(std::time::Instant::now);
                self.anim_ms = start.elapsed().as_millis() as u64;
            }
            Message::ViewPicture(url) => {
                self.want_image(Fit::Full, &url);
                self.overlay = Some(Overlay::Picture(url));
            }
            Message::AttachFile => {
                self.in_thread = false;
                return self.pick_attachment();
            }
            Message::ThreadAttach => {
                self.in_thread = true;
                return self.pick_attachment();
            }
            Message::OpenVideo(url) => {
                if !player::AVAILABLE || feed::is_video_page(&url) {
                    return self.update(Message::OpenLink(url));
                }
                let title = url.rsplit('/').next().unwrap_or("Video").to_string();
                return self.update_media(media_ui::MediaMsg::Play(player::Track { url, title, artist: None, artwork: None, live: None }));
            }
            Message::AttachChosen(path) => {
                let Some(path) = path else { return Task::none() };
                // In a private chat the file goes encrypted, as its own message (kind 15).
                if self.section == Section::Direct && !self.in_thread
                    && let Some(peer) = self.dm_peer
                {
                    self.attaching = true;
                    self.notice = Some(tr("Encrypting and uploading…", "Verschlüsselt und lädt hoch …").into());
                    return Task::perform(net::prepare_dm_file(self.blossom(), path), move |r| Message::DmFilePrepared(peer, r));
                }
                self.attaching = true;
                self.notice = Some(tr("Uploading…", "Lädt hoch …").into());
                return Task::perform(net::upload_file(self.blossom(), path), Message::Attached);
            }
            Message::Attached(res) => {
                self.attaching = false;
                match res {
                    Ok(up) => {
                        self.notice = None;
                        self.attachments.insert(up.url.clone(), up.imeta());
                        self.want_image(Fit::Inline, &up.url);
                        // GIFs I upload go into my collection.
                        if up.mime == "image/gif" && !self.settings.gifs.contains(&up.url) {
                            self.settings.gifs.insert(0, up.url.clone());
                            store::save_settings(&self.settings);
                        }
                        return self.insert_into_composer(&up.url);
                    }
                    Err(e) => self.notice = Some(format!("{}: {e}", tr("Upload failed", "Hochladen fehlgeschlagen"))),
                }
            }
            Message::PickerTab(tab) => {
                self.picker_tab = tab;
                if tab == PickerTab::MyGifs {
                    for url in self.settings.gifs.clone() {
                        self.want_image(Fit::Thumb, &url);
                    }
                }
            }
            Message::GifQuery(q) => self.gif_query = q,
            Message::SearchGifs => {
                let q = self.gif_query.trim().to_string();
                if self.gif_searching {
                    return Task::none();
                }
                self.gif_searching = true;
                return Task::perform(net::search_gifs(q), Message::GifsFound);
            }
            Message::GifsFound(res) => {
                self.gif_searching = false;
                match res {
                    Ok(hits) => {
                        for h in &hits {
                            self.want_image(Fit::Thumb, h.thumb.as_deref().unwrap_or(&h.url));
                        }
                        self.gif_results = hits;
                    }
                    Err(e) => self.notice = Some(e),
                }
            }
            Message::PickGif(url) => {
                self.picker = None;
                self.want_image(Fit::Inline, &url);
                return self.insert_into_composer(&url);
            }
            Message::ToggleGifSaved(url) => {
                if let Some(i) = self.settings.gifs.iter().position(|u| *u == url) {
                    self.settings.gifs.remove(i);
                } else {
                    self.settings.gifs.insert(0, url.clone());
                    self.want_image(Fit::Thumb, &url);
                }
                store::save_settings(&self.settings);
            }
            Message::OpenSettings => self.overlay = Some(Overlay::Settings(SettingsTab::Profile)),
            Message::SettingsTab(tab) => {
                self.overlay = Some(Overlay::Settings(tab));
                if tab == SettingsTab::Network {
                    let check = if self.settings.tor != store::TorMode::Off { self.update_network(network_ui::NetMsg::TorCheck) } else { Task::none() };
                    return Task::batch([check, self.update_network(network_ui::NetMsg::Refresh)]);
                }
            }
            Message::SetLanguage(code) => {
                i18n::set(code);
                self.settings.language = code.map(str::to_string);
                store::save_settings(&self.settings);
                // Translations were made for the old language.
                self.translations.clear();
            }
            Message::ToggleAnimations => {
                self.settings.animations_off = !self.settings.animations_off;
                anim::set_enabled(!self.settings.animations_off);
                store::save_settings(&self.settings);
            }
            Message::TranslateServer(s) => {
                self.settings.translate_server = Some(s).filter(|s| !s.is_empty());
                store::save_settings(&self.settings);
            }
            Message::TranslateKey(s) => {
                self.settings.translate_key = Some(s).filter(|s| !s.is_empty());
                store::save_settings(&self.settings);
            }
            Message::Translate(id, text) => {
                self.menu = None;
                if !translate::configured(&self.settings.translate_server) {
                    self.toast = Some((tr("Set a translation server first (LibreTranslate).", "Erst einen Übersetzungsserver eintragen (LibreTranslate).").into(), std::time::Instant::now()));
                    return self.update(Message::OpenSettingsTab(SettingsTab::Language));
                }
                if matches!(self.translations.get(&id), Some(translate::Translation::Loading)) {
                    return Task::none();
                }
                self.translations.insert(id, translate::Translation::Loading);
                let (server, key) = (self.settings.translate_server.clone().unwrap_or_default(), self.settings.translate_key.clone());
                return Task::perform(translate::translate(server, key, text, i18n::code()), move |r| Message::Translated(id, r));
            }
            Message::Translated(id, res) => {
                if self.translations.contains_key(&id) {
                    self.translations.insert(id, match res {
                        Ok((t, from)) => translate::Translation::Done(t, from),
                        Err(e) => translate::Translation::Failed(e),
                    });
                }
            }
            Message::HideTranslation(id) => {
                self.translations.remove(&id);
            }
            Message::SetAccent(accent) => {
                self.settings.accent = accent.map(str::to_string);
                style::set_look(style::chosen().id, accent);
                self.apply_reading();
                store::save_settings(&self.settings);
            }
            Message::SetTheme(id) => {
                style::set_look(id, self.settings.accent.as_deref());
                // Choosing a theme means seeing it: a reading background ends.
                if self.settings.reader.mode != "red" {
                    self.settings.reader.mode = "app".into();
                }
                self.settings.reader.before = "app".into();
                self.apply_reading();
                self.settings.theme = Some(id.to_string());
                store::save_settings(&self.settings);
            }
            Message::Zoom(step) => {
                let zoom = self.zoom();
                let next = match step {
                    0 => 1.0,
                    s if s > 0 => ZOOM_STEPS.iter().copied().find(|z| *z > zoom + 0.001).unwrap_or(zoom),
                    _ => ZOOM_STEPS.iter().rev().copied().find(|z| *z < zoom - 0.001).unwrap_or(zoom),
                };
                self.settings.zoom = Some(next).filter(|z| (*z - 1.0).abs() > 0.001);
                store::save_settings(&self.settings);
                self.zoom_toast = Some(std::time::Instant::now());
            }
            Message::WindowSize(size) => self.window_size = size,
            Message::ToastTick => {
                if self.zoom_toast.is_some_and(|t| t.elapsed() > Duration::from_millis(1200)) {
                    self.zoom_toast = None;
                }
                if self.toast.as_ref().is_some_and(|(_, t)| t.elapsed() > Duration::from_millis(4000)) {
                    self.toast = None;
                }
            }
            Message::SetSpam(level) => {
                self.settings.spam = level;
                store::save_settings(&self.settings);
                return self.load_wot();
            }
            Message::SetStartArea(area) => {
                self.settings.start_area = area;
                store::save_settings(&self.settings);
            }
            Message::WotLoaded(wot) => {
                self.wot_loading = false;
                self.wot = wot;
            }
            Message::ShowFiltered(on) => self.show_filtered = on,
            Message::WindowFocus(on) => self.window_focused = on,
            Message::Tray(e) => return self.on_tray(e),
            Message::WindowOpened(id) => {
                self.window = Some(id);
                // Which renderer and graphics card: into the console log.
                let info = iced::system::information().map(|i| {
                    for l in console::system_lines(&i) {
                        console::info("start", l);
                    }
                    Message::Console(console::ConsoleMsg::Output(Vec::new()))
                });
                return Task::batch([iced::window::gain_focus(id), info]);
            }
            Message::CloseRequested(id) => {
                if self.tray_ready && !self.settings.close_quits && !self.settings.tray_off {
                    let first = !self.tray_told;
                    self.tray_told = true;
                    self.window = None;
                    self.window_focused = false;
                    let close = iced::window::close(id);
                    if first {
                        let hint = Task::future(media::notify("Fujin Air".into(), tr("Still running in the tray. Quit from the tray menu.", "Läuft im Tray weiter. Beenden über das Tray-Menü.").into())).discard();
                        return Task::batch([close, hint]);
                    }
                    return close;
                }
                return self.quit();
            }
            Message::WindowClosed(id) => {
                if self.window == Some(id) {
                    self.window = None;
                    self.window_focused = false;
                    // The window came back un-fullscreened (or gone to the tray).
                    self.media.fullscreen = false;
                    self.call.screen.full = false;
                }
            }
            Message::SetTray(what, on) => return self.set_tray(what, on),
            Message::MenuEntry => {
                #[cfg(target_os = "linux")]
                return Task::perform(
                    async { tokio::task::spawn_blocking(|| tray::ensure_menu_entry(true)).await.map_err(|e| e.to_string()).and_then(|r| r) },
                    Message::MenuEntryDone,
                );
            }
            Message::MenuEntryDone(r) => {
                let msg = match r {
                    Ok(_) => tr("Fujin Air is in the app menu now.", "Fujin Air ist jetzt im App-Menü.").to_string(),
                    Err(e) => e,
                };
                self.toast = Some((msg, std::time::Instant::now()));
            }
            Message::SetGifsMove(on) => {
                self.settings.gifs_still = !on;
                store::save_settings(&self.settings);
            }
            Message::SetNotifications(on) => {
                self.settings.notifications_off = !on;
                store::save_settings(&self.settings);
            }
            Message::SetNotificationText(on) => {
                self.settings.notification_hide_text = !on;
                store::save_settings(&self.settings);
            }
            Message::BlossomServer(url) => {
                self.settings.blossom = Some(url.trim().to_string()).filter(|u| !u.is_empty());
                store::save_settings(&self.settings);
            }
            Message::Tab => {
                if let Some(first) = self.suggestions().into_iter().next() {
                    return self.update(Message::Suggest(first));
                }
            }
        }
        Task::none()
    }

    fn open_group(&mut self, group: GroupRef) -> Task<Message> {
        if self.group.as_ref() == Some(&group) {
            return Task::none();
        }
        let old = self.group_sub.take();
        if let Some(previous) = self.group.clone().filter(|g| self.read.contains_key(g)) {
            self.mark_read(&previous);
        }
        self.divider = self.read.get(&group).map(|t| (group.clone(), *t));
        if self.read.contains_key(&group) {
            self.mark_read(&group);
        }
        self.save_read();
        self.picker = None;
        self.picked.clear();
        self.group = Some(group.clone());
        self.reply_to = None;
        self.notice = None;
        self.chat_loading = !self.chats.contains_key(&group);
        let g = group.clone();
        let watch = Task::perform(net::watch_group(group, CHAT_LIMIT), move |res| Message::GroupWatched(g.clone(), res));
        match old {
            Some(id) => Task::batch([Task::future(net::unwatch(id)).discard(), watch]),
            None => watch,
        }
    }

    fn on_net(&mut self, event: NetEvent) -> Task<Message> {
        if std::env::var("FUJIN_DEBUG_NET").is_ok() {
            match &event {
                NetEvent::Event { relay, sub, event } => eprintln!("NET event {relay} {sub} kind {}", event.kind.as_u16()),
                other => eprintln!("NET {other:?}"),
            }
        }
        // The console: closed subscriptions always, every event at "trace".
        match &event {
            NetEvent::Closed { sub, reason } => console::warn("net", format!("subscription {sub} closed: {reason}")),
            NetEvent::Eose { sub } if console::enabled(console::Level::Debug) => console::debug("net", format!("end of stored events {sub}")),
            NetEvent::Event { relay, sub, event } if console::enabled(console::Level::Trace) => console::log(console::Level::Trace, "net", format!("{relay} {sub} kind {} {}", event.kind.as_u16(), event.id.to_hex().get(..12).unwrap_or(""))),
            _ => {}
        }
        match event {
            // Unpacked in `mailbox::target` before it gets here.
            NetEvent::Mail(..) => {}
            NetEvent::Seen { relay, id } => self.envelope_seen(id, relay),
            NetEvent::Event { event, .. } if event.kind.as_u16() == calls::SIGNAL_KIND => {
                if self.mailbox().is_none() && self.can_sign() && self.dm_wraps.insert(event.id) && Some(event.pubkey) != self.me() {
                    return Task::perform(net::open_call_signal(*event), |r| Message::Call(call_ui::CallMsg::SignalIn(r)));
                }
            }
            NetEvent::Event { sub, event, .. } if self.ui.notif_sub.as_ref() == Some(&sub) => self.on_notif_event(*event),
            NetEvent::Event { sub, event, .. } if self.on_media_event(&sub, &event) => {}
            NetEvent::Event { event, .. } if net::is_dm_kind(event.kind) => {
                if self.mail_can_sign() && self.dm_wraps.insert(event.id) {
                    // Decrypting takes a moment: off the UI thread.
                    return Task::perform(net::open_dm(self.mailbox(), *event), Message::DmOpened);
                }
            }
            NetEvent::Event { sub, event, .. } if self.feed_of(&sub).is_some() => {
                let tab = self.feed_of(&sub).expect("checked");
                // nostr-sdk hands out each event once per run: a reply that
                // came in through a feed never reaches the thread's own REQ.
                if self.thread_root.is_some() && feed::thread_refs(&event).0 == self.thread_root {
                    self.add_thread_note((*event).clone());
                }
                // Same for the other feed: a friend's note that came through
                // "All" belongs into "My circle" too (and the other way).
                let other = match tab {
                    feed::Tab::All => feed::Tab::Circle,
                    feed::Tab::Circle => feed::Tab::All,
                };
                let wanted = match other {
                    feed::Tab::Circle => self.me() == Some(event.pubkey) || self.follows(&event.pubkey),
                    feed::Tab::All => true,
                };
                if wanted && self.feeds.get(&other).is_some_and(|f| f.sub.is_some()) {
                    self.add_note(other, (*event).clone());
                }
                self.add_profile_note(&event);
                self.add_note(tab, *event);
            }
            NetEvent::Event { sub, event, .. } if self.thread_sub.as_ref() == Some(&sub) => self.add_thread_note(*event),
            NetEvent::Event { relay, event, .. } => self.on_event(relay, *event),
            NetEvent::Eose { sub } => {
                if self.ui.notif_sub.as_ref() == Some(&sub) {
                    return self.load_notif_targets();
                }
                if self.group_sub.as_ref() == Some(&sub) {
                    self.chat_loading = false;
                }
                if self.dm_sub.as_ref() == Some(&sub) {
                    self.dm_loading = false;
                }
                if let Some(tab) = self.feed_of(&sub) {
                    self.feeds.entry(tab).or_default().loaded = true;
                }
            }
            NetEvent::Closed { sub, reason } => {
                if self.group_sub.as_ref() == Some(&sub) {
                    self.chat_loading = false;
                    if groups::is_auth_reason(&reason) {
                        if let Some(g) = self.group.clone() {
                            self.refused.insert(g);
                        }
                    } else {
                        self.notice = Some(reason);
                    }
                } else if let Some(relay) = self.saved_subs.iter().find(|(_, ids)| ids.contains(&sub)).map(|(r, _)| r.clone()) {
                    if let Some(ids) = self.saved_subs.get_mut(&relay) {
                        ids.retain(|id| *id != sub);
                    }
                    // Refused as a whole: try group by group, so only the private ones are missing.
                    if groups::is_auth_reason(&reason) && self.saved_split.insert(relay.clone()) {
                        return self.watch_saved(relay);
                    }
                } else if let Some(relay) = self.relay_subs.iter().find(|(_, id)| **id == sub).map(|(r, _)| r.clone())
                    && groups::is_auth_reason(&reason)
                {
                    self.relay_refused.insert(relay);
                }
            }
        }
        Task::none()
    }

    fn on_event(&mut self, relay: String, event: Event) {
        let kind = event.kind.as_u16();
        match kind {
            groups::META => {
                // Only the relay's own key (NIP-11 `self`) may describe its groups.
                // Before its information document arrives, RelayInfo sorts out the rest.
                let signer = self.relay_info.get(&relay).and_then(|i| i.signer);
                if signer.is_some_and(|s| s != event.pubkey) {
                    return;
                }
                if let Some(meta) = groups::parse_group_meta(&event) {
                    let key = GroupRef::new(relay, meta.id.clone());
                    if self.metas.get(&key).is_none_or(|m| m.created_at < meta.created_at) {
                        if let Some(url) = meta.picture.clone() {
                            self.want_image(Fit::Square, &url);
                        }
                        self.metas.insert(key, meta);
                    }
                }
            }
            groups::ADMINS | groups::MEMBERS => {
                let Some(id) = event.tags.identifier() else { return };
                let key = GroupRef::new(relay, id);
                let people = groups::parse_people(&event);
                let at = event.created_at.as_secs();
                let map = if kind == groups::ADMINS { &mut self.admins } else { &mut self.members };
                if map.get(&key).is_none_or(|(t, _)| *t <= at) {
                    // Faces on the cards of my groups.
                    if self.saved.contains(&key) {
                        for p in people.iter().take(5) {
                            if !self.profiles.contains_key(p) && !self.asked.contains(p) {
                                self.wanted.insert(*p);
                            }
                        }
                    }
                    // Names and statuses only for the open group: member lists can be huge.
                    if self.group.as_ref() == Some(&key) {
                        self.status_wanted.extend(people.iter().take(300).copied());
                        for p in people.iter().take(300) {
                            if !self.profiles.contains_key(p) && !self.asked.contains(p) {
                                self.wanted.insert(*p);
                            }
                        }
                    }
                    map.insert(key, (at, people));
                }
            }
            groups::DELETE_EVENT => {
                // The group relay only keeps these from admins.
                for id in event.tags.iter().map(|t| t.as_slice()).filter(|t| t.len() >= 2 && t[0] == "e").filter_map(|t| EventId::from_hex(&t[1]).ok()) {
                    self.forget_message(id);
                }
            }
            groups::JOIN => {
                let Some(h) = groups::group_of(&event) else { return };
                let key = GroupRef::new(relay, h);
                self.want(event.pubkey);
                let list = self.join_requests.entry(key).or_default();
                if !list.iter().any(|(p, _)| *p == event.pubkey) {
                    list.push((event.pubkey, event.created_at.as_secs()));
                }
            }
            groups::PUT_USER | groups::REMOVE_USER | groups::LEAVE => {
                let Some(h) = groups::group_of(&event) else { return };
                self.add_system(GroupRef::new(relay, h), event);
            }
            groups::THREAD => {
                let Some(h) = groups::group_of(&event) else { return };
                self.want_pictures(&event.content);
                self.add_group_thread(GroupRef::new(relay, h), event);
            }
            groups::COMMENT => {
                self.want_pictures(&event.content);
                self.add_comment(event);
            }
            groups::ROLES => {
                let Some(id) = event.tags.identifier() else { return };
                self.roles.insert(GroupRef::new(relay, id), groups::parse_roles(&event));
            }
            groups::CHAT => {
                let Some(h) = groups::group_of(&event) else { return };
                if self.deleted.contains(&event.id) || !self.seen.insert(event.id) {
                    return;
                }
                self.want(event.pubkey);
                let mentioned: Vec<PublicKey> = compose::pieces(&event.content, &[])
                    .into_iter()
                    .filter_map(|p| if let Piece::Mention(p) = p { Some(p) } else { None })
                    .collect();
                for p in mentioned {
                    self.want(p);
                }
                let key = GroupRef::new(relay, h);
                self.remember_emoji(key.clone(), &event);
                self.want_pictures(&event.content);
                let open_here = self.window_focused && self.section == Section::Groups && self.group.as_ref() == Some(&key);
                if self.group.as_ref() == Some(&key) {
                    let t = self.ui.last_seen.entry(event.pubkey).or_insert(0);
                    *t = (*t).max(event.created_at.as_secs());
                }
                if let Some(me) = self.me()
                    && event.pubkey != me
                    && !self.muted.contains(&event.pubkey)
                {
                    let mention = compose::mentions_me(&event, &me);
                    // A reply to one of my messages.
                    let reply = groups::reply_target(&event)
                        .is_some_and(|t| self.chats.get(&key).is_some_and(|c| c.iter().any(|e| e.id == t && e.pubkey == me)));
                    let level = self.notify_level(&key);
                    if (mention || reply) && self.saved.contains(&key) {
                        self.push_notif(ui::Notif {
                            id: event.id,
                            at: event.created_at.as_secs(),
                            kind: if reply { ui::NotifKind::Reply } else { ui::NotifKind::Mention },
                            from: event.pubkey,
                            group: Some(key.clone()),
                            text: groups::chat_text(&event),
                            target: groups::reply_target(&event), mailbox: None,
                        });
                    }
                    let wanted = match level {
                        store::NotifyLevel::All => self.saved.contains(&key),
                        store::NotifyLevel::Mentions => mention || reply,
                        store::NotifyLevel::Muted => false,
                    };
                    if event.created_at.as_secs() >= self.started_at && !open_here && wanted {
                        let group = self.metas.get(&key).map(|m| m.name.clone()).unwrap_or_else(|| key.id.clone());
                        let title = format!("{} · #{group}", self.name(&event.pubkey));
                        self.queue_notification(title, &groups::chat_text(&event));
                    }
                }
                let chat = self.chats.entry(key).or_default();
                let at = chat.partition_point(|e| e.created_at <= event.created_at);
                chat.insert(at, event);
            }
            groups::REACTION => {
                let Some(target) = groups::reaction_target(&event) else { return };
                if !self.seen.insert(event.id) {
                    return;
                }
                let glyph = if event.content.is_empty() || event.content == "+" { "💜".to_string() } else { event.content.trim().to_string() };
                // A custom emoji reaction: ":code:" plus its emoji tag.
                let custom = glyph
                    .strip_prefix(':')
                    .and_then(|g| g.strip_suffix(':'))
                    .and_then(|code| media::emoji_tags(&event).into_iter().find(|(c, _)| *c == code).map(|(_, u)| u.to_string()));
                if let Some(url) = custom {
                    self.want_image(Fit::Emoji, &url);
                    self.reaction_emoji.entry(glyph.clone()).or_insert(url);
                }
                if let Some(h) = groups::group_of(&event) {
                    let key = GroupRef::new(relay, h);
                    self.remember_emoji(key.clone(), &event);
                    // A reaction to my message: a notification.
                    if let Some(me) = self.me()
                        && event.pubkey != me
                        && self.chats.get(&key).is_some_and(|c| c.iter().any(|e| e.id == target && e.pubkey == me))
                    {
                        self.push_notif(ui::Notif {
                            id: event.id,
                            at: event.created_at.as_secs(),
                            kind: ui::NotifKind::Reaction(glyph.clone()),
                            from: event.pubkey,
                            group: Some(key),
                            text: String::new(),
                            target: Some(target), mailbox: None,
                        });
                    }
                }
                self.reactions.entry(target).or_default().entry(glyph).or_default().insert(event.pubkey);
            }
            _ => {}
        }
    }

    /* -------------------------------------------------------------- */
    /* View                                                            */
    /* -------------------------------------------------------------- */

    /// The view; with FUJIN_PROFILE set, the average build time goes to stderr.
    /// The daemon's view: there is only the main window.
    fn view_window(&self, _: iced::window::Id) -> Element<'_, Message> {
        self.view()
    }

    fn view(&self) -> Element<'_, Message> {
        static PROFILE: OnceLock<bool> = OnceLock::new();
        if !*PROFILE.get_or_init(|| std::env::var("FUJIN_PROFILE").is_ok()) {
            let t = std::time::Instant::now();
            let out = self.view_inner();
            resources::note_view(t.elapsed());
            return out;
        }
        static STATS: std::sync::Mutex<(u32, u128)> = std::sync::Mutex::new((0, 0));
        let t = std::time::Instant::now();
        let out = self.view_inner();
        let mut st = STATS.lock().unwrap();
        st.0 += 1;
        st.1 += t.elapsed().as_micros();
        if st.0 == 50 {
            eprintln!("PROFILE view avg {} us", st.1 / 50);
            *st = (0, 0);
        }
        out
    }

    fn view_inner(&self) -> Element<'_, Message> {
        // The pointer position is kept for right-click menus.
        // The floating video window sits over every page, settings and
        // dialogs included (but not over the snipping tool). Always a stack.
        // The layer measures the real room first, so the video reaches every
        // corner however the window got its size.
        let float: Element<'_, Message> = iced::widget::responsive(move |size| {
            if size.width > 1.0 && size.height > 1.0 {
                self.screen.set(size);
            }
            match self.floating_video().filter(|_| !matches!(self.overlay, Some(Overlay::Snip))) {
                Some(f) => f,
                None => space().width(0).height(0).into(),
            }
        })
        .into();
        let page = cursor::track(iced::widget::stack![row![container(self.view_page()).width(Length::Fill).height(Length::Fill), self.view_resources()], float]);
        let label = match (&self.toast, self.zoom_toast) {
            (_, Some(_)) => Some(format!("{} %", (self.zoom() * 100.0).round())),
            (Some((t, _)), None) => Some(t.clone()),
            (None, None) => None,
        };
        // Always a stack, toast or not: a different root would throw away the
        // state of everything below (scroll positions, focus).
        let toast: Element<'_, Message> = match label {
            Some(label) => container(anim::appear(container(icons::labelled_bold(label, 14.0)).padding([8, 16]).style(style::dialog), self.anim_toast, anim::Kind::Drop))
                .center_x(Length::Fill)
                .padding(iced::Padding { top: 18.0, ..iced::Padding::ZERO })
                .into(),
            None => space().width(0).height(0).into(),
        };
        red::light(iced::widget::stack![page, toast])
    }

    fn view_page(&self) -> Element<'_, Message> {
        if self.session.is_none() {
            return self.view_login();
        }
        // The video fills the whole window: no columns, no rail.
        if self.media.fullscreen && self.media.now.is_some() {
            return self.view_fullscreen_video();
        }
        // Their screen too, but a call coming in still shows over it.
        if self.call.screen.full && self.section == Section::Screen && self.overlay.is_none() {
            return self.view_screen();
        }
        let base = match self.section {
            Section::Home => row![self.view_rail(), self.view_home_side(), self.view_home()],
            Section::Groups if self.group.is_none() => row![self.view_rail(), self.view_home_side(), self.view_home()],
            Section::Groups => {
                let main = match self.ui.page {
                    ui::GroupPage::Chat => self.view_chat(),
                    ui::GroupPage::Threads => self.view_group_threads(),
                    ui::GroupPage::Members => self.view_members_page(),
                };
                let mut r = row![self.view_rail(), self.view_group_side(), main];
                // Narrow windows: the chat gets the room, members go.
                if self.layout_width() >= 1100.0 && self.ui.page == ui::GroupPage::Chat && !self.ui.hide_members {
                    r = r.push(self.view_members());
                }
                r
            }
            Section::Direct => row![self.view_rail(), self.view_dm_list(), self.view_dm_chat()],
            Section::Notifications => row![self.view_rail(), self.view_notif_side(), self.view_notifications()],
            Section::Live => row![self.view_rail(), self.view_home_side(), self.view_live()],
            Section::Music => row![self.view_rail(), self.view_home_side(), self.view_music()],
            Section::Profile | Section::Search => {
                // A thread opened from a profile opens beside it (as in the feed).
                let narrow = self.layout_width() < 1150.0;
                let mut r = row![self.view_rail()];
                r = r.push(if narrow && self.thread_root.is_some() { space().width(0).into() } else { self.view_home_side() });
                r = r.push(if self.section == Section::Search { self.view_search() } else { self.view_profile() });
                if self.thread_root.is_some() {
                    r = r.push(media_ui::splitter(self.media.thread_resizing, Message::Media(media_ui::MediaMsg::ThreadResizeStart))).push(self.view_thread());
                }
                r
            }
            Section::Reader => row![self.view_rail(), self.view_home_side(), self.view_reading()],
            Section::Console => row![self.view_rail(), self.view_console()],
            Section::Screen => row![self.view_rail(), self.view_dm_list(), self.view_screen()],
            Section::Feed => {
                let narrow = self.layout_width() < 1150.0;
                let mut r = row![self.view_rail()];
                // The side column gives way to the thread on narrow windows; an
                // empty slot keeps the feed where it was in the widget tree
                // (else iced forgets its scroll position).
                r = r.push(if narrow && self.thread_root.is_some() { space().width(0).into() } else { self.view_home_side() });
                r = r.push(self.view_feed());
                if self.thread_root.is_some() {
                    // Drag the bar to make the thread wider or narrower.
                    r = r.push(media_ui::splitter(self.media.thread_resizing, Message::Media(media_ui::MediaMsg::ThreadResizeStart))).push(self.view_thread());
                }
                r
            }
        };
        let base: Element<'_, Message> = anim::appear(base, self.anim_page, anim::Kind::Rise);
        let page: Element<'_, Message> = match &self.overlay {
            None => base,
            Some(overlay) => {
                let card = match overlay {
                    Overlay::User(pubkey) => self.view_user_card(pubkey),
                    Overlay::EditProfile(form) => self.view_profile_editor(form),
                    Overlay::Picture(url) => self.view_picture(url),
                    Overlay::Settings(tab) => {
                        // Settings take the whole window, as in Nostrord and Discord.
                        let page: Element<'_, Message> = anim::appear(self.view_settings(*tab), self.anim_overlay, anim::Kind::Rise);
                        return self.with_popup(page);
                    }
                    Overlay::Group(form) => self.view_group_form(form),
                    Overlay::Reader { id, select } => self.view_reader(*id, *select),
                    Overlay::GroupInfo(g) => self.view_group_info(g),
                    Overlay::AddGroup => self.view_add_group(),
                    Overlay::JoinGroup => self.view_join_group(),
                    Overlay::Switcher => self.view_switcher(),
                    Overlay::Shortcuts => self.view_shortcuts(),
                    Overlay::IncomingCall => self.view_incoming(),
                    Overlay::ShareScreen => self.view_share_dialog(),
                    Overlay::Snip => return anim::appear(self.view_snip(), self.anim_overlay, anim::Kind::Pop),
                    Overlay::Zap(form) => self.view_zap(form),
                };
                // Dimmed backdrop; a click on it closes the card.
                let backdrop = mouse_area(container(space()).width(Length::Fill).height(Length::Fill).style(style::backdrop)).on_press(Message::CloseOverlay);
                iced::widget::stack![base, backdrop, container(anim::appear(iced::widget::opaque(card), self.anim_overlay, anim::Kind::Pop)).center(Length::Fill)].into()
            }
        };
        self.with_popup(page)
    }

    /// The page with the right-click menu or the floating emoji list over it.
    fn with_popup<'a>(&'a self, page: Element<'a, Message>) -> Element<'a, Message> {
        // Floating: the right-click menu, or the emoji list for a reaction.
        let popup: Option<(Element<'_, Message>, iced::Point, f32, f32, Message)> = if let Some((menu, at)) = &self.menu {
            let (card, h) = self.view_menu(menu);
            let w = if matches!(menu, Menu::Reading) { READING_MENU_WIDTH } else { MENU_WIDTH };
            Some((card, *at, w, h, Message::CloseMenu))
        } else if let Some(p @ Picker::Like(_)) = &self.picker {
            Some((container(self.view_picker(p)).width(360).style(style::dialog).into(), self.picker_at, 360.0, 300.0, Message::ClosePicker))
        } else {
            None
        };
        let Some((card, at, w, h, close)) = popup else { return page };
        // Kept inside the window: flipped left / up near the edges.
        let (max_x, max_y) = (self.layout_width(), self.layout_height());
        let x = if at.x + w > max_x - 4.0 { (at.x - w).max(4.0) } else { at.x };
        let y = if matches!(self.menu, Some((Menu::Attach(_) | Menu::Reading, _))) {
            // 📎 sits low in a composer: the menu opens right above the button.
            if at.y - h - 10.0 >= 4.0 { at.y - h - 10.0 } else { (at.y + 14.0).min((max_y - h - 4.0).max(4.0)) }
        } else if at.y + h > max_y - 4.0 {
            (max_y - h - 4.0).max(4.0)
        } else {
            at.y
        };
        let catcher = mouse_area(container(space()).width(Length::Fill).height(Length::Fill)).on_press(close.clone()).on_right_press(close);
        // The account menu sits right on top of my name in the sidebar (as in
        // Nostrord): anchored to the bottom, whatever its height.
        if matches!(self.menu, Some((Menu::Accounts | Menu::Audio, _))) {
            let anchored = container(anim::appear(iced::widget::opaque(card), self.anim_menu, anim::Kind::Pop))
                .width(Length::Fill)
                .height(Length::Fill)
                .align_bottom(Length::Fill)
                .padding(iced::Padding { left: FOOT_MENU_X, bottom: 58.0, ..iced::Padding::ZERO });
            return iced::widget::stack![page, catcher, anchored].into();
        }
        iced::widget::stack![page, catcher, iced::widget::pin(anim::appear(iced::widget::opaque(card), self.anim_menu, anim::Kind::Pop)).x(x).y(y)].into()
    }

    /// The right-click menu and its estimated height (for keeping it on screen).
    fn view_menu<'a>(&'a self, menu: &'a Menu) -> (Element<'a, Message>, f32) {
        let mut items: Vec<Element<'a, Message>> = Vec::new();
        let mut extra = 0.0;
        let entry = |label: String, msg: Option<Message>| -> Element<'a, Message> {
            button(icons::labelled(label, 13.0))
                .width(Length::Fill)
                .padding([6, 12])
                .style(style::row(false))
                .on_press_maybe(msg.map(|m| Message::MenuPick(Box::new(m))))
                .into()
        };
        let heading = |label: String| -> Element<'a, Message> { container(clip1(text(label).size(11).font(style::MANROPE_BOLD).color(style::muted()).wrapping(text::Wrapping::None))).padding([4, 12]).into() };
        let line = || -> Element<'a, Message> { container(iced::widget::rule::horizontal(1)).padding([3, 6]).into() };
        let user_items = |items: &mut Vec<Element<'a, Message>>, pubkey: PublicKey| {
            let me = self.me() == Some(pubkey);
            items.push(entry(format!("👤 {}", tr("Show profile", "Profil zeigen")), Some(Message::Media(media_ui::MediaMsg::ShowProfile(pubkey)))));
            if !me && self.can_sign() {
                items.push(entry(format!("✉ {}", tr("Send a message", "Nachricht schicken")), Some(Message::OpenDm(pubkey))));
                if self.group.is_some() && self.section == Section::Groups {
                    items.push(entry(format!("@ {}", tr("Mention", "Erwähnen")), Some(Message::MentionUser(pubkey))));
                }
                let following = self.follows(&pubkey);
                items.push(entry(
                    format!("{} {}", if following { "➖" } else { "➕" }, if following { tr("Unfollow", "Entfolgen") } else { tr("Follow", "Folgen") }),
                    self.contacts.is_some().then_some(Message::ToggleFollow(pubkey)),
                ));
                let muted = self.muted.contains(&pubkey);
                items.push(entry(
                    format!("🔇 {}", if muted { tr("Unmute", "Stumm aus") } else { tr("Mute", "Stummschalten") }),
                    self.account_loaded.then_some(Message::ToggleMute(pubkey)),
                ));
            }
            let npub = pubkey.to_bech32().unwrap_or_default();
            items.push(entry(format!("📋 {}", tr("Copy npub", "npub kopieren")), Some(Message::CopyText(npub.clone()))));
            items.push(entry(format!("🌐 {}", tr("Open in browser", "Im Browser öffnen")), Some(Message::OpenLink(format!("https://njump.me/{npub}")))));
        };
        match menu {
            Menu::Audio => return (self.view_audio_menu(), 0.0),
            Menu::Reading => return (self.view_reading_menu(), READING_MENU_HEIGHT),
            Menu::User(pubkey) => {
                items.push(heading(self.name(pubkey)));
                user_items(&mut items, *pubkey);
            }
            Menu::Note(note) => {
                let id = note.id;
                let article = note.kind == Kind::LongFormTextNote;
                if !article {
                    items.push(entry(format!("💬 {}", tr("Open thread", "Faden öffnen")), Some(Message::OpenThread(id))));
                }
                items.push(entry(format!("⤢ {}", if article { tr("Read article", "Artikel lesen") } else { tr("Show big", "Groß anzeigen") }), Some(if article { Message::Media(media_ui::MediaMsg::Read(id)) } else { Message::OpenReader(id, false) })));
                items.push(entry(format!("📋 {}", tr("Copy text", "Text kopieren")), Some(Message::CopyNote(id))));
                items.push(entry(format!("🌐 {}", tr("Translate", "Übersetzen")), Some(Message::Translate(id, self.plain_text(&note.content)))));
                items.push(entry(format!("✂ {}", tr("Select text…", "Text markieren …")), Some(Message::OpenReader(id, true))));
                if self.can_sign() {
                    match self.my_reactions.get(&id) {
                        Some(_) => items.push(entry(format!("↩ {}", tr("Take my reaction back", "Meine Reaktion zurücknehmen")), Some(Message::Unlike(id)))),
                        None => items.push(entry(format!("💜 {}", tr("React…", "Reagieren …")), Some(Message::Like(note.clone())))),
                    }
                    if !article && !self.reposted.contains(&id) {
                        items.push(entry(format!("🔁 {}", tr("Repost", "Teilen")), Some(Message::Repost(note.clone()))));
                    }
                    let saved = self.ui.bookmark_ids.contains(&id);
                    items.push(entry(format!("🔖 {}", if saved { tr("Remove from saved", "Aus Gespeichert entfernen") } else { tr("Save", "Speichern") }), Some(Message::Ui(ui::UiMsg::ToggleBookmark(id)))));
                }
                let nevent = Nip19Event::new(id).author(note.pubkey).kind(note.kind).to_bech32().unwrap_or_default();
                items.push(entry(format!("🔗 {}", tr("Copy note link (nostr:)", "Notiz-Link kopieren (nostr:)")), Some(Message::CopyText(format!("nostr:{nevent}")))));
                items.push(entry(format!("🌐 {}", tr("Open in browser", "Im Browser öffnen")), Some(Message::OpenLink(format!("https://njump.me/{nevent}")))));
                items.push(line());
                items.push(heading(self.name(&note.pubkey)));
                user_items(&mut items, note.pubkey);
            }
            Menu::Chat(event) => {
                if self.can_sign() {
                    items.push(entry(format!("↪ {}", tr("Reply", "Antworten")), Some(Message::Reply(event.clone()))));
                    items.push(entry(format!("😊 {}", tr("React…", "Reagieren …")), Some(Message::OpenPicker(Picker::React(event.clone())))));
                }
                items.push(entry(format!("📋 {}", tr("Copy text", "Text kopieren")), Some(Message::CopyText(self.plain_text(&groups::chat_text(event))))));
                items.push(entry(format!("🌐 {}", tr("Translate", "Übersetzen")), Some(Message::Translate(event.id, self.plain_text(&groups::chat_text(event))))));
                if let Some(g) = &self.group {
                    let nevent = Nip19Event::new(event.id).author(event.pubkey).kind(event.kind).relays([RelayUrl::parse(&g.relay).ok()].into_iter().flatten()).to_bech32().unwrap_or_default();
                    items.push(entry(format!("🔗 {}", tr("Copy message link", "Nachrichtenlink kopieren")), Some(Message::CopyText(format!("nostr:{nevent}")))));
                }
                if self.can_sign() {
                    let saved = self.ui.bookmark_ids.contains(&event.id);
                    items.push(entry(format!("🔖 {}", if saved { tr("Remove from saved", "Aus Gespeichert entfernen") } else { tr("Save message", "Nachricht speichern") }), Some(Message::Ui(ui::UiMsg::ToggleBookmark(event.id)))));
                }
                let admin = self.group.as_ref().is_some_and(|g| self.is_admin(g));
                if self.can_sign() && (admin || Some(event.pubkey) == self.me()) {
                    items.push(entry(format!("🗑 {}", tr("Delete…", "Löschen …")), Some(Message::DeleteMessage(event.clone()))));
                }
                items.push(line());
                items.push(heading(self.name(&event.pubkey)));
                user_items(&mut items, event.pubkey);
            }
            Menu::Group(g) => {
                let name = self.metas.get(g).map(|m| m.name.clone()).unwrap_or_else(|| g.id.clone());
                items.push(heading(name));
                items.push(entry(format!("💬 {}", tr("Open", "Öffnen")), Some(Message::OpenGroup(g.clone()))));
                items.push(entry(format!("ⓘ {}", tr("Group info", "Gruppeninfo")), Some(Message::Ui(ui::UiMsg::GroupInfo(g.clone())))));
                if self.read.contains_key(g) {
                    items.push(entry(format!("✓ {}", tr("Mark as read", "Als gelesen markieren")), Some(Message::Ui(ui::UiMsg::MarkGroupRead(g.clone())))));
                }
                let muted = self.notify_level(g) == store::NotifyLevel::Muted;
                items.push(entry(
                    format!("{} {}", if muted { "🔔" } else { "🔕" }, if muted { tr("Unmute group", "Gruppe laut") } else { tr("Mute group", "Gruppe stumm") }),
                    Some(Message::Ui(ui::UiMsg::SetNotify(g.clone(), if muted { store::NotifyLevel::Mentions } else { store::NotifyLevel::Muted }))),
                ));
                if calls::AVAILABLE {
                    items.push(entry(format!("🔊 {}", tr("Join voice room", "Sprachraum betreten")), Some(Message::Call(call_ui::CallMsg::JoinRoom(g.clone())))));
                }
                items.push(entry(format!("🔗 {}", tr("Copy group link", "Gruppen-Link kopieren")), Some(Message::CopyText(g.code()))));
                if self.can_sign() && self.saved.contains(g) {
                    items.push(line());
                    items.push(entry(format!("⎋ {}", tr("Leave group", "Gruppe verlassen")), Some(Message::Ui(ui::UiMsg::LeaveGroup(g.clone())))));
                }
            }
            Menu::Attach(thread) => {
                // The snip line wraps to two lines.
                extra += 20.0;
                items.push(heading(tr("ATTACH", "ANHÄNGEN").to_string()));
                let file = if *thread { Message::ThreadAttach } else { Message::AttachFile };
                items.push(entry(format!("🖼 {}", tr("Picture, GIF or file…", "Bild, GIF oder Datei …")), (!self.attaching).then_some(file)));
                items.push(entry(format!("✂ {}", tr("Snip a part of the window (Ctrl+Shift+S)", "Fensterausschnitt (Strg+Umschalt+S)")), (!self.attaching).then_some(Message::Snip(snip::SnipMsg::Start))));
                let picker = if *thread { Picker::Thread } else { Picker::Composer };
                items.push(entry(format!("😊 {}", tr("Emoji and GIFs", "Emoji und GIFs")), Some(Message::OpenPicker(picker))));
            }
            Menu::Accounts => {
                if self.can_sign() {
                    items.push(heading(tr("STATUS", "STATUS").to_string()));
                    let current = self.settings.presence.as_deref();
                    for p in ["online", "away", "dnd", "offline"] {
                        let mark = if current == Some(p) { "  ✓" } else { "" };
                        items.push(entry(format!("{} {}{mark}", media_ui::presence_dot(Some(p)), media_ui::presence_label(Some(p))), Some(Message::Media(media_ui::MediaMsg::SetPresence(p.into())))));
                    }
                    items.push(
                        container(
                            row![
                                text_input(tr("Status text, e.g. 🎧 listening", "Statustext, z. B. 🎧 höre Musik"), &self.media.status_input)
                                    .on_input(|s| Message::Media(media_ui::MediaMsg::StatusInput(s)))
                                    .on_submit(Message::Media(media_ui::MediaMsg::SaveStatus))
                                    .size(13)
                                    .padding(6)
                                    .style(style::input),
                                button(icons::line(Line::Check, 15.0)).padding([5, 9]).style(style::ghost_box).on_press(Message::Media(media_ui::MediaMsg::SaveStatus)),
                            ]
                            .spacing(4)
                            .align_y(Alignment::Center),
                        )
                        .padding([4, 8])
                        .into(),
                    );
                    extra += 14.0;
                    items.push(line());
                }
                items.push(heading(tr("ACCOUNTS", "KONTEN").to_string()));
                let me = self.me().map(|p| p.to_hex());
                for a in &self.accounts.list {
                    let Some(key) = a.pubkey.clone() else { continue };
                    let active = me.as_deref() == Some(key.as_str());
                    let row = self.account_button(a, key.clone(), active);
                    // Picking closes the menu; the active one does nothing.
                    items.push(mouse_area(row).on_release(Message::CloseMenu).into());
                    extra += 16.0;
                }
                items.push(line());
                if let Some(me) = self.me() {
                    items.push(entry(format!("👤 {}", tr("View profile", "Profil ansehen")), Some(Message::Media(media_ui::MediaMsg::ShowProfile(me)))));
                }
                items.push(entry(format!("➕ {}", tr("Add account", "Konto hinzufügen")), Some(Message::AddAccount)));
                items.push(entry(format!("🔑 {}", tr("Manage accounts", "Konten verwalten")), Some(Message::OpenSettingsTab(SettingsTab::Account))));
                items.push(entry(format!("⚙ {}", tr("Settings", "Einstellungen")), Some(Message::OpenSettings)));
            }
        }
        let h = items.len() as f32 * 30.0 + 16.0 + extra;
        (container(Column::with_children(items).spacing(1).width(Length::Fixed(MENU_WIDTH))).padding(6).style(style::dialog).into(), h)
    }

    /// A note or article big: pictures large, text selectable.
    fn view_reader(&self, id: EventId, select: bool) -> Element<'_, Message> {
        let Some(note) = self.notes.get(&id) else { return text(tr("Loading…", "Lädt …")).into() };
        let article = note.kind == Kind::LongFormTextNote;
        let author = note.pubkey;
        let mut col = Column::new().spacing(12).width(Length::Fill);
        let head = row![
            mouse_area(self.avatar(&author, 40)).on_press(Message::OpenUser(author)).on_right_press(Message::Context(Menu::User(author))).interaction(iced::mouse::Interaction::Pointer),
            column![
                mouse_area(text(self.name(&author)).font(style::MANROPE_BOLD).color(style::person_color(&author.to_bytes())))
                    .on_press(Message::OpenUser(author))
                    .on_right_press(Message::Context(Menu::User(author))),
                text(time_label(note.created_at)).size(12).color(style::muted()),
            ]
            .width(Length::Fill),
            button(icons::line(Line::Close, 16.0)).style(style::ghost).on_press(Message::CloseOverlay),
        ]
        .spacing(12)
        .align_y(Alignment::Center);
        col = col.push(head);
        if article {
            if let Some(handle) = feed::article_image(note).and_then(|u| self.picture(Fit::Inline, &u).cloned()) {
                col = col.push(container(image(handle).content_fit(iced::ContentFit::Cover).border_radius(10.0)).max_height(280).width(Length::Fill));
            }
            if let Some(title) = feed::article_title(note) {
                col = col.push(text(title).font(style::MANROPE_BOLD).size(28));
            }
        }
        if select {
            col = col.push(
                text_editor(&self.reader_text)
                    .on_action(Message::ReaderAction)
                    .size(16)
                    .padding(12)
                    .height(Length::Shrink)
                    .style(style::editor),
            );
            col = col.push(settings_hint(tr("Mark text with the mouse, copy with Ctrl+C.", "Text mit der Maus markieren, kopieren mit Strg+C.")));
        } else if let Some(md) = self.reader_md.as_ref().filter(|_| article) {
            let mut settings = iced::widget::markdown::Settings::with_text_size(style::read_px(16.0), self.theme());
            settings.style.font = style::read_font();
            col = col.push(iced::widget::markdown::view(md.items(), settings).map(Message::OpenLink));
        } else {
            let (rest, pictures) = media::split_pictures(&note.content);
            let emoji = media::emoji_tags(note);
            if !rest.is_empty() {
                col = col.push(self.rich_body(&rest, &emoji));
            }
            for url in pictures {
                let shown: Element<'_, Message> = match self.picture(Fit::Full, &url).or_else(|| self.picture(Fit::Inline, &url)) {
                    Some(handle) => container(image(handle.clone()).content_fit(iced::ContentFit::ScaleDown).border_radius(8.0)).max_height(560).into(),
                    None => text(url.clone()).size(13).color(style::muted()).into(),
                };
                col = col.push(mouse_area(shown).on_press(Message::ViewPicture(url.clone())).on_right_press(Message::SavePicture(url)).interaction(iced::mouse::Interaction::Pointer));
            }
            for url in feed::event_videos(note) {
                col = col.push(self.video_card(note, url));
            }
        }
        let mut actions = row![
            button(icons::labelled(format!("📋 {}", tr("Copy text", "Text kopieren")), 13.0)).padding([6, 12]).style(style::ghost).on_press(Message::CopyNote(id)),
            button(icons::labelled(if select { format!("👁 {}", tr("Normal view", "Normale Ansicht")) } else { format!("✂ {}", tr("Select text", "Text markieren")) }, 13.0))
                .padding([6, 12])
                .style(style::row(select))
                .on_press(Message::OpenReader(id, !select)),
        ]
        .spacing(6);
        if !article {
            actions = actions.push(
                button(icons::labelled(format!("💬 {}", tr("Thread", "Faden")), 13.0)).padding([6, 12]).style(style::ghost).on_press(Message::MenuPick(Box::new(Message::OpenThreadFromReader(id)))),
            );
        }
        if self.can_sign() {
            actions = actions.push(match self.my_reactions.get(&id) {
                Some((_, glyph)) => button(row![self.reaction_face(note, glyph, 14.0), icons::labelled(tr("✓ take back", "✓ zurücknehmen"), 13.0)].spacing(4).align_y(Alignment::Center))
                    .padding([6, 12])
                    .style(style::row(true))
                    .on_press(Message::Unlike(id)),
                None => button(icons::labelled(format!("💜 {}", tr("React…", "Reagieren …")), 13.0)).padding([6, 12]).style(style::ghost).on_press(Message::Like(Box::new(note.clone()))),
            });
        }
        col = col.push(actions);
        let width = (self.layout_width() - 120.0).clamp(360.0, 860.0);
        let height = (self.layout_height() - 80.0).max(300.0);
        container(kinetic::kinetic(vscroll(col.padding(iced::Padding { right: 14.0, ..iced::Padding::ZERO })).height(Length::Shrink)))
            .padding(22)
            .width(Length::Fixed(width))
            .max_height(height)
            .style(style::card)
            .into()
    }

    fn view_login(&self) -> Element<'_, Message> {
        let mark = svg(style::mark()).width(96).height(96);
        if let Some((login, qr)) = &self.pairing {
            return self.view_pairing(login, qr);
        }
        let input = text_input(tr("nsec…, bunker://… or npub… (read-only)", "nsec…, bunker://… oder npub… (nur lesen)"), &self.login_input)
            .on_input(Message::LoginInput)
            .on_submit(Message::Login)
            .secure(self.login_input.starts_with("nsec") && !self.new_key)
            .padding(12)
            .style(style::input);
        let mut col = column![
            mark,
            text("Fujin Air").size(32).font(style::MANROPE_BOLD),
            text(tr("Groups and channels on Nostr.", "Gruppen und Kanäle auf Nostr.")).color(style::muted()),
            space().height(16),
            input,
        ]
        .spacing(10)
        .align_x(Alignment::Center)
        .max_width(420);
        if let Some(err) = &self.login_error {
            col = col.push(text(err).color(style::danger()));
        }
        if self.new_key {
            col = col.push(
                container(
                    column![
                        text(tr("This is your new key. Save it somewhere safe before you go on: without it the account is lost.",
                                "Das ist dein neuer Schlüssel. Speichere ihn sicher, bevor du weitermachst: ohne ihn ist das Konto verloren."))
                            .color(style::lilac()),
                        button(text(tr("Copy key", "Schlüssel kopieren"))).style(style::ghost).on_press(Message::CopyNewKey),
                    ]
                    .spacing(8),
                )
                .padding(14)
                .style(style::card),
            );
        }
        col = col.push(
            row![
                button(text(tr("Log in", "Anmelden")).font(style::MANROPE_BOLD))
                    .padding([10, 22])
                    .style(style::pill)
                    .on_press_maybe((!self.login_input.trim().is_empty()).then_some(Message::Login)),
                button(text(tr("Create a new key", "Neuen Schlüssel erstellen"))).padding([10, 18]).style(style::ghost).on_press(Message::CreateKey),
            ]
            .spacing(10),
        );
        col = col.push(space().height(6)).push(
            button(text(tr("📱 Log in with a signer app (Kinko, Amber …)", "📱 Mit Signer-App anmelden (Kinko, Amber …)")))
                .padding([10, 18])
                .style(style::ghost)
                .on_press_maybe((!self.connecting).then_some(Message::StartPairing)),
        );
        if self.connecting {
            col = col.push(text(tr("Waiting for the signer app …", "Warte auf die Signer-App …")).color(style::lilac()));
        } else if self.saved_remote.is_some() {
            col = col.push(button(text(tr("Connect to the signer app again", "Erneut mit der Signer-App verbinden"))).padding([8, 16]).style(style::pill).on_press(Message::ReconnectSigner));
        }
        if self.mail.adding_for.is_some() {
            col = col.push(space().height(6)).push(
                text(tr("This account is only for private messages, next to your main account.", "Dieses Konto ist nur für private Nachrichten, zusätzlich zu deinem Hauptkonto.")).size(13).color(style::lilac()),
            );
        }
        if self.adding_account {
            col = col.push(space().height(6)).push(
                button(text(tr("← Back to my account", "← Zurück zu meinem Konto"))).padding([8, 16]).style(style::ghost).on_press(Message::CancelAddAccount),
            );
        } else if !self.accounts.list.is_empty() && !self.connecting {
            // Saved accounts (e.g. the signer did not answer): pick another one.
            col = col.push(space().height(10)).push(text(tr("Saved accounts", "Gespeicherte Konten")).size(12).color(style::muted()));
            for a in &self.accounts.list {
                let Some(key) = a.pubkey.clone() else { continue };
                col = col.push(self.account_button(a, key, false));
            }
        }
        container(col).center(Length::Fill).style(style::main_bg).into()
    }

    /// One saved account as a button: picture, name, kind of login.
    fn account_button<'a>(&'a self, a: &'a store::SavedAccount, key: String, active: bool) -> Element<'a, Message> {
        let pubkey = PublicKey::from_hex(&key).ok();
        let name = a.name.clone().filter(|n| !n.trim().is_empty()).or_else(|| pubkey.map(|p| short_npub(&p))).unwrap_or_default();
        let picture: Element<'a, Message> = match a.picture.as_deref().and_then(|u| self.picture(Fit::Square, u)) {
            Some(handle) => rounded(handle, 28.0, 14.0),
            None => letter_avatar(pubkey.map(|p| p.to_bytes()).as_ref().map(|b| &b[..]).unwrap_or(&[0; 32]), &name, 28),
        };
        let kind = if a.bunker.is_some() {
            tr("signer app", "Signer-App")
        } else if a.nsec.is_some() {
            tr("key on this computer", "Schlüssel auf diesem Computer")
        } else {
            tr("read-only", "nur lesen")
        };
        let label = column![clip1(text(name).font(style::MANROPE_BOLD).size(14).wrapping(text::Wrapping::None)), text(kind).size(11).color(style::muted())];
        let mut r = row![picture, label.width(Length::Fill)].spacing(10).align_y(Alignment::Center);
        if active {
            r = r.push(text("✓").color(style::lilac()));
        }
        button(r).width(Length::Fill).padding([6, 10]).style(style::row(active)).on_press_maybe((!active).then_some(Message::SwitchAccount(key))).into()
    }

    /// The nostrconnect:// link as QR code, for the phone's signer app to scan.
    fn view_pairing<'a>(&'a self, login: &'a net::RemoteLogin, qr: &'a iced::widget::qr_code::Data) -> Element<'a, Message> {
        let col = column![
            text(tr("Log in with a signer app", "Mit Signer-App anmelden")).size(24).font(style::MANROPE_BOLD),
            text(tr("Scan this code with Kinko (or Amber, nsec.app …) and approve. Your key stays on the phone.",
                    "Scanne den Code mit Kinko (oder Amber, nsec.app …) und bestätige. Dein Schlüssel bleibt auf dem Handy."))
                .color(style::muted())
                .align_x(iced::alignment::Horizontal::Center),
            container(iced::widget::qr_code(qr).cell_size(5).style(|_: &Theme| iced::widget::qr_code::Style {
                // Black on white whatever the theme: scanners often fail on light-on-dark codes.
                cell: iced::Color::BLACK,
                background: iced::Color::WHITE,
            })).padding(14).style(|_: &Theme| container::Style {
                background: Some(iced::Color::WHITE.into()),
                border: iced::Border { radius: 12.0.into(), ..Default::default() },
                ..Default::default()
            }),
            row![
                button(text(tr("Copy link", "Link kopieren"))).padding([8, 14]).style(style::ghost).on_press(Message::CopyText(login.uri.clone())),
                button(text(tr("Cancel", "Abbrechen"))).padding([8, 14]).style(style::ghost).on_press(Message::CancelPairing),
            ]
            .spacing(10),
            text(tr("Waiting for the signer app …", "Warte auf die Signer-App …")).color(style::lilac()),
        ]
        .spacing(14)
        .align_x(Alignment::Center)
        .max_width(460);
        container(col).center(Length::Fill).style(style::main_bg).into()
    }

    /// Bottom left: me. A click opens the settings window.
    /// My name: from the profile, else the one saved with the account.
    fn my_name(&self, me: &PublicKey) -> String {
        if !self.profiles.contains_key(me)
            && let Some(name) = self.accounts.get(&me.to_hex()).and_then(|a| a.name.clone()).filter(|n| !n.trim().is_empty())
        {
            return name;
        }
        self.name(me)
    }

    /// Me at the bottom left: a click opens the account menu (switch,
    /// add, profile); ⚙ opens the settings.
    fn view_footer(&self) -> Element<'_, Message> {
        let me = self.me();
        let open = matches!(self.menu, Some((Menu::Accounts, _)));
        let main = button(
            row![
                match me {
                    Some(p) => self.avatar_with_presence(&p, 32, self.settings.presence.as_deref().or(Some("online")).filter(|_| self.can_sign())),
                    None => letter_avatar(&[0; 32], "?", 32),
                },
                column![
                    clip1(text(me.map(|p| self.my_name(&p)).unwrap_or_default()).font(style::MANROPE_BOLD).size(14).wrapping(text::Wrapping::None)),
                    {
                        let presence = self.settings.presence.as_deref();
                        let label = if !self.can_sign() {
                            tr("read-only", "nur lesen").to_string()
                        } else if !self.settings.status_text.is_empty() {
                            format!("{} {}", media_ui::presence_dot(presence.or(Some("online"))), self.settings.status_text)
                        } else {
                            format!("{} {}", media_ui::presence_dot(presence.or(Some("online"))), media_ui::presence_label(presence.or(Some("online"))))
                        };
                        clip1(text(label).size(12).color(media_ui::presence_color(presence.or(Some("online"))).unwrap_or(style::muted())).wrapping(text::Wrapping::None))
                    },
                ]
                .width(Length::Fill),
                text(if open { "▾" } else { "▴" }).size(12).color(style::muted()),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .padding([4, 8])
        .style(style::row(open))
        .on_press(if open { Message::CloseMenu } else { Message::OpenAccountMenu });
        let sound_open = matches!(self.menu, Some((Menu::Audio, _)));
        let sound = button(icons::line_in(Line::Sound, 18.0, style::muted()))
            .padding([8, 7])
            .style(style::row(sound_open))
            .on_press(if sound_open { Message::CloseMenu } else { Message::Context(Menu::Audio) });
        let sound: Element<'_, Message> = if sound_open {
            sound.into()
        } else {
            iced::widget::tooltip(
                sound,
                container(text(tr("Microphone and speakers", "Mikrofon und Lautsprecher")).size(12)).padding(6).style(style::card),
                iced::widget::tooltip::Position::Top,
            )
            .into()
        };
        let gear = button(icons::line_in(Line::Settings, 18.0, style::muted()))
            .padding([8, 8])
            .style(style::row(matches!(self.overlay, Some(Overlay::Settings(_)))))
            .on_press(Message::OpenSettings);
        let gear: Element<'_, Message> = if open {
            gear.into()
        } else {
            iced::widget::tooltip(gear, container(text(tr("Settings", "Einstellungen")).size(12)).padding(6).style(style::card), iced::widget::tooltip::Position::Top).into()
        };
        container(row![main, sound, gear].spacing(1).align_y(Alignment::Center)).padding(8).style(style::fill(style::rail())).into()
    }

    fn view_chat(&self) -> Element<'_, Message> {
        let Some(group) = &self.group else {
            return container(
                column![
                    svg(style::mark()).width(120).height(120),
                    text(tr("Pick a group on the left.", "Wähle links eine Gruppe.")).color(style::muted()),
                ]
                .spacing(14)
                .align_x(Alignment::Center),
            )
            .center(Length::Fill)
            .style(style::main_bg)
            .into();
        };
        let meta = self.metas.get(group);
        let name = meta.map(|m| m.name.clone()).unwrap_or_else(|| group.id.clone());
        let header = self.chat_header(group);

        // Messages, with lines between days and for joins and leaves.
        let chat: &[Event] = self.chats.get(group).map(Vec::as_slice).unwrap_or(&[]);
        let mut list = Column::new().spacing(2).padding([12, 18]);
        if self.refused.contains(group) && chat.is_empty() {
            list = list.push(text(tr("This group is private: only members can read it.", "Diese Gruppe ist privat: nur Mitglieder können mitlesen.")).color(style::muted()));
        } else if self.chat_loading && chat.is_empty() {
            list = list.push(mascot::loading(tr("Loading messages…", "Nachrichten werden geladen …")));
        } else if chat.is_empty() {
            list = list.push(text(tr("No messages yet. Say hello!", "Noch keine Nachrichten. Sag hallo!")).color(style::muted()));
        }
        let by_id: HashMap<EventId, &Event> = chat.iter().map(|e| (e.id, e)).collect();
        let hits: HashSet<EventId> = self.search_hits().into_iter().collect();
        let mut prev: Option<&Event> = None;
        let me = self.me();
        let mut divider = self.divider.as_ref().filter(|(g, _)| g == group).map(|(_, t)| *t);
        // System lines only from the time the loaded chat starts.
        let first = chat.first().map(|e| e.created_at.as_secs()).unwrap_or(0);
        let system: Vec<&Event> = self.ui.system.get(group).map(|l| l.iter().filter(|e| e.created_at.as_secs() >= first).collect()).unwrap_or_default();
        let mut sys = system.into_iter().peekable();
        let mut last_day: Option<u64> = None;
        for event in chat.iter().filter(|e| !self.muted.contains(&e.pubkey)) {
            while let Some(s) = sys.peek().filter(|s| s.created_at <= event.created_at).copied() {
                sys.next();
                if last_day.is_none_or(|d| !ui::same_day(d, s.created_at.as_secs())) {
                    list = list.push(day_line(s.created_at.as_secs()));
                    last_day = Some(s.created_at.as_secs());
                }
                list = list.push(self.system_line(s));
                prev = None;
            }
            if last_day.is_none_or(|d| !ui::same_day(d, event.created_at.as_secs())) {
                list = list.push(day_line(event.created_at.as_secs()));
                last_day = Some(event.created_at.as_secs());
                prev = None;
            }
            // "New" line before the first message from someone else since the last visit.
            let new_here = divider.is_some_and(|t| event.created_at.as_secs() > t && Some(event.pubkey) != me);
            if new_here {
                divider = None;
                list = list.push(new_line());
            }
            let grouped = !new_here
                && prev.is_some_and(|p| {
                    p.pubkey == event.pubkey
                        && event.created_at.as_secs().saturating_sub(p.created_at.as_secs()) < 300
                        && groups::reply_target(event).is_none()
                });
            let flash = self.ui.flash.is_some_and(|(id, _)| id == event.id);
            list = list.push(self.message_view(event, grouped, &by_id, flash || hits.contains(&event.id)));
            prev = Some(event);
        }
        for s in sys {
            if last_day.is_none_or(|d| !ui::same_day(d, s.created_at.as_secs())) {
                list = list.push(day_line(s.created_at.as_secs()));
                last_day = Some(s.created_at.as_secs());
            }
            list = list.push(self.system_line(s));
        }
        let messages = kinetic::chat(
            vscroll(list).id("chat_scroll").anchor_bottom().on_scroll(|v| Message::Scrolled(ScrollSpot::Chat, v.absolute_offset().y)).height(Length::Fill).width(Length::Fill),
        );

        // Composer. Every slot above the input is always there (empty when
        // unused): Iced keeps widget state, focus included, by position, so a
        // row appearing above the input would take its focus away.
        // An empty container, so each slot keeps the same widget type.
        let none = || -> Element<'_, Message> { container(Column::new()).into() };
        let notice: Element<'_, Message> = match &self.notice {
            Some(notice) => text(notice).size(13).color(style::lilac()).into(),
            None => none(),
        };
        let reply: Element<'_, Message> = match &self.reply_to {
            Some(parent) => row![
                icons::labelled_in(format!("↪ {} {}", tr("Replying to", "Antwort an"), self.name(&parent.pubkey)), 13.0, style::muted()).width(Length::Fill),
                button(icons::line(Line::Close, 15.0)).style(style::ghost).on_press(Message::CancelReply),
            ]
            .align_y(Alignment::Center)
            .into(),
            None => none(),
        };
        let picker: Element<'_, Message> = match &self.picker {
            Some(picker) => self.view_picker(picker),
            None => none(),
        };
        let suggestions = self.suggestions();
        let suggestions: Element<'_, Message> =
            if !suggestions.is_empty() && self.can_sign() { self.view_suggestions(suggestions) } else { none() };
        let placeholder = if !self.can_sign() {
            tr("Read-only: log in with your nsec to write.", "Nur lesen: mit deinem nsec anmelden, um zu schreiben.").to_string()
        } else {
            format!("{} {name}", tr("Message", "Nachricht an"))
        };
        let input = draft::editor(&self.composer, "composer", placeholder, (self.can_sign() && !self.sending).then_some(Message::Composer as fn(_) -> _), Message::Send, 12);
        let mut compose_row = row![].spacing(6).align_y(Alignment::Center);
        if self.can_sign() {
            let open = matches!(self.picker, Some(Picker::Composer));
            compose_row = compose_row.push(
                button(icons::line(Line::Reactions, 21.0))
                    .padding([8, 10])
                    .style(style::row(open))
                    .on_press(if open { Message::ClosePicker } else { Message::OpenPicker(Picker::Composer) }),
            );
            compose_row = compose_row.push(self.attach_button());
        }
        let hint = text(tr("Press Ctrl + / for shortcuts · Ctrl + K to jump", "Strg + / zeigt Tastenkürzel · Strg + K springt")).size(11).color(style::muted());
        let bottom = column![notice, reply, picker, suggestions, compose_row.push(input).push(draft::enter_switch(Message::ToggleEnter)), hint].spacing(6).padding([10, 18]);

        container(column![header, messages, bottom]).width(Length::Fill).height(Length::Fill).style(style::main_bg).into()
    }

    fn message_view<'a>(&'a self, event: &'a Event, grouped: bool, by_id: &HashMap<EventId, &Event>, highlight: bool) -> Element<'a, Message> {
        let mut body = Column::new().spacing(3).width(Length::Fill);
        let name = self.name(&event.pubkey);
        let hovered = self.hovered == Some(event.id);
        let group = self.group.clone();
        // Discord-like tool bar, floating at the top right while hovering.
        let tool = |face: Element<'a, Message>, tip: &'static str, msg: Message| -> Element<'a, Message> {
            ui::tip_below(button(face).padding([3, 7]).style(style::row(false)).on_press(msg).into(), tip.to_string())
        };
        let line = |i: Line| -> Element<'a, Message> { icons::line(i, 17.0) };
        let mut tools = row![].spacing(1).align_y(Alignment::Center);
        if self.can_sign() {
            let mut quick: Vec<String> = self.settings.recent_reactions.iter().take(3).cloned().collect();
            for q in ["👍", "😂", "💜"] {
                if quick.len() < 3 && !quick.iter().any(|x| x == q) {
                    quick.push(q.to_string());
                }
            }
            for q in quick {
                let custom = self.reaction_emoji.get(&q).cloned();
                tools = tools.push(tool(text(q.clone()).size(14).into(), tr("React", "Reagieren"), Message::React(Box::new(event.clone()), q, custom)));
            }
            tools = tools.push(tool(line(Line::Reactions), tr("Add reaction", "Reaktion hinzufügen"), Message::OpenPicker(Picker::React(Box::new(event.clone())))));
            tools = tools.push(tool(line(Line::Reply), tr("Reply", "Antworten"), Message::Reply(Box::new(event.clone()))));
        }
        tools = tools.push(tool(line(Line::Copy), tr("Copy text", "Text kopieren"), Message::CopyText(self.plain_text(&groups::chat_text(event)))));
        tools = tools.push(tool(line(Line::Language), tr("Translate", "Übersetzen"), Message::Translate(event.id, self.plain_text(&groups::chat_text(event)))));
        if let Some(g) = &group {
            let nevent = Nip19Event::new(event.id).author(event.pubkey).kind(event.kind).relays([RelayUrl::parse(&g.relay).ok()].into_iter().flatten()).to_bech32().unwrap_or_default();
            tools = tools.push(tool(line(Line::Link), tr("Copy message link", "Nachrichtenlink kopieren"), Message::CopyText(format!("nostr:{nevent}"))));
        }
        if self.can_sign() {
            let saved = self.ui.bookmark_ids.contains(&event.id);
            tools = tools.push(tool(if saved { icons::line_in(Line::Bookmark, 17.0, style::lilac()) } else { line(Line::Bookmark) }, if saved { tr("Remove from saved", "Aus Gespeichert entfernen") } else { tr("Save", "Speichern") }, Message::Ui(ui::UiMsg::ToggleBookmark(event.id))));
            let admin = group.as_ref().is_some_and(|g| self.is_admin(g));
            if admin || Some(event.pubkey) == self.me() {
                let face = if self.confirm_delete == Some(event.id) { text(tr("Delete?", "Löschen?")).size(13).color(style::danger()).into() } else { line(Line::Trash) };
                tools = tools.push(tool(face, tr("Delete (click twice)", "Löschen (zweimal klicken)"), Message::DeleteMessage(Box::new(event.clone()))));
            }
        }
        tools = tools.push(tool(text("⋯").size(14).into(), tr("More", "Mehr"), Message::Context(Menu::Chat(Box::new(event.clone())))));
        if !grouped {
            let author = mouse_area(text(name.clone()).font(style::MANROPE_BOLD).color(style::person_color(&event.pubkey.to_bytes())))
                .on_press(Message::OpenUser(event.pubkey))
                .on_right_press(Message::Context(Menu::User(event.pubkey)))
                .interaction(iced::mouse::Interaction::Pointer);
            let mut header = row![author].spacing(8).align_y(Alignment::Center);
            if group.as_ref().is_some_and(|g| self.admins.get(g).is_some_and(|(_, l)| l.contains(&event.pubkey))) {
                header = header.push(ui::role_chip(tr("ADMIN", "ADMIN")));
            }
            header = header.push(text(time_label(event.created_at)).size(12).color(style::muted()));
            body = body.push(header);
        }
        if let Some(target) = groups::reply_target(event) {
            // The quoted message: a bar, who, what; a click jumps there.
            let (who, what, color) = match by_id.get(&target) {
                Some(p) => (self.name(&p.pubkey), excerpt(&self.plain_text(&groups::chat_text(p)), 100), style::person_color(&p.pubkey.to_bytes())),
                None => (tr("earlier message", "frühere Nachricht").to_string(), String::new(), style::muted()),
            };
            let quote = container(
                row![
                    container(space().width(3).height(30)).style(style::fill(style::lilac())),
                    column![text(who).size(12).font(style::MANROPE_BOLD).color(color), clip1(text(what).size(12).color(style::soft()).wrapping(text::Wrapping::None))].spacing(1),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            )
            .padding([4, 8])
            .width(Length::Fill)
            .style(style::quote);
            body = body.push(mouse_area(quote).on_press(Message::Ui(ui::UiMsg::JumpTo(target))).interaction(iced::mouse::Interaction::Pointer));
        }
        body = body.push(self.rich_text(event));
        if let Some(t) = self.translation_block(event.id) {
            body = body.push(t);
        }

        if let Some(reactions) = self.reactions.get(&event.id) {
            let me = self.me();
            let mut chips = row![].spacing(6);
            for (glyph, who) in reactions {
                let mine = me.is_some_and(|m| who.contains(&m));
                let picture = self.reaction_emoji.get(glyph).and_then(|u| self.picture(Fit::Emoji, u));
                let face: Element<'a, Message> = match picture {
                    Some(handle) => row![emoji_image(handle, 18.0), text(who.len().to_string()).size(13)]
                        .spacing(4)
                        .align_y(Alignment::Center)
                        .into(),
                    None => text(format!("{glyph} {}", who.len())).size(13).into(),
                };
                let chip = button(face)
                    .padding([2, 8])
                    .style(style::tile(mine))
                    .on_press_maybe((!mine && self.can_sign()).then(|| Message::React(Box::new(event.clone()), glyph.clone(), self.reaction_emoji.get(glyph).cloned())));
                // Who reacted, on hover.
                let names: Vec<String> = who.iter().take(12).map(|p| self.name(p)).collect();
                let more = who.len().saturating_sub(12);
                let label = if more > 0 { format!("{} +{more}", names.join(", ")) } else { names.join(", ") };
                chips = chips.push(iced::widget::tooltip(chip, container(text(format!("{glyph}  {label}")).size(12)).padding(6).max_width(320).style(style::card), iced::widget::tooltip::Position::Top));
            }
            body = body.push(chips);
        }

        let left: Element<'a, Message> = if grouped {
            // Discord-like: the time shows in the empty space while hovering.
            let time = if hovered { short_time(event.created_at) } else { String::new() };
            container(text(time).size(10).color(style::muted())).width(40).padding([3, 0]).into()
        } else {
            mouse_area(self.avatar(&event.pubkey, 40))
                .on_press(Message::OpenUser(event.pubkey))
                .on_right_press(Message::Context(Menu::User(event.pubkey)))
                .interaction(iced::mouse::Interaction::Pointer)
                .into()
        };
        let line = row![left, body].spacing(12);
        let for_me = self.me().is_some_and(|me| compose::mentions_me(event, &me));
        let line = container(line).width(Length::Fill).padding([if grouped { 1 } else { 4 }, 6]);
        let line = if highlight {
            line.style(style::flash)
        } else if for_me {
            line.style(style::mention)
        } else if hovered {
            line.style(style::fill(iced::Color { a: 0.35, ..style::hover() }))
        } else {
            line
        };
        let line: Element<'a, Message> = if hovered {
            let bar = container(container(tools).padding(2).style(style::toolbar)).align_right(Length::Fill).padding(iced::Padding { top: 0.0, right: 10.0, ..iced::Padding::ZERO });
            iced::widget::stack![line, bar].into()
        } else {
            line.into()
        };
        let line = mouse_area(line)
            .on_enter(Message::Hover(event.id))
            .on_exit(Message::HoverOut(event.id))
            .on_right_press(Message::Context(Menu::Chat(Box::new(event.clone()))));
        container(line).padding(iced::Padding { top: if grouped { 0.0 } else { 8.0 }, ..iced::Padding::ZERO }).into()
    }

    /// "X joined the group" and the like.
    fn system_line<'a>(&'a self, e: &'a Event) -> Element<'a, Message> {
        let people = ui::system_people(e);
        let who = people.first().copied().unwrap_or(e.pubkey);
        let (icon, what) = match e.kind.as_u16() {
            groups::PUT_USER => ("➜", tr("joined the group", "ist der Gruppe beigetreten")),
            groups::REMOVE_USER => ("✕", tr("was removed", "wurde entfernt")),
            _ => ("⇠", tr("left the group", "hat die Gruppe verlassen")),
        };
        let r = row![
            container(text(icon).size(11).color(if icon == "➜" { style::good() } else { style::muted() })).center(22).style(move |_: &Theme| style::chip_style(if icon == "➜" { style::good() } else { style::muted() })),
            self.avatar(&who, 18),
            mouse_area(text(self.name(&who)).size(13).font(style::MANROPE_BOLD)).on_press(Message::OpenUser(who)).on_right_press(Message::Context(Menu::User(who))),
            text(what).size(13).color(style::muted()),
            text(ui::short_age(e.created_at.as_secs())).size(11).color(style::muted()),
        ]
        .spacing(8)
        .align_y(Alignment::Center);
        container(r).center_x(Length::Fill).padding([4, 0]).into()
    }

    /// The profile picture, or a coloured letter until it has loaded.
    fn avatar<'a>(&self, pubkey: &PublicKey, size: u16) -> Element<'a, Message> {
        let picture = self.profiles.get(pubkey).and_then(|m| m.picture.as_deref()).and_then(|u| self.picture(Fit::Square, u));
        match picture {
            Some(handle) => rounded(handle, size as f32, size as f32 / 2.0),
            None => letter_avatar(&pubkey.to_bytes(), &self.name(pubkey), size),
        }
    }

    /// Text with mentions as "@Name" (for short quotes).
    fn plain_text(&self, body: &str) -> String {
        compose::pieces(body, &[])
            .into_iter()
            .map(|p| match p {
                Piece::Text(t) => t.to_string(),
                Piece::Mention(p) => format!("@{}", self.name(&p)),
                Piece::Emoji { code, .. } => format!(":{code}:"),
            })
            .collect()
    }

    /// Message text with custom emoji (NIP-30) as pictures and mentions as names.
    fn rich_text<'a>(&self, event: &'a Event) -> Element<'a, Message> {
        self.body_with_pictures(&groups::chat_text(event), &media::emoji_tags(event))
    }

    /// Text, then the pictures it links (the links themselves leave the text).
    fn body_with_pictures<'a>(&self, body: &str, emoji: &[(&str, &str)]) -> Element<'a, Message> {
        let (rest, urls) = media::split_pictures(body);
        if urls.is_empty() {
            return self.rich_body(body, emoji);
        }
        let mut col = Column::new().spacing(6);
        if !rest.is_empty() {
            col = col.push(self.rich_body(&rest, emoji));
        }
        for url in urls {
            let shown: Element<'a, Message> = match self.picture(Fit::Inline, &url) {
                Some(handle) => container(image(handle.clone()).content_fit(iced::ContentFit::ScaleDown).border_radius(8.0))
                    .max_width(360)
                    .max_height(360)
                    .into(),
                None => text(url.clone()).size(13).color(style::muted()).wrapping(text::Wrapping::WordOrGlyph).into(),
            };
            col = col.push(mouse_area(shown).on_press(Message::ViewPicture(url.clone())).on_right_press(Message::SavePicture(url)).interaction(iced::mouse::Interaction::Pointer));
        }
        col.into()
    }

    /// Text with custom emoji as pictures and mentions as clickable names.
    fn rich_body<'a>(&self, body: &str, emoji: &[(&str, &str)]) -> Element<'a, Message> {
        let pieces = compose::pieces(body, emoji);
        let formatted = body.contains("**") || body.contains('`') || body.contains("~~") || body.contains("||") || body.lines().any(|l| l.starts_with("> ")) || body.contains('*') || body.contains('_') || body.split_whitespace().any(|w| compose::hashtag(w).is_some());
        if pieces.iter().all(|p| matches!(p, Piece::Text(_))) && !body.contains("https://") && !body.contains("http://") && !formatted {
            // Long links have no spaces: break inside a word when it does not fit.
            return text(body.to_string()).size(style::read_px(15.0)).font(style::read_font()).line_height(style::read_line()).wrapping(text::Wrapping::WordOrGlyph).into();
        }
        // Only emoji (and spaces): show them big, as chat apps do.
        let only_emoji = pieces.iter().all(|p| match p {
            Piece::Text(t) => t.trim().is_empty(),
            Piece::Emoji { .. } => true,
            Piece::Mention(_) => false,
        });
        let emoji_size = if only_emoji { 44.0 } else { 22.0 };

        // One wrapping row per line; words are separate so lines can break between them.
        let mut lines = Column::new().spacing(2);
        // **bold**, *italic*, `code`, ~~strike~~, ||spoiler|| across words.
        let mut fmt = compose::Fmt::default();
        let mut line: Vec<Element<'a, Message>> = Vec::new();
        let flush = |line: &mut Vec<Element<'a, Message>>, lines: Column<'a, Message>| {
            let words = std::mem::take(line);
            lines.push(Row::with_children(words).align_y(Alignment::Center).wrap())
        };
        for piece in pieces {
            match piece {
                Piece::Emoji { code, url } => line.push(match self.picture(Fit::Emoji, url) {
                    Some(handle) => {
                        let tip = container(text(format!(":{code}:")).size(12)).padding(6).style(style::card);
                        iced::widget::tooltip(emoji_image(handle, emoji_size), tip, iced::widget::tooltip::Position::Top).into()
                    }
                    None => text(format!(":{code}:")).size(style::read_px(15.0)).color(style::muted()).into(),
                }),
                Piece::Mention(pubkey) => {
                    let mine = self.me() == Some(pubkey);
                    let label = text(format!("@{} ", self.name(&pubkey))).size(style::read_px(15.0)).font(style::MANROPE_BOLD);
                    let label = label.color(if mine { style::pink() } else { style::lilac() });
                    line.push(
                        mouse_area(label)
                            .on_press(Message::OpenUser(pubkey))
                            .on_right_press(Message::Context(Menu::User(pubkey)))
                            .interaction(iced::mouse::Interaction::Pointer)
                            .into(),
                    );
                }
                Piece::Text(t) => {
                    for (i, part) in t.split('\n').enumerate() {
                        if i > 0 {
                            lines = flush(&mut line, lines);
                        }
                        // "> quote": a bar in front of the line.
                        let part = match part.strip_prefix("> ") {
                            Some(rest) => {
                                line.push(container(space().width(3).height(18)).style(style::fill(style::muted())).into());
                                line.push(space().width(6).into());
                                rest
                            }
                            None => part,
                        };
                        for word in part.split_inclusive(' ') {
                            let bare = word.trim().trim_end_matches([',', ')', '.', '!', '?']);
                            if bare.starts_with("https://") || bare.starts_with("http://") {
                                // Links open in the browser.
                                let link = text(word.to_string()).size(style::read_px(15.0)).color(style::lilac()).wrapping(text::Wrapping::WordOrGlyph);
                                line.push(
                                    mouse_area(link)
                                        .on_press(Message::OpenLink(bare.to_string()))
                                        .on_right_press(Message::CopyText(bare.to_string()))
                                        .interaction(iced::mouse::Interaction::Pointer)
                                        .into(),
                                );
                            } else if let Some(tag) = compose::hashtag(word).filter(|_| !fmt.any()) {
                                // A hashtag opens the search for it.
                                let label = text(word.to_string()).size(style::read_px(15.0)).font(style::read_font()).line_height(style::read_line()).color(style::lilac());
                                line.push(
                                    mouse_area(label).on_press(Message::Search(search::SearchMsg::For(format!("#{tag}")))).interaction(iced::mouse::Interaction::Pointer).into(),
                                );
                            } else if fmt.any() || word.contains(['*', '`', '~', '_', '|']) {
                                for (seg, f) in compose::format_word(word, &mut fmt) {
                                    line.push(styled_text(seg, f));
                                }
                            } else {
                                line.push(text(word.to_string()).size(style::read_px(15.0)).font(style::read_font()).line_height(style::read_line()).wrapping(text::Wrapping::WordOrGlyph).into());
                            }
                        }
                    }
                }
            }
        }
        if !line.is_empty() {
            lines = flush(&mut line, lines);
        }
        lines.into()
    }

    /// Emoji picker above the composer: quick picks, my sets, emoji used in this group.
    fn view_picker<'a>(&'a self, picker: &Picker) -> Element<'a, Message> {
        let heading = match picker {
            Picker::Composer => tr("Emoji", "Emoji").to_string(),
            Picker::React(target) => format!("{} {}", tr("React to", "Reaktion auf"), self.name(&target.pubkey)),
            Picker::DmReact(_) => tr("React", "Reagieren").to_string(),
            Picker::Thread => tr("Emoji and GIFs for your reply", "Emoji und GIFs für deine Antwort").to_string(),
            Picker::Like(target) => format!("{} {}", tr("React to", "Reaktion auf"), self.name(&target.pubkey)),
            Picker::Live => tr("Emoji and GIFs for the live chat", "Emoji und GIFs für den Live-Chat").to_string(),
        };
        let mut col = Column::new().spacing(8);
        col = col.push(
            row![
                text(heading).font(style::MANROPE_BOLD).size(13).width(Length::Fill),
                button(icons::line(Line::Close, 15.0)).style(style::ghost).on_press(Message::ClosePicker),
            ]
            .align_y(Alignment::Center),
        );
        if matches!(picker, Picker::Composer | Picker::Thread | Picker::Live) {
            let tab = |t: PickerTab, label: &'a str| button(text(label).size(12)).padding([4, 10]).style(style::row(self.picker_tab == t)).on_press(Message::PickerTab(t));
            col = col.push(
                row![tab(PickerTab::Emoji, "Emoji"), tab(PickerTab::MyGifs, tr("My GIFs", "Meine GIFs")), tab(PickerTab::SearchGifs, tr("Find GIFs", "GIF-Suche"))].spacing(4).wrap(),
            );
            match self.picker_tab {
                PickerTab::Emoji => {}
                PickerTab::MyGifs => {
                    // Your own GIF file: uploaded without your account, optionally shared publicly (kind 1063).
                    let mut add = row![
                        button(icons::labelled(if self.gif_adding { tr("Uploading…", "Lädt hoch …") } else { tr("＋ Add a GIF file", "＋ GIF-Datei hinzufügen") }, 12.0))
                            .padding([4, 10])
                            .style(style::ghost_box)
                            .on_press_maybe((!self.gif_adding).then_some(Message::AddOwnGif)),
                        text_input(tr("Keywords (optional)", "Stichwörter (optional)"), &self.gif_words).on_input(Message::GifWords).size(12).padding(5).style(style::input).width(180),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center);
                    if self.can_sign() {
                        add = add.push(
                            iced::widget::checkbox(self.gif_share)
                                .label(tr("also share publicly (kind 1063)", "auch öffentlich teilen (kind 1063)"))
                                .on_toggle(Message::GifShareToggle)
                                .size(14)
                                .text_size(12),
                        );
                    }
                    col = col.push(add.wrap());
                    if self.settings.gifs.is_empty() {
                        col = col.push(
                            text(tr("No GIFs yet. GIFs you upload land here, and any GIF can be added from its big view (click on it).",
                                    "Noch keine GIFs. Hochgeladene GIFs landen hier, und jedes GIF lässt sich in seiner Großansicht (draufklicken) hinzufügen."))
                                .size(12)
                                .color(style::muted()),
                        );
                    }
                    col = col.push(self.gif_grid(self.settings.gifs.iter().map(|u| (u.clone(), u.clone())).collect()));
                    return container(vscroll(col.padding(iced::Padding { right: 12.0, ..iced::Padding::ZERO })).height(Length::Shrink))
                        .max_height(320)
                        .padding(10)
                        .style(style::card)
                        .into();
                }
                PickerTab::SearchGifs => {
                    col = col.push(
                        text_input(tr("Search GIFs (in English works best), Enter", "GIFs suchen (Englisch klappt am besten), Enter"), &self.gif_query)
                            .on_input(Message::GifQuery)
                            .on_submit(Message::SearchGifs)
                            .padding(8)
                            .style(style::input),
                    );
                    if self.gif_searching {
                        col = col.push(mascot::loading_small(tr("Searching…", "Sucht …")));
                    }
                    let hits: Vec<(String, String)> = self.gif_results.iter().map(|h| (h.url.clone(), h.thumb.clone().unwrap_or_else(|| h.url.clone()))).collect();
                    col = col.push(self.gif_grid(hits));
                    col = col.push(text(tr("GIFs come from Nostr (file events, NIP-94) via relay.ditto.pub, primal and nos.lol; only ditto sees the search words, no GIF company is asked. Enter on an empty field shows the newest.",
                                           "GIFs kommen aus Nostr (Datei-Ereignisse, NIP-94) über relay.ditto.pub, primal und nos.lol; nur ditto sieht die Suchwörter, keine GIF-Firma wird gefragt. Enter im leeren Feld zeigt die neuesten."))
                        .size(11)
                        .color(style::muted()));
                    return container(vscroll(col.padding(iced::Padding { right: 12.0, ..iced::Padding::ZERO })).height(Length::Shrink))
                        .max_height(360)
                        .padding(10)
                        .style(style::card)
                        .into();
                }
            }
        }
        let quick: Vec<Element<'a, Message>> = QUICK_EMOJI
            .iter()
            .map(|e| button(text(*e).size(20)).padding(4).style(style::ghost).on_press(Message::PickEmoji(e.to_string(), None)).into())
            .collect();
        col = col.push(Row::with_children(quick).spacing(2).wrap());

        let emoji_row = |list: &'a [(String, String)]| -> Element<'a, Message> {
            let buttons: Vec<Element<'a, Message>> = list
                .iter()
                .map(|(code, url)| {
                    let face: Element<'a, Message> = match self.picture(Fit::Emoji, url) {
                        Some(handle) => emoji_image(handle, 28.0),
                        None => text(format!(":{code}:")).size(11).color(style::muted()).into(),
                    };
                    let pick = button(face).padding(4).style(style::ghost).on_press(Message::PickEmoji(format!(":{code}:"), Some(url.clone())));
                    let tip = container(text(format!(":{code}:")).size(12)).padding(6).style(style::card);
                    iced::widget::tooltip(pick, tip, iced::widget::tooltip::Position::Top).into()
                })
                .collect();
            Row::with_children(buttons).spacing(2).align_y(Alignment::Center).wrap().into()
        };
        for set in &self.emoji_sets {
            col = col.push(section(&set.name)).push(emoji_row(&set.emoji));
        }
        if let Some(seen) = self.group.as_ref().and_then(|g| self.seen_emoji.get(g)).filter(|l| !l.is_empty()) {
            col = col.push(section(tr("USED IN THIS GROUP", "IN DIESER GRUPPE BENUTZT"))).push(emoji_row(seen));
        }
        if self.emoji_sets.is_empty() {
            col = col.push(
                text(tr("No emoji list of your own yet (kind 10030): make one in another client, it shows up here.",
                        "Noch keine eigene Emoji-Liste (Kind 10030): in einem anderen Client anlegen, dann erscheint sie hier."))
                    .size(12)
                    .color(style::muted()),
            );
        }
        container(vscroll(col.padding(iced::Padding { right: 12.0, ..iced::Padding::ZERO })).height(Length::Shrink))
            .max_height(260)
            .padding(10)
            .style(style::card)
            .into()
    }

    /// People or emoji for the word being typed; Tab takes the first.
    fn view_suggestions<'a>(&'a self, list: Vec<Suggestion>) -> Element<'a, Message> {
        let mut col = Column::new().spacing(2);
        for (i, s) in list.into_iter().enumerate() {
            let face: Element<'a, Message> = match &s {
                Suggestion::Person(name, pubkey) => row![self.avatar(pubkey, 22), text(name.clone()).size(14)].spacing(8).align_y(Alignment::Center).into(),
                Suggestion::Emoji(code, url) => {
                    let picture: Element<'a, Message> = match self.picture(Fit::Emoji, url) {
                        Some(handle) => emoji_image(handle, 22.0),
                        None => space().width(22).into(),
                    };
                    row![picture, text(format!(":{code}:")).size(14)].spacing(8).align_y(Alignment::Center).into()
                }
            };
            let mut line = row![face].align_y(Alignment::Center);
            if i == 0 {
                line = line.push(space().width(Length::Fill)).push(text("Tab").size(11).color(style::muted()));
            }
            col = col.push(button(line).width(Length::Fill).padding([4, 8]).style(style::row(i == 0)).on_press(Message::Suggest(s)));
        }
        container(col).padding(6).style(style::card).into()
    }

    /// The zap dialog: the amount (with quick presets) and the comment of a
    /// zap to a profile's lightning address.
    fn view_zap<'a>(&'a self, form: &'a ZapForm) -> Element<'a, Message> {
        let label = |l: &'a str| -> Element<'a, Message> { text(l).size(11).font(style::MANROPE_BOLD).color(style::muted()).into() };
        let head = row![
            column![
                icons::labelled_bold(format!("⚡ {} {}", tr("Zap", "Zap"), if form.name.is_empty() { "…".to_string() } else { form.name.clone() }), 20.0),
                form.lud16.clone().map(|ln| icons::labelled_in(format!("⚡ {ln}"), 12.0, style::muted()))
            ]
            .spacing(4)
            .width(Length::Fill),
            button(icons::line(Line::Close, 16.0)).padding([4, 9]).style(style::ghost).on_press(Message::CloseOverlay),
        ]
        .spacing(10)
        .align_y(Alignment::Center);
        let presets = [1u64, 5, 21, 100, 500]
            .into_iter()
            .map(|s| {
                let active = form.amount == s.to_string();
                button(text(s.to_string()).size(12))
                    .padding([4, 10])
                    .style(style::tab(active))
                    .on_press(Message::ZapAmount(s.to_string()))
                    .into()
            })
            .collect::<Vec<Element<'a, Message>>>();
        let send_label = if form.busy {
            tr("Zapping…", "Zap läuft …").to_string()
        } else {
            match form.amount.trim().parse::<u64>() {
                Ok(s) if s > 0 => format!("⚡ {} {} {}", tr("Zap", "Zap"), s, tr("sats", "Sats")),
                _ => format!("⚡ {}", tr("Zap", "Zap")),
            }
        };
        let done = form.status.is_some();
        let buttons = row![
            button(text(tr("Cancel", "Abbrechen")).size(13)).padding([8, 14]).style(style::ghost).on_press(Message::CloseOverlay),
            space().width(Length::Fill),
            button(text(send_label).size(13).font(style::MANROPE_BOLD))
                .padding([8, 18])
                .style(style::pill)
                .on_press_maybe((!form.busy && !done).then_some(Message::ZapSubmit)),
        ]
        .spacing(8)
        .align_y(Alignment::Center);
        let status: Option<Element<'a, Message>> = form.status.as_ref().map(|(ok, msg)| {
            container(text(msg.clone()).size(13).color(if *ok { style::good() } else { style::danger() }).wrapping(text::Wrapping::Word))
                .padding(10)
                .width(Length::Fill)
                .style(style::card)
                .into()
        });
        let col = column![
            head,
            label(tr("Amount (sats)", "Betrag (Sats)")),
            row(presets).spacing(4).width(Length::Fill),
            text_input(tr("Amount in sats", "Betrag in Sats"), &form.amount)
                .padding(10)
                .style(style::input)
                .on_input(Message::ZapAmount)
                .on_submit(Message::ZapSubmit),
            label(tr("Comment (optional)", "Kommentar (optional)")),
            text_input(tr("A word for the zap", "Ein Wort zum Zap"), &form.comment)
                .padding(10)
                .style(style::input)
                .on_input(Message::ZapComment),
            status,
            buttons,
            settings_hint(tr(
                "Paid by your signer app's wallet if it is connected (Kinko), else through the wallet connection set in the settings, else in your wallet app.",
                "Bezahlt wird über die Wallet deiner Signer-App (Kinko), wenn eine verbunden ist; sonst über die Wallet-Verbindung aus den Einstellungen; sonst in deiner Wallet-App."
            )),
        ]
        .spacing(10);
        container(vscroll(col))
            .padding(22)
            .width(Length::Fill)
            .max_width(480)
            .style(style::dialog)
            .into()
    }

    /// Someone's profile with what one can do with them.
    fn view_user_card<'a>(&'a self, pubkey: &PublicKey) -> Element<'a, Message> {
        let pubkey = *pubkey;
        let meta = self.profiles.get(&pubkey);
        let me = self.me() == Some(pubkey);
        let mut col = Column::new().spacing(10).width(440);

        if let Some(handle) = meta.and_then(|m| m.banner.as_deref()).and_then(|u| self.picture(Fit::Banner, u)) {
            col = col.push(image(handle.clone()).width(Length::Fill).height(140).content_fit(iced::ContentFit::Cover).border_radius(12.0));
        }
        let mut names = column![text(self.name(&pubkey)).font(style::MANROPE_BOLD).size(20)];
        if let Some(nip05) = meta.and_then(|m| m.nip05.clone()).filter(|n| !n.is_empty()) {
            names = names.push(text(nip05.trim_start_matches("_@").to_string()).size(13).color(style::lilac()));
        }
        names = names.push(text(short_npub(&pubkey)).size(12).color(style::muted()));
        col = col.push(row![self.avatar(&pubkey, 72), names].spacing(14).align_y(Alignment::Center));

        if let Some(group) = &self.group {
            let role = if self.admins.get(group).is_some_and(|(_, l)| l.contains(&pubkey)) {
                Some(tr("Admin of this group", "Admin dieser Gruppe"))
            } else if self.members.get(group).is_some_and(|(_, l)| l.contains(&pubkey)) {
                Some(tr("Member of this group", "Mitglied dieser Gruppe"))
            } else {
                None
            };
            if let Some(role) = role {
                col = col.push(text(role).size(12).color(style::muted()));
            }
        }
        if let Some(about) = meta.and_then(|m| m.about.clone()).filter(|a| !a.trim().is_empty()) {
            let about = self.plain_text(&about);
            let about = if about.chars().count() > 600 { format!("{}…", about.chars().take(600).collect::<String>()) } else { about };
            col = col.push(vscroll(text(about).size(14)).height(Length::Shrink));
        }
        if let Some(site) = meta.and_then(|m| m.website.clone()).filter(|w| w.starts_with("http")) {
            col = col.push(button(text(site.clone()).size(13).color(style::lilac())).padding(0).style(style::ghost).on_press(Message::OpenLink(site)));
        }

        let action = |label: &'a str, msg: Option<Message>| button(text(label).size(13)).padding([6, 12]).style(style::ghost).on_press_maybe(msg);
        let npub = pubkey.to_bech32().unwrap_or_default();
        let mut actions: Vec<Element<'a, Message>> = Vec::new();
        if me {
            actions.push(
                button(text(tr("Edit profile", "Profil bearbeiten")).size(13).font(style::MANROPE_BOLD))
                    .padding([6, 14])
                    .style(style::pill)
                    .on_press_maybe((self.can_sign() && self.account_loaded).then_some(Message::EditProfile))
                    .into(),
            );
        } else if self.can_sign() {
            actions.push(
                button(text(tr("Message", "Nachricht")).size(13).font(style::MANROPE_BOLD))
                    .padding([6, 14])
                    .style(style::pill)
                    .on_press(Message::OpenDm(pubkey))
                    .into(),
            );
            if self.group.is_some() && self.section == Section::Groups {
                actions.push(action(tr("Mention", "Erwähnen"), Some(Message::MentionUser(pubkey))).into());
            }
            if let Some(group) = self.group.as_ref().filter(|g| self.section == Section::Groups && self.is_admin(g)) {
                let is_admin = self.admins.get(group).is_some_and(|(_, l)| l.contains(&pubkey));
                let is_member = is_admin || self.members.get(group).is_some_and(|(_, l)| l.contains(&pubkey));
                if is_member {
                    actions.push(action(tr("Remove from group", "Aus Gruppe entfernen"), Some(Message::RemoveUser(pubkey))).into());
                } else {
                    actions.push(action(tr("Add to group", "In Gruppe aufnehmen"), Some(Message::PutUser(pubkey, Vec::new()))).into());
                }
                if is_admin {
                    actions.push(action(tr("Take admin away", "Admin entziehen"), Some(Message::PutUser(pubkey, Vec::new()))).into());
                } else {
                    let role = self.admin_role(group);
                    actions.push(action(tr("Make admin", "Zum Admin machen"), Some(Message::PutUser(pubkey, vec![role]))).into());
                }
            }
            let following = self.follows(&pubkey);
            let follow_label = if following { tr("Unfollow", "Entfolgen") } else { tr("Follow", "Folgen") };
            actions.push(action(follow_label, self.contacts.is_some().then_some(Message::ToggleFollow(pubkey))).into());
            let muted = self.muted.contains(&pubkey);
            let mute_label = if muted { tr("Unmute", "Stumm aus") } else { tr("Mute", "Stummschalten") };
            actions.push(action(mute_label, self.account_loaded.then_some(Message::ToggleMute(pubkey))).into());
        }
        actions.push(action(tr("👤 Full profile", "👤 Ganzes Profil"), Some(Message::Media(media_ui::MediaMsg::ShowProfile(pubkey)))).into());
        actions.push(action(tr("Copy npub", "npub kopieren"), Some(Message::CopyText(npub.clone()))).into());
        actions.push(action(tr("Open in browser", "Im Browser öffnen"), Some(Message::OpenLink(format!("https://njump.me/{npub}")))).into());
        col = col.push(Row::with_children(actions).spacing(6).wrap());
        if !me && self.can_sign() && self.contacts.is_none() && self.account_loaded {
            col = col.push(
                text(tr("Your follow list was not found, so following is off (a new list would replace the real one).",
                        "Deine Folgeliste wurde nicht gefunden, darum ist Folgen aus (eine neue Liste würde die echte ersetzen)."))
                    .size(12)
                    .color(style::muted()),
            );
        }
        container(col).padding(18).max_width(480).style(style::card).into()
    }

    /// Create a group, or change one as its admin: name, picture, private /
    /// closed, invite codes, waiting join requests, delete.
    fn view_group_form<'a>(&'a self, form: &'a GroupForm) -> Element<'a, Message> {
        let busy = form.saving;
        let label = |l: &'a str| -> Element<'a, Message> { text(l).size(11).font(style::MANROPE_BOLD).color(style::muted()).into() };
        let input = |f: GroupField, value: &'a str, placeholder: &'a str| -> Element<'a, Message> {
            let mut i = text_input(placeholder, value).padding(10).style(style::input);
            if f == GroupField::Name {
                i = i.id("group_name");
            }
            if !busy {
                i = i.on_input(move |v| Message::GroupFormInput(f, v)).on_submit(Message::SaveGroupForm);
            }
            i.into()
        };
        let new = form.target.is_none();
        let (title, sub) = match &form.target {
            None => (
                tr("Create a group", "Gruppe erstellen").to_string(),
                tr("Give your new group a name and description. You can always change these later.", "Gib deiner Gruppe Namen und Beschreibung. Du kannst beides später ändern."),
            ),
            Some(g) => (format!("{} · {}", tr("Group settings", "Gruppeneinstellungen"), g.code()), tr("Only admins can change these.", "Nur Admins können das ändern.")),
        };
        let mut col = Column::new().spacing(10).width(520);
        col = col.push(
            row![
                column![text(title).font(style::MANROPE_BOLD).size(20), text(sub).size(13).color(style::muted())].spacing(4).width(Length::Fill),
                button(icons::line(Line::Close, 16.0)).padding([4, 9]).style(style::ghost).on_press(Message::CloseOverlay),
            ]
            .align_y(Alignment::Start),
        );
        let preview: Element<'a, Message> = match self.picture(Fit::Square, &form.edit.picture) {
            Some(handle) => rounded(handle, 56.0, 14.0),
            None => container(text("?").size(26).font(style::MANROPE_BOLD).color(iced::Color::WHITE)).center(56).style(style::banner_box(form.edit.name.as_bytes())).into(),
        };
        col = col.push(
            row![
                preview,
                button(icons::labelled_bold(if busy { tr("Uploading…", "Lädt hoch …") } else { tr("⬆ Change photo", "⬆ Foto ändern") }, 13.0))
                    .padding([8, 14])
                    .style(style::ghost_box)
                    .on_press_maybe((!busy).then_some(Message::ChooseFile(Field::Picture))),
                input(GroupField::Picture, &form.edit.picture, tr("…or a picture link", "… oder ein Bild-Link")),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        );
        col = col.push(label(tr("GROUP NAME", "GRUPPENNAME"))).push(input(GroupField::Name, &form.edit.name, "#example"));
        if new {
            if form.show_id {
                col = col.push(input(GroupField::CustomId, &form.custom_id, tr("custom-id (letters, digits, - and _)", "eigene-id (Buchstaben, Ziffern, - und _)")));
            } else {
                col = col.push(button(text(tr("Set a custom ID", "Eigene ID festlegen")).size(12).color(style::lilac())).padding(0).style(style::ghost).on_press(Message::GroupFormToggle(GroupField::CustomId, true)));
            }
            col = col.push(label(tr("RELAY", "RELAY")));
            let mut relays: Vec<String> = self.rail.iter().map(|r| r.trim_start_matches("wss://").to_string()).collect();
            let current = form.relay.trim_start_matches("wss://").to_string();
            if !relays.contains(&current) {
                relays.insert(0, current.clone());
            }
            col = col.push(
                iced::widget::pick_list(relays, Some(current), |r| Message::GroupFormInput(GroupField::Relay, format!("wss://{r}"))).width(Length::Fill).padding(10),
            );
        }
        col = col.push(label(tr("DESCRIPTION", "BESCHREIBUNG"))).push(input(GroupField::About, &form.edit.about, tr("What is this group about?", "Worum geht es in der Gruppe?")));
        col = col.push(label(tr("ACCESS SETTINGS", "ZUGANG")));
        let flag = |icon: &'a str, t: &'a str, hint: &'a str, on: bool, f: GroupField| -> Element<'a, Message> {
            container(
                row![
                    icons::labelled(icon, 16.0),
                    column![text(t).size(14), text(hint).size(12).color(style::muted())].spacing(1).width(Length::Fill),
                    iced::widget::toggler(on).on_toggle_maybe((!busy).then_some(move |v| Message::GroupFormToggle(f, v))),
                ]
                .spacing(12)
                .align_y(Alignment::Center),
            )
            .padding([9, 12])
            .style(style::soft_box)
            .into()
        };
        col = col
            .push(flag("🔒", tr("Private", "Privat"), tr("Only members can read group messages", "Nur Mitglieder können mitlesen"), form.edit.is_private, GroupField::Private))
            .push(flag("⊘", tr("Closed", "Geschlossen"), tr("Join requests are ignored (invite-only)", "Beitrittsanfragen zählen nicht (nur mit Einladung)"), form.edit.is_closed, GroupField::Closed))
            .push(flag("➤", tr("Restricted", "Eingeschränkt"), tr("Only members can post messages", "Nur Mitglieder können schreiben"), form.edit.restricted, GroupField::Restricted))
            .push(flag("👁", tr("Hidden", "Versteckt"), tr("Hidden from non-members, not discoverable", "Für Nicht-Mitglieder unsichtbar, nicht auffindbar"), form.edit.hidden, GroupField::Hidden));
        if new {
            col = col.push(label(tr("YOUR LIST", "DEINE LISTE"))).push(flag(
                "🛡",
                tr("Private on my list", "Privat auf meiner Liste"),
                tr("Kept encrypted in your group list so others can't see you joined", "Verschlüsselt in deiner Gruppenliste: andere sehen nicht, dass du drin bist"),
                form.private_list,
                GroupField::PrivateList,
            ));
            col = col.push(
                text(tr("The relay decides who may create groups; some only allow their members.", "Das Relay entscheidet, wer Gruppen anlegen darf; manche nur ihre Mitglieder."))
                    .size(11)
                    .color(style::muted()),
            );
        }
        if let Some(group) = &form.target {
            // Invite codes.
            let mut invite = row![
                button(text(tr("Create invite code", "Einladungscode erzeugen")).size(13)).padding([6, 12]).style(style::ghost).on_press_maybe((!busy).then_some(Message::CreateInvite))
            ]
            .spacing(8)
            .align_y(Alignment::Center);
            if let Some(code) = &form.invite {
                invite = invite
                    .push(text(code).font(style::MANROPE_BOLD).size(14).color(style::lilac()))
                    .push(button(text(tr("Copy", "Kopieren")).size(12)).padding([4, 8]).style(style::ghost).on_press(Message::CopyText(code.clone())));
            }
            col = col.push(invite);
            // Waiting join requests.
            let waiting = self.waiting_requests(group);
            if !waiting.is_empty() {
                col = col.push(section(tr("JOIN REQUESTS", "BEITRITTSANFRAGEN")));
                for (who, at) in waiting.into_iter().take(30) {
                    col = col.push(
                        row![
                            self.avatar(&who, 24),
                            text(self.name(&who)).size(13).width(Length::Fill),
                            text(time_label(Timestamp::from(at))).size(11).color(style::muted()),
                            button(text(tr("Let in", "Aufnehmen")).size(12)).padding([4, 10]).style(style::pill).on_press(Message::PutUser(who, Vec::new())),
                        ]
                        .spacing(8)
                        .align_y(Alignment::Center),
                    );
                }
            }
        }
        if let Some(e) = &form.error {
            col = col.push(text(e).size(13).color(style::danger()));
        }
        let mut buttons = row![].spacing(8).align_y(Alignment::Center);
        if form.target.is_some() {
            let label = if form.confirm_delete { tr("Really delete the group?", "Gruppe wirklich löschen?") } else { tr("Delete group", "Gruppe löschen") };
            buttons = buttons.push(button(text(label).size(13).color(style::danger())).padding([8, 12]).style(style::ghost).on_press_maybe((!busy).then_some(Message::DeleteGroup)));
        }
        let save_label = match (&form.target, busy) {
            (_, true) => tr("Saving…", "Speichert …"),
            (None, false) => tr("Create group", "Gruppe erstellen"),
            (Some(_), false) => tr("Save", "Speichern"),
        };
        buttons = buttons
            .push(space().width(Length::Fill))
            .push(button(text(tr("Cancel", "Abbrechen")).size(13)).padding([8, 14]).style(style::ghost).on_press(Message::CloseOverlay))
            .push(button(text(save_label).size(13).font(style::MANROPE_BOLD)).padding([8, 18]).style(style::pill).on_press_maybe((!busy).then_some(Message::SaveGroupForm)));
        col = col.push(buttons);
        container(vscroll(col)).padding(22).max_width(560).max_height(self.layout_height() - 40.0).style(style::dialog).into()
    }

    /// The profile editor (kind 0).
    fn view_profile_editor<'a>(&'a self, form: &'a ProfileForm) -> Element<'a, Message> {
        let busy = form.saving || form.uploading.is_some();
        let field = |label: &'a str, f: Field, placeholder: &'a str| -> Element<'a, Message> {
            let mut input = text_input(placeholder, form.get(f)).padding(8).style(style::input);
            if !busy {
                input = input.on_input(move |v| Message::ProfileField(f, v));
            }
            column![text(label).size(12).color(style::muted()), input].spacing(4).into()
        };
        let picture_field = |label: &'a str, f: Field, fit: Fit| -> Element<'a, Message> {
            let preview: Element<'a, Message> = match self.picture(fit, form.get(f)) {
                Some(handle) if fit == Fit::Banner => rounded_banner(handle),
                Some(handle) => rounded(handle, 48.0, 24.0),
                None => space().width(0).into(),
            };
            let choose = if form.uploading == Some(f) {
                button(text(tr("Uploading…", "Lädt hoch …")).size(12)).padding([6, 10]).style(style::ghost)
            } else {
                button(text(tr("Choose file…", "Datei wählen …")).size(12))
                    .padding([6, 10])
                    .style(style::ghost)
                    .on_press_maybe((!busy).then_some(Message::ChooseFile(f)))
            };
            let mut input = text_input("https://…", form.get(f)).padding(8).style(style::input);
            if !busy {
                input = input.on_input(move |v| Message::ProfileField(f, v));
            }
            column![text(label).size(12).color(style::muted()), row![preview, input, choose].spacing(8).align_y(Alignment::Center)].spacing(4).into()
        };
        let mut col = Column::new().spacing(10).width(520);
        col = col.push(text(tr("Edit profile", "Profil bearbeiten")).font(style::MANROPE_BOLD).size(18));
        if self.profile.is_none() {
            col = col.push(text(tr("No profile found yet: saving creates a new one.", "Noch kein Profil gefunden: Speichern legt ein neues an.")).size(12).color(style::lilac()));
        }
        col = col
            .push(row![field(tr("Display name", "Anzeigename"), Field::DisplayName, ""), field(tr("Username", "Benutzername"), Field::Name, "")].spacing(10))
            .push(picture_field(tr("Profile picture", "Profilbild"), Field::Picture, Fit::Square))
            .push(picture_field(tr("Banner", "Banner"), Field::Banner, Fit::Banner))
            .push(column![
                text(tr("About you", "Über dich")).size(12).color(style::muted()),
                text_editor(&self.about_editor).on_action(Message::AboutEdit).height(110).padding(8).style(style::editor),
            ].spacing(4))
            .push(row![field("NIP-05", Field::Nip05, "name@example.com"), field(tr("Lightning address", "Lightning-Adresse"), Field::Lud16, "name@wallet.com")].spacing(10))
            .push(field(tr("Website", "Webseite"), Field::Website, "https://…"))
            .push(column![
                text(tr("Picture server (Blossom)", "Bild-Server (Blossom)")).size(12).color(style::muted()),
                text_input(net::BLOSSOM, self.settings.blossom.as_deref().unwrap_or("")).on_input(Message::BlossomServer).padding(8).style(style::input),
            ].spacing(4))
            .push(text(tr("Tip: drop a picture onto the window to make it your profile picture. Uploads are public on that server.",
                          "Tipp: Ein Bild aufs Fenster ziehen macht es zum Profilbild. Hochgeladene Bilder sind auf dem Server öffentlich."))
                .size(11)
                .color(style::muted()));
        if let Some(e) = &form.error {
            col = col.push(text(e).size(13).color(style::danger()));
        }
        col = col.push(
            row![
                space().width(Length::Fill),
                button(text(tr("Cancel", "Abbrechen")).size(13)).padding([8, 14]).style(style::ghost).on_press(Message::CloseOverlay),
                button(text(if form.saving { tr("Saving…", "Speichert …") } else { tr("Save", "Speichern") }).size(13).font(style::MANROPE_BOLD))
                    .padding([8, 18])
                    .style(style::pill)
                    .on_press_maybe((!busy).then_some(Message::SaveProfile)),
            ]
            .spacing(8),
        );
        container(vscroll(col)).padding(18).max_width(560).max_height(720).style(style::card).into()
    }

    /// Feed choice on the left.
    fn view_feed(&self) -> Element<'_, Message> {
        let tab = self.feed_tab;
        let state = self.feeds.get(&tab);
        let none = || -> Element<'_, Message> { container(Column::new()).into() };

        // Writing a note (fixed slots, see the group composer).
        let picker: Element<'_, Message> = match (&self.picker, self.section) {
            (Some(p @ Picker::Composer), Section::Feed) => self.view_picker(p),
            _ => none(),
        };
        let input = draft::editor(&self.feed_composer, "feed_composer", tr("What's new?", "Was gibt's Neues?"), (self.can_sign() && !self.feed_posting).then_some(Message::FeedComposer as fn(_) -> _), Message::PostNote, 12);
        let open = matches!(self.picker, Some(Picker::Composer));
        let compose: Element<'_, Message> = if self.can_sign() {
            column![
                picker,
                row![
                    button(icons::line(Line::Reactions, 21.0)).padding([8, 10]).style(style::row(open)).on_press(if open { Message::ClosePicker } else { Message::OpenPicker(Picker::Composer) }),
                    self.attach_button(),
                    input,
                    draft::enter_switch(Message::ToggleEnter),
                    button(text(tr("Post", "Posten")).size(13).font(style::MANROPE_BOLD))
                        .padding([10, 16])
                        .style(style::pill)
                        .on_press_maybe((!self.feed_composer.trim().is_empty() && !self.feed_posting).then_some(Message::PostNote)),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            ]
            .spacing(6)
            .into()
        } else {
            none()
        };
        let notice: Element<'_, Message> = match &self.notice {
            Some(n) => text(n).size(13).color(style::lilac()).into(),
            None => none(),
        };
        let pending = state.map(|s| s.pending.len()).unwrap_or(0);
        let pill: Element<'_, Message> = if pending > 0 {
            container(
                button(icons::labelled_bold(format!("▲ {pending} {}", tr("new", "neue")), 13.0))
                    .padding([6, 14])
                    .style(style::pill)
                    .on_press(Message::ShowPending),
            )
            .center_x(Length::Fill)
            .into()
        } else {
            none()
        };
        let top = column![notice, compose, pill].spacing(8).padding([12, 18]);

        let mut list = Column::new().spacing(6).padding([4, 18]);
        if tab == feed::Tab::Circle && self.contacts.is_none() {
            if !self.account_loaded {
                list = list.push(mascot::loading(tr("Loading your follow list…", "Deine Folgeliste wird geladen …")));
            } else if self.confirm_new_contacts {
                list = list.push(
                    container(
                        column![
                            text(tr("Only if you have never followed anyone with this key: a new list replaces any list that exists but was not found.",
                                    "Nur wenn du mit diesem Schlüssel noch nie jemandem gefolgt bist: Eine neue Liste ersetzt eine vorhandene, die nur nicht gefunden wurde."))
                                .size(13)
                                .color(style::lilac()),
                            row![
                                button(text(tr("Yes, create a new list", "Ja, neue Liste anlegen")).size(13)).padding([6, 12]).style(style::pill).on_press(Message::CreateContacts),
                                button(text(tr("Cancel", "Abbrechen")).size(13)).padding([6, 12]).style(style::ghost).on_press(Message::AskNewContacts(false)),
                            ]
                            .spacing(8),
                        ]
                        .spacing(8),
                    )
                    .padding(12)
                    .style(style::card),
                );
            } else {
                list = list.push(
                    column![
                        text(tr("No follow list found, so your circle is empty. Follow people from their profile card.",
                                "Keine Folgeliste gefunden, dein Kreis ist leer. Folge Leuten über ihre Profilkarte."))
                            .color(style::muted()),
                        button(text(tr("Start a new follow list…", "Neue Folgeliste anlegen …")).size(13)).padding([6, 12]).style(style::ghost).on_press_maybe(self.can_sign().then_some(Message::AskNewContacts(true))),
                    ]
                    .spacing(8),
                );
            }
        }
        let shown: Vec<&EventId> = state.map(|s| s.shown.iter().collect()).unwrap_or_default();
        let mut count = 0;
        let mut hidden = 0;
        for id in shown {
            let Some(event) = self.notes.get(id) else { continue };
            let note = feed::reposted(event);
            let inner = note.as_ref().unwrap_or(event);
            if !self.show_replies && feed::is_reply(inner) {
                continue;
            }
            // The circle is my choice already; "All" goes through the spam filter.
            if tab == feed::Tab::All && !self.passes_filter(inner) {
                hidden += 1;
                continue;
            }
            count += 1;
            if count > 300 {
                break;
            }
            list = list.push(self.note_card(event, note));
        }
        if hidden > 0 || self.show_filtered {
            let label = if self.show_filtered {
                tr("Showing everything (spam filter paused) · filter again", "Alles wird gezeigt (Spam-Filter pausiert) · wieder filtern").to_string()
            } else {
                format!("{hidden} {}", tr("hidden by the spam filter · show anyway", "vom Spam-Filter ausgeblendet · trotzdem zeigen"))
            };
            list = list.push(
                container(button(text(label).size(12).color(style::muted())).padding([4, 10]).style(style::ghost).on_press(Message::ShowFiltered(!self.show_filtered)))
                    .center_x(Length::Fill),
            );
        }
        if count == 0 && !(tab == feed::Tab::Circle && self.contacts.is_none()) {
            list = list.push(if state.is_some_and(|s| s.loaded) {
                text(tr("Nothing here yet.", "Hier ist noch nichts.")).color(style::muted()).into()
            } else {
                mascot::loading(tr("Loading notes…", "Notizen werden geladen …"))
            });
        }
        if count > 0 {
            let older = state.is_some_and(|s| s.loading_older);
            let exhausted = state.is_some_and(|s| s.exhausted);
            list = list.push(
                container(
                    button(text(if older { tr("Loading…", "Lädt …") } else if exhausted { tr("No older notes", "Keine älteren Notizen") } else { tr("Load older", "Ältere laden") }).size(13))
                        .padding([6, 14])
                        .style(style::ghost)
                        .on_press_maybe((!older && !exhausted).then_some(Message::LoadOlder)),
                )
                .center_x(Length::Fill)
                .padding(10),
            );
        }
        let notes = kinetic::lifted(
            vscroll(list).id("feed").on_scroll(move |v| Message::Scrolled(ScrollSpot::Feed(tab), v.absolute_offset().y)).height(Length::Fill).width(Length::Fill),
        );
        container(column![top, self.with_reading_button(notes)]).width(Length::Fill).height(Length::Fill).style(style::main_bg).into()
    }

    /// One note in a feed or thread. `inner` is the reposted note of a repost.
    /// Right click: menu; double click: thread (an article: the reader).
    /// A quoted note (nostr:note/nevent) inside a card: author, text, its
    /// pictures/videos; a click opens its thread.
    fn quote_card<'a>(&'a self, id: EventId) -> Element<'a, Message> {
        let Some(q) = self.quoted.get(&id).or_else(|| self.notes.get(&id)) else {
            let label = if self.quote_asked.contains(&id) { tr("Quoted note (loading or not found)", "Zitierte Notiz (lädt oder nicht gefunden)") } else { tr("Quoted note", "Zitierte Notiz") };
            return container(text(format!("❝ {label}")).size(12).color(style::muted())).padding([8, 12]).width(Length::Fill).style(style::card).into();
        };
        let q = feed::reposted(q).unwrap_or_else(|| q.clone());
        let mut col = Column::new().spacing(4);
        col = col.push(
            row![self.avatar(&q.pubkey, 20), text(self.name(&q.pubkey)).size(13).font(style::MANROPE_BOLD).color(style::person_color(&q.pubkey.to_bytes())), text(time_label(q.created_at)).size(11).color(style::muted())]
                .spacing(8)
                .align_y(Alignment::Center),
        );
        if let Some(title) = feed::article_title(&q) {
            col = col.push(text(title).size(14).font(style::MANROPE_BOLD));
        }
        let body = feed::without_quotes(&q.content);
        if feed::looks_like_script(&body) {
            col = col.push(text(tr("⚠ Contains script code (not run).", "⚠ Enthält Skript-Code (nicht ausgeführt).")).size(12).color(style::danger()));
        }
        if q.kind == Kind::LongFormTextNote {
            col = col.push(text(feed::article_summary(&q)).size(13).color(style::soft()));
        } else if !body.trim().is_empty() {
            let cut: String = body.chars().take(400).collect();
            let more = if body.chars().count() > 400 { "…" } else { "" };
            col = col.push(self.body_with_pictures(&format!("{}{more}", cut.trim_end()), &media::emoji_tags(&q)));
        }
        for url in feed::event_videos(&q) {
            col = col.push(self.video_card(&q, url));
        }
        let open = if q.kind == Kind::LongFormTextNote { Message::OpenReader(q.id, false) } else { Message::OpenThread(q.id) };
        mouse_area(container(col).padding([8, 12]).width(Length::Fill).style(style::card)).on_press(open).interaction(iced::mouse::Interaction::Pointer).into()
    }

    fn note_card<'a>(&'a self, event: &'a Event, inner: Option<Event>) -> Element<'a, Message> {
        self.note_card_in(event, inner, false)
    }

    /// `in_thread`: shown inside the thread panel (no "go to the thread" line).
    fn note_card_in<'a>(&'a self, event: &'a Event, inner: Option<Event>, in_thread: bool) -> Element<'a, Message> {
        let mut col = Column::new().spacing(4).width(Length::Fill);
        if inner.is_some() {
            col = col.push(
                mouse_area(icons::labelled_in(format!("🔁 {} {}", self.name(&event.pubkey), tr("reposted", "hat geteilt")), 12.0, style::muted()))
                    .on_press(Message::OpenUser(event.pubkey))
                    .on_right_press(Message::Context(Menu::User(event.pubkey))),
            );
        }
        let unknown_repost = inner.is_none() && event.kind == Kind::Repost;
        let mut note = inner.unwrap_or_else(|| event.clone());
        // A repost the card cannot show (other kind, broken signature): never
        // the raw JSON, a short line instead.
        if unknown_repost {
            let what = Event::from_json(&event.content).ok().map(|e| format!("kind {}", e.kind.as_u16())).unwrap_or_else(|| tr("a note", "eine Notiz").to_string());
            note.content = format!("🔁 {} ({what})", tr("Shared something this app cannot show", "Hat etwas geteilt, das diese App nicht zeigen kann"));
        }
        let author = note.pubkey;
        let article = note.kind == Kind::LongFormTextNote;
        let head = row![
            mouse_area(text(self.name(&author)).font(style::MANROPE_BOLD).color(style::person_color(&author.to_bytes())))
                .on_press(Message::OpenUser(author))
                .on_right_press(Message::Context(Menu::User(author)))
                .interaction(iced::mouse::Interaction::Pointer),
            text(time_label(note.created_at)).size(12).color(style::muted()),
        ]
        .spacing(8)
        .align_y(Alignment::Center);
        col = col.push(head);
        if feed::is_reply(&note) && !in_thread {
            // Who it answers (when that note is here), and a jump into the thread.
            let parent = feed::thread_refs(&note).1.and_then(|p| self.notes.get(&p).or_else(|| self.quoted.get(&p)));
            let label = match parent {
                Some(p) => format!("↪ {} {} · {}", tr("Reply to", "Antwort an"), self.name(&p.pubkey), tr("go to the thread", "zum Faden")),
                None => format!("↪ {} · {}", tr("Reply in a thread", "Antwort in einem Faden"), tr("go to the thread", "zum Faden")),
            };
            col = col.push(
                button(text(label).size(12).color(style::lilac()))
                    .padding([1, 0])
                    .style(style::ghost)
                    .on_press(Message::OpenThread(note.id)),
            );
        }
        let id = note.id;
        if article {
            col = col.push(self.article_preview(&note));
        } else {
            if feed::looks_like_script(&note.content) {
                col = col.push(
                    container(text(tr(
                        "⚠ This note contains script code: an attack on web apps that run it. Fujin Air never runs it; do not copy it into a browser.",
                        "⚠ Diese Notiz enthält Skript-Code: ein Angriff auf Web-Apps, die ihn ausführen. Fujin Air führt ihn nie aus; nicht in einen Browser kopieren.",
                    )).size(12).color(style::danger()))
                    .padding([6, 10])
                    .style(style::card),
                );
            }
            let quotes = feed::quoted_refs(&note.content);
            if !quotes.is_empty() {
                note.content = feed::without_quotes(&note.content);
            }
            if feed::is_video_kind(note.kind)
                && let Some(title) = feed::article_title(&note)
            {
                col = col.push(text(title).font(style::MANROPE_BOLD).size(15));
            }
            let emoji = media::emoji_tags(&note);
            // Long notes are cut; the reader shows them whole.
            let full = note.content.chars().count();
            if full > LONG_NOTE {
                let cut: String = note.content.chars().take(LONG_NOTE).collect();
                col = col.push(self.body_with_pictures(&format!("{}…", cut.trim_end()), &emoji));
                col = col.push(
                    button(text(tr("Read more", "Weiterlesen")).size(12).color(style::lilac())).padding([2, 0]).style(style::ghost).on_press(Message::OpenReader(id, false)),
                );
            } else {
                col = col.push(self.body_with_pictures(&note.content, &emoji));
            }
            if let Some(t) = self.translation_block(id) {
                col = col.push(t);
            }
            for url in feed::event_videos(&note) {
                col = col.push(self.video_card(&note, url));
            }
            for (q, _) in quotes {
                col = col.push(self.quote_card(q));
            }
        }

        let mine = self.my_reactions.get(&id);
        let reposted = self.reposted.contains(&id);
        let mut actions = row![].spacing(4).align_y(Alignment::Center);
        if article {
            actions = actions.push(button(icons::labelled(format!("📖 {}", tr("Read", "Lesen")), 12.0)).padding([2, 8]).style(style::ghost).on_press(Message::Media(media_ui::MediaMsg::Read(id))));
        } else {
            actions = actions.push(button(icons::labelled(format!("💬 {}", tr("Thread", "Faden")), 12.0)).padding([2, 8]).style(style::ghost).on_press(Message::OpenThread(id)));
        }
        if self.can_sign() {
            if !article {
                actions = actions.push(
                    button(icons::labelled(if reposted { "🔁 ✓" } else { "🔁" }, 12.0)).padding([2, 8]).style(style::row(reposted)).on_press_maybe((!reposted).then(|| Message::Repost(Box::new(note.clone())))),
                );
            }
            let like: Element<'a, Message> = match mine {
                Some((_, glyph)) => {
                    let face = self.reaction_face(&note, glyph, 14.0);
                    let tip = container(text(tr("Your reaction — click to take it back", "Deine Reaktion – klicken zum Zurücknehmen")).size(12)).padding(6).style(style::card);
                    let busy = self.unliking.contains(&id);
                    iced::widget::tooltip(
                        button(row![face, text(if busy { "…" } else { "✓" }).size(12)].spacing(4).align_y(Alignment::Center))
                            .padding([2, 8])
                            .style(style::row(true))
                            .on_press_maybe((!busy).then_some(Message::Unlike(id))),
                        tip,
                        iced::widget::tooltip::Position::Top,
                    )
                    .into()
                }
                None => button(icons::line(Line::Heart, 15.0)).padding([2, 8]).style(style::ghost).on_press(Message::Like(Box::new(note.clone()))).into(),
            };
            actions = actions.push(like);
        }
        actions = actions.push(
            iced::widget::tooltip(
                button(icons::line(Line::Expand, 15.0)).padding([2, 8]).style(style::ghost).on_press(Message::OpenReader(id, false)),
                container(text(tr("Show big, select text", "Groß anzeigen, Text markieren")).size(12)).padding(6).style(style::card),
                iced::widget::tooltip::Position::Top,
            ),
        );
        col = col.push(actions);
        let avatar = mouse_area(self.avatar(&author, 40))
            .on_press(Message::OpenUser(author))
            .on_right_press(Message::Context(Menu::User(author)))
            .interaction(iced::mouse::Interaction::Pointer);
        let card = container(row![avatar, col].spacing(12)).padding([10, 12]).style(style::card);
        mouse_area(card)
            .on_right_press(Message::Context(Menu::Note(Box::new(note.clone()))))
            .on_double_click(if article { Message::Media(media_ui::MediaMsg::Read(id)) } else { Message::OpenThread(id) })
            .into()
    }

    /// A reaction as shown: a custom emoji's picture (from the note's tags or
    /// ones I know), else the glyph; "+" (NIP-25 like) as 💜.
    fn reaction_face<'a>(&self, _note: &Event, glyph: &str, size: f32) -> Element<'a, Message> {
        if glyph.starts_with(':') && glyph.ends_with(':') && glyph.len() > 2 {
            let code = glyph.trim_matches(':');
            let url = self.reaction_emoji.get(glyph).cloned().or_else(|| self.known_emoji().iter().find(|(c, _)| *c == code).map(|(_, u)| u.to_string()));
            if let Some(handle) = url.as_deref().and_then(|u| self.picture(Fit::Emoji, u)) {
                return emoji_image(handle, size + 4.0);
            }
        }
        let shown = if glyph == "+" || glyph.is_empty() { "💜" } else { glyph };
        text(shown.to_string()).size(size).into()
    }

    /// An article in a feed: picture, title, summary.
    fn article_preview<'a>(&'a self, note: &Event) -> Element<'a, Message> {
        let mut col = Column::new().spacing(6);
        col = col.push(icons::labelled_in(format!("📰 {}", tr("Article", "Artikel")), 11.0, style::muted()));
        if let Some(handle) = feed::article_image(note).and_then(|u| self.picture(Fit::Inline, &u).cloned()) {
            col = col.push(container(image(handle).content_fit(iced::ContentFit::Cover).border_radius(8.0)).max_height(200).width(Length::Fill));
        }
        if let Some(title) = feed::article_title(note) {
            col = col.push(text(title).font(style::MANROPE_BOLD).size(18));
        }
        col = col.push(text(feed::article_summary(note)).size(14).color(style::muted()).wrapping(text::Wrapping::WordOrGlyph));
        mouse_area(col).on_press(Message::Media(media_ui::MediaMsg::Read(note.id))).interaction(iced::mouse::Interaction::Pointer).into()
    }

    /// A video link: its preview picture if the note has one, ▶ plays it in the system player.
    /// Videos that play by themselves (muted) right now: those in the open
    /// thread and in the reading view, not the one in the big player.
    fn inline_wanted(&self) -> Vec<String> {
        if !player::AVAILABLE {
            return Vec::new();
        }
        let mut notes: Vec<&Event> = Vec::new();
        if matches!(self.section, Section::Feed | Section::Profile)
            && let Some(root) = self.thread_root
        {
            notes.extend(std::iter::once(root).chain(self.thread_ids.iter().copied()).filter_map(|id| self.notes.get(&id)));
        }
        if self.section == Section::Reader
            && let Some(note) = self.media.reading.and_then(|id| self.notes.get(&id))
        {
            notes.push(note);
        }
        let playing = self.media.now.as_ref().map(|t| t.url.as_str());
        let mut urls: Vec<String> = Vec::new();
        for n in notes {
            for u in feed::event_videos(n) {
                if Some(u.as_str()) != playing && !urls.contains(&u) && !feed::is_video_page(&u) {
                    urls.push(u);
                }
            }
        }
        // Videos in the feed that are on screen, like on the phone (also while
        // the big player or the video window plays something else).
        if matches!(self.section, Section::Feed | Section::Profile) && !self.settings.feed_videos_still {
            // Only cards of the list shown now: a tab switch drops old cards
            // without telling, and their videos would take the free places.
            let ids: Vec<EventId> = match self.section {
                Section::Feed => self.feeds.get(&self.feed_tab).map(|f| f.shown.iter().take(200).copied().collect()).unwrap_or_default(),
                _ => self.media.profile_notes.iter().take(200).copied().collect(),
            };
            let mut here: HashSet<String> = HashSet::new();
            for e in ids.iter().filter_map(|id| self.notes.get(id)) {
                let note = feed::reposted(e).unwrap_or_else(|| e.clone());
                here.extend(feed::event_videos(&note));
                for (q, _) in feed::quoted_refs(&note.content) {
                    if let Some(qe) = self.quoted.get(&q).or_else(|| self.notes.get(&q)) {
                        here.extend(feed::event_videos(qe));
                    }
                }
            }
            for u in &self.feed_videos {
                if here.contains(u) && Some(u.as_str()) != playing && !urls.contains(u) && !feed::is_video_page(u) {
                    urls.push(u.clone());
                }
            }
        }
        urls.truncate(inline_video::MAX);
        urls
    }

    fn video_card<'a>(&'a self, note: &Event, url: String) -> Element<'a, Message> {
        let mut card = self.video_card_inner(note, url.clone());
        if media::can_save_video(&url) {
            // In the corner of the picture, above its click.
            let save = container(self.save_video_button(&url, 16.0, iced::Color::WHITE)).style(|_: &Theme| style::chip_solid(iced::Color { a: 0.55, ..iced::Color::BLACK }));
            card = iced::widget::stack![card, container(save).width(Length::Fill).align_x(Alignment::End).padding(8)].into();
        }
        if !player::AVAILABLE && feed::youtube_id(&url).is_none() {
            return card;
        }
        // Tells when the card comes into view and leaves it (feed autoplay, YouTube previews).
        iced::widget::sensor(card).on_show({
            let url = url.clone();
            move |_| Message::VideoSeen(url.clone(), true)
        })
        .on_hide(Message::VideoSeen(url, false))
        .into()
    }

    /// Saves a video as a file; while it runs: how far it is, a click stops it.
    pub fn save_video_button<'a>(&self, url: &str, size: f32, color: iced::Color) -> Element<'a, Message> {
        let (face, tip): (Element<'a, Message>, _) = match self.video_saves.get(url) {
            None => (icons::line_in(Line::Save, size, color), tr("Save video", "Video speichern")),
            Some((p, _)) => {
                let far = p.map_or("…".to_string(), |p| format!("{:.0} %", p * 100.0));
                (text(format!("{far} ×")).size(12).color(color).font(style::MANROPE_BOLD).into(), tr("Saving the video. Click: stop", "Video wird gespeichert. Klick: abbrechen"))
            }
        };
        ui::tip_below(button(face).padding([4, 7]).style(style::icon_button).on_press(Message::SaveVideo(url.to_string())).into(), tip.to_string())
    }

    fn video_card_inner<'a>(&'a self, note: &Event, url: String) -> Element<'a, Message> {
        // Playing muted already (thread, reader): the moving picture itself.
        if let Some((_, frame)) = self.inline_frames.get(&url) {
            let badge = container(icons::line(Line::SoundOff, 15.0)).padding([3, 7]).style(|_: &Theme| style::chip_solid(iced::Color { a: 0.55, ..iced::Color::BLACK }));
            let face = iced::widget::stack![
                container(image(frame.clone()).content_fit(iced::ContentFit::Contain).border_radius(8.0)).max_width(420).max_height(300),
                container(badge).padding(8),
            ];
            let tip = container(text(tr("Click: play with sound", "Klick: mit Ton abspielen")).size(12)).padding(6).style(style::card);
            return iced::widget::tooltip(
                mouse_area(face).on_press(Message::OpenVideo(url)).interaction(iced::mouse::Interaction::Pointer),
                tip,
                iced::widget::tooltip::Position::Top,
            )
            .into();
        }
        if let Some(id) = feed::youtube_id(&url).filter(|_| !self.settings.youtube_plain) {
            return self.youtube_card(id.to_string(), url);
        }
        let name = url.split(['?', '#']).next().unwrap_or("").rsplit('/').next().unwrap_or("").to_string();
        let preview: Element<'a, Message> = match feed::video_preview(note, &url).and_then(|u| self.picture(Fit::Inline, &u).cloned()) {
            Some(handle) => iced::widget::stack![
                container(image(handle).content_fit(iced::ContentFit::Cover).border_radius(8.0)).max_width(360).max_height(220),
                container(text("▶").size(42).color(iced::Color::WHITE)).center(Length::Fill),
            ]
            .into(),
            None => container(
                row![
                    text("▶").size(28).color(style::lilac()),
                    column![
                        text(feed::video_site(&url).map(|s| format!("{s} · {}", tr("opens in the browser", "öffnet im Browser"))).unwrap_or_else(|| tr("Video", "Video").to_string())).font(style::MANROPE_BOLD).size(14),
                        clip1(text(if feed::is_video_page(&url) { url.split("://").nth(1).unwrap_or(&url).to_string() } else { name }).size(12).color(style::muted()).wrapping(text::Wrapping::None))
                    ]
                ]
                    .spacing(12)
                    .align_y(Alignment::Center),
            )
            .padding([12, 16])
            .width(Length::Fixed(320.0))
            .style(style::card)
            .into(),
        };
        let tip = container(text(tr("Play (opens your video player or browser)", "Abspielen (öffnet deinen Videoplayer oder Browser)")).size(12)).padding(6).style(style::card);
        iced::widget::tooltip(
            mouse_area(preview).on_press(Message::OpenVideo(url)).interaction(iced::mouse::Interaction::Pointer),
            tip,
            iced::widget::tooltip::Position::Top,
        )
        .into()
    }

    /// A YouTube link with picture, title and channel; a click opens the browser.
    /// The size is fixed, so nothing jumps when the picture arrives.
    fn youtube_card<'a>(&'a self, id: String, url: String) -> Element<'a, Message> {
        const W: f32 = 360.0;
        const H: f32 = 202.0;
        let face: Element<'a, Message> = match self.picture(Fit::Inline, &feed::youtube_picture(&id)) {
            Some(handle) => image(handle.clone()).content_fit(iced::ContentFit::Cover).width(W).height(H).into(),
            None => space().width(W).height(H).into(),
        };
        let play = container(text("▶").size(24).color(iced::Color::WHITE))
            .padding([8, 18])
            .style(|_: &Theme| style::chip_solid(iced::Color { a: 0.6, ..iced::Color::BLACK }));
        let (title, channel) = self.youtube.get(&id).and_then(|t| t.as_ref()).map_or(("YouTube", ""), |(t, c)| (t.as_str(), c.as_str()));
        let opens = tr("opens in the browser", "öffnet im Browser");
        let line = if channel.is_empty() { format!("YouTube · {opens}") } else { format!("YouTube · {channel} · {opens}") };
        let card = column![
            iced::widget::stack![face, container(play).center(Length::Fill)].width(W).height(H),
            container(
                column![
                    clip1(text(title.to_string()).font(style::MANROPE_BOLD).size(14).wrapping(text::Wrapping::None)),
                    clip1(text(line).size(12).color(style::muted()).wrapping(text::Wrapping::None)),
                ]
                .spacing(2)
            )
            .padding([8, 12]),
        ];
        mouse_area(container(card).width(W).clip(true).style(style::card)).on_press(Message::OpenVideo(url)).interaction(iced::mouse::Interaction::Pointer).into()
    }

    /// The open thread on the right.
    fn view_thread(&self) -> Element<'_, Message> {
        let mut col = Column::new().spacing(8).padding([12, 14]);
        col = col.push(
            row![
                text(tr("Thread", "Faden")).font(style::MANROPE_BOLD).size(16).width(Length::Fill),
                button(icons::line(Line::Close, 15.0)).style(style::ghost).on_press(Message::CloseThread),
            ]
            .align_y(Alignment::Center),
        );
        match self.thread_root.and_then(|r| self.notes.get(&r)) {
            Some(root) => col = col.push(self.note_card_in(root, None, true)),
            None => col = col.push(mascot::loading(tr("Loading the start of the thread…", "Anfang des Fadens wird geladen …"))),
        }
        if self.thread_ids.is_empty() {
            col = col.push(text(tr("No replies yet.", "Noch keine Antworten.")).size(13).color(style::muted()));
        }
        let mut hidden = 0;
        for id in &self.thread_ids {
            if let Some(e) = self.notes.get(id) {
                if !self.passes_filter(e) {
                    hidden += 1;
                    continue;
                }
                let parent = feed::thread_refs(e).1.filter(|p| Some(*p) != self.thread_root).and_then(|p| self.notes.get(&p));
                let mut entry = Column::new().spacing(2);
                if let Some(p) = parent {
                    entry = entry.push(icons::labelled_in(format!("↪ {}: {}", self.name(&p.pubkey), excerpt(&self.plain_text(&p.content), 50)), 11.0, style::muted()));
                }
                let entry = entry.push(self.note_card_in(e, None, true));
                // The reply the thread was opened from: marked.
                if self.thread_target == Some(*id) && self.thread_root != Some(*id) {
                    col = col.push(container(entry).padding(4).style(|_: &Theme| container::Style {
                        border: iced::Border { radius: 12.0.into(), width: 2.0, color: style::lilac() },
                        ..Default::default()
                    }));
                } else {
                    col = col.push(entry);
                }
            }
        }
        if hidden > 0 || (self.show_filtered && !self.thread_ids.is_empty()) {
            let label = if self.show_filtered {
                tr("Filter again", "Wieder filtern").to_string()
            } else {
                format!("{hidden} {}", tr("replies hidden by the spam filter · show", "Antworten vom Spam-Filter ausgeblendet · zeigen"))
            };
            col = col.push(button(text(label).size(12).color(style::muted())).padding([4, 8]).style(style::ghost).on_press(Message::ShowFiltered(!self.show_filtered)));
        }
        let target_name = self.thread_target.and_then(|t| self.notes.get(&t)).map(|e| self.name(&e.pubkey)).unwrap_or_default();
        let input = draft::editor(&self.thread_composer, "thread_composer", format!("{} {target_name}", tr("Reply to", "Antwort an")), (self.can_sign() && !self.thread_sending).then_some(Message::ThreadComposer as fn(_) -> _), Message::SendThreadReply, 10);
        // Emoji and GIFs (picker above the input), upload, send.
        let open = matches!(self.picker, Some(Picker::Thread));
        let picker: Element<'_, Message> = match &self.picker {
            Some(p @ Picker::Thread) => self.view_picker(p),
            _ => container(Column::new()).into(),
        };
        let attach = self.attach_for(true, 16.0, [6, 8]);
        let bottom: Element<'_, Message> = if self.can_sign() {
            column![
                picker,
                row![
                    button(icons::line(Line::Reactions, 18.0)).padding([6, 8]).style(style::row(open)).on_press(if open { Message::ClosePicker } else { Message::OpenPicker(Picker::Thread) }),
                    attach,
                    input,
                    draft::enter_switch(Message::ToggleEnter),
                    button(icons::line(Line::Send, 16.0))
                        .padding([8, 12])
                        .style(style::pill)
                        .on_press_maybe((!self.thread_composer.trim().is_empty() && !self.thread_sending).then_some(Message::SendThreadReply)),
                ]
                .spacing(4)
                .align_y(Alignment::Center),
            ]
            .spacing(6)
            .padding([10, 14])
            .into()
        } else {
            container(Column::new()).into()
        };
        container(column![kinetic::kinetic(vscroll(col).id("thread_scroll").height(Length::Fill)), bottom]).width(self.thread_width()).height(Length::Fill).style(style::panel_bg).into()
    }

    /// Conversations, newest first.
    fn view_dm_list(&self) -> Element<'_, Message> {
        if self.settings.side_hidden {
            let mut peers: Vec<(&PublicKey, &Vec<Dm>)> = self.dms.iter().filter(|(p, _)| !self.muted.contains(p)).collect();
            peers.sort_by_key(|(_, l)| std::cmp::Reverse(l.last().map(|m| m.at).unwrap_or(Timestamp::from(0))));
            let mut slim = Column::new().push(self.view_mailboxes(true));
            for (peer, _) in peers.into_iter().take(300) {
                let face = container(self.avatar(peer, 32)).center(Length::Fill);
                slim = slim.push(ui::slim_entry(face.into(), self.name(peer), self.dm_peer.as_ref() == Some(peer), self.dm_unread(peer), Message::OpenDm(*peer)));
            }
            return self.slim_side(slim);
        }
        let mut col = Column::new().spacing(2).padding([12, 10]);
        col = col.push(row![text(tr("Direct messages", "Direktnachrichten")).font(style::MANROPE_BOLD).size(16).width(Length::Fill), self.side_toggle()].align_y(Alignment::Center)).push(space().height(6));
        if let Some(boxes) = self.view_mailboxes(false) {
            col = col.push(boxes).push(space().height(8));
        }
        if self.mailbox().is_some() && !self.mail_can_sign() {
            col = col.push(text(tr("This account is not signed in yet.", "Dieses Konto ist noch nicht angemeldet.")).size(13).color(style::muted()));
        } else if !self.mail_can_sign() {
            col = col.push(text(tr("Direct messages need your nsec: they are encrypted for your key.", "Direktnachrichten brauchen deinen nsec: sie sind für deinen Schlüssel verschlüsselt.")).size(13).color(style::muted()));
        } else {
            col = col.push(
                text_input(tr("New: npub or name", "Neu: npub oder Name"), &self.dm_new)
                    .on_input(Message::DmNewInput)
                    .on_submit(Message::DmNewSubmit)
                    .padding(8)
                    .style(style::input),
            );
            if (self.account_loaded || self.mailbox().is_some()) && self.mail_relays().0.is_empty() {
                col = col.push(space().height(6)).push(
                    container(
                        column![
                            text(tr("You have no DM inbox (kind 10050) yet, so others' apps do not know where to send you messages.",
                                    "Du hast noch kein DM-Postfach (Kind 10050). Andere Apps wissen dann nicht, wohin sie dir schreiben sollen."))
                                .size(12)
                                .color(style::lilac()),
                            button(text(tr("Set up (your read relays)", "Einrichten (deine Lese-Relays)")).size(12)).padding([4, 10]).style(style::ghost).on_press(Message::SetupInbox),
                        ]
                        .spacing(6),
                    )
                    .padding(10)
                    .style(style::card),
                );
            }
            col = col.push(space().height(8));
            let mut peers: Vec<(&PublicKey, &Vec<Dm>)> = self.dms.iter().filter(|(p, _)| !self.muted.contains(p)).collect();
            peers.sort_by_key(|(_, l)| std::cmp::Reverse(l.last().map(|m| m.at).unwrap_or(Timestamp::from(0))));
            if peers.is_empty() {
                col = col.push(if self.dm_loading {
                    mascot::loading_small(tr("Loading messages…", "Nachrichten werden geladen …"))
                } else {
                    container(text(tr("No conversations yet.", "Noch keine Unterhaltungen.")).size(13).color(style::muted())).padding([4, 8]).into()
                });
            }
            for (peer, list) in peers.into_iter().take(300) {
                let unread = self.dm_unread(peer);
                let last = list.last().map(|m| {
                    let who = if m.from_me { format!("{}: ", tr("You", "Du")) } else { String::new() };
                    format!("{who}{}", excerpt(&self.plain_text(&m.text), 40))
                });
                let mut name = text(self.name(peer)).size(14).wrapping(text::Wrapping::None);
                if unread > 0 {
                    name = name.font(style::MANROPE_BOLD);
                }
                let mut line = row![
                    self.avatar(peer, 34),
                    column![clip1(name), clip1(text(last.unwrap_or_default()).size(12).color(style::muted()).wrapping(text::Wrapping::None))].width(Length::Fill),
                ]
                .spacing(10)
                .align_y(Alignment::Center);
                if unread > 0 {
                    line = line.push(badge(unread, true));
                }
                let selected = self.dm_peer.as_ref() == Some(peer);
                col = col.push(button(line).width(Length::Fill).padding([6, 8]).style(style::row(selected)).on_press(Message::OpenDm(*peer)));
            }
        }
        container(column![kinetic::kinetic(vscroll(col).height(Length::Fill)), self.view_mini_player(), self.view_call_panel(), self.view_footer()]).width(ui::SIDE).height(Length::Fill).style(style::panel_bg).into()
    }

    /// One conversation.
    /// The short line of a message's route: me ››› relay ››› them, with ticks;
    /// a click opens the details. The arrows run while it is on its way.
    fn view_route_line(&self, m: &Dm, peer: PublicKey) -> Element<'_, Message> {
        let route = self.routes.get(&m.id);
        let ticks = route.and_then(|r| r.ticks());
        let sending = m.state == DmState::Sending || ticks == Some(dm_route::Ticks::Sending);
        let ok = iced::Color::from_rgb8(0x3d, 0xd6, 0x8c);
        let color = match (&m.state, ticks) {
            (DmState::Failed(_), _) | (_, Some(dm_route::Ticks::Failed)) => style::danger(),
            (_, Some(dm_route::Ticks::Delivered)) => ok,
            _ if m.from_me => style::look().accent,
            _ => style::muted(),
        };
        let relays: Vec<&str> = route.map(|r| r.shown_relays()).unwrap_or_default();
        let middle = match relays.first() {
            Some(first) if relays.len() > 1 => format!("{} +{}", dm_route::host(first), relays.len() - 1),
            Some(first) => dm_route::host(first).to_string(),
            None if m.legacy => "NIP-04".into(),
            None if sending => tr("on its way", "unterwegs").into(),
            None => tr("route unknown", "Weg unbekannt").into(),
        };
        // Three chevrons; while sending a light runs through them.
        let step = (self.anim_ms / 140) % 3;
        let arrows = |c: iced::Color| -> Element<'_, Message> {
            let mut r = row![].spacing(0);
            for i in 0..3u64 {
                let lit = !sending || i == step;
                let col = if lit { c } else { iced::Color { a: 0.3, ..c } };
                r = r.push(text("›").size(13).font(style::MANROPE_BOLD).color(col));
            }
            r.into()
        };
        let me_label = tr("You", "Du");
        let (left, right) = if m.from_me { (me_label.to_string(), self.name(&peer)) } else { (self.name(&peer), me_label.to_string()) };
        let tick: Element<'_, Message> = match (&m.state, ticks) {
            (DmState::Failed(_), _) | (_, Some(dm_route::Ticks::Failed)) => text("!").size(12).font(style::MANROPE_BOLD).color(style::danger()).into(),
            (_, Some(dm_route::Ticks::Delivered)) => text("✓✓").size(12).color(ok).into(),
            (_, Some(dm_route::Ticks::Sent)) => text("✓").size(12).color(style::muted()).into(),
            _ if sending && m.from_me => text("◷").size(12).color(style::muted()).into(),
            _ => Column::new().into(),
        };
        let open = self.route_open.contains(&m.id);
        let line = row![
            text("🔒").size(10),
            text(left).size(11).color(style::muted()),
            arrows(color),
            text(middle).size(11).font(iced::Font::MONOSPACE).color(color),
            arrows(color),
            text(right).size(11).color(style::muted()),
            tick,
            text(if open { "▴" } else { "▾" }).size(10).color(style::muted()),
        ]
        .spacing(4)
        .align_y(Alignment::Center);
        button(line).padding([1, 4]).style(style::ghost).on_press(Message::RouteToggle(m.id)).into()
    }

    /// The opened route: each relay's answer, their inbox, my copy, a check.
    fn view_route_details(&self, m: &Dm, peer: PublicKey) -> Element<'_, Message> {
        let ok = iced::Color::from_rgb8(0x3d, 0xd6, 0x8c);
        let mut col = Column::new().spacing(3);
        col = col.push(text(tr("Route of this message", "Weg dieser Nachricht")).size(12).font(style::MANROPE_BOLD));
        col = col.push(
            text(if m.legacy {
                tr("Old encryption (NIP-04): relays can see who writes to whom.", "Alte Verschlüsselung (NIP-04): Relays sehen, wer wem schreibt.")
            } else {
                tr("End-to-end encrypted (NIP-17): sealed and gift-wrapped (NIP-59, NIP-44). Relays see a random sender key, not who wrote it.",
                   "Ende-zu-Ende verschlüsselt (NIP-17): versiegelt und als Geschenk verpackt (NIP-59, NIP-44). Relays sehen einen zufälligen Absender-Schlüssel, nicht wer geschrieben hat.")
            })
            .size(11)
            .color(style::muted()),
        );
        let time = |secs: u64| chrono::DateTime::from_timestamp(secs as i64, 0).map(|t| t.with_timezone(&chrono::Local).format("%H:%M:%S").to_string()).unwrap_or_default();
        let hop_row = |h: &Hop, inbox: bool| -> Element<'_, Message> {
            let (mark, label, c) = if h.present == Some(true) {
                ("✓✓", tr("is there (checked)", "liegt bereit (geprüft)").to_string(), ok)
            } else if h.ok == Some(true) {
                ("✓", match h.ms { Some(ms) => format!("{} {ms} ms", tr("accepted in", "angenommen in")), None => tr("accepted", "angenommen").into() }, ok)
            } else if h.ok == Some(false) {
                ("✗", h.error.clone().unwrap_or_else(|| tr("refused", "abgelehnt").into()), style::danger())
            } else if h.present == Some(false) {
                ("?", tr("not found on this relay", "auf diesem Relay nicht gefunden").into(), style::danger())
            } else if let Some(e) = &h.error {
                ("·", e.clone(), style::muted())
            } else {
                ("…", tr("waiting for an answer…", "wartet auf Antwort …").into(), style::look().accent)
            };
            let mut name = row![text(dm_route::host(&h.relay).to_string()).size(12).font(iced::Font::MONOSPACE)].spacing(6).align_y(Alignment::Center);
            if inbox {
                name = name.push(text(tr("inbox", "Postfach")).size(10).color(style::look().accent));
            }
            row![
                container(text(mark).size(12).font(style::MANROPE_BOLD).color(c)).width(22),
                column![name, text(label).size(11).color(c)].spacing(0),
            ]
            .spacing(6)
            .into()
        };
        match self.routes.get(&m.id) {
            None => col = col.push(text(tr("This message arrived before Fujin Air recorded routes.", "Diese Nachricht kam an, bevor Fujin Air Wege aufgezeichnet hat.")).size(11).color(style::muted())),
            Some(r) if r.out => {
                let who = self.name(&peer);
                col = col.push(
                    text(if r.from_10050 {
                        format!("{} {who} ({}):", tr("To the message inbox of", "In das Nachrichten-Postfach von"), tr("relay list, kind 10050", "Relay-Liste, kind 10050"))
                    } else {
                        format!("{who} {}", tr("has no message inbox (kind 10050), so it went to general relays:", "hat kein Nachrichten-Postfach (kind 10050), deshalb ging sie an allgemeine Relays:"))
                    })
                    .size(11)
                    .font(style::MANROPE_BOLD)
                    .color(style::muted()),
                );
                for h in &r.to_peer {
                    col = col.push(hop_row(h, r.from_10050 && r.peer_inbox.contains(&h.relay)));
                }
                if !r.to_me.is_empty() {
                    let n = r.to_me.iter().filter(|h| h.ok == Some(true) || h.present == Some(true)).count();
                    col = col.push(text(format!("{} {n} / {}", tr("Your own copy (for your other devices):", "Deine eigene Kopie (für deine anderen Geräte):"), r.to_me.len())).size(11).font(style::MANROPE_BOLD).color(style::muted()));
                    for h in &r.to_me {
                        col = col.push(hop_row(h, false));
                    }
                }
                let mut info = format!("{} {}", tr("sent", "gesendet"), time(r.at));
                if let Some(c) = r.checked_at {
                    info.push_str(&format!(" · {} {}", tr("last checked", "zuletzt geprüft"), time(c)));
                }
                col = col.push(text(info).size(10).font(iced::Font::MONOSPACE).color(style::muted()));
                let mut actions = row![].spacing(8);
                if r.wrap.is_some() {
                    let busy = self.route_checking.contains(&m.id);
                    actions = actions.push(
                        button(text(if busy { tr("Checking…", "Prüft …") } else { tr("Check delivery", "Zustellung prüfen") }).size(12))
                            .padding([3, 10])
                            .style(style::ghost_box)
                            .on_press_maybe((!busy).then_some(Message::RouteCheck(m.id))),
                    );
                }
                if matches!(m.state, DmState::Failed(_)) && self.dm_outbox.contains_key(&m.id) {
                    actions = actions.push(button(text(tr("Send again", "Erneut senden")).size(12).color(style::danger())).padding([3, 10]).style(style::ghost_box).on_press(Message::RetryDm(m.id)));
                }
                col = col.push(actions);
                col = col.push(
                    text(format!(
                        "{} {who}{}",
                        tr("Nostr has no read receipts: ✓ means a relay took it, ✓✓ that one of the inbox relays of", "Nostr kennt keine Lesebestätigung: ✓ heißt, ein Relay hat sie angenommen, ✓✓, dass eines der Postfach-Relays von"),
                        tr(" has it. Whether it was read, nobody can tell.", " sie hat. Ob sie gelesen wurde, kann niemand sagen.")
                    ))
                    .size(10)
                    .color(style::muted()),
                );
            }
            Some(r) => {
                col = col.push(text(format!("{} {} {}", tr("Came in through", "Kam über"), r.seen_on.len(), tr("relay(s):", "Relay(s):"))).size(11).font(style::MANROPE_BOLD).color(style::muted()));
                for relay in &r.seen_on {
                    col = col.push(row![container(text("↓").size(12).color(ok)).width(22), text(dm_route::host(relay).to_string()).size(12).font(iced::Font::MONOSPACE)].spacing(6));
                }
                col = col.push(text(format!("{} {}", tr("first seen", "zuerst gesehen"), time(r.at))).size(10).font(iced::Font::MONOSPACE).color(style::muted()));
            }
        }
        if let Some(w) = self.routes.get(&m.id).and_then(|r| r.wrap.clone().or(r.own_wrap.clone())) {
            col = col.push(text(format!("{} {}…", tr("envelope", "Umschlag"), &w[..16.min(w.len())])).size(10).font(iced::Font::MONOSPACE).color(style::muted()));
        }
        container(col).padding(10).max_width(560).style(style::card).into()
    }

    /// A file of a private message: the picture itself, or a card to open or save it.
    fn view_dm_file<'a>(&'a self, f: &'a DmFile) -> Element<'a, Message> {
        let state = self.dm_files.get(&f.url);
        let size = f.size.map(|b| if b < 1024 * 1024 { format!("{} KB", b / 1024) } else { format!("{:.1} MB", b as f64 / 1048576.0) }).unwrap_or_default();
        if f.is_image() {
            return match state {
                Some(FileState::Ready(path)) => {
                    let (w, h) = f.dim.unwrap_or((400, 300));
                    let width = (w as f32).min(360.0);
                    let height = width * h.max(1) as f32 / w.max(1) as f32;
                    let pic = iced::widget::image(iced::widget::image::Handle::from_path(path)).width(width).height(height.min(420.0));
                    let mut stack = iced::widget::stack![pic];
                    stack = stack.push(container(text("🔒").size(11)).padding(4));
                    mouse_area(stack).on_press(Message::DmFileLoaded(f.url.clone(), true, Ok(path.clone()))).interaction(iced::mouse::Interaction::Pointer).into()
                }
                Some(FileState::Loading) => text(format!("🔒 {} …", tr("loading and decrypting", "lädt und entschlüsselt"))).size(13).color(style::muted()).into(),
                Some(FileState::Failed(e)) => row![
                    text(format!("{} {e}", tr("Could not open:", "Öffnen fehlgeschlagen:"))).size(12).color(style::danger()),
                    button(text(tr("Try again", "Erneut")).size(12)).padding([2, 8]).style(style::ghost_box).on_press(Message::DmFileLoad(f.clone())),
                ]
                .spacing(8)
                .into(),
                None => button(icons::labelled(format!("🖼️ {} · {size}", tr("Show picture", "Bild anzeigen")), 13.0)).padding([4, 10]).style(style::ghost_box).on_press(Message::DmFileLoad(f.clone())).into(),
            };
        }
        let mut info = column![
            text(f.label()).size(14).font(style::MANROPE_BOLD),
            text([f.mime.as_str(), size.as_str(), "🔒"].iter().filter(|s| !s.is_empty()).cloned().collect::<Vec<_>>().join(" · ")).size(11).color(style::muted()),
        ]
        .spacing(2);
        if let Some(FileState::Failed(e)) = state {
            info = info.push(text(format!("{} {e}", tr("Could not open:", "Öffnen fehlgeschlagen:"))).size(11).color(style::danger()));
        }
        let busy = matches!(state, Some(FileState::Loading));
        let open = match state {
            Some(FileState::Ready(path)) => Message::DmFileLoaded(f.url.clone(), true, Ok(path.clone())),
            _ => Message::DmFileLoad(f.clone()),
        };
        info = info.push(
            row![
                button(text(if busy { tr("Loading…", "Lädt …") } else { tr("Open", "Öffnen") }).size(12)).padding([3, 10]).style(style::ghost_box).on_press_maybe((!busy).then_some(open)),
                button(text(tr("Save as…", "Speichern unter …")).size(12)).padding([3, 10]).style(style::ghost_box).on_press(Message::DmFileSave(f.clone())),
            ]
            .spacing(8),
        );
        container(row![text(match f.mime.as_str() { "application/pdf" => "📄", m if m.starts_with("video/") => "🎬", m if m.starts_with("audio/") => "🎵", _ => "📎" }).size(30), info].spacing(10).align_y(Alignment::Center))
            .padding(10)
            .max_width(420)
            .style(style::card)
            .into()
    }

    /// A message of only emojis: large, each moving its own way.
    fn view_jumbo(&self, emojis: Vec<String>) -> Element<'_, Message> {
        let base = match emojis.len() { 1 => 52.0, 2 => 44.0, _ => 38.0 };
        let mut r = row![].spacing(4);
        for (i, e) in emojis.into_iter().enumerate() {
            let motion = dm_route::motion_of(&e);
            let (grow, dx, dy) = dm_route::pose(motion, self.anim_ms, i as u64 * 180);
            let pad_left = (12.0 + dx).max(0.0);
            let pad_top = (24.0 - dy).max(0.0);
            r = r.push(
                container(text(e).size(base + grow).shaping(iced::widget::text::Shaping::Advanced))
                    .padding(iced::Padding { top: pad_top, left: pad_left, right: 0.0, bottom: 0.0 })
                    .width(base * 1.6 + 30.0)
                    .height(base * 1.4 + 40.0),
            );
        }
        r.into()
    }

    fn view_dm_chat(&self) -> Element<'_, Message> {
        let Some(peer) = self.dm_peer else {
            return container(
                column![
                    svg(style::mark()).width(120).height(120),
                    text(tr("Pick a conversation, or start one with an npub.", "Wähle eine Unterhaltung oder beginne eine mit einem npub.")).color(style::muted()),
                ]
                .spacing(14)
                .align_x(Alignment::Center),
            )
            .center(Length::Fill)
            .style(style::main_bg)
            .into();
        };
        let mut ident = column![
            mouse_area(text(self.name(&peer)).font(style::MANROPE_BOLD).size(17)).on_press(Message::OpenUser(peer)).interaction(iced::mouse::Interaction::Pointer),
            text(format!("{} · {}", short_npub(&peer), tr("end-to-end encrypted (NIP-17)", "Ende-zu-Ende verschlüsselt (NIP-17)"))).size(12).color(style::muted()),
        ];
        // Which of my accounts is talking here.
        if !self.mail.extras.is_empty()
            && let Some(me) = self.mail_me()
        {
            ident = ident.push(text(format!("{} {}", tr("You write as", "Du schreibst als"), self.account_name(&me))).size(12).color(style::lilac()));
        }
        if self.dm_peer_typing.is_some_and(|(p, until)| p == peer && std::time::Instant::now() < until) {
            ident = ident.push(text(format!("{} {}", self.name(&peer), tr("is typing…", "tippt …"))).size(12).color(style::lilac()));
        }
        let header = container(
            row![
                mouse_area(self.avatar(&peer, 36)).on_press(Message::OpenUser(peer)).interaction(iced::mouse::Interaction::Pointer),
                ident.width(Length::Fill),
            ]
            // Before the phone, which then stays where it was clicked.
            .push(self.share_button().filter(|_| self.mailbox().is_none() && self.call.target.as_ref().is_some_and(|t| matches!(t, call_ui::CallTarget::Direct { peer: p, .. } if *p == peer))))
            // Calls are the main account's.
            .push(self.mailbox().is_none().then(|| self.dm_call_button(peer)))
            .spacing(12)
            .align_y(Alignment::Center),
        )
        .padding([12, 18])
        .width(Length::Fill)
        .style(style::header_bg);

        let list = self.dms.get(&peer).map(Vec::as_slice).unwrap_or(&[]);
        let mut col = Column::new().spacing(2).padding([12, 18]);
        if list.is_empty() {
            col = col.push(text(tr("No messages yet. Say hello!", "Noch keine Nachrichten. Sag hallo!")).color(style::muted()));
        }
        let me = self.mail_me();
        let mut prev: Option<&Dm> = None;
        for m in list {
            let grouped = prev.is_some_and(|p| p.from_me == m.from_me && m.at.as_secs().saturating_sub(p.at.as_secs()) < 300) && m.reply_to.is_none();
            let author = if m.from_me { me.unwrap_or(peer) } else { peer };
            let hovered = self.hovered == Some(m.id);
            let mut tools = row![].spacing(2).align_y(Alignment::Center);
            if self.mail_can_sign() && !m.legacy {
                tools = tools
                    .push(button(icons::line(Line::Heart, 14.0)).padding([0, 6]).style(style::ghost).on_press(Message::DmReact(m.id, "💜".into(), None)))
                    .push(button(text("+😊").size(12)).padding([0, 6]).style(style::ghost).on_press(Message::OpenPicker(Picker::DmReact(m.id))))
                    .push(button(text(tr("Reply", "Antworten")).size(12)).padding([0, 8]).style(style::ghost).on_press(Message::DmReply(m.id)));
            }
            tools = tools.push(button(icons::line(Line::World, 14.0)).padding([0, 6]).style(style::ghost).on_press(Message::Translate(m.id, m.text.clone())));
            let mut body = Column::new().spacing(3).width(Length::Fill);
            let mut floating: Option<Element<'_, Message>> = None;
            if !grouped {
                let mut head = row![
                    text(self.name(&author)).font(style::MANROPE_BOLD).color(style::person_color(&author.to_bytes())),
                    text(time_label(m.at)).size(12).color(style::muted()),
                ]
                .spacing(8)
                .align_y(Alignment::Center);
                if m.legacy {
                    head = head.push(text(tr("old format (NIP-04)", "altes Format (NIP-04)")).size(11).color(style::muted()));
                }
                if hovered {
                    head = head.push(tools);
                }
                body = body.push(head);
            } else if hovered && self.mail_can_sign() && !m.legacy {
                // On the right: on the left it would cover the route line.
                floating = Some(container(container(tools).padding(2).style(style::card)).width(Length::Fill).align_x(Alignment::End).into());
            }
            if let Some(target) = m.reply_to {
                let quoted = list
                    .iter()
                    .find(|q| q.id == target)
                    .map(|q| {
                        let who = if q.from_me { me.unwrap_or(peer) } else { peer };
                        format!("↪ {}: {}", self.name(&who), excerpt(&q.text, 80))
                    })
                    .unwrap_or_else(|| format!("↪ {}", tr("earlier message", "frühere Nachricht")));
                body = body.push(text(quoted).size(13).color(style::muted()));
            }
            body = body.push(self.view_route_line(m, peer));
            if self.route_open.contains(&m.id) {
                body = body.push(self.view_route_details(m, peer));
            }
            let jumbo = if m.file.is_none() && m.emoji.is_empty() && !m.legacy { dm_route::emoji_only(&m.text) } else { None };
            if let Some(f) = &m.file {
                body = body.push(self.view_dm_file(f));
            } else if let Some(list) = jumbo {
                body = body.push(self.view_jumbo(list));
            } else {
                let emoji: Vec<(&str, &str)> = m.emoji.iter().map(|(c, u)| (c.as_str(), u.as_str())).collect();
                body = body.push(self.body_with_pictures(&m.text, &emoji));
            }
            if let Some(t) = self.translation_block(m.id) {
                body = body.push(t);
            }
            if let Some(reactions) = self.dm_reactions.get(&m.id) {
                // Grouped by emoji: glyph, picture, who.
                let mut groups: Vec<(&str, Option<&str>, Vec<PublicKey>)> = Vec::new();
                for (who, glyph, url) in reactions {
                    match groups.iter_mut().find(|(g, _, _)| *g == glyph.as_str()) {
                        Some(entry) => entry.2.push(*who),
                        None => groups.push((glyph.as_str(), url.as_deref(), vec![*who])),
                    }
                }
                let mut chips = row![].spacing(6);
                for (glyph, url, who) in groups {
                    let mine = me.is_some_and(|me| who.contains(&me));
                    let face: Element<'_, Message> = match url.and_then(|u| self.picture(Fit::Emoji, u)) {
                        Some(handle) => row![emoji_image(handle, 18.0), text(who.len().to_string()).size(13)].spacing(4).align_y(Alignment::Center).into(),
                        None => text(format!("{glyph} {}", who.len())).size(13).into(),
                    };
                    chips = chips.push(
                        button(face)
                            .padding([2, 8])
                            .style(style::row(mine))
                            .on_press_maybe((!mine && self.mail_can_sign()).then(|| Message::DmReact(m.id, glyph.to_string(), url.map(str::to_string)))),
                    );
                }
                body = body.push(chips);
            }
            match &m.state {
                DmState::Sent => {}
                DmState::Sending => body = body.push(text(tr("sending …", "wird gesendet …")).size(11).color(style::muted())),
                DmState::Failed(e) => {
                    let mut line = row![text(format!("{}: {e}", tr("Not sent", "Nicht gesendet"))).size(12).color(style::danger())].spacing(8).align_y(Alignment::Center);
                    if self.dm_outbox.contains_key(&m.id) {
                        line = line.push(button(text(tr("Send again", "Erneut senden")).size(12)).padding([2, 8]).style(style::ghost).on_press(Message::RetryDm(m.id)));
                    }
                    body = body.push(line);
                }
            }
            let left: Element<'_, Message> = if grouped {
                let time = if hovered { short_time(m.at) } else { String::new() };
                container(text(time).size(10).color(style::muted())).width(40).padding([3, 0]).into()
            } else {
                self.avatar(&author, 40)
            };
            let body: Element<'_, Message> = match floating {
                Some(tools) => iced::widget::stack![body, tools].into(),
                None => body.into(),
            };
            let line = mouse_area(container(row![left, body].spacing(12)).width(Length::Fill)).on_enter(Message::Hover(m.id)).on_exit(Message::HoverOut(m.id));
            col = col.push(container(line).padding(iced::Padding { top: if grouped { 0.0 } else { 10.0 }, ..iced::Padding::ZERO }));
            prev = Some(m);
        }
        let messages = kinetic::chat(vscroll(col).anchor_bottom().height(Length::Fill).width(Length::Fill));

        // Fixed slots above the input, as in the group chat (focus stays).
        let none = || -> Element<'_, Message> { container(Column::new()).into() };
        let error: Element<'_, Message> = match &self.dm_error {
            Some(e) => text(e).size(13).color(style::danger()).into(),
            None => none(),
        };
        let picker: Element<'_, Message> = match &self.picker {
            Some(p) => self.view_picker(p),
            None => none(),
        };
        let input = draft::editor(&self.dm_composer, "dm_composer", format!("{} {}", tr("Message to", "Nachricht an"), self.name(&peer)), self.mail_can_sign().then_some(Message::DmComposer as fn(_) -> _), Message::SendDm, 12);
        let open = matches!(self.picker, Some(Picker::Composer));
        let emoji_button = button(icons::line(Line::Reactions, 21.0))
            .padding([8, 10])
            .style(style::row(open))
            .on_press(if open { Message::ClosePicker } else { Message::OpenPicker(Picker::Composer) });
        let notice: Element<'_, Message> = match &self.notice {
            Some(n) => text(n).size(13).color(style::lilac()).into(),
            None => none(),
        };
        let reply: Element<'_, Message> = match self.dm_reply.and_then(|id| list.iter().find(|m| m.id == id)) {
            Some(target) => row![
                icons::labelled_in(format!("↪ {}: {}", tr("Replying to", "Antwort auf"), excerpt(&target.text, 60)), 13.0, style::muted()).width(Length::Fill),
                button(icons::line(Line::Close, 15.0)).style(style::ghost).on_press(Message::DmCancelReply),
            ]
            .align_y(Alignment::Center)
            .into(),
            None => none(),
        };
        let bottom = column![error, notice, reply, picker, row![emoji_button, self.attach_button(), input, draft::enter_switch(Message::ToggleEnter)].spacing(6).align_y(Alignment::Center)].spacing(6).padding([10, 18]);
        container(column![header, messages, bottom]).width(Length::Fill).height(Length::Fill).style(style::main_bg).into()
    }

    /// The settings window: tabs on the left, the page on the right.
    /// The settings, over the whole window: sections on the left (Nostrord-like).
    fn view_settings(&self, tab: SettingsTab) -> Element<'_, Message> {
        let tabs = [
            (SettingsTab::Profile, Line::Account, tr("Profile", "Profil")),
            (SettingsTab::Keys, Line::Key, tr("Backup keys", "Schlüssel sichern")),
            (SettingsTab::Account, Line::Accounts, tr("Accounts", "Konten")),
            (SettingsTab::Look, Line::Design, tr("Appearance", "Darstellung")),
            (SettingsTab::Language, Line::Language, tr("Language & translation", "Sprache & Übersetzung")),
            (SettingsTab::Pictures, Line::Media, tr("Media", "Medien")),
            (SettingsTab::Notifications, Line::Bell, tr("Notifications", "Benachrichtigungen")),
            (SettingsTab::Desktop, Line::Tray, tr("Tray & start", "Tray & Start")),
            (SettingsTab::Network, Line::Relays, tr("Network & Tor", "Netzwerk & Tor")),
            (SettingsTab::Voice, Line::Mic, tr("Voice & audio", "Sprache & Audio")),
            (SettingsTab::Muted, Line::SoundOff, tr("Muted", "Stummgeschaltet")),
            (SettingsTab::Filter, Line::Shield, tr("Spam filter", "Spam-Filter")),
        ];
        let mut nav = Column::new().spacing(2).width(220);
        nav = nav.push(container(text(tr("SETTINGS", "EINSTELLUNGEN")).size(12).font(style::MANROPE_BOLD).color(style::muted())).padding([4, 10]));
        for (t, icon, label) in tabs {
            nav = nav.push(
                button(row![icons::line(icon, 18.0), text(label).size(14)].spacing(10).align_y(Alignment::Center))
                    .width(Length::Fill)
                    .padding([8, 10])
                    .style(style::row(t == tab))
                    .on_press(Message::SettingsTab(t)),
            );
        }
        nav = nav.push(container(iced::widget::rule::horizontal(1)).padding([8, 6]));
        nav = nav.push(
            button(text(tr("Log out", "Abmelden")).size(14).color(style::danger())).width(Length::Fill).padding([8, 10]).style(style::row(false)).on_press(Message::Logout),
        );
        let title = tabs.iter().find(|(t, _, _)| *t == tab).map(|(_, _, l)| *l).unwrap_or("");
        let page: Element<'_, Message> = match tab {
            SettingsTab::Profile => self.settings_profile(),
            SettingsTab::Look => self.settings_look(),
            SettingsTab::Language => self.settings_language(),
            SettingsTab::Notifications => self.settings_notifications(),
            SettingsTab::Desktop => self.settings_desktop(),
            SettingsTab::Network => self.settings_network(),
            SettingsTab::Filter => self.settings_filter(),
            SettingsTab::Pictures => self.settings_pictures(),
            SettingsTab::Account => self.settings_account(),
            SettingsTab::Voice => self.settings_voice(),
            SettingsTab::Muted => self.settings_muted(),
            SettingsTab::Keys => self.settings_keys(),
        };
        let close = button(icons::line(Line::Close, 18.0)).padding([8, 12]).style(style::ghost_box).on_press(Message::CloseOverlay);
        let content = column![
            text(title).size(24).font(style::MANROPE_BOLD),
            container(iced::widget::rule::horizontal(1)).padding([4, 0]),
            container(page).padding(18).width(Length::Fill).style(style::soft_box),
        ]
        .spacing(12)
        .max_width(720);
        let left = container(container(nav).padding([28, 12])).width(Length::FillPortion(2)).height(Length::Fill).align_x(Alignment::End).style(style::panel_bg);
        let right = container(
            row![
                container(kinetic::kinetic(vscroll(container(content).padding([28, 36])).height(Length::Fill))).width(Length::Fill),
                container(column![close, text("ESC").size(10).color(style::muted())].spacing(2).align_x(Alignment::Center)).padding([28, 24]),
            ],
        )
        .width(Length::FillPortion(5))
        .height(Length::Fill)
        .style(style::main_bg);
        row![left, right].into()
    }

    /// Muted people and groups, with a way to unmute.
    fn settings_muted(&self) -> Element<'_, Message> {
        let mut col = Column::new().spacing(10);
        col = col.push(settings_heading(tr("Muted users", "Stummgeschaltete Leute")));
        if self.muted.is_empty() {
            col = col.push(settings_hint(tr("Nobody. Right-click someone → Mute.", "Niemand. Rechtsklick auf jemanden → Stummschalten.")));
        }
        for p in self.muted.iter().take(200) {
            col = col.push(
                row![
                    self.avatar(p, 28),
                    clip1(text(self.name(p)).size(14).wrapping(text::Wrapping::None)),
                    button(text(tr("Unmute", "Stumm aus")).size(12)).padding([4, 10]).style(style::ghost_box).on_press_maybe(self.account_loaded.then_some(Message::ToggleMute(*p))),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
            );
        }
        col = col.push(space().height(8)).push(settings_heading(tr("Muted groups", "Stummgeschaltete Gruppen")));
        let muted: Vec<GroupRef> = self
            .settings
            .group_notify
            .iter()
            .filter(|(_, l)| **l == store::NotifyLevel::Muted)
            .filter_map(|(code, _)| groups::parse_group_code(code))
            .collect();
        if muted.is_empty() {
            col = col.push(settings_hint(tr("None. Group info → Notifications → Muted.", "Keine. Gruppeninfo → Benachrichtigungen → Stumm.")));
        }
        for g in muted {
            let name = self.metas.get(&g).map(|m| m.name.clone()).unwrap_or_else(|| g.id.clone());
            col = col.push(
                row![
                    clip1(text(format!("# {name}")).size(14).wrapping(text::Wrapping::None)),
                    button(text(tr("Unmute", "Stumm aus")).size(12)).padding([4, 10]).style(style::ghost_box).on_press(Message::Ui(ui::UiMsg::SetNotify(g.clone(), store::NotifyLevel::Mentions))),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
            );
        }
        col.into()
    }

    /// My keys: npub to share, nsec to back up (hidden until asked).
    fn settings_keys(&self) -> Element<'_, Message> {
        let Some(me) = self.me() else { return space().into() };
        let npub = me.to_bech32().unwrap_or_default();
        let mut col = Column::new().spacing(10);
        col = col.push(settings_heading(tr("Public key (npub)", "Öffentlicher Schlüssel (npub)")));
        col = col.push(settings_hint(tr("Share it: it is how others find you.", "Teile ihn: so finden dich andere.")));
        col = col.push(
            row![
                container(text(npub.clone()).size(12).wrapping(text::Wrapping::Glyph)).padding(10).width(Length::Fill).style(style::card),
                button(text(tr("Copy", "Kopieren")).size(12)).padding([6, 12]).style(style::ghost_box).on_press(Message::CopyText(npub)),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        );
        let saved = self.accounts.get(&me.to_hex());
        col = col.push(space().height(6)).push(settings_heading(tr("Private key (nsec)", "Privater Schlüssel (nsec)")));
        match saved.and_then(|a| a.nsec.clone()) {
            Some(nsec) => {
                col = col.push(settings_hint(tr(
                    "Whoever has it IS you. Keep a copy offline (password manager, paper). Never paste it into websites.",
                    "Wer ihn hat, IST du. Bewahre eine Kopie offline auf (Passwortmanager, Papier). Füge ihn nie in Webseiten ein.",
                )));
                let shown = if self.ui_reveal_key { nsec.clone() } else { "nsec1••••••••••••••••••••••••••••••••••••••••••••".to_string() };
                col = col.push(
                    row![
                        container(text(shown).size(12).wrapping(text::Wrapping::Glyph)).padding(10).width(Length::Fill).style(style::card),
                        button(text(if self.ui_reveal_key { tr("Hide", "Verbergen") } else { tr("Show", "Zeigen") }).size(12))
                            .padding([6, 12])
                            .style(style::ghost_box)
                            .on_press(Message::RevealKey(!self.ui_reveal_key)),
                        button(text(tr("Copy", "Kopieren")).size(12)).padding([6, 12]).style(style::ghost_box).on_press(Message::CopyText(nsec)),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                );
            }
            None if saved.is_some_and(|a| a.bunker.is_some()) => {
                col = col.push(settings_hint(tr("Your key stays in your signer app; back it up there.", "Dein Schlüssel bleibt in deiner Signer-App; sichere ihn dort.")));
            }
            None => col = col.push(settings_hint(tr("Read-only login: no private key on this computer.", "Nur-lesen-Anmeldung: kein privater Schlüssel auf diesem Computer."))),
        }
        col.into()
    }

    fn settings_profile(&self) -> Element<'_, Message> {
        let Some(me) = self.me() else { return space().into() };
        let meta = self.profiles.get(&me);
        let mut col = Column::new().spacing(12);
        col = col.push(settings_heading(tr("Your profile", "Dein Profil")));
        if let Some(handle) = meta.and_then(|m| m.banner.as_deref()).and_then(|u| self.picture(Fit::Banner, u)) {
            col = col.push(image(handle.clone()).width(Length::Fill).height(130).content_fit(iced::ContentFit::Cover).border_radius(style::r(12.0)));
        }
        let mut names = column![text(self.name(&me)).font(style::MANROPE_BOLD).size(20)];
        if let Some(nip05) = meta.and_then(|m| m.nip05.clone()).filter(|n| !n.is_empty()) {
            names = names.push(text(nip05.trim_start_matches("_@").to_string()).size(13).color(style::lilac()));
        }
        names = names.push(text(short_npub(&me)).size(12).color(style::muted()));
        col = col.push(row![self.avatar(&me, 72), names].spacing(14).align_y(Alignment::Center));
        if let Some(about) = meta.and_then(|m| m.about.clone()).filter(|a| !a.trim().is_empty()) {
            col = col.push(text(excerpt(&self.plain_text(&about), 400)).size(14));
        }
        let npub = me.to_bech32().unwrap_or_default();
        col = col.push(
            Row::new()
                .spacing(8)
                .push(
                    button(text(tr("Edit profile", "Profil bearbeiten")).size(13).font(style::MANROPE_BOLD))
                        .padding([7, 16])
                        .style(style::pill)
                        .on_press_maybe((self.can_sign() && self.account_loaded).then_some(Message::EditProfile)),
                )
                .push(button(text(tr("Show card", "Karte zeigen")).size(13)).padding([7, 12]).style(style::ghost).on_press(Message::OpenUser(me)))
                .push(button(text(tr("Copy npub", "npub kopieren")).size(13)).padding([7, 12]).style(style::ghost).on_press(Message::CopyText(npub)))
                .wrap(),
        );
        if !self.can_sign() {
            col = col.push(settings_hint(tr(
                "Signed in with an npub: reading only. Sign in with your nsec to edit your profile.",
                "Mit npub angemeldet: nur lesen. Mit deinem nsec anmelden, um das Profil zu bearbeiten.",
            )));
        }
        col.into()
    }

    /// The page with the "Aa" button at its bottom right corner.
    fn with_reading_button<'a>(&'a self, page: Element<'a, Message>) -> Element<'a, Message> {
        let open = matches!(self.menu, Some((Menu::Reading, _)));
        let aa = button(container(icons::line(Line::Text, 20.0)).center(Length::Fill))
            .width(42)
            .height(42)
            .padding(0)
            .style(style::float_button)
            .on_press(if open { Message::CloseMenu } else { Message::Context(Menu::Reading) });
        let aa: Element<'a, Message> = if open {
            aa.into()
        } else {
            iced::widget::tooltip(
                aa,
                container(text(tr("Reading options, red night light", "Leseoptionen, rotes Nachtlicht")).size(12)).padding(6).style(style::card),
                iced::widget::tooltip::Position::Left,
            )
            .into()
        };
        iced::widget::stack![page, container(aa).align_right(Length::Fill).align_bottom(Length::Fill).padding([16, 20])].into()
    }

    fn view_reading_menu(&self) -> Element<'_, Message> {
        container(self.reading_options()).width(READING_MENU_WIDTH).padding(16).style(style::dialog).into()
    }

    /// Background, red night light, text size, serif, line spacing (as on the phone).
    fn reading_options(&self) -> Element<'_, Message> {
        use media_ui::{MediaMsg, ReaderEdit};
        let r = &self.settings.reader;
        let red = r.mode == "red";
        let edit = |e: ReaderEdit| Message::Media(MediaMsg::Reader(e));
        let head = |label: &'static str| text(label).size(12).font(style::MANROPE_BOLD).color(style::muted());
        let mode = |id: &'static str, label: &'static str| -> Element<'_, Message> {
            let look = style::reading_look(id);
            let sample = container(text("Aa").size(16).font(style::MANROPE_BOLD).color(look.text)).center_x(Length::Fill).center_y(38).style(style::swatch(look.bg, 8.0));
            button(column![sample, container(text(label).size(11)).center_x(Length::Fill)].spacing(4)).width(Length::Fill).padding(4).style(style::tile(r.mode == id)).on_press(edit(ReaderEdit::Mode(id))).into()
        };
        let mut col = column![
            head(tr("Background", "Hintergrund")),
            row![mode("app", tr("App", "App")), mode("light", tr("Light", "Hell")), mode("sepia", tr("Sepia", "Sepia")), mode("night", tr("Night", "Nacht"))].spacing(6),
            row![
                column![text(tr("Red night light", "Rotes Nachtlicht")).size(14), text(tr("Only red light, pictures too. Easy on eyes in the dark.", "Nur rotes Licht, auch in Bildern. Schont die Augen im Dunkeln.")).size(11).color(style::muted())]
                    .spacing(2)
                    .width(Length::Fill),
                iced::widget::toggler(red).on_toggle(move |on| edit(ReaderEdit::Red(on))),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        ]
        .spacing(10);
        if red {
            let at = red::LEVELS.iter().position(|l| (l - r.red_level).abs() < 0.02).unwrap_or(red::LEVELS.len() - 2);
            col = col.push(
                row![
                    text(tr("Brightness", "Helligkeit")).size(13).width(90),
                    iced::widget::slider(0..=(red::LEVELS.len() as u8 - 1), at as u8, move |i| edit(ReaderEdit::Level(red::LEVELS[i as usize]))),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
            );
        }
        col = col.push(iced::widget::rule::horizontal(1));
        col = col.push(
            row![
                text(tr("Text size", "Schriftgröße")).size(14).width(Length::Fill),
                button(text("A−").size(13)).padding([5, 12]).style(style::ghost_box).on_press(edit(ReaderEdit::Size(-1))),
                container(text(format!("{:.0} %", r.size * 100.0)).size(13)).center_x(52),
                button(text("A+").size(13)).padding([5, 12]).style(style::ghost_box).on_press(edit(ReaderEdit::Size(1))),
            ]
            .spacing(4)
            .align_y(Alignment::Center),
        );
        col = col.push(row![text(tr("Serif", "Serifen")).size(14).width(Length::Fill), iced::widget::toggler(r.serif).on_toggle(move |on| edit(ReaderEdit::Serif(on)))].align_y(Alignment::Center));
        col = col.push(row![text(tr("Wide lines", "Weiter Abstand")).size(14).width(Length::Fill), iced::widget::toggler(r.wide).on_toggle(move |on| edit(ReaderEdit::Wide(on)))].align_y(Alignment::Center));
        col.into()
    }

    fn settings_look(&self) -> Element<'_, Message> {
        let current = style::chosen().id;
        let mut col = Column::new().spacing(12);
        col = col.push(settings_heading(tr("Reading", "Lesen")));
        col = col.push(settings_hint(tr(
            "Background and text for the whole app. Also behind the Aa button at the bottom right of feeds and profiles.",
            "Hintergrund und Text für die ganze App. Auch über den Knopf Aa unten rechts in Feeds und Profilen.",
        )));
        col = col.push(container(self.reading_options()).max_width(420).padding(14).style(style::soft_box));
        col = col.push(settings_heading(tr("Theme", "Thema")));
        let mut grid = Row::new().spacing(10);
        let own = self.settings.accent.as_deref().and_then(style::hex);
        for l in style::LOOKS.iter() {
            let r = 4.0 * l.round;
            let accent = own.unwrap_or(l.accent);
            let mock = container(
                row![
                    container(column![
                        container(space().width(14).height(14)).style(style::swatch(accent, 7.0)),
                        container(space().width(14).height(14)).style(style::swatch(l.card, 7.0)),
                        container(space().width(14).height(14)).style(style::swatch(l.card, 7.0)),
                    ].spacing(5))
                    .padding(5)
                    .height(Length::Fill)
                    .style(style::swatch(l.rail, r)),
                    container(column![
                        container(space().width(Length::Fill).height(6)).style(style::swatch(l.hover, 3.0)),
                        container(space().width(Length::Fill).height(6)).style(style::swatch(l.card, 3.0)),
                        container(space().width(Length::Fill).height(6)).style(style::swatch(l.card, 3.0)),
                    ].spacing(5))
                    .padding(5)
                    .width(44)
                    .height(Length::Fill)
                    .style(style::swatch(l.panel, r)),
                    column![
                        container(space().width(Length::Fill).height(18)).style(style::swatch(l.card, r * 2.0)),
                        container(space().width(60).height(18)).style(style::swatch(accent, r * 2.0)),
                        space().height(Length::Fill),
                        container(space().width(Length::Fill).height(12)).style(style::swatch(l.card, r * 2.0)),
                    ]
                    .spacing(5)
                    .padding(6)
                    .align_x(Alignment::End)
                    .width(Length::Fill),
                ]
                .spacing(4),
            )
            .height(92)
            .width(Length::Fill)
            .padding(3)
            .style(style::preview_bg(l));
            let name = text(tr(l.name_en, l.name_de)).size(13).font(style::MANROPE_BOLD);
            let tag = text(if l.light { tr("light", "hell") } else { tr("dark", "dunkel") }).size(11).color(style::muted());
            grid = grid.push(
                button(column![mock, row![name, space().width(Length::Fill), tag].align_y(Alignment::Center)].spacing(6))
                    .width(164)
                    .padding(6)
                    .style(style::tile(l.id == current))
                    .on_press(Message::SetTheme(l.id)),
            );
        }
        col = col.push(grid.wrap().vertical_spacing(10));

        // The accent: the theme's own, or one colour for all themes (as on the phone).
        col = col.push(space().height(6)).push(settings_heading(tr("Accent color", "Akzentfarbe")));
        let base = style::LOOKS.iter().find(|l| l.id == current).map_or(style::look().accent, |l| l.accent);
        let circle = |fill: iced::Color, on: bool, face: &'static str, code: Option<&'static str>| {
            button(container(text(face).size(15).font(style::MANROPE_BOLD).color(style::readable_on(fill))).center(Length::Fill))
                .width(38)
                .height(38)
                .padding(0)
                .style(style::accent_dot(fill, on))
                .on_press(Message::SetAccent(code))
        };
        let mut dots = row![crate::ui::tip_below(circle(base, own.is_none(), "A", None).into(), tr("Theme default", "Standard des Themas").to_string())].spacing(8);
        for code in style::ACCENTS {
            let c = style::hex(code).unwrap_or(base);
            let on = own == Some(c);
            dots = dots.push(circle(c, on, if on { "✓" } else { "" }, Some(code)));
        }
        col = col.push(dots.wrap().vertical_spacing(8));
        col = col.push(settings_hint(tr("A = goes with the theme. A color of your own stays when you change the theme.", "A = passt zum Thema. Eine eigene Farbe bleibt auch beim Wechsel des Themas.")));

        col = col.push(space().height(6)).push(settings_heading(tr("Size", "Größe")));
        let zoom = self.zoom();
        col = col.push(
            row![
                button(text("−").size(18)).padding([2, 14]).style(style::ghost).on_press_maybe((zoom > ZOOM_STEPS[0] + 0.001).then_some(Message::Zoom(-1))),
                container(text(format!("{} %", (zoom * 100.0).round())).font(style::MANROPE_BOLD).size(15)).center_x(70),
                button(icons::line(Line::Plus, 21.0)).padding([2, 14]).style(style::ghost).on_press_maybe((zoom < ZOOM_STEPS[ZOOM_STEPS.len() - 1] - 0.001).then_some(Message::Zoom(1))),
                button(text(tr("Reset", "Zurücksetzen")).size(13)).padding([6, 12]).style(style::ghost).on_press_maybe(((zoom - 1.0).abs() > 0.001).then_some(Message::Zoom(0))),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        );
        col = col.push(settings_hint(tr(
            "Shortcuts: Ctrl + bigger, Ctrl − smaller, Ctrl 0 back to 100 %.",
            "Tastenkürzel: Strg + größer, Strg − kleiner, Strg 0 zurück auf 100 %.",
        )));
        col = col.push(space().height(6)).push(settings_heading(tr("Movement", "Bewegung")));
        col = col.push(
            iced::widget::toggler(!self.settings.animations_off)
                .label(tr("Animations (dialogs pop in, pages glide)", "Animationen (Dialoge springen auf, Seiten gleiten)"))
                .on_toggle(|_| Message::ToggleAnimations),
        );
        col = col.push(space().height(6)).push(settings_heading(tr("Resources", "Ressourcen")));
        col = col.push(
            iced::widget::toggler(self.settings.resource_tile)
                .label(tr("Resource tile: shows what the app uses, with switches", "Ressourcen-Kachel: zeigt, was die App verbraucht, mit Schaltern"))
                .on_toggle(|on| Message::Resources(resources::ResourceMsg::Show(on))),
        );
        col = col.push(space().height(6)).push(settings_heading(tr("Writing", "Schreiben")));
        col = col.push(
            iced::widget::toggler(!self.settings.enter_newline)
                .label(tr("Enter sends (Shift + Enter = new line)", "Enter sendet (Umschalt + Enter = neue Zeile)"))
                .on_toggle(|_| Message::ToggleEnter),
        );
        col = col.push(settings_hint(tr(
            "Off: Enter makes a new line and Ctrl + Enter sends. The ↵ / ¶ button beside every input switches it too.",
            "Aus: Enter macht eine neue Zeile, Strg + Enter sendet. Der ⏎-/¶-Knopf neben jedem Eingabefeld schaltet auch um.",
        )));
        col.into()
    }

    fn settings_language(&self) -> Element<'_, Message> {
        let mut col = Column::new().spacing(12);
        col = col.push(settings_heading(tr("Language", "Sprache")));
        let chosen = self.settings.language.as_deref();
        let mut grid = Row::new().spacing(8);
        let auto = chosen.is_none();
        grid = grid.push(button(text(tr("As the system", "Wie das System")).size(14)).padding([8, 14]).style(style::tile(auto)).on_press(Message::SetLanguage(None)));
        for (code, name) in i18n::LANGS {
            grid = grid.push(button(text(name).size(14)).padding([8, 14]).style(style::tile(chosen == Some(code))).on_press(Message::SetLanguage(Some(code))));
        }
        col = col.push(grid.wrap().vertical_spacing(8));

        col = col.push(space().height(8)).push(settings_heading(tr("Translating messages", "Nachrichten übersetzen")));
        col = col.push(settings_hint(tr(
            "Messages, notes and DMs get a 🌐 button: it translates them into the app language. That needs a LibreTranslate server: your own (it is free software and runs on a small server or at home) or one you trust. The text of the message is sent to that server.",
            "Nachrichten, Notizen und DMs bekommen einen 🌐-Knopf: Er übersetzt in die App-Sprache. Dafür braucht es einen LibreTranslate-Server: deinen eigenen (freie Software, läuft auf einem kleinen Server oder zu Hause) oder einen, dem du vertraust. Der Text der Nachricht geht an diesen Server.",
        )));
        col = col.push(
            column![
                text(tr("Server address", "Server-Adresse")).size(13).font(style::MANROPE_BOLD),
                text_input("https://translate.example.com", self.settings.translate_server.as_deref().unwrap_or("")).on_input(Message::TranslateServer).padding(8).style(style::input),
                text(tr("API key (only if the server needs one)", "API-Schlüssel (nur wenn der Server einen will)")).size(13).font(style::MANROPE_BOLD),
                text_input(tr("empty = none", "leer = keiner"), self.settings.translate_key.as_deref().unwrap_or("")).on_input(Message::TranslateKey).secure(true).padding(8).style(style::input),
            ]
            .spacing(6)
            .max_width(520),
        );
        col = col.push(settings_hint(tr(
            "Run your own: docker run -p 5000:5000 libretranslate/libretranslate, then enter http://localhost:5000.",
            "Selbst betreiben: docker run -p 5000:5000 libretranslate/libretranslate, dann http://localhost:5000 eintragen.",
        )));
        col.into()
    }

    /// A translated message below the original: from which language, ✕.
    fn translation_block(&self, id: EventId) -> Option<Element<'_, Message>> {
        let t = self.translations.get(&id)?;
        let (head, body): (String, Option<String>) = match t {
            translate::Translation::Loading => (format!("🌐 {}", tr("Translating …", "Übersetzt …")), None),
            translate::Translation::Done(text, from) => {
                let from = from.as_deref().map(|f| format!(" ({} {})", tr("from", "aus"), f.to_uppercase())).unwrap_or_default();
                (format!("🌐 {}{from}", tr("Translated", "Übersetzt")), Some(text.clone()))
            }
            translate::Translation::Failed(e) => (format!("⚠ {}: {}", tr("Translation failed", "Übersetzung fehlgeschlagen"), excerpt(e, 120)), None),
        };
        let top = row![text(head).size(11).color(style::muted()).width(Length::Fill), button(icons::line(Line::Close, 13.0)).padding([0, 6]).style(style::ghost).on_press(Message::HideTranslation(id))]
            .align_y(Alignment::Center);
        let mut col = column![top].spacing(2);
        if let Some(b) = body {
            col = col.push(text(b).size(14).color(style::text_c()));
        }
        Some(container(col.width(Length::Fill)).padding([4, 10]).width(Length::Fill).style(style::quote).into())
    }

    fn settings_notifications(&self) -> Element<'_, Message> {
        column![
            settings_heading(tr("Notifications", "Benachrichtigungen")),
            iced::widget::checkbox(!self.settings.notifications_off)
                .label(tr("Desktop notifications for direct messages and mentions", "Desktop-Benachrichtigungen bei Direktnachrichten und Erwähnungen"))
                .on_toggle(Message::SetNotifications)
                .size(16)
                .text_size(13),
            iced::widget::checkbox(!self.settings.notification_hide_text)
                .label(tr("Show the message text in them (others may see your screen)", "Nachrichtentext darin zeigen (andere könnten deinen Bildschirm sehen)"))
                .on_toggle(Message::SetNotificationText)
                .size(16)
                .text_size(13),
        ]
        .spacing(12)
        .into()
    }

    fn settings_desktop(&self) -> Element<'_, Message> {
        let check = |on: bool, label: &'static str, what: TraySetting, enabled: bool| -> Element<'_, Message> {
            let mut c = iced::widget::checkbox(on).label(label).size(16).text_size(13);
            if enabled {
                c = c.on_toggle(move |v| Message::SetTray(what, v));
            }
            c.into()
        };
        let tray_on = !self.settings.tray_off;
        let mut col = column![
            settings_heading(tr("Tray", "Tray")),
            check(tray_on, tr("Show Fujin Air in the tray (system tray / notification area)", "Fujin Air im Tray zeigen (Infobereich)"), TraySetting::Icon, true),
            check(
                tray_on && !self.settings.close_quits,
                tr("Closing the window keeps Fujin Air running in the tray", "Fenster schließen lässt Fujin Air im Tray weiterlaufen"),
                TraySetting::CloseToTray,
                tray_on,
            ),
            check(tray_on && self.settings.start_hidden, tr("Start in the tray, without a window", "Im Tray starten, ohne Fenster"), TraySetting::StartHidden, tray_on),
        ]
        .spacing(12);
        let status = if !tray_on {
            tr("The tray icon is off: closing the window quits Fujin Air.", "Das Tray-Symbol ist aus: Fenster schließen beendet Fujin Air.")
        } else if self.tray_ready {
            tr("✓ The tray icon is showing.", "✓ Das Tray-Symbol wird angezeigt.")
        } else if tray::is_gnome() {
            tr(
                "GNOME shows tray icons only with the AppIndicator extension. On Fedora: sudo dnf install gnome-shell-extension-appindicator, log out and in again, then switch on \"AppIndicator and KStatusNotifierItem Support\" in the Extensions app. Until then closing the window quits Fujin Air.",
                "GNOME zeigt Tray-Symbole nur mit der AppIndicator-Erweiterung. Unter Fedora: sudo dnf install gnome-shell-extension-appindicator, ab- und wieder anmelden, dann in der App „Erweiterungen“ „AppIndicator and KStatusNotifierItem Support“ einschalten. Bis dahin beendet Fenster schließen Fujin Air.",
            )
        } else {
            tr(
                "No tray found on this desktop: closing the window quits Fujin Air.",
                "Kein Tray auf diesem Desktop gefunden: Fenster schließen beendet Fujin Air.",
            )
        };
        col = col.push(settings_hint(status));
        col = col.push(settings_heading(tr("Start", "Start")));
        col = col.push(check(tray::autostart_on(), tr("Start Fujin Air when I log in", "Fujin Air beim Anmelden starten"), TraySetting::Autostart, true));
        col = col.push(settings_hint(tr("It starts in the tray when the tray icon is on.", "Es startet im Tray, wenn das Tray-Symbol an ist.")));
        col = col.push(settings_heading(tr("Start area", "Startbereich")));
        col = col.push(settings_hint(tr("Open when Fujin Air starts.", "Wird geöffnet, wenn Fujin Air startet.")));
        let area = |a: store::StartArea, icon: Line, label: &'static str| -> Element<'_, Message> {
            button(row![icons::line(icon, 16.0), text(label).size(12)].spacing(5).align_y(Alignment::Center))
                .padding([7, 10])
                .style(style::tile(self.settings.start_area == a))
                .on_press(Message::SetStartArea(a))
                .into()
        };
        let areas = row![
            area(store::StartArea::Groups, Line::People, tr("Groups", "Gruppen")),
            area(store::StartArea::Everyone, Line::World, tr("Everyone", "Alle")),
            area(store::StartArea::Circle, Line::Heart, tr("My circle", "Mein Kreis")),
            area(store::StartArea::Live, Line::Live, tr("Live", "Live")),
            area(store::StartArea::Music, Line::Music, tr("Music & podcasts", "Musik & Podcasts")),
        ]
        .spacing(6)
        .wrap()
        .vertical_spacing(6);
        col = col.push(areas);
        #[cfg(target_os = "linux")]
        {
            col = col.push(settings_heading(tr("App menu", "App-Menü")));
            col = col.push(settings_hint(tr(
                "Fujin Air puts itself with its icon into the app menu (GNOME: Activities and the dock). Missing or wrong? Write it again:",
                "Fujin Air trägt sich mit Symbol ins App-Menü ein (GNOME: Aktivitäten und Dock). Fehlt es oder stimmt es nicht? Neu eintragen:",
            )));
            col = col.push(button(text(tr("Add to the app menu", "Ins App-Menü eintragen")).size(13)).padding([6, 12]).style(style::ghost_box).on_press(Message::MenuEntry));
        }
        col.into()
    }

    fn settings_filter(&self) -> Element<'_, Message> {
        use store::SpamFilter;
        let choice = |level: SpamFilter, title: &'static str, about: &'static str| -> Element<'_, Message> {
            let on = self.settings.spam == level;
            button(column![text(title).size(13).font(style::MANROPE_BOLD), text(about).size(12).color(style::muted())].spacing(2))
                .width(Length::Fill)
                .padding([8, 12])
                .style(style::tile(on))
                .on_press(Message::SetSpam(level))
                .into()
        };
        let mut col = column![
            settings_heading(tr("Spam filter", "Spam-Filter")),
            settings_hint(tr("Applies to \"All\" and to thread replies.", "Gilt für „Alle“ und für Antworten im Faden.")),
            choice(SpamFilter::Off, tr("Off", "Aus"), tr("Show everything.", "Alles zeigen.")),
            choice(SpamFilter::Basic, tr("Basic", "Einfach"), tr("Hide junk (long unbroken blobs) and people without a profile.", "Müll (lange Zeichenblöcke) und Leute ohne Profil ausblenden.")),
            choice(SpamFilter::Network, tr("Only my network", "Nur mein Netzwerk"), tr("Only people I follow and the people they follow.", "Nur Leute, denen ich folge, und deren Gefolgte.")),
        ]
        .spacing(10);
        if self.settings.spam == SpamFilter::Network {
            let status = if self.wot_loading {
                tr("Loading your network…", "Dein Netzwerk wird geladen …").to_string()
            } else if self.wot.is_empty() {
                tr("No network yet (follow list missing or empty).", "Noch kein Netzwerk (Folgeliste fehlt oder ist leer).").to_string()
            } else {
                format!("{} {}", self.wot.len(), tr("people in your network.", "Leute in deinem Netzwerk."))
            };
            col = col.push(text(status).size(12).color(style::lilac()));
        }
        col.into()
    }

    fn settings_pictures(&self) -> Element<'_, Message> {
        column![
            settings_heading(tr("Pictures", "Bilder")),
            iced::widget::checkbox(!self.settings.gifs_still)
                .label(tr("Play GIFs automatically (off: only under the pointer, saves power)", "GIFs automatisch abspielen (aus: nur unter der Maus, spart Strom)"))
                .on_toggle(Message::SetGifsMove)
                .size(16)
                .text_size(13),
            iced::widget::checkbox(player::AVAILABLE && !self.settings.feed_videos_still)
                .label(tr("Play videos in the feed muted while they are on screen (a click plays them with sound)", "Videos im Feed stumm abspielen, solange sie zu sehen sind (Klick: mit Ton)"))
                .on_toggle_maybe(player::AVAILABLE.then_some(Message::SetFeedVideos))
                .size(16)
                .text_size(13),
            iced::widget::checkbox(!self.settings.youtube_plain)
                .label(tr("Show picture and title of YouTube links", "Bild und Titel von YouTube-Links anzeigen"))
                .on_toggle(Message::SetYouTube)
                .size(16)
                .text_size(13),
            settings_hint(tr("Both come from Google, which then sees your IP address. Off: a plain link, nothing is asked of Google until you open it.", "Beides kommt von Google, das dabei deine IP-Adresse sieht. Aus: nur ein Link, bei Google wird nichts angefragt, bis du ihn öffnest.")),
            space().height(6),
            settings_heading(tr("Picture server (Blossom)", "Bild-Server (Blossom)")),
            settings_hint(tr("Uploads (pictures, GIFs, profile pictures) go here.", "Hochgeladene Bilder, GIFs und Profilbilder landen hier.")),
            text_input(net::BLOSSOM, self.settings.blossom.as_deref().unwrap_or("")).on_input(Message::BlossomServer).padding(8).style(style::input),
        ]
        .spacing(12)
        .into()
    }

    fn settings_account(&self) -> Element<'_, Message> {
        let npub = self.me().and_then(|p| p.to_bech32().ok()).unwrap_or_default();
        column![
            settings_heading(tr("Account", "Konto")),
            text(tr("Signed in as", "Angemeldet als")).size(12).color(style::muted()),
            row![
                container(text(npub.clone()).size(13).wrapping(text::Wrapping::Glyph)).width(Length::Fill),
                button(text(tr("Copy", "Kopieren")).size(13)).padding([6, 12]).style(style::ghost).on_press(Message::CopyText(npub)),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            text(if self.can_sign() && net::is_remote() {
                tr("Can write through your signer app (NIP-46): the key stays on the phone. The app may ask you to approve signatures.",
                   "Kann schreiben über deine Signer-App (NIP-46): der Schlüssel bleibt auf dem Handy. Die App fragt eventuell nach Bestätigung.")
            } else if self.can_sign() {
                tr("Can write: your nsec is saved on this computer (readable only by you).", "Kann schreiben: dein nsec liegt auf diesem Computer (nur für dich lesbar).")
            } else {
                tr("Read-only: signed in with an npub.", "Nur lesen: mit einem npub angemeldet.")
            })
            .size(13),
            space().height(6),
            self.accounts_list(),
            space().height(10),
            button(text(tr("Log out", "Abmelden")).size(13).font(style::MANROPE_BOLD))
                .padding([8, 18])
                .style(|t: &Theme, s| iced::widget::button::Style { background: Some(iced::Background::Color(style::danger())), text_color: iced::Color::WHITE, ..style::pill(t, s) })
                .on_press(Message::Logout),
            settings_hint(tr("Logging out removes this account and its saved key from this computer; another saved account takes over.",
                             "Abmelden entfernt dieses Konto samt gespeichertem Schlüssel von diesem Computer; ein anderes gespeichertes Konto übernimmt.")),
            space().height(6),
            settings_heading(tr("Zaps", "Zaps")),
            text(tr("Nostr Wallet Connect: the zap's invoice is paid in the background through this wallet connection. A connected signer app (Kinko) pays first; this stays the fallback. Without both, the invoice opens in your wallet app.",
                    "Nostr Wallet Connect: die Zap-Rechnung wird im Hintergrund über diese Wallet-Verbindung bezahlt. Eine verbundene Signer-App (Kinko) zahlt zuerst; das hier ist der Rückweg. Ohne beides öffnet die Rechnung deine Wallet-App."))
                .size(13),
            text_input("nostr+walletconnect://…", &self.settings.zap_nwc)
                .padding(8)
                .style(style::input)
                .on_input(Message::ZapNwc),
        ]
        .spacing(10)
        .into()
    }

    /// All saved accounts: switch, remove, add one.
    fn accounts_list(&self) -> Element<'_, Message> {
        let me = self.me().map(|p| p.to_hex());
        let mut col = Column::new().spacing(4);
        col = col.push(text(tr("Accounts on this computer", "Konten auf diesem Computer")).size(12).color(style::muted()));
        for a in &self.accounts.list {
            let Some(key) = a.pubkey.clone() else { continue };
            let active = me.as_deref() == Some(key.as_str());
            let mut r = row![self.account_button(a, key.clone(), active)].spacing(6).align_y(Alignment::Center);
            if !active {
                if a.can_decrypt() {
                    let id = key.clone();
                    r = r.push(iced::widget::checkbox(a.mail).label(tr("Messages", "Nachrichten")).size(16).text_size(12).on_toggle(move |on| Message::MailAccount(id.clone(), on)));
                }
                let asking = self.confirm_remove.as_deref() == Some(key.as_str());
                let label = if asking { tr("Remove? (click again)", "Entfernen? (nochmal klicken)") } else { "✕" };
                r = r.push(button(text(label).size(13).color(if asking { style::danger() } else { style::muted() })).padding([6, 10]).style(style::ghost).on_press(Message::RemoveAccount(key)));
            }
            col = col.push(r);
        }
        col = col.push(
            row![
                button(icons::labelled(tr("+ Add account", "+ Konto hinzufügen"), 13.0)).padding([6, 12]).style(style::ghost).on_press(Message::AddAccount),
                button(icons::labelled(tr("+ Account for messages only", "+ Konto nur für Nachrichten"), 13.0)).padding([6, 12]).style(style::ghost).on_press(Message::AddMailAccount),
            ]
            .wrap(),
        );
        col = col.push(settings_hint(tr(
            "Messages on: this account's private messages arrive too, and you choose the mailbox under Direct messages. Feed, groups and calls stay with the main account. Each account has its own connections, but the relays still see the same IP address.",
            "Nachrichten an: die privaten Nachrichten dieses Kontos kommen zusätzlich an, das Postfach wählst du bei den Direktnachrichten. Feed, Gruppen und Anrufe bleiben beim Hauptkonto. Jedes Konto hat eigene Verbindungen, die Relays sehen aber dieselbe IP-Adresse.",
        )));
        col.into()
    }

    /// 📎: a click opens the attach menu right above it (file, snip, emoji/GIFs).
    fn attach_button(&self) -> Element<'_, Message> {
        self.attach_for(false, 18.0, [8, 10])
    }

    fn attach_for(&self, thread: bool, size: f32, pad: [u16; 2]) -> Element<'_, Message> {
        let open = matches!(self.menu, Some((Menu::Attach(_), _)));
        let face = button(icons::line(if self.attaching { Line::Refresh } else { Line::Attach }, size * 1.15))
            .padding(pad)
            .style(style::row(open))
            .on_press_maybe((!self.attaching).then_some(Message::Context(Menu::Attach(thread))));
        // A second click lands on the menu's click catcher and closes it.
        face.into()
    }

    /// GIFs as a grid of animated previews: (link to send, preview link).
    fn gif_grid<'a>(&'a self, gifs: Vec<(String, String)>) -> Element<'a, Message> {
        let items: Vec<Element<'a, Message>> = gifs
            .into_iter()
            .map(|(url, preview)| {
                let face: Element<'a, Message> = match self.picture(Fit::Thumb, &preview) {
                    Some(handle) => image(handle.clone()).height(96).content_fit(iced::ContentFit::Contain).border_radius(6.0).into(),
                    None => container(text("GIF").size(11).color(style::muted())).center_x(96).center_y(96).style(style::fill(style::hover())).into(),
                };
                button(face).padding(2).style(style::ghost).on_press(Message::PickGif(url)).into()
            })
            .collect();
        Row::with_children(items).spacing(4).wrap().into()
    }

    /// A picture big: open in the browser, copy, keep as GIF.
    fn view_picture<'a>(&'a self, url: &'a str) -> Element<'a, Message> {
        let (w, h) = ((self.layout_width() - 80.0).max(300.0), (self.layout_height() - 140.0).max(200.0));
        let shown: Element<'a, Message> = match self.picture(Fit::Full, url).or_else(|| self.picture(Fit::Inline, url)) {
            // Mouse wheel zooms, dragging moves it.
            Some(handle) => iced::widget::image::Viewer::new(handle.clone()).width(w).height(h).min_scale(0.5).max_scale(8.0).scale_step(0.15).into(),
            None => mascot::loading(tr("Loading…", "Lädt …")),
        };
        let gif = url.split(['?', '#']).next().unwrap_or("").to_ascii_lowercase().ends_with(".gif");
        let saved = self.settings.gifs.iter().any(|u| u == url);
        let mut actions = row![
            text(tr("Mouse wheel: zoom · drag: move", "Mausrad: zoomen · ziehen: verschieben")).size(12).color(style::muted()),
            button(icons::labelled_bold(tr("💾 Save", "💾 Speichern"), 13.0)).padding([6, 12]).style(style::pill).on_press(Message::SavePicture(url.to_string())),
            button(text(tr("Open in browser", "Im Browser öffnen")).size(13)).padding([6, 12]).style(style::ghost).on_press(Message::OpenLink(url.to_string())),
            button(text(tr("Copy link", "Link kopieren")).size(13)).padding([6, 12]).style(style::ghost).on_press(Message::CopyText(url.to_string())),
        ]
        .spacing(6);
        if gif {
            let label = if saved { tr("★ In my GIFs (remove)", "★ In meinen GIFs (entfernen)") } else { tr("☆ Add to my GIFs", "☆ Zu meinen GIFs") };
            actions = actions.push(button(text(label).size(13)).padding([6, 12]).style(style::row(saved)).on_press(Message::ToggleGifSaved(url.to_string())));
        }
        container(column![shown, actions].spacing(10).align_x(Alignment::Center)).padding(14).style(style::card).into()
    }

    fn view_members(&self) -> Element<'_, Message> {
        let n = self.group.as_ref().and_then(|g| self.members.get(g)).map(|(_, l)| l.len()).unwrap_or(0);
        let head = container(text(format!("{} · {n}", tr("MEMBERS", "MITGLIEDER"))).size(12).font(style::MANROPE_BOLD).color(style::muted())).padding([18, 16]).height(52);
        container(column![head, self.members_list(false)]).width(250).height(Length::Fill).style(style::panel_bg).into()
    }
}

/* ------------------------------------------------------------------ */
/* Small view helpers                                                  */
/* ------------------------------------------------------------------ */

fn section<'a>(label: &'a str) -> Element<'a, Message> {
    container(text(label).size(11).font(style::MANROPE_BOLD).color(style::muted())).padding([6, 8]).into()
}

/// A round letter avatar until the profile picture has loaded.
fn letter_avatar<'a>(seed: &[u8], name: &str, size: u16) -> Element<'a, Message> {
    // No name at all (faces on group cards): just the colour.
    let letter: String = if name.is_empty() { String::new() } else { name.chars().find(|c| c.is_alphanumeric()).map(|c| c.to_uppercase().collect()).unwrap_or_else(|| "?".into()) };
    let color = style::person_color(seed);
    container(text(letter).size(size as f32 * 0.45).font(style::MANROPE_BOLD).color(style::bg()))
        .center_x(size as f32)
        .center_y(size as f32)
        .style(move |_: &Theme| container::Style {
            background: Some(iced::Background::Color(color)),
            border: iced::Border { radius: (size as f32 / 2.0).into(), ..iced::Border::default() },
            ..container::Style::default()
        })
        .into()
}

/// A round counter: mentions in pink, unread in lilac.
fn badge<'a>(n: usize, mention: bool) -> Element<'a, Message> {
    let label = if n > 99 { "99+".to_string() } else if mention { format!("@{n}") } else { n.to_string() };
    container(text(label).size(11).font(style::MANROPE_BOLD).color(style::bg()))
        .padding([1, 6])
        .style(move |_: &Theme| container::Style {
            background: Some(iced::Background::Color(if mention { style::pink() } else { style::lilac() })),
            border: iced::Border { radius: 999.0.into(), ..iced::Border::default() },
            ..container::Style::default()
        })
        .into()
}

/// One formatted piece of a word.
fn styled_text<'a>(seg: String, f: compose::Fmt) -> Element<'a, Message> {
    let mut span = iced::widget::span(seg).size(style::read_px(15.0)).font(style::read_font());
    if f.bold {
        span = span.font(iced::Font { weight: iced::font::Weight::Bold, ..style::read_font() });
    }
    if f.italic {
        span = span.font(iced::Font { style: iced::font::Style::Italic, weight: if f.bold { iced::font::Weight::Bold } else { iced::font::Weight::Normal }, ..style::read_font() }).color(style::soft());
    }
    if f.code {
        span = span.font(iced::Font::MONOSPACE).color(style::lilac()).background(iced::Color { a: 0.5, ..style::hover() });
    }
    if f.strike {
        span = span.strikethrough(true).color(style::muted());
    }
    if f.spoiler {
        span = span.color(style::hover()).background(style::hover());
    }
    iced::widget::rich_text([span]).line_height(style::read_line()).on_link_click(iced::never).wrapping(text::Wrapping::WordOrGlyph).into()
}

/// The date between days in a chat ("Today", "10 Nov").
fn day_line<'a>(at: u64) -> Element<'a, Message> {
    let rule = || container(space().height(1).width(Length::Fill)).style(style::fill(style::hover()));
    row![rule(), text(ui::day_label(at)).size(12).font(style::MANROPE_BOLD).color(style::muted()), rule()]
        .spacing(10)
        .align_y(Alignment::Center)
        .padding([10, 0])
        .into()
}

/// The "new" line in the chat.
fn new_line<'a>() -> Element<'a, Message> {
    let rule = || container(space().height(1).width(Length::Fill)).style(style::fill(style::pink()));
    row![rule(), text(tr("NEW", "NEU")).size(11).font(style::MANROPE_BOLD).color(style::pink()), rule()]
        .spacing(8)
        .align_y(Alignment::Center)
        .padding([8, 0])
        .into()
}

/// A square picture with rounded corners (half the size: a circle).
fn rounded<'a>(handle: &image::Handle, size: f32, radius: f32) -> Element<'a, Message> {
    image(handle.clone())
        .width(size)
        .height(size)
        .content_fit(iced::ContentFit::Cover)
        .border_radius(radius)
        .into()
}

fn rounded_banner<'a>(handle: &image::Handle) -> Element<'a, Message> {
    image(handle.clone()).width(96).height(32).content_fit(iced::ContentFit::Cover).border_radius(6.0).into()
}

fn emoji_image<'a>(handle: &image::Handle, size: f32) -> Element<'a, Message> {
    // Fixed height, width from the picture: wide emoji stay wide (up to 4:1).
    container(image(handle.clone()).height(size).content_fit(iced::ContentFit::Contain)).max_width(size * 4.0).into()
}

fn short_npub(pubkey: &PublicKey) -> String {
    let npub = pubkey.to_bech32().unwrap_or_default();
    format!("{}…{}", &npub[..10], &npub[npub.len() - 4..])
}

fn excerpt(text: &str, max: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= max { flat } else { format!("{}…", flat.chars().take(max).collect::<String>()) }
}

/// Just the clock time, for follow-up messages.
fn short_time(at: Timestamp) -> String {
    use chrono::{Local, TimeZone};
    Local.timestamp_opt(at.as_secs() as i64, 0).single().map(|t| t.format("%H:%M").to_string()).unwrap_or_default()
}

fn time_label(at: Timestamp) -> String {
    use chrono::{Local, TimeZone};
    let Some(when) = Local.timestamp_opt(at.as_secs() as i64, 0).single() else { return String::new() };
    let now = Local::now();
    if when.date_naive() == now.date_naive() {
        when.format("%H:%M").to_string()
    } else {
        i18n::date_time(&when)
    }
}

/// A vertical scrollable with a thin, themed scrollbar that sits beside the
/// content instead of over it.
/// The menus above my name and the sound button start here (right of the rail).
const FOOT_MENU_X: f32 = 80.0;
const AUDIO_MENU_WIDTH: f32 = 320.0;
const READING_MENU_WIDTH: f32 = 350.0;
/// About its height with the brightness line, to keep it on the screen.
const READING_MENU_HEIGHT: f32 = 390.0;

/// The list of a page that has just one (its position: `App::page_offsets`).
const PAGE_SCROLL: &str = "page_scroll";

fn page_scroll<'a>(section: Section, content: impl Into<Element<'a, Message>>) -> iced::widget::Scrollable<'a, Message> {
    vscroll(content).id(PAGE_SCROLL).on_scroll(move |v| Message::Scrolled(ScrollSpot::Page(section), v.absolute_offset().y)).height(Length::Fill)
}

fn vscroll<'a>(content: impl Into<Element<'a, Message>>) -> iced::widget::Scrollable<'a, Message> {
    scrollable(content)
        .direction(scrollable::Direction::Vertical(scrollable::Scrollbar::new().width(6).scroller_width(6).spacing(4)))
        .style(style::scrollbar)
}

/// One line that is cut off at the edge instead of running over its neighbours.
/// Longer than the room: it scrolls by itself after a while (marquee).
fn clip1<'a>(t: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    container(marquee::marquee(t)).width(Length::Fill).clip(true).into()
}

fn settings_heading<'a>(label: &'a str) -> Element<'a, Message> {
    text(label).font(style::MANROPE_BOLD).size(16).into()
}

fn settings_hint<'a>(label: &'a str) -> Element<'a, Message> {
    text(label).size(12).color(style::muted()).into()
}

/// Opens a web link in the system browser, as in the phone app; never an
/// embedded one. Only http(s); the link is parsed and written out again, so
/// no shell ever sees raw text from a note (Windows: no `cmd /C start`,
/// where `&` or `|` in a link would run commands).
pub fn open_url(raw: &str) {
    let Ok(url) = reqwest::Url::parse(raw.trim()) else { return };
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return;
    }
    let url = url.to_string();
    let _ = if cfg!(windows) {
        std::process::Command::new("rundll32.exe").args(["url.dll,FileProtocolHandler", &url]).spawn()
    } else if cfg!(target_os = "macos") {
        std::process::Command::new("open").arg(&url).spawn()
    } else {
        std::process::Command::new("xdg-open").arg(&url).spawn()
    };
}

/// Opens a file on this computer with the app registered for its type.
fn open_path(path: &std::path::Path) {
    let _ = if cfg!(windows) {
        std::process::Command::new("explorer").arg(path).spawn()
    } else if cfg!(target_os = "macos") {
        std::process::Command::new("open").arg(path).spawn()
    } else {
        std::process::Command::new("xdg-open").arg(path).spawn()
    };
}

/// Opens a URI scheme in the app registered for it (zap: "lightning:";
/// profiles: "nostr:"). Unlike `open_url`, no http(s) check.
fn open_scheme(raw: &str) {
    let _ = if cfg!(windows) {
        std::process::Command::new("rundll32.exe").args(["url.dll,FileProtocolHandler", raw]).spawn()
    } else if cfg!(target_os = "macos") {
        std::process::Command::new("open").arg(raw).spawn()
    } else {
        std::process::Command::new("xdg-open").arg(raw).spawn()
    };
}

/// Windows without a graphics card (virtual machines: QXL, basic display)
/// gives wgpu only Microsoft's software adapter (WARP, "Microsoft Basic Render
/// Driver"). There wgpu draws backgrounds and borders with an old window size
/// after a resize, snap or zoom, while the text is right; iced's own software
/// renderer (tiny-skia) draws correctly. Choose it unless ICED_BACKEND is set.
/// Returns the software adapter's name when it switched.
#[cfg(windows)]
fn software_renderer_if_no_gpu() -> Option<String> {
    if std::env::var_os("ICED_BACKEND").is_some() {
        return None;
    }
    let backends = wgpu::Backends::from_env().unwrap_or(wgpu::Backends::PRIMARY);
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor { backends, ..Default::default() });
    let adapters: Vec<wgpu::AdapterInfo> = instance.enumerate_adapters(backends).iter().map(|a| a.get_info()).collect();
    let software = |a: &wgpu::AdapterInfo| a.device_type == wgpu::DeviceType::Cpu || a.name.contains("Basic Render");
    if adapters.is_empty() || adapters.iter().any(|a| !software(a)) {
        return None;
    }
    // SAFETY: Windows keeps the environment behind a lock; iced reads the
    // variable later on this thread.
    unsafe { std::env::set_var("ICED_BACKEND", "tiny-skia") };
    Some(adapters[0].name.clone())
}

/// Windows: GStreamer comes in the app's folder (DLLs beside the .exe,
/// plugins in lib\gstreamer-1.0). Point GStreamer, GIO and TLS there before
/// any thread starts, so an installed GStreamer or old registry never mixes in.
#[cfg(all(windows, feature = "media"))]
fn bundled_gstreamer() {
    let Some(dir) = std::env::current_exe().ok().and_then(|e| e.parent().map(|p| p.to_path_buf())) else { return };
    let plugins = dir.join("lib").join("gstreamer-1.0");
    if !plugins.is_dir() {
        return;
    }
    let registry = directories::ProjectDirs::from("com", "raijin", "fujin-air").map(|d| d.cache_dir().join("gst-registry.bin"));
    // SAFETY: called first thing in main, before any other thread exists.
    unsafe {
        std::env::set_var("GST_PLUGIN_SYSTEM_PATH_1_0", &plugins);
        std::env::remove_var("GST_PLUGIN_PATH_1_0");
        std::env::remove_var("GST_PLUGIN_PATH");
        std::env::set_var("GST_PLUGIN_SCANNER_1_0", dir.join("libexec").join("gstreamer-1.0").join("gst-plugin-scanner.exe"));
        std::env::set_var("GIO_MODULE_DIR", dir.join("lib").join("gio").join("modules"));
        let certs = dir.join("etc").join("ssl").join("certs").join("ca-certificates.crt");
        if certs.is_file() {
            std::env::set_var("SSL_CERT_FILE", certs);
        }
        if let Some(r) = registry {
            if let Some(p) = r.parent() {
                let _ = std::fs::create_dir_all(p);
            }
            std::env::set_var("GST_REGISTRY_1_0", r);
        }
    }
}
