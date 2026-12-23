//! The Nostrord-like shell: the rail (Fujin logo = home, my groups, DMs and
//! notifications at the bottom), the home page with group cards, the group
//! sidebar (chat, threads, members, voice room), group info, joining and
//! adding groups, the notification centre, group threads (NIP-7D/NIP-22),
//! the quick switcher (Ctrl+K) and the shortcut list (Ctrl+/).

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use iced::widget::{button, column, container, mouse_area, row, space, svg, text, text_input, toggler, Column, Row};
use iced::{Alignment, Element, Length, Task, Theme};
use nostr_sdk::prelude::*;

use crate::groups::{self, GroupRef};
use crate::icons::{self, Line};
use crate::media::Fit;
use crate::media_ui::MediaMsg;
use crate::search::SearchMsg;
use crate::store::NotifyLevel;
use crate::{
    badge, clip1, excerpt, kinetic, letter_avatar, net, rounded, section, store, style, time_label, tr, vscroll, App, Menu,
    Message, Overlay, Section,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HomeTab {
    #[default]
    Mine,
    Friends,
    Recommended,
    Relays,
    People,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SideTab {
    #[default]
    Friends,
    Saved,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GroupPage {
    #[default]
    Chat,
    Threads,
    Members,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NotifFilter {
    #[default]
    All,
    Mentions,
    Replies,
    Messages,
    Reactions,
}

#[derive(Debug, Clone, PartialEq)]
pub enum NotifKind {
    /// @mention in a group chat.
    Mention,
    /// A reply to my group message.
    Reply,
    /// A reaction to my group message (the emoji).
    Reaction(String),
    /// A direct message.
    Message,
    /// A note that mentions me.
    FeedMention,
    /// A reply to my note.
    FeedReply,
    /// A reaction to my note.
    FeedReaction(String),
    Repost,
    /// A zap: sats.
    Zap(u64),
}

#[derive(Debug, Clone)]
pub struct Notif {
    pub id: EventId,
    pub at: u64,
    pub kind: NotifKind,
    pub from: PublicKey,
    pub group: Option<GroupRef>,
    pub text: String,
    /// The message or note it is about (a reaction's target, a reply itself).
    pub target: Option<EventId>,
    /// A private message: which mailbox it came to.
    pub mailbox: crate::mailbox::Who,
}

/// Width of the side column, open and folded.
pub const SIDE: f32 = 260.0;
pub const SLIM: f32 = 64.0;

/// Where the quick switcher can go.
#[derive(Debug, Clone)]
pub enum Jump {
    Group(GroupRef),
    Dm(PublicKey),
    Home,
    Groups,
    Notifications,
    /// These words on the search page.
    Search(String),
}

#[derive(Debug, Clone)]
pub enum UiMsg {
    /// The groups page.
    ShowHome,
    /// What the app starts with (the logo): my circle, unless chosen otherwise.
    ShowStart,
    /// Folds the side column to a strip of icons, and back.
    ToggleSide,
    ShowNotifications,
    HomeTab(HomeTab),
    HomeFilter(String),
    HomeRelay(Option<String>),
    SideTab(SideTab),
    FriendFilter(String),
    Page(GroupPage),
    ToggleMembers,
    MemberFilter(String),
    /// Opens (Some) or closes (None) the message search of the open chat.
    Search(Option<String>),
    SearchStep(i32),
    JumpTo(EventId),
    FlashTick,
    GroupInfo(GroupRef),
    SetNotify(GroupRef, NotifyLevel),
    SetPrivateOnList(GroupRef, bool),
    LeaveGroup(GroupRef),
    AddGroup,
    JoinGroup,
    JoinInput(String),
    JoinCodeInput(String),
    JoinSubmit,
    NotifFilter(NotifFilter),
    NotifUnread(bool),
    NotifGroup(Option<GroupRef>),
    MarkAllRead,
    OpenNotif(EventId),
    Switcher,
    SwitcherInput(String),
    SwitchTo(Jump),
    SwitcherFirst,
    Shortcuts,
    /// Alt+↑ / Alt+↓: the previous / next group in the rail.
    StepGroup(i32),
    GroupMenu(GroupRef),
    OpenThread(Option<EventId>),
    NewThread(bool),
    ThreadTitle(String),
    ThreadBody(iced::widget::text_editor::Action),
    PostThread,
    ThreadPosted(Result<Event, String>),
    CommentInput(iced::widget::text_editor::Action),
    SendComment,
    CommentSent(Result<Event, String>),
    ToggleBookmark(EventId),
    BookmarksSaved(Result<Event, String>),
    BookmarkedNotes(Vec<Event>),
    MarkGroupRead(GroupRef),
}

/// State of the shell (kept apart from the chat and feed state in `App`).
#[derive(Default)]
pub struct UiState {
    pub home_tab: HomeTab,
    pub home_filter: String,
    pub home_relay: Option<String>,
    pub side_tab: SideTab,
    pub friend_filter: String,
    pub page: GroupPage,
    pub hide_members: bool,
    pub member_filter: String,
    pub search: Option<String>,
    pub search_at: usize,
    /// A message to highlight for a moment (jumped to).
    pub flash: Option<(EventId, std::time::Instant)>,
    pub join_input: String,
    pub join_code: String,
    pub join_error: Option<String>,
    pub notifs: Vec<Notif>,
    pub notif_ids: HashSet<EventId>,
    /// Everything up to here (unix seconds) has been seen.
    pub notif_read: u64,
    pub notif_filter: NotifFilter,
    pub notif_unread_only: bool,
    pub notif_group: Option<GroupRef>,
    pub notif_sub: Option<SubscriptionId>,
    pub switcher: String,
    /// Group threads (kind 11) per group, newest first.
    pub threads: HashMap<GroupRef, Vec<Event>>,
    /// Comments (kind 1111) per thread, oldest first.
    pub comments: HashMap<EventId, Vec<Event>>,
    pub thread_seen: HashSet<EventId>,
    pub open_thread: Option<EventId>,
    pub new_thread: bool,
    pub thread_title: String,
    pub thread_body: crate::draft::Draft,
    pub comment: crate::draft::Draft,
    pub posting: bool,
    /// Joins, leaves and removals per group (kinds 9000, 9001, 9022).
    pub system: HashMap<GroupRef, Vec<Event>>,
    /// Saved notes (kind 10003) and their ids, newest first.
    pub bookmarks: Option<Event>,
    pub bookmark_ids: Vec<EventId>,
    /// Groups kept privately on my list (encrypted).
    pub private_groups: Vec<GroupRef>,
    /// When someone last wrote in the open group (for the "active" dot).
    pub last_seen: HashMap<PublicKey, u64>,
}

/// A notification is something for me in a group I follow, a DM or a note.
pub const NOTIF_KIND_ZAP: u16 = 9735;

impl App {
    /* -------------------------------------------------------------- */
    /* Update                                                          */
    /* -------------------------------------------------------------- */

    pub fn update_ui(&mut self, msg: UiMsg) -> Task<Message> {
        match msg {
            UiMsg::ShowHome => {
                self.leave_dm();
                self.section = Section::Home;
                self.thread_root = None;
            }
            UiMsg::ShowStart => {
                return match self.settings.start_area {
                    store::StartArea::Groups => self.update_ui(UiMsg::ShowHome),
                    store::StartArea::Everyone => self.update(Message::FeedTab(crate::feed::Tab::All)),
                    store::StartArea::Circle => self.update(Message::FeedTab(crate::feed::Tab::Circle)),
                    store::StartArea::Live => self.update(Message::Media(MediaMsg::ShowLive)),
                    store::StartArea::Music => self.update(Message::Media(MediaMsg::ShowMusic(self.media.audio_tab))),
                };
            }
            UiMsg::ToggleSide => {
                self.menu = None;
                self.settings.side_hidden = !self.settings.side_hidden;
                store::save_settings(&self.settings);
            }
            UiMsg::ShowNotifications => {
                self.leave_dm();
                self.section = Section::Notifications;
            }
            UiMsg::HomeTab(t) => {
                self.ui.home_tab = t;
                if self.section != Section::Home {
                    self.section = Section::Home;
                }
            }
            UiMsg::HomeFilter(s) => self.ui.home_filter = s,
            UiMsg::HomeRelay(r) => {
                self.ui.home_relay = r.clone();
                if let Some(relay) = r {
                    return self.watch_relay(relay);
                }
            }
            UiMsg::SideTab(t) => self.ui.side_tab = t,
            UiMsg::FriendFilter(s) => {
                self.ui.friend_filter = s.clone();
                return self.update_people(crate::people::PeopleMsg::Query(s));
            }
            UiMsg::Page(p) => {
                self.ui.page = p;
                self.ui.open_thread = None;
                self.ui.new_thread = false;
            }
            UiMsg::ToggleMembers => self.ui.hide_members = !self.ui.hide_members,
            UiMsg::MemberFilter(s) => self.ui.member_filter = s,
            UiMsg::Search(q) => {
                let opening = self.ui.search.is_none() && q.is_some();
                self.ui.search = q;
                self.ui.search_at = 0;
                self.ui.page = GroupPage::Chat;
                if opening {
                    return iced::widget::operation::focus("chat_search");
                }
                if let Some(id) = self.search_hits().first().copied() {
                    return self.jump_to(id);
                }
            }
            UiMsg::SearchStep(d) => {
                let hits = self.search_hits();
                if hits.is_empty() {
                    return Task::none();
                }
                let n = hits.len() as i32;
                self.ui.search_at = ((self.ui.search_at as i32 + d).rem_euclid(n)) as usize;
                return self.jump_to(hits[self.ui.search_at]);
            }
            UiMsg::JumpTo(id) => return self.jump_to(id),
            UiMsg::FlashTick => {
                if self.ui.flash.is_some_and(|(_, at)| at.elapsed() > Duration::from_millis(1800)) {
                    self.ui.flash = None;
                }
            }
            UiMsg::GroupInfo(g) => {
                self.menu = None;
                self.overlay = Some(Overlay::GroupInfo(g));
            }
            UiMsg::SetNotify(g, level) => {
                if level == NotifyLevel::Mentions {
                    self.settings.group_notify.remove(&g.code());
                } else {
                    self.settings.group_notify.insert(g.code(), level);
                }
                store::save_settings(&self.settings);
            }
            UiMsg::SetPrivateOnList(g, on) => {
                if !self.can_sign() || !self.account_loaded {
                    return Task::none();
                }
                self.ui.private_groups.retain(|x| x != &g);
                if on {
                    self.ui.private_groups.push(g);
                }
                return self.save_group_list();
            }
            UiMsg::LeaveGroup(g) => {
                self.overlay = None;
                if self.group.as_ref() != Some(&g) {
                    let open = self.open_group(g);
                    return Task::batch([open, Task::done(Message::Leave)]);
                }
                return self.update(Message::Leave);
            }
            UiMsg::AddGroup => {
                self.menu = None;
                self.overlay = Some(Overlay::AddGroup);
            }
            UiMsg::JoinGroup => {
                self.ui.join_error = None;
                self.overlay = Some(Overlay::JoinGroup);
                return iced::widget::operation::focus("join_input");
            }
            UiMsg::JoinInput(s) => {
                self.ui.join_input = s;
                self.ui.join_error = None;
            }
            UiMsg::JoinCodeInput(s) => self.ui.join_code = s,
            UiMsg::JoinSubmit => {
                let Some((group, code)) = parse_invite(&self.ui.join_input) else {
                    self.ui.join_error = Some(
                        tr("Paste a group link, naddr or code like groups.example.com'abc.", "Füge einen Gruppen-Link, naddr oder Code wie groups.example.com'abc ein.").into(),
                    );
                    return Task::none();
                };
                self.overlay = None;
                self.ui.join_input.clear();
                if let Some(c) = code.or_else(|| Some(self.ui.join_code.trim().to_string()).filter(|c| !c.is_empty())) {
                    self.join_code = c;
                }
                self.ui.join_code.clear();
                self.add_to_rail(&group.relay);
                self.section = Section::Groups;
                self.ui.page = GroupPage::Chat;
                let watch = self.watch_relay(group.relay.clone());
                let open = self.open_group(group);
                return Task::batch([watch, open]);
            }
            UiMsg::NotifFilter(f) => self.ui.notif_filter = f,
            UiMsg::NotifUnread(on) => self.ui.notif_unread_only = on,
            UiMsg::NotifGroup(g) => self.ui.notif_group = g,
            UiMsg::MarkAllRead => {
                self.ui.notif_read = Timestamp::now().as_secs();
                self.read_dirty = true;
                self.save_read();
            }
            UiMsg::OpenNotif(id) => {
                let Some(n) = self.ui.notifs.iter().find(|n| n.id == id).cloned() else { return Task::none() };
                match (&n.kind, n.group.clone()) {
                    (_, Some(g)) => {
                        self.section = Section::Groups;
                        self.ui.page = GroupPage::Chat;
                        let open = self.open_group(g);
                        let target = match n.kind {
                            NotifKind::Reaction(_) => n.target.unwrap_or(n.id),
                            _ => n.id,
                        };
                        return Task::batch([open, Task::done(Message::Ui(UiMsg::JumpTo(target)))]);
                    }
                    (NotifKind::Message, None) => return self.update(Message::OpenDmIn(n.mailbox, n.from)),
                    _ => {
                        self.section = Section::Feed;
                        let target = match n.kind {
                            NotifKind::FeedReaction(_) | NotifKind::Repost | NotifKind::Zap(_) => n.target.unwrap_or(n.id),
                            _ => n.id,
                        };
                        return self.update(Message::OpenThread(target));
                    }
                }
            }
            UiMsg::Switcher => {
                self.menu = None;
                self.ui.switcher.clear();
                self.overlay = Some(Overlay::Switcher);
                return iced::widget::operation::focus("switcher");
            }
            UiMsg::SwitcherInput(s) => self.ui.switcher = s,
            UiMsg::SwitcherFirst => {
                if let Some((_, jump)) = self.switcher_hits().into_iter().next() {
                    return self.update_ui(UiMsg::SwitchTo(jump));
                }
            }
            UiMsg::SwitchTo(jump) => {
                self.overlay = None;
                match jump {
                    Jump::Group(g) => {
                        self.leave_dm();
                        self.section = Section::Groups;
                        self.ui.page = GroupPage::Chat;
                        return self.open_group(g);
                    }
                    Jump::Dm(p) => return self.update(Message::OpenDm(p)),
                    Jump::Home => return self.update_ui(UiMsg::ShowStart),
                    Jump::Groups => return self.update_ui(UiMsg::ShowHome),
                    Jump::Search(q) => return self.update(Message::Search(SearchMsg::For(q))),
                    Jump::Notifications => return self.update_ui(UiMsg::ShowNotifications),
                }
            }
            UiMsg::Shortcuts => {
                self.menu = None;
                self.overlay = if matches!(self.overlay, Some(Overlay::Shortcuts)) { None } else { Some(Overlay::Shortcuts) };
            }
            UiMsg::StepGroup(d) => {
                if self.saved.is_empty() {
                    return Task::none();
                }
                let n = self.saved.len() as i32;
                let at = self.group.as_ref().and_then(|g| self.saved.iter().position(|s| s == g)).map(|i| i as i32).unwrap_or(if d > 0 { -1 } else { 0 });
                let next = self.saved[((at + d).rem_euclid(n)) as usize].clone();
                self.leave_dm();
                self.section = Section::Groups;
                self.ui.page = GroupPage::Chat;
                return self.open_group(next);
            }
            UiMsg::GroupMenu(g) => self.menu = Some((Menu::Group(g), crate::cursor::last())),
            UiMsg::OpenThread(id) => {
                self.ui.open_thread = id;
                self.ui.new_thread = false;
                self.ui.comment.clear();
                if let Some(id) = id
                    && let Some(root) = self.group.as_ref().and_then(|g| self.ui.threads.get(g)).and_then(|l| l.iter().find(|e| e.id == id))
                {
                    self.want(root.pubkey);
                }
            }
            UiMsg::NewThread(on) => {
                self.ui.new_thread = on;
                self.ui.open_thread = None;
                if on {
                    return iced::widget::operation::focus("thread_title");
                }
            }
            UiMsg::ThreadTitle(s) => self.ui.thread_title = s,
            UiMsg::ThreadBody(a) => self.ui.thread_body.perform(a),
            UiMsg::PostThread => {
                let Some(group) = self.group.clone() else { return Task::none() };
                let (title, body) = (self.ui.thread_title.trim().to_string(), self.ui.thread_body.trim().to_string());
                if title.is_empty() || self.ui.posting || !self.can_sign() {
                    return Task::none();
                }
                self.ui.posting = true;
                let builder = EventBuilder::new(Kind::Custom(groups::THREAD), body)
                    .tag(Tag::custom("h", [group.id.clone()]))
                    .tag(Tag::custom("title", [title]));
                return Task::perform(net::publish(group.relay.clone(), builder), |r| Message::Ui(UiMsg::ThreadPosted(r)));
            }
            UiMsg::ThreadPosted(res) => {
                self.ui.posting = false;
                match res {
                    Ok(event) => {
                        self.ui.thread_title.clear();
                        self.ui.thread_body.clear();
                        self.ui.new_thread = false;
                        self.ui.open_thread = Some(event.id);
                        if let Some(g) = self.group.clone() {
                            self.add_group_thread(g, event);
                        }
                    }
                    Err(e) => self.notice = Some(e),
                }
            }
            UiMsg::CommentInput(a) => self.ui.comment.perform(a),
            UiMsg::SendComment => {
                let (Some(group), Some(root_id)) = (self.group.clone(), self.ui.open_thread) else { return Task::none() };
                let text = self.ui.comment.trim().to_string();
                let Some(root) = self.ui.threads.get(&group).and_then(|l| l.iter().find(|e| e.id == root_id)).cloned() else { return Task::none() };
                if text.is_empty() || self.ui.posting || !self.can_sign() {
                    return Task::none();
                }
                self.ui.posting = true;
                let (text, mentioned) = crate::compose::apply_mentions(&text, &self.picked);
                let mut builder = EventBuilder::new(Kind::Custom(groups::COMMENT), text)
                    .tag(Tag::custom("h", [group.id.clone()]))
                    .tag(Tag::custom("E", [root.id.to_hex(), group.relay.clone(), root.pubkey.to_hex()]))
                    .tag(Tag::custom("K", [groups::THREAD.to_string()]))
                    .tag(Tag::custom("P", [root.pubkey.to_hex()]))
                    .tag(Tag::custom("e", [root.id.to_hex(), group.relay.clone(), root.pubkey.to_hex()]))
                    .tag(Tag::custom("k", [groups::THREAD.to_string()]))
                    .tag(Tag::custom("p", [root.pubkey.to_hex()]));
                for p in mentioned {
                    builder = builder.tag(Tag::public_key(p));
                }
                return Task::perform(net::publish(group.relay.clone(), builder), |r| Message::Ui(UiMsg::CommentSent(r)));
            }
            UiMsg::CommentSent(res) => {
                self.ui.posting = false;
                match res {
                    Ok(event) => {
                        self.ui.comment.clear();
                        self.add_comment(event);
                    }
                    Err(e) => self.notice = Some(e),
                }
            }
            UiMsg::ToggleBookmark(id) => {
                if !self.can_sign() || !self.account_loaded {
                    return Task::none();
                }
                let saved = self.ui.bookmark_ids.contains(&id);
                let base = self.ui.bookmarks.clone();
                let mut tags: Vec<Tag> = base
                    .as_ref()
                    .map(|e| e.tags.iter().filter(|t| !(t.as_slice().len() >= 2 && t.as_slice()[0] == "e" && t.as_slice()[1] == id.to_hex())).cloned().collect())
                    .unwrap_or_default();
                if saved {
                    self.ui.bookmark_ids.retain(|x| *x != id);
                } else {
                    tags.push(Tag::event(id));
                    self.ui.bookmark_ids.insert(0, id);
                }
                let content = base.map(|e| e.content).unwrap_or_default();
                let msg = if saved { tr("Removed from saved.", "Aus Gespeichert entfernt.") } else { tr("🔖 Saved.", "🔖 Gespeichert.") };
                self.toast = Some((msg.into(), std::time::Instant::now()));
                return Task::perform(net::publish_general(EventBuilder::new(Kind::Bookmarks, content).tags(tags)), |r| Message::Ui(UiMsg::BookmarksSaved(r)));
            }
            UiMsg::BookmarksSaved(res) => match res {
                Ok(e) => self.ui.bookmarks = Some(e),
                Err(e) => self.notice = Some(format!("{}: {e}", tr("Not saved", "Nicht gespeichert"))),
            },
            UiMsg::BookmarkedNotes(events) => {
                for e in events {
                    self.want(e.pubkey);
                    self.want_pictures(&e.content);
                    self.notes.entry(e.id).or_insert(e);
                }
            }
            UiMsg::MarkGroupRead(g) => {
                self.menu = None;
                self.mark_read(&g);
                self.save_read();
            }
        }
        Task::none()
    }

    /// Saves my group list with the private part encrypted.
    pub fn save_group_list(&mut self) -> Task<Message> {
        Task::perform(net::save_group_list(self.group_list.clone(), self.saved.clone(), self.ui.private_groups.clone()), Message::ListSaved)
    }

    /// Scrolls the chat near a message and highlights it.
    pub fn jump_to(&mut self, id: EventId) -> Task<Message> {
        self.ui.flash = Some((id, std::time::Instant::now()));
        let Some(chat) = self.group.as_ref().and_then(|g| self.chats.get(g)) else { return Task::none() };
        let Some(at) = chat.iter().position(|e| e.id == id) else { return Task::none() };
        let y = if chat.len() <= 1 { 1.0 } else { at as f32 / (chat.len() - 1) as f32 };
        iced::widget::operation::snap_to("chat_scroll", iced::widget::scrollable::RelativeOffset { x: 0.0, y })
    }

    /// Messages of the open chat that contain the search text, oldest first.
    pub fn search_hits(&self) -> Vec<EventId> {
        let (Some(q), Some(g)) = (self.ui.search.as_ref(), self.group.as_ref()) else { return Vec::new() };
        let q = q.trim().to_lowercase();
        if q.is_empty() {
            return Vec::new();
        }
        self.chats
            .get(g)
            .map(|c| {
                c.iter()
                    .filter(|e| groups::chat_text(e).to_lowercase().contains(&q) || self.name(&e.pubkey).to_lowercase().contains(&q))
                    .map(|e| e.id)
                    .collect()
            })
            .unwrap_or_default()
    }

    pub fn notify_level(&self, g: &GroupRef) -> NotifyLevel {
        self.settings.group_notify.get(&g.code()).copied().unwrap_or_default()
    }

    pub fn add_group_thread(&mut self, group: GroupRef, event: Event) {
        if !self.ui.thread_seen.insert(event.id) {
            return;
        }
        self.want(event.pubkey);
        let list = self.ui.threads.entry(group).or_default();
        let at = list.partition_point(|e| e.created_at > event.created_at);
        list.insert(at, event);
    }

    pub fn add_comment(&mut self, event: Event) {
        if !self.ui.thread_seen.insert(event.id) {
            return;
        }
        let root = event
            .tags
            .iter()
            .map(|t| t.as_slice())
            .find(|t| t.len() >= 2 && t[0] == "E")
            .or_else(|| event.tags.iter().map(|t| t.as_slice()).find(|t| t.len() >= 2 && t[0] == "e"))
            .and_then(|t| EventId::from_hex(&t[1]).ok());
        let Some(root) = root else { return };
        self.want(event.pubkey);
        let list = self.ui.comments.entry(root).or_default();
        let at = list.partition_point(|e| e.created_at <= event.created_at);
        list.insert(at, event);
    }

    pub fn add_system(&mut self, group: GroupRef, event: Event) {
        if !self.ui.thread_seen.insert(event.id) {
            return;
        }
        for p in system_people(&event) {
            self.want(p);
        }
        let list = self.ui.system.entry(group).or_default();
        let at = list.partition_point(|e| e.created_at <= event.created_at);
        list.insert(at, event);
    }

    /// Adds a notification (once), newest first.
    pub fn push_notif(&mut self, n: Notif) {
        if Some(n.from) == self.me() || self.muted.contains(&n.from) || !self.ui.notif_ids.insert(n.id) {
            return;
        }
        if let Some(g) = &n.group
            && self.notify_level(g) == NotifyLevel::Muted
        {
            return;
        }
        self.want(n.from);
        let at = self.ui.notifs.partition_point(|x| x.at > n.at);
        self.ui.notifs.insert(at, n);
        self.ui.notifs.truncate(500);
    }

    pub fn notif_unread(&self) -> usize {
        self.ui.notifs.iter().filter(|n| n.at > self.ui.notif_read && n.kind != NotifKind::Message).count()
    }

    /// Notes about me (mentions, replies, reactions, reposts, zaps), live.
    pub fn watch_notifs(&mut self) -> Task<Message> {
        let Some(me) = self.me() else { return Task::none() };
        if self.ui.notif_sub.is_some() {
            return Task::none();
        }
        // Set before asking: a fast relay answers before subscribe() returns.
        let sub = SubscriptionId::generate();
        self.ui.notif_sub = Some(sub.clone());
        let since = Timestamp::from(Timestamp::now().as_secs().saturating_sub(7 * 24 * 3600));
        let filters = vec![Filter::new()
            .kinds([Kind::TextNote, Kind::Repost, Kind::Reaction, Kind::Custom(NOTIF_KIND_ZAP)])
            .pubkey(me)
            .since(since)
            .limit(200)];
        let mut relays = self.feed_relays();
        relays.extend(self.read_relays.iter().filter(|r| !relays.contains(r)).cloned().collect::<Vec<_>>());
        Task::perform(net::watch_general_as(sub, filters, relays), |r| match r {
            Ok(id) => Message::NotifWatched(Some(id)),
            Err(_) => Message::NotifWatched(None),
        })
    }

    /// The notes that reactions, reposts and zaps are about (for their text).
    pub fn load_notif_targets(&mut self) -> Task<Message> {
        let ids: Vec<EventId> = self
            .ui
            .notifs
            .iter()
            .filter(|n| n.group.is_none())
            .filter_map(|n| n.target)
            .filter(|t| !self.notes.contains_key(t))
            .take(200)
            .collect();
        if ids.is_empty() {
            return Task::none();
        }
        let filters = vec![Filter::new().ids(ids)];
        Task::perform(net::fetch_general(filters, self.feed_relays()), |e| Message::Ui(UiMsg::BookmarkedNotes(e)))
    }

    /// A note from the notification subscription.
    pub fn on_notif_event(&mut self, event: Event) {
        let Some(me) = self.me() else { return };
        if event.pubkey == me {
            return;
        }
        let target = event.tags.iter().map(|t| t.as_slice()).filter(|t| t.len() >= 2 && t[0] == "e").next_back().and_then(|t| EventId::from_hex(&t[1]).ok());
        let kind = match event.kind {
            Kind::TextNote => {
                // The spam filter of the feeds applies here too.
                if !self.passes_filter(&event) {
                    return;
                }
                if crate::feed::is_reply(&event) { NotifKind::FeedReply } else { NotifKind::FeedMention }
            }
            Kind::Repost => NotifKind::Repost,
            Kind::Reaction => {
                let glyph = if event.content.is_empty() || event.content == "+" { "💜".to_string() } else { event.content.trim().to_string() };
                NotifKind::FeedReaction(glyph)
            }
            k if k.as_u16() == NOTIF_KIND_ZAP => {
                let sats = zap_sats(&event);
                // The zapper is inside the request (description), not the receipt's signer.
                let from = zap_sender(&event).unwrap_or(event.pubkey);
                let n = Notif { id: event.id, at: event.created_at.as_secs(), kind: NotifKind::Zap(sats), from, group: None, text: String::new(), target, mailbox: None };
                self.push_notif(n);
                return;
            }
            _ => return,
        };
        if matches!(kind, NotifKind::FeedMention | NotifKind::FeedReply) {
            self.notes.entry(event.id).or_insert(event.clone());
        }
        let text = if event.kind == Kind::TextNote { event.content.clone() } else { String::new() };
        let n = Notif { id: event.id, at: event.created_at.as_secs(), kind, from: event.pubkey, group: None, text, target, mailbox: None };
        let notify = n.at >= self.started_at && !self.settings.notifications_off;
        let title = format!("{} {}", self.name(&n.from), notif_verb(&n.kind));
        let body = n.text.clone();
        self.push_notif(n);
        if notify {
            self.queue_notification(title, &body);
        }
    }

    /* -------------------------------------------------------------- */
    /* Rail                                                            */
    /* -------------------------------------------------------------- */

    pub fn view_rail(&self) -> Element<'_, Message> {
        let home_active = matches!(self.section, Section::Home | Section::Feed);
        // The Fujin logo is the home button (Nostrord's top-left).
        let logo = button(container(svg(style::mark()).width(34).height(34)).center(Length::Fill))
            .width(48)
            .height(48)
            .style(style::rail_icon(home_active))
            .on_press(Message::Ui(UiMsg::ShowStart));
        let mut top = Column::new().spacing(10).padding([12, 12]).align_x(Alignment::Center);
        top = top.push(tip(logo.into(), tr("Home", "Start").to_string(), Some(self.start_label().to_string())));
        let search = button(container(icons::line(Line::Search, 21.0)).center(Length::Fill))
            .width(48)
            .height(48)
            .style(style::rail_icon(self.section == Section::Search))
            .on_press(Message::Search(SearchMsg::Show));
        top = top.push(tip(search.into(), tr("Search", "Suche").to_string(), Some(tr("People, notes, groups, messages (Ctrl+Shift+F)", "Leute, Notizen, Gruppen, Nachrichten (Strg+Umschalt+F)").to_string())));
        top = top.push(container(space().height(2).width(32)).style(style::fill(style::hover())));
        for g in &self.saved {
            top = top.push(self.rail_group(g));
        }
        let add = button(container(icons::line(Line::Plus, 22.0)).center(Length::Fill))
            .width(48)
            .height(48)
            .style(style::rail_icon(matches!(self.overlay, Some(Overlay::AddGroup | Overlay::JoinGroup))))
            .on_press(Message::Ui(UiMsg::AddGroup));
        top = top.push(tip(add.into(), tr("Add a group", "Gruppe hinzufügen").to_string(), None));
        let scroll = kinetic::kinetic(
            iced::widget::scrollable(top).direction(iced::widget::scrollable::Direction::Vertical(iced::widget::scrollable::Scrollbar::new().width(0).scroller_width(0))),
        );

        // Bottom: direct messages and notifications.
        let dm_unread = self.dm_unread_total();
        let dm = with_badge(
            button(container(icons::line(Line::Mail, 22.0)).center(Length::Fill))
                .width(48)
                .height(48)
                .style(style::rail_icon(self.section == Section::Direct))
                .on_press(Message::ShowDirect)
                .into(),
            dm_unread,
            true,
        );
        let unread = self.notif_unread();
        let bell = with_badge(
            button(container(icons::line(Line::Bell, 21.0)).center(Length::Fill))
                .width(48)
                .height(48)
                .style(style::rail_icon(self.section == Section::Notifications))
                .on_press(Message::Ui(UiMsg::ShowNotifications))
                .into(),
            unread,
            true,
        );
        // Geek mode: live logs and commands (F12).
        let console = button(container(icons::line(Line::Console, 21.0)).center(Length::Fill))
            .width(48)
            .height(48)
            .style(style::rail_icon(self.section == Section::Console))
            .on_press(Message::Console(crate::console::ConsoleMsg::Show));
        let bottom = column![
            tip(console.into(), tr("Console · Geek mode", "Konsole · Geek-Modus").to_string(), Some(tr("Live logs and commands (F12)", "Live-Logs und Befehle (F12)").to_string())),
            tip(dm, tr("Direct messages", "Direktnachrichten").to_string(), None),
            tip(bell, tr("Notifications", "Benachrichtigungen").to_string(), None),
        ]
        .spacing(10)
        .padding([12, 12])
        .align_x(Alignment::Center);
        container(column![container(scroll).height(Length::Fill), bottom]).height(Length::Fill).style(style::rail_bg).into()
    }

    fn rail_group<'a>(&'a self, g: &GroupRef) -> Element<'a, Message> {
        let meta = self.metas.get(g);
        let name = meta.map(|m| m.name.clone()).unwrap_or_else(|| g.id.clone());
        let selected = self.section == Section::Groups && self.group.as_ref() == Some(g);
        let face: Element<'a, Message> = match meta.and_then(|m| m.picture.as_deref()).and_then(|u| self.picture(Fit::Square, u)) {
            Some(handle) => rounded(handle, 44.0, if selected { 14.0 } else { 22.0 }),
            None => {
                let letters: String = name.chars().filter(|c| c.is_alphanumeric()).take(2).collect::<String>().to_uppercase();
                text(letters).font(style::MANROPE_BOLD).size(15).into()
            }
        };
        let b = button(container(face).center(Length::Fill)).width(48).height(48).padding(2).style(style::rail_icon(selected)).on_press(Message::OpenGroup(g.clone()));
        let muted = self.notify_level(g) == NotifyLevel::Muted;
        let (unread, mentions) = self.unread(g);
        let icon: Element<'a, Message> = if mentions > 0 && !muted {
            iced::widget::stack![b, container(badge(mentions, true)).align_right(48).align_bottom(48)].into()
        } else if unread > 0 && !muted {
            iced::widget::stack![b, container(container(space().width(10).height(10)).style(style::dot)).align_right(48).align_bottom(48)].into()
        } else {
            b.into()
        };
        // A bar on the left of the selected one, as in Discord.
        let marker = container(space().width(4).height(if selected { 36 } else { 0 })).style(style::fill(style::text_c()));
        let host = g.relay.trim_start_matches("wss://").to_string();
        let icon = mouse_area(icon).on_right_press(Message::Ui(UiMsg::GroupMenu(g.clone())));
        row![marker, tip(icon.into(), name, Some(host))].spacing(4).align_y(Alignment::Center).into()
    }

    /* -------------------------------------------------------------- */
    /* Home                                                            */
    /* -------------------------------------------------------------- */

    /// The pages in the side column: icon, name, open now, message.
    fn home_nav(&self) -> Vec<(Line, &'static str, bool, Message)> {
        use crate::feed::Tab;
        let feed = |t: Tab| self.section == Section::Feed && self.feed_tab == t;
        vec![
            (Line::Heart, tr("My circle", "Mein Kreis"), feed(Tab::Circle), Message::FeedTab(Tab::Circle)),
            (Line::World, tr("Everyone", "Alle"), feed(Tab::All), Message::FeedTab(Tab::All)),
            (Line::People, tr("Groups", "Gruppen"), self.section == Section::Home, Message::Ui(UiMsg::ShowHome)),
            (Line::Live, tr("Live", "Live"), self.section == Section::Live, Message::Media(MediaMsg::ShowLive)),
            (Line::Music, tr("Music & podcasts", "Musik & Podcasts"), self.section == Section::Music, Message::Media(MediaMsg::ShowMusic(self.media.audio_tab))),
            (Line::Search, tr("Search", "Suche"), self.section == Section::Search, Message::Search(SearchMsg::Show)),
        ]
    }

    fn start_label(&self) -> &'static str {
        match self.settings.start_area {
            store::StartArea::Groups => tr("Groups", "Gruppen"),
            store::StartArea::Everyone => tr("Everyone", "Alle"),
            store::StartArea::Circle => tr("My circle", "Mein Kreis"),
            store::StartArea::Live => tr("Live", "Live"),
            store::StartArea::Music => tr("Music & podcasts", "Musik & Podcasts"),
        }
    }

    /// How wide the column next to the rail is now.
    pub fn side_width(&self) -> f32 {
        if self.settings.side_hidden { SLIM } else { SIDE }
    }

    /// Folds the side column (or opens it again).
    pub fn side_toggle(&self) -> Element<'_, Message> {
        let hidden = self.settings.side_hidden;
        tip(
            button(icons::line(Line::Sidebar, 17.0)).padding([5, 7]).style(style::ghost).on_press(Message::Ui(UiMsg::ToggleSide)).into(),
            if hidden { tr("Open the side bar", "Leiste ausklappen") } else { tr("Fold the side bar", "Leiste einklappen") }.to_string(),
            Some(tr("Ctrl+B", "Strg+B").to_string()),
        )
    }

    /// An icon in the folded side column.
    fn slim_icon<'a>(&self, icon: Line, label: String, selected: bool, n: usize, msg: Message) -> Element<'a, Message> {
        slim_entry(container(icons::line(icon, 20.0)).center(Length::Fill).into(), label, selected, n, msg)
    }

    /// The folded side column: icons and faces, the names come as tips. What
    /// plays and a running call stay in reach at the bottom.
    pub fn slim_side<'a>(&'a self, col: Column<'a, Message>) -> Element<'a, Message> {
        let list = iced::widget::scrollable(col.spacing(4).padding([4, 10]).width(SLIM).align_x(Alignment::Center))
            .direction(iced::widget::scrollable::Direction::Vertical(iced::widget::scrollable::Scrollbar::new().width(0).scroller_width(0)))
            .height(Length::Fill);
        let mut foot = Column::new().spacing(4).padding([8, 10]).width(SLIM).align_x(Alignment::Center);
        if let Some(t) = &self.media.now {
            let playing = self.media.state.playing;
            let face = icons::icon(if playing { icons::Icon::Pause } else { icons::Icon::Play }, 18.0, style::look().on_accent);
            foot = foot.push(tip(
                button(container(face).center(Length::Fill)).width(36).height(36).padding(0).style(style::play_button).on_press(Message::Media(MediaMsg::Toggle)).into(),
                t.title.clone(),
                t.artist.clone(),
            ));
        }
        if self.in_call() {
            foot = foot.push(self.slim_icon(
                if self.call.muted { Line::MicOff } else { Line::Mic },
                tr("Mute (Ctrl+Shift+M)", "Stumm (Strg+Umschalt+M)").into(),
                self.call.muted,
                0,
                Message::Call(crate::call_ui::CallMsg::ToggleMute),
            ));
            let hang = button(container(icons::line(Line::PhoneOff, 20.0)).center(Length::Fill)).width(44).height(40).padding(0).style(style::danger_pill).on_press(Message::Call(crate::call_ui::CallMsg::Hangup));
            foot = foot.push(tip(hang.into(), tr("Hang up", "Auflegen").to_string(), None));
        }
        let accounts = matches!(self.menu, Some((Menu::Accounts, _)));
        let me: Element<'a, Message> = match self.me() {
            Some(p) => self.avatar_with_presence(&p, 32, self.settings.presence.as_deref().or(Some("online")).filter(|_| self.can_sign())),
            None => letter_avatar(&[0; 32], "?", 32),
        };
        foot = foot.push(slim_entry(
            container(me).center(Length::Fill).into(),
            self.me().map(|p| self.name(&p)).unwrap_or_default(),
            accounts,
            0,
            if accounts { Message::CloseMenu } else { Message::OpenAccountMenu },
        ));
        let sound = matches!(self.menu, Some((Menu::Audio, _)));
        foot = foot.push(self.slim_icon(Line::Sound, tr("Microphone and speakers", "Mikrofon und Lautsprecher").into(), sound, 0, if sound { Message::CloseMenu } else { Message::Context(Menu::Audio) }));
        foot = foot.push(self.slim_icon(Line::Settings, tr("Settings", "Einstellungen").into(), matches!(self.overlay, Some(Overlay::Settings(_))), 0, Message::OpenSettings));
        container(column![container(self.side_toggle()).center_x(SLIM).padding([12, 0]), kinetic::kinetic(list), container(foot).style(style::fill(style::rail()))])
            .width(SLIM)
            .height(Length::Fill)
            .style(style::panel_bg)
            .into()
    }

    /// The folded column of the feeds: pages, then the faces of my circle.
    fn slim_home(&self) -> Element<'_, Message> {
        let mut col = Column::new();
        for (icon, label, selected, msg) in self.home_nav() {
            col = col.push(self.slim_icon(icon, label.to_string(), selected, 0, msg));
        }
        col = col.push(container(space().height(2).width(28)).style(style::fill(style::hover())));
        for p in self.contacts.as_ref().map(groups::parse_people).unwrap_or_default().into_iter().take(200) {
            let face = container(self.avatar_with_presence(&p, 32, self.presence(&p))).center(Length::Fill);
            let selected = self.section == Section::Profile && self.media.profile == Some(p);
            col = col.push(mouse_area(slim_entry(face.into(), self.name(&p), selected, 0, Message::Media(MediaMsg::ShowProfile(p)))).on_right_press(Message::Context(Menu::User(p))));
        }
        self.slim_side(col)
    }

    fn slim_group<'a>(&'a self, group: &'a GroupRef) -> Element<'a, Message> {
        let name = |g: &GroupRef| self.metas.get(g).map(|m| m.name.clone()).unwrap_or_else(|| g.id.clone());
        let face = |g: &GroupRef| -> Element<'a, Message> {
            let pic: Element<'a, Message> = match self.metas.get(g).and_then(|m| m.picture.as_deref()).and_then(|u| self.picture(Fit::Square, u)) {
                Some(h) => rounded(h, 32.0, 9.0),
                None => letter_avatar(g.id.as_bytes(), &name(g), 32),
            };
            container(pic).center(Length::Fill).into()
        };
        let mut col = Column::new().push(slim_entry(face(group), name(group), false, 0, Message::Ui(UiMsg::GroupInfo(group.clone()))));
        let page = self.ui.page;
        let go = |p: GroupPage| Message::Ui(UiMsg::Page(p));
        col = col
            .push(self.slim_icon(Line::Chat, tr("Chat", "Chat").into(), page == GroupPage::Chat, 0, go(GroupPage::Chat)))
            .push(self.slim_icon(Line::Thread, tr("Threads", "Threads").into(), page == GroupPage::Threads, 0, go(GroupPage::Threads)))
            .push(self.slim_icon(Line::People, tr("Members", "Mitglieder").into(), page == GroupPage::Members, 0, go(GroupPage::Members)));
        if crate::calls::AVAILABLE {
            use crate::call_ui::{CallMsg, CallTarget};
            let here = self.call.target == Some(CallTarget::Room(group.clone()));
            let msg = if here { Message::Ui(UiMsg::ToggleSide) } else { Message::Call(CallMsg::JoinRoom(group.clone())) };
            col = col.push(self.slim_icon(Line::Sound, tr("Voice room", "Sprachraum").into(), here, 0, msg));
        }
        if self.can_sign() && self.is_admin(group) {
            col = col.push(self.slim_icon(Line::Settings, tr("Group settings", "Gruppeneinstellungen").into(), false, self.waiting_requests(group).len(), Message::OpenGroupForm(Some(group.clone()))));
        }
        let (root, children) = self.channels(group);
        if !children.is_empty() {
            col = col.push(container(space().height(2).width(28)).style(style::fill(style::hover())));
            for c in std::iter::once(root).filter(|r| r != group).chain(children) {
                let (unread, _) = self.unread(&c);
                col = col.push(slim_entry(face(&c), name(&c), self.group.as_ref() == Some(&c), unread, Message::OpenGroup(c.clone())));
            }
        }
        // Reading only: joining happens in the open column.
        if self.can_sign() && !self.is_member(group) {
            col = col.push(self.slim_icon(Line::Plus, tr("Join group", "Gruppe beitreten").into(), false, 0, Message::Ui(UiMsg::ToggleSide)));
        }
        self.slim_side(col)
    }

    /// The group at the top of this one's family, and its channels.
    fn channels(&self, group: &GroupRef) -> (GroupRef, Vec<GroupRef>) {
        let root = GroupRef::new(group.relay.clone(), self.metas.get(group).and_then(|m| m.parent.clone()).unwrap_or_else(|| group.id.clone()));
        let children =
            self.metas.get(&root).map(|m| m.children.iter().map(|c| GroupRef::new(group.relay.clone(), c.clone())).filter(|c| self.metas.contains_key(c)).collect()).unwrap_or_default();
        (root, children)
    }

    /// Left of the home page and the feeds: feeds, friends and saved notes.
    pub fn view_home_side(&self) -> Element<'_, Message> {
        if self.settings.side_hidden {
            return self.slim_home();
        }
        let mut col = Column::new().spacing(4).padding([14, 10]);
        col = col.push(
            row![container(text("Fujin Air").size(13).font(style::MANROPE_BOLD).color(style::muted())).padding([2, 8]).width(Length::Fill), self.side_toggle()].align_y(Alignment::Center),
        );
        for (icon, label, selected, msg) in self.home_nav() {
            col = col.push(
                button(row![icons::line(icon, 18.0), text(label).size(14)].spacing(10).align_y(Alignment::Center))
                    .width(Length::Fill)
                    .padding([7, 10])
                    .style(style::row(selected))
                    .on_press(msg),
            );
        }
        col = col.push(space().height(8));
        // Long words ("Gespeichert", "Αποθηκευμένα") get a smaller font, both
        // halves alike, so nothing runs over the edge.
        let (friends, saved) = (tr("👥 Friends", "👥 Freunde"), tr("🔖 Saved", "🔖 Gespeichert"));
        let longest = friends.chars().count().max(saved.chars().count());
        let seg_size = if longest <= 10 { 13.0 } else if longest <= 13 { 11.5 } else { 10.5 };
        let seg = move |label: &'static str, t: SideTab| -> Element<'_, Message> {
            button(container(icons::labelled_bold(label, seg_size)).center_x(Length::Fill))
                .width(Length::Fill)
                .padding([7, 4])
                .style(style::tab(self.ui.side_tab == t))
                .on_press(Message::Ui(UiMsg::SideTab(t)))
                .into()
        };
        col = col.push(
            container(row![seg(friends, SideTab::Friends), seg(saved, SideTab::Saved)].spacing(4))
                .padding(4)
                .style(style::segment),
        );
        col = col.push(space().height(6));
        match self.ui.side_tab {
            SideTab::Friends => {
                col = col.push(
                    text_input(tr("Search people…", "Leute suchen …"), &self.ui.friend_filter)
                        .on_input(|s| Message::Ui(UiMsg::FriendFilter(s)))
                        .padding(8)
                        .style(style::input),
                );
                let friends = self.contacts.as_ref().map(groups::parse_people).unwrap_or_default();
                if friends.is_empty() {
                    col = col.push(container(text(tr("You follow nobody yet.", "Du folgst noch niemandem.")).size(13).color(style::muted())).padding([6, 8]));
                }
                let needle = self.ui.friend_filter.trim().to_lowercase();
                let mut shown = 0;
                for p in friends.iter() {
                    let name = self.name(p);
                    if !needle.is_empty() && !name.to_lowercase().contains(&needle) {
                        continue;
                    }
                    shown += 1;
                    if shown > 200 {
                        break;
                    }
                    let presence = self.presence(p);
                    let mut label = column![clip1(text(name).size(14).wrapping(text::Wrapping::None))];
                    if let Some(st) = self.media.statuses.get(p).filter(|s| !s.text.is_empty()) {
                        label = label.push(clip1(text(st.text.clone()).size(11).color(style::muted()).wrapping(text::Wrapping::None)));
                    }
                    let line = row![self.avatar_with_presence(p, 30, presence), label.width(Length::Fill)].spacing(10).align_y(Alignment::Center);
                    let selected = self.section == Section::Profile && self.media.profile == Some(*p);
                    col = col.push(
                        mouse_area(button(line).width(Length::Fill).padding([4, 8]).style(style::row(selected)).on_press(Message::Media(crate::media_ui::MediaMsg::ShowProfile(*p))))
                            .on_right_press(Message::Context(Menu::User(*p))),
                    );
                }
                if needle.chars().count() >= 2 {
                    let skip: HashSet<PublicKey> = friends.iter().copied().collect();
                    col = col.push(self.view_people_side(&skip));
                }
            }
            SideTab::Saved => {
                if self.ui.bookmark_ids.is_empty() {
                    col = col.push(
                        container(
                            text(tr("Nothing saved yet. Right-click a note or message → Save.", "Noch nichts gespeichert. Rechtsklick auf eine Notiz oder Nachricht → Speichern."))
                                .size(13)
                                .color(style::muted()),
                        )
                        .padding([6, 8]),
                    );
                }
                for id in self.ui.bookmark_ids.iter().take(200) {
                    let Some(note) = self.notes.get(id).or_else(|| self.chats.values().flatten().find(|e| e.id == *id)) else { continue };
                    let line = column![
                        row![self.avatar(&note.pubkey, 20), clip1(text(self.name(&note.pubkey)).size(12).font(style::MANROPE_BOLD).wrapping(text::Wrapping::None))]
                            .spacing(6)
                            .align_y(Alignment::Center),
                        text(match crate::feed::article_title(note) {
                            Some(title) => title,
                            None => excerpt(&self.plain_text(&note.content), 90),
                        })
                        .size(12)
                        .wrapping(text::Wrapping::WordOrGlyph)
                        .color(style::soft()),
                    ]
                    .spacing(3);
                    col = col.push(
                        mouse_area(
                            button(line)
                                .width(Length::Fill)
                                .padding([6, 8])
                                .style(style::row(self.section == Section::Reader && self.media.reading == Some(*id)))
                                .on_press(Message::Media(crate::media_ui::MediaMsg::Read(*id))),
                        )
                            .on_right_press(Message::Context(Menu::Note(Box::new(note.clone())))),
                    );
                }
            }
        }
        container(column![kinetic::kinetic(vscroll(col).height(Length::Fill)), self.view_mini_player(), self.view_call_panel(), self.view_footer()])
            .width(SIDE)
            .height(Length::Fill)
            .style(style::panel_bg)
            .into()
    }

    /// The home page: my groups and groups to discover, as cards.
    pub fn view_home(&self) -> Element<'_, Message> {
        let head = page_header(Line::People, tr("Groups", "Gruppen"), row![].into());
        let mut col = Column::new().spacing(16).padding([24, 28]).max_width(1100);
        let mut actions = row![].spacing(8).align_y(Alignment::Center);
        actions = actions.push(button(icons::labelled_bold(tr("🔗 Join group", "🔗 Gruppe beitreten"), 14.0)).padding([9, 16]).style(style::ghost_box).on_press(Message::Ui(UiMsg::JoinGroup)));
        if self.can_sign() {
            actions = actions.push(button(icons::labelled_bold(tr("+ Create group", "+ Gruppe erstellen"), 14.0)).padding([9, 16]).style(style::pill).on_press(Message::OpenGroupForm(None)));
        }
        col = col.push(
            row![
                column![
                    text(tr("Groups", "Gruppen")).size(28).font(style::MANROPE_BOLD),
                    text(tr("Your groups and new ones to discover through your friends", "Deine Gruppen und neue, die du über deine Freunde entdeckst")).size(14).color(style::muted()),
                ]
                .spacing(2)
                .width(Length::Fill),
                actions,
            ]
            .align_y(Alignment::Center),
        );
        let tab = |icon: Line, label: &'static str, t: HomeTab| -> Element<'_, Message> {
            button(container(row![icons::line(icon, 17.0), text(label).size(14).font(style::MANROPE_BOLD)].spacing(7).align_y(Alignment::Center)).center_x(Length::Fill))
                .width(Length::Fill)
                .padding([9, 8])
                .style(style::tab(self.ui.home_tab == t))
                .on_press(Message::Ui(UiMsg::HomeTab(t)))
                .into()
        };
        col = col.push(
            container(
                row![
                    tab(Line::Chat, tr("My groups", "Meine Gruppen"), HomeTab::Mine),
                    tab(Line::People, tr("From friends", "Von Freunden"), HomeTab::Friends),
                    tab(Line::ThumbUp, tr("Recommended", "Empfohlen"), HomeTab::Recommended),
                    tab(Line::Relays, tr("Relays", "Relays"), HomeTab::Relays),
                    tab(Line::Account, tr("People", "Leute"), HomeTab::People),
                ]
                .spacing(4),
            )
            .padding(4)
            .style(style::segment),
        );
        if self.ui.home_tab == HomeTab::People {
            col = col.push(self.view_people_page());
            let body = kinetic::kinetic(crate::page_scroll(Section::Home, container(col).center_x(Length::Fill)));
            return container(column![head, body]).width(Length::Fill).height(Length::Fill).style(style::main_bg).into();
        }
        col = col.push(
            text_input(tr("Filter groups", "Gruppen filtern"), &self.ui.home_filter)
                .on_input(|s| Message::Ui(UiMsg::HomeFilter(s)))
                .padding(12)
                .style(style::input),
        );
        let needle = self.ui.home_filter.trim().to_lowercase();
        let matches = |g: &GroupRef| {
            needle.is_empty()
                || g.id.to_lowercase().contains(&needle)
                || self.metas.get(g).is_some_and(|m| m.name.to_lowercase().contains(&needle) || m.about.as_deref().is_some_and(|a| a.to_lowercase().contains(&needle)))
        };
        let listed = |g: &GroupRef| self.metas.get(g).is_some_and(|m| m.name != "[deleted]" && !m.hidden);
        let cards: Vec<(GroupRef, Option<usize>)> = match self.ui.home_tab {
            HomeTab::Mine => self.saved.iter().filter(|g| matches(g)).map(|g| (g.clone(), None)).collect(),
            HomeTab::Friends => {
                let friends: HashSet<PublicKey> = self.contacts.as_ref().map(groups::parse_people).unwrap_or_default().into_iter().collect();
                let mut list: Vec<(GroupRef, Option<usize>)> = self
                    .members
                    .iter()
                    .filter(|(g, _)| !self.saved.contains(g) && listed(g) && matches(g))
                    .map(|(g, (_, people))| (g.clone(), Some(people.iter().filter(|p| friends.contains(p)).count())))
                    .filter(|(_, n)| n.unwrap_or(0) > 0)
                    .collect();
                list.sort_by_key(|(g, n)| (std::cmp::Reverse(n.unwrap_or(0)), g.clone()));
                list.truncate(60);
                list
            }
            HomeTab::Recommended => {
                let mut list: Vec<(GroupRef, Option<usize>)> = self
                    .metas
                    .iter()
                    .filter(|(g, m)| !self.saved.contains(g) && listed(g) && !m.is_private && m.parent.is_none() && matches(g))
                    .map(|(g, _)| (g.clone(), None))
                    .collect();
                list.sort_by_key(|(g, _)| (std::cmp::Reverse(self.members.get(g).map(|(_, l)| l.len()).unwrap_or(0)), g.clone()));
                list.truncate(60);
                list
            }
            HomeTab::People => Vec::new(),
            HomeTab::Relays => match &self.ui.home_relay {
                None => Vec::new(),
                Some(relay) => {
                    let mut list: Vec<(GroupRef, Option<usize>)> =
                        self.metas.iter().filter(|(g, _)| &g.relay == relay && listed(g) && matches(g)).map(|(g, _)| (g.clone(), None)).collect();
                    list.sort_by_key(|(g, _)| (std::cmp::Reverse(self.members.get(g).map(|(_, l)| l.len()).unwrap_or(0)), g.clone()));
                    list.truncate(300);
                    list
                }
            },
        };
        if self.ui.home_tab == HomeTab::Relays {
            col = col.push(self.relay_strip());
        }
        if cards.is_empty() {
            let msg = match self.ui.home_tab {
                HomeTab::Mine => tr("You have no groups yet. Join one, create one, or look at the recommended ones.", "Du hast noch keine Gruppen. Tritt einer bei, erstelle eine oder schau bei den empfohlenen."),
                HomeTab::Friends => tr("None of your friends' groups found yet (it fills as relays answer).", "Noch keine Gruppen deiner Freunde gefunden (füllt sich, wenn die Relays antworten)."),
                HomeTab::Recommended => tr("Loading groups…", "Gruppen werden geladen …"),
                HomeTab::Relays if self.ui.home_relay.is_none() => tr("Pick a relay above to see its groups.", "Wähle oben ein Relay, um seine Gruppen zu sehen."),
                HomeTab::People => "",
                HomeTab::Relays => tr("No groups on this relay (or it shows them only to members).", "Keine Gruppen auf diesem Relay (oder es zeigt sie nur Mitgliedern)."),
            };
            col = col.push(container(text(msg).size(14).color(style::muted())).padding([20, 4]));
        } else {
            let cards: Vec<Element<'_, Message>> = cards.into_iter().map(|(g, friends)| self.group_card(g, friends)).collect();
            col = col.push(Row::with_children(cards).spacing(14).wrap().vertical_spacing(14));
        }
        let body = kinetic::kinetic(crate::page_scroll(Section::Home, container(col).center_x(Length::Fill)));
        container(column![head, body]).width(Length::Fill).height(Length::Fill).style(style::main_bg).into()
    }

    /// The relays I know, as chips; a click lists their groups.
    fn relay_strip(&self) -> Element<'_, Message> {
        let mut chips: Vec<Element<'_, Message>> = Vec::new();
        for relay in &self.rail {
            let info = self.relay_info.get(relay);
            let host = relay.trim_start_matches("wss://").to_string();
            let icon: Element<'_, Message> = match info.and_then(|i| i.icon.as_deref()).and_then(|u| self.picture(Fit::Square, u)) {
                Some(h) => rounded(h, 18.0, 5.0),
                None => icons::line(Line::Relays, 15.0).into(),
            };
            let count = self.metas.keys().filter(|g| &g.relay == relay).count();
            let label = info.and_then(|i| i.name.clone()).unwrap_or_else(|| host.clone());
            let selected = self.ui.home_relay.as_deref() == Some(relay.as_str());
            chips.push(
                button(row![icon, text(label).size(13), text(count.to_string()).size(11).color(style::muted())].spacing(6).align_y(Alignment::Center))
                    .padding([6, 12])
                    .style(style::tile(selected))
                    .on_press(Message::Ui(UiMsg::HomeRelay(if selected { None } else { Some(relay.clone()) })))
                    .into(),
            );
        }
        let add = row![
            text_input(tr("Add a relay: groups.example.com", "Relay hinzufügen: groups.example.com"), &self.add_input)
                .on_input(Message::AddInput)
                .on_submit(Message::AddSubmit)
                .padding(8)
                .width(320)
                .style(style::input),
            button(text(tr("Add", "Hinzufügen")).size(13)).padding([8, 14]).style(style::ghost_box).on_press(Message::AddSubmit),
        ]
        .spacing(6)
        .align_y(Alignment::Center);
        let mut col = column![Row::with_children(chips).spacing(8).wrap().vertical_spacing(8), add].spacing(10);
        if let Some(e) = &self.add_error {
            col = col.push(text(e).size(13).color(style::danger()));
        }
        col.into()
    }

    /// A group as a card: picture, name, member faces, about, relay.
    fn group_card<'a>(&'a self, g: GroupRef, friends: Option<usize>) -> Element<'a, Message> {
        let meta = self.metas.get(&g);
        let name = meta.map(|m| m.name.clone()).unwrap_or_else(|| g.id.clone());
        let picture: Element<'a, Message> = match meta.and_then(|m| m.picture.as_deref()).and_then(|u| self.picture(Fit::Square, u)) {
            Some(h) => rounded(h, 48.0, 12.0),
            None => letter_avatar(g.id.as_bytes(), &name, 48),
        };
        let people = self.members.get(&g).map(|(_, l)| l.as_slice()).unwrap_or(&[]);
        let shown = people.len().min(5);
        let mut faces = iced::widget::Stack::new().width(Length::Fixed(20.0 + 13.0 * shown.saturating_sub(1) as f32)).height(20);
        for (i, p) in people.iter().take(5).enumerate() {
            let face = match self.profiles.get(p).and_then(|m| m.picture.as_deref()).and_then(|u| self.picture(Fit::Square, u)) {
                Some(h) => rounded(h, 20.0, 10.0),
                None => letter_avatar(&p.to_bytes(), "", 20),
            };
            faces = faces.push(container(container(face).style(style::ring)).padding(iced::Padding { left: i as f32 * 13.0, ..iced::Padding::ZERO }));
        }
        let mut people_row = row![].spacing(8).align_y(Alignment::Center);
        if !people.is_empty() {
            people_row = people_row.push(faces);
        }
        let mut count = if people.is_empty() { String::new() } else { format!("{} {}", people.len(), tr("people", "Leute")) };
        if let Some(n) = friends.filter(|n| *n > 0) {
            count = format!("{count} · {n} {}", tr("friends", "Freunde"));
        }
        people_row = people_row.push(text(count).size(12).color(style::muted()));
        let mut flags = String::new();
        if meta.is_some_and(|m| m.is_private) {
            flags.push_str(" 🔒");
        }
        let title = row![clip1(text(format!("{name}{flags}")).size(16).font(style::MANROPE_BOLD).wrapping(text::Wrapping::None))];
        let about = meta.and_then(|m| m.about.clone()).map(|a| excerpt(&a, 70)).unwrap_or_else(|| tr("No description", "Keine Beschreibung").to_string());
        let info = self.relay_info.get(&g.relay);
        let relay_icon: Element<'a, Message> = match info.and_then(|i| i.icon.as_deref()).and_then(|u| self.picture(Fit::Square, u)) {
            Some(h) => rounded(h, 14.0, 4.0),
            None => icons::line(Line::Relays, 13.0).into(),
        };
        let (unread, mentions) = self.unread(&g);
        let mut top = row![picture, column![title, people_row].spacing(4).width(Length::Fill)].spacing(12).align_y(Alignment::Center);
        if mentions > 0 {
            top = top.push(badge(mentions, true));
        } else if unread > 0 {
            top = top.push(badge(unread, false));
        }
        let body = column![
            top,
            clip1(text(about).size(13).color(style::soft()).wrapping(text::Wrapping::None)),
            row![relay_icon, text(g.relay.trim_start_matches("wss://").to_string()).size(11).color(style::muted())].spacing(6).align_y(Alignment::Center),
        ]
        .spacing(10);
        let card = button(body).width(330).padding(16).style(style::tile(false)).on_press(Message::OpenGroup(g.clone()));
        mouse_area(card).on_right_press(Message::Ui(UiMsg::GroupMenu(g))).into()
    }

    /* -------------------------------------------------------------- */
    /* Group sidebar                                                   */
    /* -------------------------------------------------------------- */

    pub fn view_group_side(&self) -> Element<'_, Message> {
        let Some(group) = &self.group else { return self.view_home_side() };
        if self.settings.side_hidden {
            return self.slim_group(group);
        }
        let meta = self.metas.get(group);
        let name = meta.map(|m| m.name.clone()).unwrap_or_else(|| group.id.clone());
        let picture: Element<'_, Message> = match meta.and_then(|m| m.picture.as_deref()).and_then(|u| self.picture(Fit::Square, u)) {
            Some(h) => rounded(h, 34.0, 9.0),
            None => letter_avatar(group.id.as_bytes(), &name, 34),
        };
        let info = self.relay_info.get(&group.relay);
        let relay_icon: Element<'_, Message> = match info.and_then(|i| i.icon.as_deref()).and_then(|u| self.picture(Fit::Square, u)) {
            Some(h) => rounded(h, 14.0, 4.0),
            None => icons::line(Line::Relays, 13.0).into(),
        };
        let banner = button(
            row![
                picture,
                column![
                    clip1(text(name.clone()).size(16).font(style::MANROPE_BOLD).color(iced::Color::WHITE).wrapping(text::Wrapping::None)),
                    row![relay_icon, clip1(text(group.relay.trim_start_matches("wss://").to_string()).size(12).color(iced::Color { a: 0.85, ..iced::Color::WHITE }).wrapping(text::Wrapping::None))]
                        .spacing(5)
                        .align_y(Alignment::Center),
                ]
                .spacing(2)
                .width(Length::Fill),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .height(88)
        .padding([14, 14])
        .style(style::banner(group.id.as_bytes()))
        .on_press(Message::Ui(UiMsg::GroupInfo(group.clone())));
        let banner = iced::widget::stack![banner, container(self.side_toggle()).align_right(Length::Fill).padding([4, 4])].height(88);

        let mut col = Column::new().spacing(2).padding([10, 8]);
        let nav = |icon: Line, label: String, selected: bool, msg: Message| -> Element<'_, Message> {
            button(row![icons::line(icon, 18.0), text(label).size(14)].spacing(10).align_y(Alignment::Center))
                .width(Length::Fill)
                .padding([7, 10])
                .style(style::row(selected))
                .on_press(msg)
                .into()
        };
        let page = self.ui.page;
        col = col.push(nav(Line::Chat, tr("Chat", "Chat").into(), page == GroupPage::Chat, Message::Ui(UiMsg::Page(GroupPage::Chat))));
        let threads = self.ui.threads.get(group).map(Vec::len).unwrap_or(0);
        let label = if threads > 0 { format!("{} · {threads}", tr("Threads", "Threads")) } else { tr("Threads", "Threads").into() };
        col = col.push(nav(Line::Thread, label, page == GroupPage::Threads, Message::Ui(UiMsg::Page(GroupPage::Threads))));
        let members = self.members.get(group).map(|(_, l)| l.len()).unwrap_or(0);
        col = col.push(nav(Line::People, format!("{} · {members}", tr("Members", "Mitglieder")), page == GroupPage::Members, Message::Ui(UiMsg::Page(GroupPage::Members))));
        col = col.push(self.voice_room_entry(group));
        if self.can_sign() && self.is_admin(group) {
            let waiting = self.waiting_requests(group).len();
            let label = if waiting > 0 { format!("{} · {waiting}", tr("Group settings", "Gruppeneinstellungen")) } else { tr("Group settings", "Gruppeneinstellungen").into() };
            col = col.push(nav(Line::Settings, label, false, Message::OpenGroupForm(Some(group.clone()))));
        }
        // Channels: subgroups of this group (or of its parent).
        let parent_id = meta.and_then(|m| m.parent.clone());
        let (root, children) = self.channels(group);
        if !children.is_empty() {
            col = col.push(space().height(8)).push(section(tr("CHANNELS", "KANÄLE")));
            if parent_id.is_some() {
                col = col.push(self.channel_link(&root, true));
            }
            for c in &children {
                col = col.push(self.channel_link(c, false));
            }
        }
        if self.can_sign() && !self.is_member(group) {
            col = col.push(space().height(12));
            if self.pending_join.contains(group) {
                col = col.push(container(text(tr("Join request sent", "Beitrittsanfrage gesendet")).size(13).color(style::muted())).padding([4, 10]));
            } else {
                if meta.is_some_and(|m| m.is_closed) {
                    col = col.push(
                        text_input(tr("Invite code", "Einladungscode"), &self.join_code).on_input(Message::JoinCode).on_submit(Message::Join).padding(8).style(style::input),
                    );
                }
                col = col.push(
                    button(container(text(tr("Join group", "Gruppe beitreten")).size(14).font(style::MANROPE_BOLD)).center_x(Length::Fill))
                        .width(Length::Fill)
                        .padding([9, 12])
                        .style(style::pill)
                        .on_press(Message::Join),
                );
            }
        }
        container(column![banner, kinetic::kinetic(vscroll(col).height(Length::Fill)), self.view_mini_player(), self.view_call_panel(), self.view_footer()])
            .width(SIDE)
            .height(Length::Fill)
            .style(style::panel_bg)
            .into()
    }

    fn channel_link<'a>(&'a self, g: &GroupRef, parent: bool) -> Element<'a, Message> {
        let name = self.metas.get(g).map(|m| m.name.clone()).unwrap_or_else(|| g.id.clone());
        let selected = self.group.as_ref() == Some(g);
        let (unread, mentions) = self.unread(g);
        let mut label = text(name).size(14).wrapping(text::Wrapping::None);
        if unread > 0 {
            label = label.font(style::MANROPE_BOLD);
        }
        let mut r = row![icons::line(if parent { Line::ChevronLeft } else { Line::Tag }, 15.0), clip1(label)].spacing(8).align_y(Alignment::Center);
        if mentions > 0 {
            r = r.push(badge(mentions, true));
        } else if unread > 0 {
            r = r.push(badge(unread, false));
        }
        button(r).width(Length::Fill).padding([5, 10]).style(style::row(selected)).on_press(Message::OpenGroup(g.clone())).into()
    }

    /// The chat header: picture, name, about, and the tools on the right.
    pub fn chat_header<'a>(&'a self, group: &'a GroupRef) -> Element<'a, Message> {
        let meta = self.metas.get(group);
        let name = meta.map(|m| m.name.clone()).unwrap_or_else(|| group.id.clone());
        let picture: Element<'a, Message> = match meta.and_then(|m| m.picture.as_deref()).and_then(|u| self.picture(Fit::Square, u)) {
            Some(h) => rounded(h, 26.0, 7.0),
            None => letter_avatar(group.id.as_bytes(), &name, 26),
        };
        let member = self.is_member(group);
        let dot: Element<'a, Message> = if member { container(space().width(8).height(8)).style(style::online).into() } else { space().width(0).into() };
        let about = meta.and_then(|m| m.about.clone()).map(|a| a.lines().next().unwrap_or("").to_string()).unwrap_or_default();
        let icon = |icon: Line, tipline: &'static str, active: bool, msg: Message| -> Element<'a, Message> {
            tip_below(button(icons::line(icon, 18.0)).padding([6, 9]).style(style::row(active)).on_press(msg).into(), tipline.to_string())
        };
        let mut tools = row![].spacing(2).align_y(Alignment::Center);
        if !member && self.can_sign() && !self.pending_join.contains(group) {
            tools = tools.push(button(text(tr("Join", "Beitreten")).size(13).font(style::MANROPE_BOLD)).padding([6, 14]).style(style::pill).on_press(Message::Join));
            tools = tools.push(space().width(6));
        }
        tools = tools.push(self.voice_header_button(group));
        tools = tools.push(icon(Line::Search, tr("Search messages (Ctrl+F)", "Nachrichten suchen (Strg+F)"), self.ui.search.is_some(), Message::Ui(UiMsg::Search(if self.ui.search.is_some() { None } else { Some(String::new()) }))));
        tools = tools.push(icon(Line::Link, tr("Copy group link", "Gruppen-Link kopieren"), false, Message::CopyCode));
        tools = tools.push(icon(Line::Info, tr("Group info", "Gruppeninfo"), matches!(self.overlay, Some(Overlay::GroupInfo(_))), Message::Ui(UiMsg::GroupInfo(group.clone()))));
        tools = tools.push(icon(Line::People, tr("Show or hide members", "Mitglieder zeigen/verbergen"), !self.ui.hide_members, Message::Ui(UiMsg::ToggleMembers)));
        let head = row![
            picture,
            text(name).size(16).font(style::MANROPE_BOLD),
            dot,
            clip1(text(about).size(13).color(style::muted()).wrapping(text::Wrapping::None)),
            tools,
        ]
        .spacing(10)
        .align_y(Alignment::Center);
        let mut col = column![container(head).padding([10, 16]).height(52).align_y(Alignment::Center)];
        if let Some(q) = &self.ui.search {
            let hits = self.search_hits();
            let count = if q.trim().is_empty() {
                String::new()
            } else if hits.is_empty() {
                tr("no hits", "keine Treffer").to_string()
            } else {
                format!("{} / {}", self.ui.search_at + 1, hits.len())
            };
            col = col.push(
                container(
                    row![
                        text_input(tr("Search messages", "Nachrichten suchen"), q)
                            .id("chat_search")
                            .on_input(|s| Message::Ui(UiMsg::Search(Some(s))))
                            .on_submit(Message::Ui(UiMsg::SearchStep(-1)))
                            .padding(8)
                            .style(style::input),
                        text(count).size(12).color(style::muted()),
                        button(icons::line(Line::Top, 14.0)).padding([6, 9]).style(style::ghost).on_press(Message::Ui(UiMsg::SearchStep(-1))),
                        button(icons::line(Line::Down, 14.0)).padding([6, 9]).style(style::ghost).on_press(Message::Ui(UiMsg::SearchStep(1))),
                        button(icons::line(Line::Close, 14.0)).padding([6, 9]).style(style::ghost).on_press(Message::Ui(UiMsg::Search(None))),
                    ]
                    .spacing(6)
                    .align_y(Alignment::Center),
                )
                .padding([0, 16]),
            );
            col = col.push(space().height(8));
        }
        container(col).width(Length::Fill).style(style::header_bg).into()
    }

    /* -------------------------------------------------------------- */
    /* Group info, add and join                                        */
    /* -------------------------------------------------------------- */

    pub fn view_group_info<'a>(&'a self, g: &'a GroupRef) -> Element<'a, Message> {
        let meta = self.metas.get(g);
        let name = meta.map(|m| m.name.clone()).unwrap_or_else(|| g.id.clone());
        let picture: Element<'a, Message> = match meta.and_then(|m| m.picture.as_deref()).and_then(|u| self.picture(Fit::Square, u)) {
            Some(h) => container(rounded(h, 76.0, 18.0)).style(style::ring).padding(3).into(),
            None => letter_avatar(g.id.as_bytes(), &name, 76),
        };
        let head = row![
            text(tr("Group info", "Gruppeninfo")).size(18).font(style::MANROPE_BOLD).width(Length::Fill),
            button(icons::line(Line::Close, 16.0)).padding([4, 9]).style(style::ghost).on_press(Message::CloseOverlay),
        ]
        .align_y(Alignment::Center);
        let banner = container(picture).center_x(Length::Fill).center_y(110).style(style::banner_box(g.id.as_bytes()));
        let mut chips = row![].spacing(6).align_y(Alignment::Center);
        let private = meta.is_some_and(|m| m.is_private);
        let closed = meta.is_some_and(|m| m.is_closed);
        chips = chips.push(chip(if private { tr("Private", "Privat") } else { tr("Public", "Öffentlich") }, !private));
        chips = chips.push(chip(if closed { tr("Closed", "Geschlossen") } else { tr("Open", "Offen") }, !closed));
        if meta.is_some_and(|m| m.restricted) {
            chips = chips.push(chip(tr("Restricted", "Eingeschränkt"), false));
        }
        let members = self.members.get(g).map(|(_, l)| l.len()).unwrap_or(0);
        chips = chips.push(text(format!("{members} {}", tr("members", "Mitglieder"))).size(12).color(style::muted()));
        let mut col = Column::new().spacing(12).width(440);
        col = col.push(head).push(banner).push(text(name).size(22).font(style::MANROPE_BOLD)).push(chips);
        if let Some(about) = meta.and_then(|m| m.about.clone()).filter(|a| !a.trim().is_empty()) {
            col = col.push(section(tr("ABOUT", "INFO"))).push(text(about).size(14));
        }
        col = col.push(section(tr("NOTIFICATIONS", "BENACHRICHTIGUNGEN")));
        let level = self.notify_level(g);
        let choice = |l: NotifyLevel, title: &'static str, hint: &'static str| -> Element<'a, Message> {
            let selected = level == l;
            button(
                row![
                    text(if selected { "◉" } else { "○" }).size(18).color(if selected { style::lilac() } else { style::muted() }),
                    column![text(title).size(14), text(hint).size(12).color(style::muted())].spacing(1),
                ]
                .spacing(12)
                .align_y(Alignment::Center),
            )
            .width(Length::Fill)
            .padding([9, 12])
            .style(style::tile(selected))
            .on_press(Message::Ui(UiMsg::SetNotify(g.clone(), l)))
            .into()
        };
        col = col
            .push(choice(NotifyLevel::All, tr("All messages", "Alle Nachrichten"), tr("Notify for every message in this group.", "Bei jeder Nachricht in dieser Gruppe benachrichtigen.")))
            .push(choice(
                NotifyLevel::Mentions,
                tr("Mentions & replies", "Erwähnungen & Antworten"),
                tr("Only replies, @mentions and reactions to your messages.", "Nur Antworten, @Erwähnungen und Reaktionen auf deine Nachrichten."),
            ))
            .push(choice(NotifyLevel::Muted, tr("Muted", "Stumm"), tr("Silence everything, including replies and mentions.", "Alles still, auch Antworten und Erwähnungen.")));
        let info = self.relay_info.get(&g.relay);
        let relay_icon: Element<'a, Message> = match info.and_then(|i| i.icon.as_deref()).and_then(|u| self.picture(Fit::Square, u)) {
            Some(h) => rounded(h, 18.0, 5.0),
            None => icons::line(Line::Relays, 14.0).into(),
        };
        col = col.push(section(tr("RELAY", "RELAY"))).push(
            row![relay_icon, text(g.relay.trim_start_matches("wss://").to_string()).size(14), space().width(Length::Fill), button(text(tr("Copy link", "Link kopieren")).size(12)).padding([4, 10]).style(style::ghost).on_press(Message::CopyText(g.code()))]
                .spacing(8)
                .align_y(Alignment::Center),
        );
        if self.saved.contains(g) && self.can_sign() {
            let private_on = self.ui.private_groups.contains(g);
            col = col.push(section(tr("YOUR LIST", "DEINE LISTE"))).push(
                container(
                    row![
                        text("🔒").size(16),
                        column![
                            text(tr("Private on my list", "Privat auf meiner Liste")).size(14),
                            text(tr(
                                "Encrypted, so nobody can see you are in this group. People who follow you stop discovering it.",
                                "Verschlüsselt: niemand sieht, dass du in der Gruppe bist. Wer dir folgt, entdeckt sie dann nicht mehr."
                            ))
                            .size(12)
                            .color(style::muted()),
                        ]
                        .spacing(2)
                        .width(Length::Fill),
                        toggler(private_on).on_toggle(move |on| Message::Ui(UiMsg::SetPrivateOnList(g.clone(), on))),
                    ]
                    .spacing(12)
                    .align_y(Alignment::Center),
                )
                .padding(12)
                .style(style::soft_box),
            );
        }
        let mut foot = row![].spacing(8).align_y(Alignment::Center);
        if self.can_sign() && self.is_member(g) {
            foot = foot.push(button(icons::labelled_in(tr("⎋ Leave group", "⎋ Gruppe verlassen"), 14.0, style::danger())).padding([8, 12]).style(style::ghost).on_press(Message::Ui(UiMsg::LeaveGroup(g.clone()))));
        }
        if self.can_sign() && self.is_admin(g) {
            foot = foot.push(space().width(Length::Fill));
            foot = foot.push(button(icons::labelled(tr("⚙ Settings", "⚙ Einstellungen"), 13.0)).padding([8, 12]).style(style::ghost_box).on_press(Message::OpenGroupForm(Some(g.clone()))));
        }
        col = col.push(foot);
        container(kinetic::kinetic(vscroll(col).height(Length::Shrink))).padding(20).max_height(self.layout_height() - 60.0).style(style::dialog).into()
    }

    pub fn view_add_group(&self) -> Element<'_, Message> {
        let big = |icon: Line, title: &'static str, hint: &'static str, msg: Option<Message>| -> Element<'_, Message> {
            button(
                column![
                    container(icons::line_in(icon, 27.0, style::lilac())).center(56).style(style::soft_box),
                    text(title).size(17).font(style::MANROPE_BOLD),
                    text(hint).size(13).color(style::muted()).align_x(iced::alignment::Horizontal::Center),
                ]
                .spacing(8)
                .align_x(Alignment::Center),
            )
            .width(Length::Fill)
            .padding(20)
            .style(style::tile(false))
            .on_press_maybe(msg)
            .into()
        };
        let col = column![
            text(tr("Add group", "Gruppe hinzufügen")).size(20).font(style::MANROPE_BOLD),
            text(tr("How do you want to start?", "Wie möchtest du starten?")).size(13).color(style::muted()),
            big(
                Line::Link,
                tr("Join a group", "Einer Gruppe beitreten"),
                tr("Use an invite link, naddr, or ID to join a group that already exists.", "Mit Einladungslink, naddr oder ID einer bestehenden Gruppe beitreten."),
                Some(Message::Ui(UiMsg::JoinGroup)),
            ),
            big(
                Line::People,
                tr("Create a group", "Gruppe erstellen"),
                tr("Create a moderated group from scratch, hosted on a groups relay.", "Eine moderierte Gruppe neu anlegen, auf einem Gruppen-Relay."),
                self.can_sign().then_some(Message::OpenGroupForm(None)),
            ),
        ]
        .spacing(12)
        .width(400);
        container(col).padding(22).style(style::dialog).into()
    }

    pub fn view_join_group(&self) -> Element<'_, Message> {
        let mut col = column![
            row![
                text(tr("Join a group", "Einer Gruppe beitreten")).size(20).font(style::MANROPE_BOLD).width(Length::Fill),
                button(icons::line(Line::Close, 16.0)).padding([4, 9]).style(style::ghost).on_press(Message::CloseOverlay),
            ]
            .align_y(Alignment::Center),
            text(tr(
                "Paste an invite link, an naddr, or a group code (relay'id). Links from Nostrord, Chachi, Flotilla and 0xchat work.",
                "Füge einen Einladungslink, eine naddr oder einen Gruppen-Code (relay'id) ein. Links aus Nostrord, Chachi, Flotilla und 0xchat gehen."
            ))
            .size(13)
            .color(style::muted()),
            text_input("groups.example.com'abc  ·  naddr1…  ·  https://…", &self.ui.join_input)
                .id("join_input")
                .on_input(|s| Message::Ui(UiMsg::JoinInput(s)))
                .on_submit(Message::Ui(UiMsg::JoinSubmit))
                .padding(12)
                .style(style::input),
            text_input(tr("Invite code (if the group is closed)", "Einladungscode (bei geschlossenen Gruppen)"), &self.ui.join_code)
                .on_input(|s| Message::Ui(UiMsg::JoinCodeInput(s)))
                .on_submit(Message::Ui(UiMsg::JoinSubmit))
                .padding(10)
                .style(style::input),
        ]
        .spacing(12)
        .width(480);
        if let Some(e) = &self.ui.join_error {
            col = col.push(text(e).size(13).color(style::danger()));
        }
        col = col.push(
            row![
                space().width(Length::Fill),
                button(text(tr("Cancel", "Abbrechen")).size(13)).padding([8, 14]).style(style::ghost).on_press(Message::CloseOverlay),
                button(text(tr("Open group", "Gruppe öffnen")).size(13).font(style::MANROPE_BOLD)).padding([8, 18]).style(style::pill).on_press(Message::Ui(UiMsg::JoinSubmit)),
            ]
            .spacing(8),
        );
        container(col).padding(22).style(style::dialog).into()
    }

    /* -------------------------------------------------------------- */
    /* Notifications                                                   */
    /* -------------------------------------------------------------- */

    pub fn view_notif_side(&self) -> Element<'_, Message> {
        let f = self.ui.notif_filter;
        let count = |filter: NotifFilter| self.ui.notifs.iter().filter(|n| n.at > self.ui.notif_read && filter_ok(filter, &n.kind)).count();
        let filters = [
            (Line::Bell, tr("All", "Alle"), NotifFilter::All),
            (Line::Mention, tr("Mentions", "Erwähnungen"), NotifFilter::Mentions),
            (Line::Reply, tr("Replies", "Antworten"), NotifFilter::Replies),
            (Line::Reactions, tr("Reactions & zaps", "Reaktionen & Zaps"), NotifFilter::Reactions),
            (Line::Mail, tr("Messages", "Nachrichten"), NotifFilter::Messages),
        ];
        if self.settings.side_hidden {
            let mut slim = Column::new();
            for (icon, label, filter) in filters {
                slim = slim.push(self.slim_icon(icon, label.to_string(), f == filter, count(filter), Message::Ui(UiMsg::NotifFilter(filter))));
            }
            return self.slim_side(slim);
        }
        let mut col = Column::new().spacing(2).padding([12, 8]);
        col = col.push(row![container(text(tr("Notifications", "Benachrichtigungen")).font(style::MANROPE_BOLD).size(14)).padding([2, 8]).width(Length::Fill), self.side_toggle()].align_y(Alignment::Center));
        let entry = |icon: Line, label: &'static str, filter: NotifFilter| -> Element<'_, Message> {
            let n = count(filter);
            let mut r = row![icons::line(icon, 18.0), text(label).size(14).width(Length::Fill)].spacing(10).align_y(Alignment::Center);
            if n > 0 {
                r = r.push(badge(n, false));
            }
            button(r).width(Length::Fill).padding([7, 10]).style(style::row(f == filter)).on_press(Message::Ui(UiMsg::NotifFilter(filter))).into()
        };
        for (icon, label, filter) in filters {
            col = col.push(entry(icon, label, filter));
        }
        col = col.push(
            container(
                row![icons::line(Line::Check, 17.0), text(tr("Unread only", "Nur ungelesen")).size(14).width(Length::Fill), toggler(self.ui.notif_unread_only).on_toggle(|on| Message::Ui(UiMsg::NotifUnread(on)))]
                    .spacing(10)
                    .align_y(Alignment::Center),
            )
            .padding([7, 10]),
        );
        col = col.push(space().height(8)).push(section(tr("GROUPS", "GRUPPEN")));
        col = col.push(
            button(row![icons::line(Line::People, 17.0), text(tr("All groups", "Alle Gruppen")).size(14)].spacing(10).align_y(Alignment::Center))
                .width(Length::Fill)
                .padding([7, 10])
                .style(style::row(self.ui.notif_group.is_none()))
                .on_press(Message::Ui(UiMsg::NotifGroup(None))),
        );
        for g in &self.saved {
            let name = self.metas.get(g).map(|m| m.name.clone()).unwrap_or_else(|| g.id.clone());
            let muted = self.notify_level(g) == NotifyLevel::Muted;
            let mut line = row![clip1(text(name).size(14).wrapping(text::Wrapping::None))].align_y(Alignment::Center);
            if muted {
                line = line.push(icons::line_in(Line::BellOff, 14.0, style::muted()));
            }
            col = col.push(
                button(line)
                    .width(Length::Fill)
                    .padding([6, 10])
                    .style(style::row(self.ui.notif_group.as_ref() == Some(g)))
                    .on_press(Message::Ui(UiMsg::NotifGroup(Some(g.clone())))),
            );
        }
        container(column![kinetic::kinetic(vscroll(col).height(Length::Fill)), self.view_mini_player(), self.view_call_panel(), self.view_footer()])
            .width(SIDE)
            .height(Length::Fill)
            .style(style::panel_bg)
            .into()
    }

    pub fn view_notifications(&self) -> Element<'_, Message> {
        let right: Element<'_, Message> =
            button(icons::labelled(tr("✓ Mark all as read", "✓ Alle als gelesen markieren"), 13.0)).padding([6, 12]).style(style::ghost).on_press(Message::Ui(UiMsg::MarkAllRead)).into();
        let head = page_header(Line::Bell, tr("Notifications", "Benachrichtigungen"), right);
        let list: Vec<&Notif> = self
            .ui
            .notifs
            .iter()
            .filter(|n| filter_ok(self.ui.notif_filter, &n.kind))
            .filter(|n| !self.ui.notif_unread_only || n.at > self.ui.notif_read)
            .filter(|n| self.ui.notif_group.as_ref().is_none_or(|g| n.group.as_ref() == Some(g)))
            .take(300)
            .collect();
        let mut col = Column::new().spacing(4).padding([16, 24]).max_width(900);
        if list.is_empty() {
            col = col.push(container(text(tr("No notifications", "Keine Benachrichtigungen")).size(15).color(style::muted())).center_x(Length::Fill).padding(40));
        }
        for n in list {
            col = col.push(self.notif_row(n));
        }
        let body = kinetic::kinetic(crate::page_scroll(Section::Notifications, container(col).center_x(Length::Fill)));
        container(column![head, body]).width(Length::Fill).height(Length::Fill).style(style::main_bg).into()
    }

    fn notif_row<'a>(&'a self, n: &'a Notif) -> Element<'a, Message> {
        let unread = n.at > self.ui.notif_read;
        let icon = match &n.kind {
            NotifKind::Mention | NotifKind::FeedMention => "@ ".to_string(),
            NotifKind::Reply | NotifKind::FeedReply => "↩".to_string(),
            NotifKind::Reaction(g) | NotifKind::FeedReaction(g) => {
                if g.starts_with(':') {
                    "😊".to_string()
                } else {
                    g.clone()
                }
            }
            NotifKind::Message => "✉".to_string(),
            NotifKind::Repost => "🔁".to_string(),
            NotifKind::Zap(_) => "⚡".to_string(),
        };
        let face: Element<'a, Message> = match &n.kind {
            NotifKind::Reaction(_) | NotifKind::FeedReaction(_) => text(icon).size(16).into(),
            _ => icons::labelled_in(icon, 15.0, style::lilac()).into(),
        };
        let place = match &n.group {
            Some(g) => format!(" {} #{}", tr("in", "in"), self.metas.get(g).map(|m| m.name.clone()).unwrap_or_else(|| g.id.clone())),
            None => String::new(),
        };
        let verb = match &n.kind {
            NotifKind::Zap(sats) => format!("{} {sats} sats", tr("zapped you", "hat dir gezappt:")),
            k => notif_verb(k).to_string(),
        };
        let mut lines = column![rich_line(self.name(&n.from), format!("{verb}{place}"))].spacing(3).width(Length::Fill);
        let quoted = match &n.kind {
            NotifKind::Reaction(_) | NotifKind::FeedReaction(_) | NotifKind::Repost | NotifKind::Zap(_) => n
                .target
                .and_then(|t| self.notes.get(&t).map(|e| e.content.clone()).or_else(|| self.chats.values().flatten().find(|e| e.id == t).map(groups::chat_text))),
            _ => Some(n.text.clone()),
        };
        if let Some(q) = quoted.filter(|q| !q.trim().is_empty()) {
            lines = lines.push(text(excerpt(&self.plain_text(&q), 160)).size(13).color(style::soft()));
        }
        let dot: Element<'a, Message> = if unread { container(space().width(8).height(8)).style(style::unread_dot).into() } else { space().width(8).into() };
        let r = row![
            dot,
            container(face).center(30),
            self.avatar(&n.from, 36),
            lines,
            text(short_age(n.at)).size(12).color(style::muted()),
        ]
        .spacing(10)
        .align_y(Alignment::Center);
        mouse_area(button(r).width(Length::Fill).padding([10, 12]).style(style::row(false)).on_press(Message::Ui(UiMsg::OpenNotif(n.id))))
            .on_right_press(Message::Context(Menu::User(n.from)))
            .into()
    }

    /* -------------------------------------------------------------- */
    /* Group threads                                                   */
    /* -------------------------------------------------------------- */

    pub fn view_group_threads(&self) -> Element<'_, Message> {
        let Some(group) = &self.group else { return space().into() };
        if let Some(id) = self.ui.open_thread
            && let Some(root) = self.ui.threads.get(group).and_then(|l| l.iter().find(|e| e.id == id))
        {
            return self.view_group_thread(root);
        }
        let right: Element<'_, Message> = if self.can_sign() && self.is_member(group) {
            button(icons::labelled_bold(tr("+ New thread", "+ Neuer Thread"), 13.0)).padding([7, 14]).style(style::pill).on_press(Message::Ui(UiMsg::NewThread(!self.ui.new_thread))).into()
        } else {
            row![].into()
        };
        let head = page_header(Line::Thread, tr("Threads", "Threads"), right);
        let mut col = Column::new().spacing(6).padding([14, 22]);
        if self.ui.new_thread {
            col = col.push(
                container(
                    column![
                        text_input(tr("Title", "Titel"), &self.ui.thread_title).id("thread_title").on_input(|s| Message::Ui(UiMsg::ThreadTitle(s))).padding(10).style(style::input),
                        crate::draft::editor(&self.ui.thread_body, "thread_body", tr("What do you want to talk about?", "Worüber möchtest du sprechen?"), Some(thread_body_action as fn(_) -> _), Message::Ui(UiMsg::PostThread), 10),
                        row![
                            space().width(Length::Fill),
                            button(text(tr("Cancel", "Abbrechen")).size(13)).padding([7, 14]).style(style::ghost).on_press(Message::Ui(UiMsg::NewThread(false))),
                            button(text(if self.ui.posting { tr("Posting…", "Sendet …") } else { tr("Post thread", "Thread posten") }).size(13).font(style::MANROPE_BOLD))
                                .padding([7, 16])
                                .style(style::pill)
                                .on_press_maybe((!self.ui.posting && !self.ui.thread_title.trim().is_empty()).then_some(Message::Ui(UiMsg::PostThread))),
                        ]
                        .spacing(8),
                    ]
                    .spacing(8),
                )
                .padding(14)
                .style(style::card),
            );
        }
        let list = self.ui.threads.get(group).map(Vec::as_slice).unwrap_or(&[]);
        if list.is_empty() && !self.ui.new_thread {
            col = col.push(container(text(tr("No threads yet. Start one for a longer conversation.", "Noch keine Threads. Starte einen für ein längeres Gespräch.")).size(14).color(style::muted())).padding(20));
        }
        for t in list {
            let title = thread_title(t);
            let replies = self.ui.comments.get(&t.id).map(Vec::len).unwrap_or(0);
            let r = row![
                self.avatar(&t.pubkey, 36),
                column![
                    text(title).size(15).font(style::MANROPE_BOLD),
                    clip1(text(excerpt(&self.plain_text(&t.content), 140)).size(13).color(style::muted()).wrapping(text::Wrapping::None)),
                    text(format!("{} · {replies} {} · {}", self.name(&t.pubkey), tr("replies", "Antworten"), short_day(t.created_at.as_secs()))).size(12).color(style::soft()),
                ]
                .spacing(2)
                .width(Length::Fill),
            ]
            .spacing(12)
            .align_y(Alignment::Center);
            col = col.push(button(r).width(Length::Fill).padding([10, 12]).style(style::row(false)).on_press(Message::Ui(UiMsg::OpenThread(Some(t.id)))));
        }
        let body = kinetic::kinetic(vscroll(col).height(Length::Fill));
        container(column![head, body]).width(Length::Fill).height(Length::Fill).style(style::main_bg).into()
    }

    fn view_group_thread<'a>(&'a self, root: &'a Event) -> Element<'a, Message> {
        let back: Element<'a, Message> = button(icons::labelled(tr("← All threads", "← Alle Threads"), 13.0)).padding([6, 12]).style(style::ghost).on_press(Message::Ui(UiMsg::OpenThread(None))).into();
        let head = page_header(Line::Thread, tr("Thread", "Thread"), back);
        let mut col = Column::new().spacing(10).padding([16, 24]);
        col = col.push(text(thread_title(root)).size(24).font(style::MANROPE_BOLD));
        col = col.push(self.post_block(root));
        col = col.push(container(iced::widget::rule::horizontal(1)).padding([4, 0]));
        let comments = self.ui.comments.get(&root.id).map(Vec::as_slice).unwrap_or(&[]);
        col = col.push(section(if comments.is_empty() { tr("NO REPLIES YET", "NOCH KEINE ANTWORTEN") } else { tr("REPLIES", "ANTWORTEN") }));
        for c in comments.iter().filter(|c| !self.muted.contains(&c.pubkey)) {
            col = col.push(self.post_block(c));
        }
        let body = kinetic::chat(vscroll(col).anchor_bottom().height(Length::Fill));
        let input = crate::draft::editor(&self.ui.comment, "thread_comment", tr("Reply to the thread", "Im Thread antworten"), (self.can_sign() && !self.ui.posting).then_some(comment_action as fn(_) -> _), Message::Ui(UiMsg::SendComment), 12);
        let composer = container(row![input, crate::draft::enter_switch(Message::ToggleEnter)].spacing(6).align_y(Alignment::Center)).padding([10, 18]);
        container(column![head, body, composer]).width(Length::Fill).height(Length::Fill).style(style::main_bg).into()
    }

    /// A thread post or comment: author, time, text.
    fn post_block<'a>(&'a self, e: &'a Event) -> Element<'a, Message> {
        let author = mouse_area(text(self.name(&e.pubkey)).font(style::MANROPE_BOLD).color(style::person_color(&e.pubkey.to_bytes())))
            .on_press(Message::OpenUser(e.pubkey))
            .on_right_press(Message::Context(Menu::User(e.pubkey)))
            .interaction(iced::mouse::Interaction::Pointer);
        row![
            mouse_area(self.avatar(&e.pubkey, 36)).on_press(Message::OpenUser(e.pubkey)).interaction(iced::mouse::Interaction::Pointer),
            column![
                row![
                    author,
                    text(time_label(e.created_at)).size(12).color(style::muted()),
                    button(icons::line(Line::World, 13.0)).padding([0, 5]).style(style::ghost).on_press(Message::Translate(e.id, e.content.clone())),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
                self.body_with_pictures(&e.content, &crate::media::emoji_tags(e))
            ]
            .extend(self.translation_block(e.id))
            .spacing(3)
            .width(Length::Fill),
        ]
        .spacing(12)
        .into()
    }

    /* -------------------------------------------------------------- */
    /* Members page                                                    */
    /* -------------------------------------------------------------- */

    /// Members with search, roles and an "active" dot (wrote in the last 15 minutes).
    /// An avatar with a coloured presence dot (none when unknown or invisible).
    pub fn avatar_with_presence<'a>(&self, p: &PublicKey, size: u16, presence: Option<&str>) -> Element<'a, Message> {
        match crate::media_ui::presence_color(presence) {
            Some(c) => iced::widget::stack![
                self.avatar(p, size),
                container(container(space().width(10).height(10)).style(style::presence(c))).align_right(size as f32).align_bottom(size as f32)
            ]
            .into(),
            None => self.avatar(p, size),
        }
    }

    pub fn members_list(&self, wide: bool) -> Element<'_, Message> {
        let Some(group) = &self.group else { return space().into() };
        let mut col = Column::new().spacing(3).padding([12, 12]);
        col = col.push(
            text_input(tr("Search members", "Mitglieder suchen"), &self.ui.member_filter)
                .on_input(|s| Message::Ui(UiMsg::MemberFilter(s)))
                .padding(8)
                .style(style::input),
        );
        let needle = self.ui.member_filter.trim().to_lowercase();
        let admins = self.admins.get(group).map(|(_, l)| l.clone()).unwrap_or_default();
        let all: Vec<PublicKey> = self.members.get(group).map(|(_, l)| l.clone()).unwrap_or_default();
        let now = Timestamp::now().as_secs();
        let active = |p: &PublicKey| {
            matches!(self.presence(p), Some("online" | "away" | "dnd")) || (self.presence(p) != Some("offline") && self.ui.last_seen.get(p).is_some_and(|t| now.saturating_sub(*t) < 900))
        };
        let keep = |p: &PublicKey| needle.is_empty() || self.name(p).to_lowercase().contains(&needle);
        let online: Vec<PublicKey> = all.iter().chain(admins.iter()).filter(|p| active(p) && keep(p)).copied().collect::<Vec<_>>();
        let mut seen: HashSet<PublicKey> = HashSet::new();
        let online: Vec<PublicKey> = online.into_iter().filter(|p| seen.insert(*p)).collect();
        let admin_list: Vec<PublicKey> = admins.iter().filter(|p| !online.contains(p) && keep(p)).copied().collect();
        let rest: Vec<PublicKey> = all.iter().filter(|p| !admins.contains(p) && !online.contains(p) && keep(p)).copied().collect();
        if all.is_empty() && admins.is_empty() {
            col = col.push(text(tr("The relay does not show the member list.", "Das Relay zeigt die Mitgliederliste nicht.")).size(13).color(style::muted()));
        }
        for (label, list) in [(tr("ACTIVE", "AKTIV"), online), (tr("ADMINS", "ADMINS"), admin_list), (tr("MEMBERS", "MITGLIEDER"), rest)] {
            if list.is_empty() {
                continue;
            }
            col = col.push(container(text(format!("{label} · {}", list.len())).size(11).font(style::MANROPE_BOLD).color(style::muted())).padding([8, 4]));
            for p in list.iter().take(if wide { 1000 } else { 300 }) {
                let presence = self.presence(p).or(if active(p) { Some("online") } else { Some("offline") });
                let avatar = self.avatar_with_presence(p, 30, presence);
                let mut line = row![avatar, clip1(text(self.name(p)).size(14).wrapping(text::Wrapping::None))].spacing(10).align_y(Alignment::Center);
                if admins.contains(p) {
                    line = line.push(role_chip(tr("ADMIN", "ADMIN")));
                }
                if wide {
                    line = line.push(text(crate::short_npub(p)).size(11).color(style::muted()));
                }
                col = col.push(
                    mouse_area(button(line).width(Length::Fill).padding([4, 6]).style(style::row(false)).on_press(Message::OpenUser(*p)))
                        .on_right_press(Message::Context(Menu::User(*p))),
                );
            }
        }
        kinetic::kinetic(vscroll(col).height(Length::Fill)).into()
    }

    pub fn view_members_page(&self) -> Element<'_, Message> {
        let members = self.group.as_ref().and_then(|g| self.members.get(g)).map(|(_, l)| l.len()).unwrap_or(0);
        let head = page_header(Line::People, tr("Members", "Mitglieder"), text(members.to_string()).size(14).color(style::muted()).into());
        container(column![head, container(self.members_list(true)).max_width(760)]).width(Length::Fill).height(Length::Fill).style(style::main_bg).into()
    }

    /* -------------------------------------------------------------- */
    /* Quick switcher and shortcuts                                    */
    /* -------------------------------------------------------------- */

    pub fn switcher_hits(&self) -> Vec<(String, Jump)> {
        let q = self.ui.switcher.trim().to_lowercase();
        let mut out: Vec<(String, Jump)> = Vec::new();
        let hit = |s: &str| q.is_empty() || s.to_lowercase().contains(&q);
        if hit(tr("Home", "Start")) {
            out.push((format!("🏠 {}", tr("Home", "Start")), Jump::Home));
        }
        if hit(tr("Groups", "Gruppen")) {
            out.push((format!("👥 {}", tr("Groups", "Gruppen")), Jump::Groups));
        }
        if hit(tr("Notifications", "Benachrichtigungen")) {
            out.push((format!("🔔 {}", tr("Notifications", "Benachrichtigungen")), Jump::Notifications));
        }
        for g in &self.saved {
            let name = self.metas.get(g).map(|m| m.name.clone()).unwrap_or_else(|| g.id.clone());
            if hit(&name) {
                out.push((format!("# {name}  ·  {}", g.relay.trim_start_matches("wss://")), Jump::Group(g.clone())));
            }
        }
        let mut peers: Vec<(&PublicKey, &Vec<net::Dm>)> = self.main_dms().iter().collect();
        peers.sort_by_key(|(_, l)| std::cmp::Reverse(l.last().map(|m| m.at).unwrap_or(Timestamp::from(0))));
        for (p, _) in peers.into_iter().take(50) {
            let name = self.name(p);
            if hit(&name) {
                out.push((format!("✉ {name}"), Jump::Dm(*p)));
            }
        }
        if !q.is_empty() {
            let mut others: Vec<(&GroupRef, &groups::GroupMeta)> =
                self.metas.iter().filter(|(g, m)| !self.saved.contains(g) && m.name.to_lowercase().contains(&q) && !m.hidden).collect();
            others.sort_by_key(|(g, _)| std::cmp::Reverse(self.members.get(*g).map(|(_, l)| l.len()).unwrap_or(0)));
            for (g, m) in others.into_iter().take(20) {
                out.push((format!("◇ {}  ·  {}", m.name, g.relay.trim_start_matches("wss://")), Jump::Group(g.clone())));
            }
        }
        out.truncate(14);
        // The last line takes the words to the search page.
        if q.chars().count() >= 2 {
            let words = self.ui.switcher.trim().to_string();
            out.push((format!("🔍 {} {words}", tr("Search everywhere:", "Überall suchen:")), Jump::Search(words)));
        }
        out
    }

    pub fn view_switcher(&self) -> Element<'_, Message> {
        let mut col = Column::new().spacing(4).width(520);
        col = col.push(
            text_input(tr("Where do you want to go?", "Wohin möchtest du?"), &self.ui.switcher)
                .id("switcher")
                .on_input(|s| Message::Ui(UiMsg::SwitcherInput(s)))
                .on_submit(Message::Ui(UiMsg::SwitcherFirst))
                .padding(14)
                .size(16)
                .style(style::input),
        );
        for (i, (label, jump)) in self.switcher_hits().into_iter().enumerate() {
            col = col.push(
                button(container(icons::labelled(label, 14.0)).clip(true).width(Length::Fill))
                    .width(Length::Fill)
                    .padding([8, 12])
                    .style(style::row(i == 0))
                    .on_press(Message::Ui(UiMsg::SwitchTo(jump))),
            );
        }
        col = col.push(text(tr("Enter opens the first · Esc closes", "Enter öffnet den ersten · Esc schließt")).size(11).color(style::muted()));
        container(col).padding(14).style(style::dialog).into()
    }

    pub fn view_shortcuts(&self) -> Element<'_, Message> {
        let keys: [(&str, &str); 21] = [
            ("Ctrl + Shift + F", tr("Search everything", "Alles durchsuchen")),
            ("Ctrl + B", tr("Fold or open the side bar", "Leiste ein- oder ausklappen")),
            ("Ctrl + Shift + R", tr("Red night light on / off", "Rotes Nachtlicht an / aus")),
            ("Home", tr("Back to the top of a list", "Zurück an den Anfang einer Liste")),
            ("End", tr("To the newest message in a chat", "Zur neuesten Nachricht im Chat")),
            ("F11", tr("Video fullscreen (while a video plays)", "Video-Vollbild (während ein Video läuft)")),
            ("Ctrl + Shift + S", tr("Snip a part of the window into the chat", "Ausschnitt des Fensters in den Chat")),
            ("Ctrl + K", tr("Quick switcher: groups, DMs, pages", "Schnellwechsler: Gruppen, DMs, Seiten")),
            ("Ctrl + F", tr("Search in this chat", "In diesem Chat suchen")),
            ("Ctrl + /", tr("This list", "Diese Liste")),
            ("Alt + ↑ / ↓", tr("Previous / next group", "Vorherige / nächste Gruppe")),
            ("Ctrl + Shift + M", tr("Mute / unmute the microphone in a call", "Mikrofon im Anruf stumm / an")),
            ("Ctrl + Shift + D", tr("Deafen / undeafen in a call", "Im Anruf taub / hören")),
            ("Esc", tr("Close, cancel the reply, mark as read", "Schließen, Antwort abbrechen, als gelesen markieren")),
            ("Tab", tr("Take the @name or :emoji: suggestion", "@Name- oder :Emoji:-Vorschlag übernehmen")),
            ("Ctrl + + / − / 0", tr("Zoom", "Zoom")),
            ("Right click", tr("Menu for messages, people and groups", "Menü für Nachrichten, Personen und Gruppen")),
            ("Double click", tr("Open a note as thread", "Notiz als Thread öffnen")),
            ("**bold**  *italic*", tr("Formatting in messages", "Formatierung in Nachrichten")),
            ("`code`  ~~strike~~", tr("Code and strike-through", "Code und durchgestrichen")),
            ("> quote", tr("A quote line", "Eine Zitat-Zeile")),
        ];
        let mut col = Column::new().spacing(6).width(560);
        col = col.push(
            row![
                text(tr("Keyboard shortcuts", "Tastenkürzel")).size(20).font(style::MANROPE_BOLD).width(Length::Fill),
                button(icons::line(Line::Close, 16.0)).padding([4, 9]).style(style::ghost).on_press(Message::CloseOverlay),
            ]
            .align_y(Alignment::Center),
        );
        for (k, label) in keys {
            col = col.push(
                row![container(text(k).size(13).font(style::MANROPE_BOLD)).padding([3, 8]).width(190).style(style::soft_box), text(label).size(14)]
                    .spacing(14)
                    .align_y(Alignment::Center),
            );
        }
        container(col).padding(22).style(style::dialog).into()
    }
}

/* ------------------------------------------------------------------ */
/* Helpers                                                             */
/* ------------------------------------------------------------------ */

/// The page title bar above home, notifications, threads.
pub fn page_header<'a>(icon: Line, title: &'a str, right: Element<'a, Message>) -> Element<'a, Message> {
    container(row![icons::line(icon, 19.0), text(title).size(16).font(style::MANROPE_BOLD).width(Length::Fill), right].spacing(10).align_y(Alignment::Center))
        .padding([10, 18])
        .height(52)
        .align_y(Alignment::Center)
        .width(Length::Fill)
        .style(style::header_bg)
        .into()
}

/// One square of the folded side column.
pub fn slim_entry<'a>(face: Element<'a, Message>, label: String, selected: bool, n: usize, msg: Message) -> Element<'a, Message> {
    let b: Element<'a, Message> = button(face).width(44).height(40).padding(0).style(style::row(selected)).on_press(msg).into();
    let b = if n == 0 { b } else { iced::widget::stack![b, container(badge(n, true)).align_right(44).align_bottom(40)].into() };
    tip(b, label, None)
}

fn tip<'a>(content: Element<'a, Message>, title: String, sub: Option<String>) -> Element<'a, Message> {
    let mut col = column![text(title).size(13).font(style::MANROPE_BOLD)];
    if let Some(s) = sub {
        col = col.push(text(s).size(12).color(style::muted()));
    }
    iced::widget::tooltip(content, container(col).padding(8).style(style::card), iced::widget::tooltip::Position::Right).into()
}

fn thread_body_action(a: iced::widget::text_editor::Action) -> Message {
    Message::Ui(UiMsg::ThreadBody(a))
}

fn comment_action(a: iced::widget::text_editor::Action) -> Message {
    Message::Ui(UiMsg::CommentInput(a))
}

pub fn tip_below<'a>(content: Element<'a, Message>, title: String) -> Element<'a, Message> {
    iced::widget::tooltip(content, container(text(title).size(12)).padding(6).style(style::card), iced::widget::tooltip::Position::Bottom).into()
}

fn with_badge<'a>(content: Element<'a, Message>, n: usize, mention: bool) -> Element<'a, Message> {
    if n == 0 {
        return content;
    }
    iced::widget::stack![content, container(badge(n, mention)).align_right(48).align_bottom(48)].into()
}

fn chip<'a>(label: &'a str, good: bool) -> Element<'a, Message> {
    container(text(label).size(11).font(style::MANROPE_BOLD).color(if good { style::good() } else { style::lilac() }))
        .padding([2, 8])
        .style(move |_: &Theme| style::chip_style(if good { style::good() } else { style::lilac() }))
        .into()
}

pub fn role_chip<'a>(label: &'a str) -> Element<'a, Message> {
    container(text(label).size(9).font(style::MANROPE_BOLD).color(style::lilac())).padding([1, 5]).style(|_: &Theme| style::chip_style(style::lilac())).into()
}

fn rich_line<'a>(name: String, rest: String) -> Element<'a, Message> {
    let spans = [
        iced::widget::span(name).font(style::MANROPE_BOLD).color(style::text_c()),
        iced::widget::span(format!(" {rest}")).color(style::soft()),
    ];
    iced::widget::rich_text(spans).on_link_click(iced::never).size(14).into()
}

fn filter_ok(filter: NotifFilter, kind: &NotifKind) -> bool {
    match filter {
        NotifFilter::All => !matches!(kind, NotifKind::Message),
        NotifFilter::Mentions => matches!(kind, NotifKind::Mention | NotifKind::FeedMention),
        NotifFilter::Replies => matches!(kind, NotifKind::Reply | NotifKind::FeedReply),
        NotifFilter::Messages => matches!(kind, NotifKind::Message),
        NotifFilter::Reactions => matches!(kind, NotifKind::Reaction(_) | NotifKind::FeedReaction(_) | NotifKind::Repost | NotifKind::Zap(_)),
    }
}

pub fn notif_verb(kind: &NotifKind) -> &'static str {
    match kind {
        NotifKind::Mention => tr("mentioned you", "hat dich erwähnt"),
        NotifKind::Reply => tr("replied to you", "hat dir geantwortet"),
        NotifKind::Reaction(_) => tr("reacted to your message", "hat auf deine Nachricht reagiert"),
        NotifKind::Message => tr("sent you a message", "hat dir geschrieben"),
        NotifKind::FeedMention => tr("mentioned you in a note", "hat dich in einer Notiz erwähnt"),
        NotifKind::FeedReply => tr("replied to your note", "hat auf deine Notiz geantwortet"),
        NotifKind::FeedReaction(_) => tr("reacted to your note", "hat auf deine Notiz reagiert"),
        NotifKind::Repost => tr("reposted your note", "hat deine Notiz geteilt"),
        NotifKind::Zap(_) => tr("zapped you", "hat dich gezappt"),
    }
}

/// "5m", "3h", "2d", or the date.
pub fn short_age(at: u64) -> String {
    let d = Timestamp::now().as_secs().saturating_sub(at);
    match d {
        0..60 => tr("now", "jetzt").to_string(),
        60..3600 => format!("{}m", d / 60),
        3600..86400 => format!("{}h", d / 3600),
        86400..604800 => format!("{}d", d / 86400),
        _ => short_day(at),
    }
}

/// "10 Nov" / "10. Nov."
pub fn short_day(at: u64) -> String {
    use chrono::{Local, TimeZone};
    Local.timestamp_opt(at as i64, 0).single().map(|t| crate::i18n::date(t.date_naive(), false)).unwrap_or_default()
}

/// "Today", "Yesterday", or the date: the line between days in a chat.
pub fn day_label(at: u64) -> String {
    use chrono::{Local, TimeZone};
    let Some(when) = Local.timestamp_opt(at as i64, 0).single() else { return String::new() };
    let today = Local::now().date_naive();
    let day = when.date_naive();
    if day == today {
        tr("Today", "Heute").to_string()
    } else if today.pred_opt() == Some(day) {
        tr("Yesterday", "Gestern").to_string()
    } else if day.format("%Y").to_string() == today.format("%Y").to_string() {
        short_day(at)
    } else {
        crate::i18n::date(day, true)
    }
}

pub fn same_day(a: u64, b: u64) -> bool {
    use chrono::{Local, TimeZone};
    let d = |t: u64| Local.timestamp_opt(t as i64, 0).single().map(|w| w.date_naive());
    d(a) == d(b)
}

fn thread_title(e: &Event) -> String {
    e.tags
        .iter()
        .map(|t| t.as_slice())
        .find(|t| t.len() >= 2 && t[0] == "title")
        .map(|t| t[1].clone())
        .filter(|t| !t.trim().is_empty())
        .unwrap_or_else(|| excerpt(&e.content, 60))
}

/// People a system event (9000, 9001, 9022) is about.
pub fn system_people(e: &Event) -> Vec<PublicKey> {
    if e.kind.as_u16() == groups::LEAVE {
        return vec![e.pubkey];
    }
    e.tags.iter().map(|t| t.as_slice()).filter(|t| t.len() >= 2 && t[0] == "p").filter_map(|t| PublicKey::from_hex(&t[1]).ok()).collect()
}

/// sats of a zap receipt (from its bolt11 "amount" in the request, else 0).
fn zap_sats(e: &Event) -> u64 {
    let req = e.tags.iter().map(|t| t.as_slice()).find(|t| t.len() >= 2 && t[0] == "description").and_then(|t| serde_json::from_str::<serde_json::Value>(&t[1]).ok());
    let msat = req
        .as_ref()
        .and_then(|r| r.get("tags"))
        .and_then(|t| t.as_array())
        .and_then(|tags| tags.iter().find(|t| t.get(0).and_then(|v| v.as_str()) == Some("amount")))
        .and_then(|t| t.get(1))
        .and_then(|v| v.as_str())
        .and_then(|v| v.parse::<u64>().ok());
    if let Some(m) = msat {
        return m / 1000;
    }
    // Else read the amount from the bolt11 invoice prefix (lnbc<amount><unit>).
    e.tags
        .iter()
        .map(|t| t.as_slice())
        .find(|t| t.len() >= 2 && t[0] == "bolt11")
        .and_then(|t| crate::zap::bolt11_sats(&t[1]))
        .unwrap_or(0)
}

fn zap_sender(e: &Event) -> Option<PublicKey> {
    let req = e.tags.iter().map(|t| t.as_slice()).find(|t| t.len() >= 2 && t[0] == "description")?;
    let v: serde_json::Value = serde_json::from_str(&req[1]).ok()?;
    PublicKey::from_hex(v.get("pubkey")?.as_str()?).ok()
}

/// A group from an invite: host'id, wss://host'id, naddr (kind 39000 with a
/// relay), nostr:naddr, or a web link that ends in one of these. A "code"
/// query parameter is the invite code.
pub fn parse_invite(input: &str) -> Option<(GroupRef, Option<String>)> {
    let input = input.trim();
    let (body, code) = match input.split_once("?code=").or_else(|| input.split_once("&code=")) {
        Some((b, c)) => (b, Some(c.split('&').next().unwrap_or("").to_string()).filter(|c| !c.is_empty())),
        None => (input, None),
    };
    let body = body.trim_end_matches('/');
    let bare = body.strip_prefix("nostr:").unwrap_or(body);
    if let Some(start) = bare.find("naddr1") {
        let addr = &bare[start..];
        let addr: String = addr.chars().take_while(|c| c.is_ascii_alphanumeric()).collect();
        if let Ok(coord) = Nip19Coordinate::from_bech32(&addr) {
            let relay = coord.relays.first().and_then(|r| groups::normalize_relay(r.as_str()))?;
            return Some((GroupRef::new(relay, coord.identifier.clone()), code));
        }
    }
    if let Some(g) = groups::parse_group_code(bare) {
        return Some((g, code));
    }
    // A web link: take the last path parts, "…/relay'id" or "…/relay/id".
    if bare.starts_with("http://") || bare.starts_with("https://") {
        let parts: Vec<&str> = bare.split('/').skip(3).filter(|p| !p.is_empty()).collect();
        if let Some(last) = parts.last() {
            let decoded = last.replace("%27", "'");
            if let Some(g) = groups::parse_group_code(&decoded) {
                return Some((g, code));
            }
        }
        if parts.len() >= 2 {
            let relay = parts[parts.len() - 2].replace("%3A", ":").replace("%2F", "/");
            let url = if relay.contains("://") { relay } else { format!("wss://{relay}") };
            if let Some(r) = groups::normalize_relay(&url).filter(|r| r.contains('.')) {
                return Some((GroupRef::new(r, parts[parts.len() - 1].to_string()), code));
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invites() {
        let (g, c) = parse_invite("groups.example.com'abc").unwrap();
        assert_eq!((g.relay.as_str(), g.id.as_str(), c), ("wss://groups.example.com", "abc", None));
        let (g, c) = parse_invite("https://chachi.chat/groups.example.com/abc?code=xyz").unwrap();
        assert_eq!((g.relay.as_str(), g.id.as_str(), c.as_deref()), ("wss://groups.example.com", "abc", Some("xyz")));
        let (g, _) = parse_invite("https://nostrord.com/open/groups.example.com%27abc").unwrap();
        assert_eq!(g.id, "abc");
        assert!(parse_invite("hello").is_none());
    }

}
