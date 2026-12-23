//! Mailboxes: next to the account in use, more accounts can be signed in only
//! for private messages. Feed, groups, calls and everything else stay with
//! the main account.
//!
//! `App` holds the private messages of one mailbox in its own fields (the one
//! on screen). The others wait in `App::mail.parked`; what arrives for one of
//! them is handled by swapping it in for that moment (see `App::update`). So
//! the code for messages exists once and always works on "the" mailbox.

use std::collections::{HashMap, HashSet};

use iced::widget::{button, column, container, row, text, Column, Row};
use iced::{Alignment, Element, Length, Task};
use nostr_sdk::prelude::*;

use crate::net::{self, Dm, NetEvent, Outgoing};
use crate::{badge, clip1, console, dm_route, draft, media, store, style, tr, App, Envelope, Fit, Message, Section};

/// Whose mailbox: None = the main account, else an extra account.
pub type Who = Option<PublicKey>;

/// The private messages of one account while another mailbox is swapped in.
#[derive(Default)]
pub struct Parked {
    dms: HashMap<PublicKey, Vec<Dm>>,
    seen: HashSet<EventId>,
    wraps: HashSet<EventId>,
    outbox: HashMap<EventId, (Outgoing, u32)>,
    reactions: HashMap<EventId, Vec<(PublicKey, String, Option<String>)>>,
    routes: HashMap<EventId, dm_route::Route>,
    routes_dirty: bool,
    wrap_seen: HashMap<EventId, Vec<String>>,
    wrap_msg: HashMap<EventId, (EventId, Envelope)>,
    route_open: HashSet<EventId>,
    route_checking: HashSet<EventId>,
    reply: Option<EventId>,
    peer: Option<PublicKey>,
    read: HashMap<PublicKey, u64>,
    since: u64,
    sub: Option<SubscriptionId>,
    loading: bool,
    composer: draft::Draft,
    new: String,
    error: Option<String>,
    last_typing: Option<(PublicKey, bool, std::time::Instant)>,
    peer_typing: Option<(PublicKey, std::time::Instant)>,
}

/// How an extra account's sign-in is doing.
#[derive(Debug, Clone, PartialEq)]
pub enum State {
    Connecting,
    Ready,
    Failed(String),
}

/// An extra account: where it reads its messages.
#[derive(Debug, Clone)]
pub struct Extra {
    pub state: State,
    pub inbox: Vec<String>,
    pub read_relays: Vec<String>,
}

#[derive(Default)]
pub struct Mail {
    /// The extra accounts, in the order of the account list.
    pub extras: Vec<(PublicKey, Extra)>,
    /// The mailbox on screen.
    pub shown: Who,
    /// The mailbox in App's fields right now (differs from `shown` only while
    /// something for another one is handled).
    current: Who,
    parked: HashMap<Who, Parked>,
    /// While an account for messages only is being added: the main account to
    /// go back to.
    pub adding_for: Option<String>,
}

fn unread(dms: &HashMap<PublicKey, Vec<Dm>>, read: &HashMap<PublicKey, u64>, since: u64, muted: &HashSet<PublicKey>) -> usize {
    dms.iter()
        .filter(|(p, _)| !muted.contains(p))
        .map(|(p, list)| {
            let from = read.get(p).copied().unwrap_or(0).max(since);
            list.iter().filter(|m| !m.from_me && m.at.as_secs() > from).count()
        })
        .sum()
}

impl App {
    /// The mailbox being worked on.
    pub fn mailbox(&self) -> Who {
        self.mail.current
    }

    /// Is the mailbox being worked on the one on screen?
    pub fn mailbox_visible(&self) -> bool {
        self.mail.current == self.mail.shown
    }

    pub fn extra(&self, who: PublicKey) -> Option<&Extra> {
        self.mail.extras.iter().find(|(p, _)| *p == who).map(|(_, e)| e)
    }

    /// Whose messages these are.
    pub fn mail_me(&self) -> Option<PublicKey> {
        self.mail.current.or(self.me())
    }

    /// Can messages of this mailbox be read and written?
    pub fn mail_can_sign(&self) -> bool {
        match self.mail.current {
            None => self.can_sign(),
            Some(p) => self.extra(p).is_some_and(|e| e.state == State::Ready),
        }
    }

    /// The DM inbox (kind 10050) and the read relays of this mailbox.
    pub fn mail_relays(&self) -> (&[String], &[String]) {
        match self.mail.current.and_then(|p| self.extra(p)) {
            Some(e) => (&e.inbox, &e.read_relays),
            None => (&self.inbox, &self.read_relays),
        }
    }

    pub fn set_mail_inbox(&mut self, inbox: Vec<String>) {
        match self.mail.current {
            None => self.inbox = inbox,
            Some(p) => {
                if let Some((_, e)) = self.mail.extras.iter_mut().find(|(q, _)| *q == p) {
                    e.inbox = inbox;
                }
            }
        }
    }

    /// Puts a mailbox into App's fields and parks the one that was there.
    pub fn swap_mailbox(&mut self, to: Who) {
        if self.mail.current == to {
            return;
        }
        let mut other = self.mail.parked.remove(&to).unwrap_or_default();
        macro_rules! swap {
            ($($mine:ident $theirs:ident),* $(,)?) => { $(std::mem::swap(&mut self.$mine, &mut other.$theirs);)* };
        }
        swap!(
            dms dms, dm_seen seen, dm_wraps wraps, dm_outbox outbox, dm_reactions reactions, routes routes, routes_dirty routes_dirty,
            wrap_seen wrap_seen, wrap_msg wrap_msg, route_open route_open, route_checking route_checking, dm_reply reply, dm_peer peer,
            dm_read read, dm_since since, dm_sub sub, dm_loading loading, dm_composer composer, dm_new new, dm_error error,
            dm_last_typing last_typing, dm_peer_typing peer_typing,
        );
        self.mail.parked.insert(self.mail.current, other);
        self.mail.current = to;
    }

    /// Shows a mailbox.
    pub fn show_mailbox(&mut self, who: Who) {
        if self.mail.shown == who || who.is_some_and(|p| self.extra(p).is_none()) {
            return;
        }
        self.leave_dm();
        self.picker = None;
        self.mail.shown = who;
        self.swap_mailbox(who);
    }

    /// The main account's conversations, whatever mailbox is on screen.
    pub fn main_dms(&self) -> &HashMap<PublicKey, Vec<Dm>> {
        if self.mail.current.is_none() { &self.dms } else { self.mail.parked.get(&None).map_or(&self.dms, |p| &p.dms) }
    }

    /// Unread messages of one mailbox.
    pub fn mailbox_unread(&self, who: Who) -> usize {
        if who == self.mail.current {
            return self.dms.keys().map(|p| self.dm_unread(p)).sum();
        }
        self.mail.parked.get(&who).map_or(0, |p| unread(&p.dms, &p.read, p.since, &self.muted))
    }

    /// Read markers of a mailbox: (conversation → time), and since when they count.
    fn markers_of(&self, who: Who) -> Option<HashMap<String, u64>> {
        let (read, since) = if who == self.mail.current { (&self.dm_read, self.dm_since) } else { self.mail.parked.get(&who).map(|p| (&p.read, p.since))? };
        let mut out: HashMap<String, u64> = read.iter().map(|(p, t)| (format!("dm:{}", p.to_hex()), *t)).collect();
        out.insert("dm:*".into(), since);
        Some(out)
    }

    pub fn main_markers(&self) -> HashMap<String, u64> {
        self.markers_of(None).unwrap_or_default()
    }

    /// Saves the read markers of the extra accounts, beside whatever else is
    /// saved for them from when they were the main account.
    pub fn save_extra_markers(&self) {
        for (who, extra) in &self.mail.extras {
            if extra.state != State::Ready {
                continue;
            }
            if let Some(markers) = self.markers_of(Some(*who)) {
                let mut all = store::load_read(&who.to_hex());
                all.extend(markers);
                store::save_read(&who.to_hex(), &all);
            }
        }
    }

    /// Saves changed message routes of every mailbox.
    pub fn save_routes(&mut self) {
        let Some(me) = self.me() else { return };
        if std::mem::take(&mut self.routes_dirty) {
            dm_route::save(&self.mail.current.unwrap_or(me), &self.routes);
        }
        for (who, p) in self.mail.parked.iter_mut().filter(|(_, p)| p.routes_dirty) {
            p.routes_dirty = false;
            dm_route::save(&who.unwrap_or(me), &p.routes);
        }
    }

    /// Signs in the extra accounts of the account list (after the main one).
    pub fn open_mailboxes(&mut self) -> Task<Message> {
        let me = self.me().map(|p| p.to_hex());
        let wanted: Vec<store::SavedAccount> =
            self.accounts.list.iter().filter(|a| a.mail && a.can_decrypt() && a.pubkey != me).cloned().collect();
        Task::batch(wanted.into_iter().map(|a| self.open_mailbox(a)).collect::<Vec<_>>())
    }

    fn open_mailbox(&mut self, saved: store::SavedAccount) -> Task<Message> {
        let Some(who) = saved.pubkey.as_deref().and_then(|h| PublicKey::from_hex(h).ok()) else { return Task::none() };
        let fresh = Extra { state: State::Connecting, inbox: Vec::new(), read_relays: Vec::new() };
        match self.mail.extras.iter_mut().find(|(p, _)| *p == who) {
            Some((_, e)) => *e = fresh,
            None => self.mail.extras.push((who, fresh)),
        }
        self.want(who);
        Task::perform(net::open_mailbox(who, saved), move |r| Message::MailOpened(who, r))
    }

    fn close_mailbox(&mut self, who: PublicKey) -> Task<Message> {
        self.save_read();
        if self.mail.shown == Some(who) {
            self.show_mailbox(None);
        }
        self.mail.extras.retain(|(p, _)| *p != who);
        self.mail.parked.remove(&Some(who));
        Task::future(net::close_mailbox(who)).discard()
    }

    pub fn on_mail_opened(&mut self, who: PublicKey, res: Result<net::MailInfo, String>) -> Task<Message> {
        let Some((_, extra)) = self.mail.extras.iter_mut().find(|(p, _)| *p == who) else {
            // Switched off while it was connecting.
            return Task::future(net::close_mailbox(who)).discard();
        };
        let info = match res {
            Ok(info) => info,
            Err(e) => {
                console::warn("mail", format!("{}: {e}", net::short(&who)));
                extra.state = State::Failed(e);
                return Task::none();
            }
        };
        extra.state = State::Ready;
        extra.inbox = info.inbox;
        extra.read_relays = info.read_relays;
        if let Some(profile) = info.profile {
            if let Some(a) = self.accounts.list.iter_mut().find(|a| a.pubkey.as_deref() == Some(who.to_hex().as_str())) {
                a.name = profile.display_name.clone().filter(|n| !n.trim().is_empty()).or(profile.name.clone()).or(a.name.take());
                a.picture = profile.picture.clone().or(a.picture.take());
                store::save_accounts(&self.accounts);
            }
            self.want_profile_picture(&profile);
            self.profiles.insert(who, profile);
        }
        console::info("mail", format!("mailbox open: {} ({})", self.name(&who), net::short(&who)));
        // The rest happens inside this mailbox.
        let back = self.mail.current;
        self.swap_mailbox(Some(who));
        let markers = store::load_read(&who.to_hex());
        self.routes = dm_route::load(&who);
        self.dm_read = markers.iter().filter_map(|(code, t)| code.strip_prefix("dm:").and_then(|h| PublicKey::from_hex(h).ok()).map(|p| (p, *t))).collect();
        self.dm_since = markers.get("dm:*").copied().unwrap_or_else(|| Timestamp::now().as_secs());
        self.read_dirty = true;
        self.dm_loading = true;
        let watch = Task::perform(net::watch_dms(Some(who), self.dm_relays(), who), move |r| Message::For(Some(who), Box::new(Message::DmWatched(r))));
        self.swap_mailbox(back);
        watch
    }

    /// The switch in the account list.
    pub fn set_mail_account(&mut self, pubkey: String, on: bool) -> Task<Message> {
        let Some(saved) = self.accounts.list.iter_mut().find(|a| a.pubkey.as_deref() == Some(&pubkey)) else { return Task::none() };
        saved.mail = on;
        let saved = saved.clone();
        store::save_accounts(&self.accounts);
        let Ok(who) = PublicKey::from_hex(&pubkey) else { return Task::none() };
        if on { self.open_mailbox(saved) } else { self.close_mailbox(who) }
    }

    /// Lines for the console: who is signed in, and what each mailbox does.
    pub fn account_lines(&self) -> Vec<String> {
        let Some(me) = self.me() else { return vec![tr("Not logged in.", "Nicht angemeldet.").into()] };
        let how = |hex: &str| match self.accounts.get(hex) {
            Some(a) if a.bunker.is_some() => tr("signer app", "Signer-App"),
            Some(a) if a.nsec.is_some() => tr("key on this computer", "Schlüssel auf diesem Computer"),
            _ => tr("read-only", "nur lesen"),
        };
        let mail = |who: Who| {
            let (chats, waiting) = if who == self.mail.current {
                (self.dms.len(), self.dm_outbox.len())
            } else {
                self.mail.parked.get(&who).map_or((0, 0), |p| (p.dms.len(), p.outbox.len()))
            };
            format!("{chats} {} · {} {} · {waiting} {}", tr("chats", "Chats"), self.mailbox_unread(who), tr("unread", "ungelesen"), tr("waiting to be sent", "noch nicht gesendet"))
        };
        let mut out = vec![format!("★ {} ({}) · {} · {}", self.name(&me), net::short(&me), tr("main account: feed, groups, calls, messages", "Hauptkonto: Feed, Gruppen, Anrufe, Nachrichten"), how(&me.to_hex()))];
        out.push(format!("    {}", mail(None)));
        for (p, e) in &self.mail.extras {
            let state = match &e.state {
                State::Connecting => tr("connecting …", "verbindet …").to_string(),
                State::Ready => tr("connected", "verbunden").to_string(),
                State::Failed(e) => format!("{}: {e}", tr("failed", "fehlgeschlagen")),
            };
            out.push(format!("✉ {} ({}) · {} · {} · {state}", self.name(p), net::short(p), tr("messages only", "nur Nachrichten"), how(&p.to_hex())));
            out.push(format!("    {}", mail(Some(*p))));
        }
        let writes = self.mail.shown.unwrap_or(me);
        out.push(format!("→ {} {}", tr("Private messages are written as", "Private Nachrichten schreibst du als"), self.name(&writes)));
        out
    }

    fn mailbox_face(&self, who: PublicKey, size: u16) -> Element<'_, Message> {
        let saved = self.accounts.get(&who.to_hex());
        match saved.and_then(|a| a.picture.as_deref()).filter(|u| media::usable(u)).and_then(|u| self.picture(Fit::Square, u)) {
            Some(handle) => crate::rounded(handle, f32::from(size), f32::from(size) / 2.0),
            None => self.avatar(&who, size),
        }
    }

    /// Name of an account of mine: from its profile, else as saved.
    pub fn account_name(&self, who: &PublicKey) -> String {
        if !self.profiles.contains_key(who)
            && let Some(n) = self.accounts.get(&who.to_hex()).and_then(|a| a.name.clone())
        {
            return n;
        }
        self.name(who)
    }

    /// Which mailbox: one row per account above the conversations.
    pub fn view_mailboxes(&self, slim: bool) -> Option<Element<'_, Message>> {
        let me = self.me().filter(|_| !self.mail.extras.is_empty())?;
        let all = std::iter::once((None, me)).chain(self.mail.extras.iter().map(|(p, _)| (Some(*p), *p)));
        if slim {
            let mut faces = Column::new().spacing(4).align_x(Alignment::Center);
            for (who, p) in all {
                let n = self.mailbox_unread(who);
                let mut face = Row::new().push(self.mailbox_face(p, 26)).align_y(Alignment::Center);
                if n > 0 {
                    face = face.push(badge(n, true));
                }
                let b = button(face).padding(4).style(style::row(self.mail.shown == who)).on_press(Message::Mailbox(who));
                faces = faces.push(crate::ui::tip_below(b.into(), self.account_name(&p)));
            }
            return Some(container(faces).center_x(Length::Fill).into());
        }
        let mut col = Column::new().spacing(2);
        for (who, p) in all {
            let extra = who.and_then(|p| self.extra(p));
            let note = match extra.map(|e| &e.state) {
                None => tr("main account", "Hauptkonto").to_string(),
                Some(State::Ready) => tr("messages only", "nur Nachrichten").to_string(),
                Some(State::Connecting) => tr("connecting …", "verbindet …").to_string(),
                Some(State::Failed(e)) => format!("⚠ {e}"),
            };
            let failed = matches!(extra.map(|e| &e.state), Some(State::Failed(_)));
            let mut line = row![
                self.mailbox_face(p, 26),
                column![
                    clip1(text(self.account_name(&p)).size(13).font(style::MANROPE_BOLD).wrapping(text::Wrapping::None)),
                    clip1(text(note).size(11).color(if failed { style::danger() } else { style::muted() }).wrapping(text::Wrapping::None)),
                ]
                .width(Length::Fill),
            ]
            .spacing(8)
            .align_y(Alignment::Center);
            let n = self.mailbox_unread(who);
            if n > 0 {
                line = line.push(badge(n, true));
            }
            if failed {
                line = line.push(button(text(tr("Again", "Nochmal")).size(11)).padding([3, 8]).style(style::ghost).on_press(Message::MailAccount(p.to_hex(), true)));
            }
            col = col.push(button(line).width(Length::Fill).padding([5, 8]).style(style::row(self.mail.shown == who)).on_press(Message::Mailbox(who)));
        }
        Some(container(col).padding(4).style(style::soft_box).into())
    }
}

/// Answers to something a mailbox started: they belong back to it.
pub fn is_answer(m: &Message) -> bool {
    matches!(
        m,
        Message::DmWatched(_)
            | Message::DmOpened(_)
            | Message::DmDelivered(..)
            | Message::DmFilePrepared(..)
            | Message::DmTypingSent(_)
            | Message::DmFileSaved(_)
            | Message::RouteChecked(..)
            | Message::InboxSaved(_)
            | Message::AttachChosen(_)
    )
}

/// Which mailbox a message is for: a tagged one says so; news from the main
/// account's relays and its loaded lists belong to the main one; anything
/// else is about what is on screen.
pub fn target(m: Message) -> (Option<Who>, Message) {
    match m {
        Message::For(who, inner) => (Some(who), *inner),
        Message::Net(NetEvent::Mail(who, inner)) => (Some(Some(who)), Message::Net(*inner)),
        m @ (Message::Net(_) | Message::AccountLoaded(..)) => (Some(None), m),
        m => (None, m),
    }
}

/// Is the mailbox still there (the account may have been switched off)?
pub fn known(app: &App, who: Who) -> bool {
    who.is_none_or(|p| app.extra(p).is_some())
}

/// Leaving the messages for another page keeps the mailbox; a conversation
/// opened from elsewhere (a profile, the search) is the main account's.
pub fn from_elsewhere(app: &App) -> bool {
    !matches!(app.section, Section::Direct | Section::Screen)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dm(peer: PublicKey, id: u8, at: u64) -> Dm {
        Dm {
            id: EventId::from_byte_array([id; 32]),
            peer,
            from_me: false,
            text: format!("message {id}"),
            at: Timestamp::from(at),
            legacy: false,
            emoji: Vec::new(),
            reply_to: None,
            react_to: None,
            typing: false,
            state: net::DmState::Sent,
            wrap: None,
            file: None,
        }
    }

    #[test]
    fn mailboxes_stay_apart() {
        let (extra, friend) = (Keys::generate().public_key(), Keys::generate().public_key());
        let mut app = App { session: Some(net::Session { pubkey: Keys::generate().public_key(), can_sign: true }), ..App::default() };
        app.mail.extras.push((extra, Extra { state: State::Ready, inbox: vec!["wss://extra.example".into()], read_relays: Vec::new() }));
        let _ = app.update(Message::DmOpened(Ok(dm(friend, 1, 100))));
        let _ = app.update(Message::For(Some(extra), Box::new(Message::DmOpened(Ok(dm(friend, 2, 200))))));
        // On screen: the main mailbox, with its own message only.
        assert_eq!((app.mailbox(), app.dms[&friend].len()), (None, 1));
        assert_eq!((app.mailbox_unread(None), app.mailbox_unread(Some(extra)), app.dm_unread_total()), (1, 1, 2));
        assert!(app.mail_relays().0.is_empty());
        app.show_mailbox(Some(extra));
        assert_eq!(app.dms[&friend][0].text, "message 2");
        assert_eq!(app.main_dms()[&friend][0].text, "message 1");
        assert_eq!((app.mail_me(), app.mail_relays().0.len()), (Some(extra), 1));
        // An answer for the main account while the extra one is on screen.
        let _ = app.update(Message::For(None, Box::new(Message::DmOpened(Ok(dm(friend, 3, 300))))));
        assert_eq!((app.dms[&friend].len(), app.main_dms()[&friend].len()), (1, 2));
        // Something late for an account that is no longer signed in.
        let _ = app.update(Message::For(Some(friend), Box::new(Message::DmOpened(Ok(dm(friend, 4, 400))))));
        assert_eq!(app.dm_unread_total(), 3);
    }
}
