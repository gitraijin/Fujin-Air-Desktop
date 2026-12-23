//! Search everything, as on the phone: people, notes, hashtags, any Nostr
//! code (npub, nprofile, note, nevent, naddr, hex) and NIP-05 addresses. On
//! top of that what only this computer knows: my groups, the group chats
//! loaded here and my private messages. Those never leave the computer; only
//! the search words for people and public notes go to search relays (NIP-50).

use std::collections::HashSet;
use std::time::Duration;

use iced::widget::{Column, button, column, container, mouse_area, row, text, text_input};
use iced::{Alignment, Element, Length, Task};
use nostr_sdk::prelude::*;

use crate::groups::GroupRef;
use crate::icons::{self, Line};
use crate::media_ui::MediaMsg;
use crate::people::PeopleMsg;
use crate::{App, Menu, Message, Section, clip1, excerpt, feed, kinetic, mascot, net, style, tr, ui};

/// Wait this long after the last key before asking the relays.
const DEBOUNCE: Duration = Duration::from_millis(500);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SearchTab {
    #[default]
    All,
    People,
    Notes,
    Groups,
    Messages,
}

#[derive(Default)]
pub struct SearchState {
    pub query: String,
    pub tab: SearchTab,
    seq: u64,
    pub busy: bool,
    /// Notes found for `found_for`, newest first.
    pub notes: Vec<EventId>,
    found_for: String,
    opening: bool,
}

#[derive(Debug, Clone)]
pub enum SearchMsg {
    Show,
    /// Opens the page with these words.
    For(String),
    Query(String),
    Go(u64),
    Submit,
    Tab(SearchTab),
    Found(String, Vec<Event>),
    Open(Target),
    /// A group chat at one of its messages.
    OpenChat(GroupRef, EventId),
    /// The note or article asked for by its code (None = nowhere to be found).
    Fetched(Option<Box<Event>>),
}

/// What a pasted code points at.
#[derive(Debug, Clone, PartialEq)]
pub enum Target {
    Person(PublicKey),
    /// Id, relay hints.
    Note(EventId, Vec<String>),
    Article(Box<Nip19Coordinate>),
    Tag(String),
    Group(GroupRef),
}

/// Reads a code, a hashtag or a group link; None = words to search for.
pub fn target(input: &str) -> Option<Target> {
    let q = input.trim();
    if let Some(tag) = q.strip_prefix('#') {
        return (!tag.is_empty() && !tag.contains(char::is_whitespace)).then(|| Target::Tag(tag.to_lowercase()));
    }
    // A web address that ends in a code (njump.me/nevent1…) counts too.
    let bare = q.strip_prefix("nostr:").unwrap_or(q);
    let bare = if bare.starts_with("http") { bare.split(['?', '#']).next().unwrap_or("").trim_end_matches('/').rsplit('/').next().unwrap_or("") } else { bare };
    if bare.starts_with("npub1") || bare.len() == 64 && bare.chars().all(|c| c.is_ascii_hexdigit()) {
        return PublicKey::parse(&bare.to_lowercase()).ok().map(Target::Person);
    }
    if bare.starts_with("nprofile1") {
        return Nip19Profile::from_bech32(bare).ok().map(|p| Target::Person(p.public_key));
    }
    if bare.starts_with("note1") {
        return EventId::from_bech32(bare).ok().map(|id| Target::Note(id, Vec::new()));
    }
    if bare.starts_with("nevent1") {
        return Nip19Event::from_bech32(bare).ok().map(|e| Target::Note(e.event_id, e.relays.iter().map(|r| r.to_string()).collect()));
    }
    if bare.starts_with("naddr1")
        && let Ok(c) = Nip19Coordinate::from_bech32(bare)
        && c.kind == Kind::LongFormTextNote
    {
        return Some(Target::Article(Box::new(c)));
    }
    if q.contains(char::is_whitespace) {
        return None;
    }
    // Group codes: host'id, naddr of a group, invite links.
    if q.contains('\'') || bare.starts_with("naddr1") || q.contains("%27") { ui::parse_invite(q).map(|(g, _)| Target::Group(g)) } else { None }
}

/// Every word of the search is in the text.
fn has_words(text: &str, words: &[String]) -> bool {
    let t = text.to_lowercase();
    !words.is_empty() && words.iter().all(|w| t.contains(w))
}

fn words(q: &str) -> Vec<String> {
    q.to_lowercase().split_whitespace().map(str::to_string).collect()
}

impl App {
    /// The results from their beginning, with the search field in view.
    fn search_top(&mut self) -> Task<Message> {
        self.page_offsets.remove(&Section::Search);
        iced::widget::operation::snap_to(crate::PAGE_SCROLL, iced::widget::scrollable::RelativeOffset::START)
    }

    pub fn update_search(&mut self, msg: SearchMsg) -> Task<Message> {
        match msg {
            SearchMsg::Show => {
                self.leave_dm();
                let close = if self.section == Section::Search { Task::none() } else { self.update(Message::CloseThread) };
                self.section = Section::Search;
                // Opened to type something: the field has to be in view.
                return Task::batch([close, self.search_top(), iced::widget::operation::focus("search_all")]);
            }
            SearchMsg::For(q) => {
                let show = self.update_search(SearchMsg::Show);
                self.search.tab = SearchTab::All;
                let ask = self.update_search(SearchMsg::Query(q));
                return Task::batch([show, ask]);
            }
            SearchMsg::Query(q) => {
                self.search.query = q.clone();
                self.search.seq += 1;
                let seq = self.search.seq;
                let known = target(&q);
                // People come from their own search (it knows NIP-05 and ranking).
                let people = if matches!(known, None | Some(Target::Person(_))) { q.clone() } else { String::new() };
                let people = Task::batch([self.update_people(PeopleMsg::Query(people)), self.search_top()]);
                if q.trim().chars().count() < 2 || matches!(known, Some(Target::Person(_) | Target::Note(..) | Target::Article(_) | Target::Group(_))) {
                    self.search.busy = false;
                    self.search.notes.clear();
                    self.search.found_for.clear();
                    return people;
                }
                self.search.busy = true;
                return Task::batch([people, Task::perform(tokio::time::sleep(DEBOUNCE), move |_| Message::Search(SearchMsg::Go(seq)))]);
            }
            SearchMsg::Go(seq) => {
                if seq != self.search.seq {
                    return Task::none();
                }
                let q = self.search.query.trim().to_string();
                let tag = match target(&q) {
                    Some(Target::Tag(t)) => Some(t),
                    _ => None,
                };
                let relays = self.feed_relays();
                return Task::perform(net::search_notes(q.clone(), tag, relays), move |r| Message::Search(SearchMsg::Found(q.clone(), r)));
            }
            SearchMsg::Submit => match target(&self.search.query) {
                Some(Target::Tag(_)) | None => {
                    self.search.seq += 1;
                    let seq = self.search.seq;
                    if self.search.query.trim().chars().count() >= 2 {
                        self.search.busy = true;
                        return self.update_search(SearchMsg::Go(seq));
                    }
                }
                Some(t) => return self.update_search(SearchMsg::Open(t)),
            },
            SearchMsg::Tab(t) => {
                self.search.tab = t;
                return self.search_top();
            }
            SearchMsg::Found(q, events) => {
                if q != self.search.query.trim() {
                    return Task::none();
                }
                self.search.busy = false;
                self.search.found_for = q.clone();
                self.search.notes.clear();
                // What this computer has already counts as well.
                let mut found: Vec<Event> = events;
                match target(&q) {
                    Some(Target::Tag(tag)) => found.extend(self.notes.values().filter(|n| is_note(n) && n.tags.hashtags().any(|t| t.eq_ignore_ascii_case(&tag))).cloned()),
                    _ => {
                        let w = words(&q);
                        found.extend(self.notes.values().filter(|n| is_note(n) && has_words(&n.content, &w)).cloned());
                    }
                }
                found.sort_by_key(|e| (std::cmp::Reverse(e.created_at), e.id));
                let mut seen = HashSet::new();
                for e in found {
                    if !seen.insert(e.id) || self.muted.contains(&e.pubkey) || feed::looks_like_junk(&e.content) {
                        continue;
                    }
                    self.want_note(&e);
                    self.search.notes.push(e.id);
                    self.notes.entry(e.id).or_insert(e);
                    if self.search.notes.len() >= 120 {
                        break;
                    }
                }
            }
            SearchMsg::Open(target) => match target {
                Target::Person(pk) => return self.update(Message::Media(MediaMsg::ShowProfile(pk))),
                Target::Tag(t) => return self.update_search(SearchMsg::For(format!("#{t}"))),
                Target::Group(g) => {
                    self.leave_dm();
                    return self.update(Message::OpenGroup(g));
                }
                Target::Note(id, hints) => {
                    if let Some(e) = self.notes.get(&id).cloned() {
                        return self.update_search(SearchMsg::Fetched(Some(Box::new(e))));
                    }
                    self.search.opening = true;
                    return self.fetch_target(Filter::new().id(id), hints);
                }
                Target::Article(c) => {
                    self.search.opening = true;
                    let filter = Filter::new().kind(c.kind).author(c.public_key).identifier(c.identifier.clone()).limit(1);
                    return self.fetch_target(filter, c.relays.iter().map(|r| r.to_string()).collect());
                }
            },
            SearchMsg::OpenChat(g, id) => {
                let open = self.update(Message::OpenGroup(g));
                return Task::batch([open, Task::done(Message::Ui(ui::UiMsg::JumpTo(id)))]);
            }
            SearchMsg::Fetched(event) => {
                self.search.opening = false;
                let Some(event) = event else {
                    self.toast = Some((tr("Not found on your relays.", "Auf deinen Relays nicht gefunden.").into(), std::time::Instant::now()));
                    return Task::none();
                };
                self.want_note(&event);
                let id = event.id;
                let plain = event.kind == Kind::TextNote;
                self.notes.entry(id).or_insert(*event);
                return self.update(if plain { Message::OpenThread(id) } else { Message::Media(MediaMsg::Read(id)) });
            }
        }
        Task::none()
    }

    fn fetch_target(&self, filter: Filter, hints: Vec<String>) -> Task<Message> {
        let mut relays = self.feed_relays();
        for h in hints.into_iter().filter_map(|h| crate::groups::normalize_relay(&h)).take(4) {
            if !relays.contains(&h) {
                relays.push(h);
            }
        }
        Task::perform(net::fetch_general(vec![filter], relays), |mut found| {
            found.sort_by_key(|e| std::cmp::Reverse(e.created_at));
            Message::Search(SearchMsg::Fetched(found.into_iter().next().map(Box::new)))
        })
    }

    /// Names and pictures a note card needs.
    fn want_note(&mut self, e: &Event) {
        self.want(e.pubkey);
        self.want_mentioned(&e.content);
        self.want_pictures(&e.content);
        if let Some(url) = feed::article_image(e) {
            self.want_image(crate::Fit::Inline, &url);
        }
        for video in feed::event_videos(e) {
            if let Some(url) = feed::video_preview(e, &video) {
                self.want_image(crate::Fit::Inline, &url);
            }
        }
    }

    /// Groups whose name, description or id fits: mine first, then the biggest.
    fn found_groups(&self, words: &[String]) -> Vec<GroupRef> {
        let mut list: Vec<(bool, usize, &GroupRef)> = self
            .metas
            .iter()
            .filter(|(g, m)| m.name != "[deleted]" && (!m.hidden || self.saved.contains(g)))
            .filter(|(g, m)| has_words(&format!("{} {} {}", m.name, m.about.as_deref().unwrap_or(""), g.id), words))
            .map(|(g, _)| (!self.saved.contains(g), usize::MAX - self.members.get(g).map_or(0, |(_, l)| l.len()), g))
            .collect();
        list.sort();
        list.into_iter().map(|(_, _, g)| g.clone()).take(60).collect()
    }

    /// Private messages and chat lines on this computer, newest first.
    fn found_messages(&self, words: &[String]) -> Vec<Hit> {
        let mut out: Vec<Hit> = Vec::new();
        for (peer, list) in self.main_dms() {
            if !self.muted.contains(peer) {
                out.extend(list.iter().filter(|m| has_words(&m.text, words)).map(|m| Hit { at: m.at, text: m.text.clone(), place: Place::Direct(*peer, m.from_me) }));
            }
        }
        for (g, list) in &self.chats {
            out.extend(
                list.iter()
                    .filter(|e| !self.muted.contains(&e.pubkey) && has_words(&e.content, words))
                    .map(|e| Hit { at: e.created_at, text: e.content.clone(), place: Place::Group(g.clone(), e.pubkey, e.id) }),
            );
        }
        out.sort_by_key(|h| std::cmp::Reverse(h.at));
        out.truncate(100);
        out
    }

    pub fn view_search(&self) -> Element<'_, Message> {
        let q = self.search.query.trim();
        let head = ui::page_header(Line::Search, tr("Search", "Suche"), row![].into());
        let mut col = Column::new().spacing(14).padding([20, 24]).max_width(860);
        col = col.push(
            text_input(tr("Search people, notes, #hashtags, groups, messages, or paste any Nostr code", "Leute, Notizen, #Hashtags, Gruppen, Nachrichten suchen oder einen Nostr-Code einfügen"), &self.search.query)
                .id("search_all")
                .on_input(|s| Message::Search(SearchMsg::Query(s)))
                .on_submit(Message::Search(SearchMsg::Submit))
                .padding(14)
                .size(16)
                .style(style::input),
        );
        let code = target(q);
        let direct = matches!(code, Some(Target::Note(..) | Target::Article(_) | Target::Group(_) | Target::Person(_)));
        if let Some(t) = code.clone().filter(|_| direct) {
            let (icon, label) = match &t {
                Target::Person(pk) => (Line::Account, format!("{}: {}", tr("Open the profile", "Profil öffnen"), self.name(pk))),
                Target::Note(..) => (Line::Chat, tr("Open the note", "Notiz öffnen").to_string()),
                Target::Article(_) => (Line::Read, tr("Open the article", "Artikel öffnen").to_string()),
                Target::Group(g) => (Line::People, format!("{}: {}", tr("Open the group", "Gruppe öffnen"), self.metas.get(g).map(|m| m.name.clone()).unwrap_or_else(|| g.id.clone()))),
                Target::Tag(_) => (Line::Tag, String::new()),
            };
            col = col.push(
                button(row![icons::line(icon, 20.0), clip1(text(label).size(15).font(style::MANROPE_BOLD).wrapping(text::Wrapping::None)), text("Enter").size(11)].spacing(12).align_y(Alignment::Center))
                    .width(Length::Fill)
                    .padding([12, 16])
                    .style(style::tile(true))
                    .on_press_maybe((!self.search.opening).then_some(Message::Search(SearchMsg::Open(t)))),
            );
            if self.search.opening {
                col = col.push(mascot::loading(tr("Fetching it from the relays…", "Wird von den Relays geholt …")));
            }
        }

        if q.chars().count() < 2 {
            col = col.push(self.search_help());
        } else if !direct {
            col = self.search_results(col, q, matches!(code, Some(Target::Tag(_))));
        }
        let body = kinetic::lifted(crate::page_scroll(Section::Search, container(col).center_x(Length::Fill)));
        container(column![head, self.with_reading_button(body)]).width(Length::Fill).height(Length::Fill).style(style::main_bg).into()
    }

    fn search_help(&self) -> Element<'_, Message> {
        let line = |icon: Line, what: &'static str| row![icons::line_in(icon, 18.0, style::lilac()), text(what).size(14).color(style::soft())].spacing(12).align_y(Alignment::Center);
        container(
            column![
                line(Line::Account, tr("People by name, npub or address (name@domain)", "Leute nach Name, npub oder Adresse (name@domain)")),
                line(Line::Notes, tr("Words in public notes and articles", "Wörter in öffentlichen Notizen und Artikeln")),
                line(Line::Tag, tr("#hashtag for everything on a topic", "#Hashtag für alles zu einem Thema")),
                line(Line::People, tr("Groups by name or invite link", "Gruppen nach Name oder Einladungslink")),
                line(Line::Mail, tr("Your messages: searched only on this computer", "Deine Nachrichten: nur auf diesem Computer durchsucht")),
                line(Line::Link, tr("Any code: note, nevent, naddr, nprofile, web links to them", "Jeder Code: note, nevent, naddr, nprofile, Weblinks darauf")),
            ]
            .spacing(14),
        )
        .padding(20)
        .width(Length::Fill)
        .style(style::card)
        .into()
    }

    fn search_results<'a>(&'a self, mut col: Column<'a, Message>, q: &str, tag: bool) -> Column<'a, Message> {
        let w = words(q);
        let people: Vec<PublicKey> = if tag { Vec::new() } else { self.found_people() };
        let current = self.search.found_for == q;
        let notes: Vec<&Event> = if current { self.search.notes.iter().filter_map(|id| self.notes.get(id)).collect() } else { Vec::new() };
        let groups = if tag { Vec::new() } else { self.found_groups(&w) };
        let messages = self.found_messages(&w);
        let busy_people = !tag && self.people.searching;
        let tab = self.search.tab;

        let pick = |label: &'static str, t: SearchTab, n: Option<usize>| -> Element<'a, Message> {
            let label = match n {
                Some(n) if n > 0 => format!("{label} · {n}"),
                _ => label.to_string(),
            };
            button(container(text(label).size(13).font(style::MANROPE_BOLD).wrapping(text::Wrapping::None)).center_x(Length::Fill))
                .width(Length::Fill)
                .padding([8, 4])
                .style(style::tab(tab == t))
                .on_press(Message::Search(SearchMsg::Tab(t)))
                .into()
        };
        col = col.push(
            container(
                row![
                    pick(tr("All", "Alle"), SearchTab::All, None),
                    pick(tr("People", "Leute"), SearchTab::People, Some(people.len())),
                    pick(tr("Notes", "Notizen"), SearchTab::Notes, Some(notes.len())),
                    pick(tr("Groups", "Gruppen"), SearchTab::Groups, Some(groups.len())),
                    pick(tr("Messages", "Nachrichten"), SearchTab::Messages, Some(messages.len())),
                ]
                .spacing(4),
            )
            .padding(4)
            .style(style::segment),
        );

        let part = |t: SearchTab| tab == SearchTab::All || tab == t;
        let most = |few: usize, many: usize| if tab == SearchTab::All { few } else { many };
        let title = |icon: Line, label: &'static str, t: SearchTab, total: usize, few: usize| -> Element<'a, Message> {
            let mut r = row![icons::line_in(icon, 18.0, style::lilac()), text(label).size(15).font(style::MANROPE_BOLD).width(Length::Fill)].spacing(10).align_y(Alignment::Center);
            if tab == SearchTab::All && total > few {
                r = r.push(button(text(format!("{} ({total})", tr("Show all", "Alle zeigen"))).size(12)).padding([4, 10]).style(style::ghost).on_press(Message::Search(SearchMsg::Tab(t))));
            }
            container(r).padding([6, 0]).into()
        };
        let mut any = false;
        if part(SearchTab::People) && !people.is_empty() {
            any = true;
            col = col.push(title(Line::Account, tr("People", "Leute"), SearchTab::People, people.len(), 5));
            let mut list = Column::new().spacing(2);
            for pk in people.iter().take(most(5, 60)) {
                list = list.push(self.person_line(*pk));
            }
            col = col.push(list);
        }
        if part(SearchTab::Groups) && !groups.is_empty() {
            any = true;
            col = col.push(title(Line::People, tr("Groups", "Gruppen"), SearchTab::Groups, groups.len(), 4));
            let mut list = Column::new().spacing(2);
            for g in groups.iter().take(most(4, 60)) {
                let meta = self.metas.get(g);
                let name = meta.map(|m| m.name.clone()).unwrap_or_else(|| g.id.clone());
                let face: Element<'a, Message> = match meta.and_then(|m| m.picture.as_deref()).and_then(|u| self.picture(crate::Fit::Square, u)) {
                    Some(h) => crate::rounded(h, 34.0, 10.0),
                    None => crate::letter_avatar(g.id.as_bytes(), &name, 34),
                };
                let sub = format!("{} · {} {}", g.relay.trim_start_matches("wss://"), self.members.get(g).map_or(0, |(_, l)| l.len()), tr("members", "Mitglieder"));
                let line = row![face, column![clip1(text(name).size(14).wrapping(text::Wrapping::None)), clip1(text(sub).size(11).color(style::muted()).wrapping(text::Wrapping::None))].width(Length::Fill)]
                    .spacing(12)
                    .align_y(Alignment::Center);
                list = list.push(
                    mouse_area(button(line).width(Length::Fill).padding([7, 10]).style(style::row(false)).on_press(Message::Search(SearchMsg::Open(Target::Group(g.clone())))))
                        .on_right_press(Message::Context(Menu::Group(g.clone()))),
                );
            }
            col = col.push(list);
        }
        if part(SearchTab::Messages) && !messages.is_empty() {
            any = true;
            col = col.push(title(Line::Mail, tr("Messages", "Nachrichten"), SearchTab::Messages, messages.len(), 4));
            let mut list = Column::new().spacing(2);
            for h in messages.into_iter().take(most(4, 100)) {
                list = list.push(self.message_line(h));
            }
            col = col.push(list);
        }
        if part(SearchTab::Notes) && !notes.is_empty() {
            any = true;
            col = col.push(title(Line::Notes, tr("Notes", "Notizen"), SearchTab::Notes, notes.len(), usize::MAX));
            let mut list = Column::new().spacing(8);
            for n in notes.into_iter().take(120) {
                list = list.push(self.note_card(n, None));
            }
            col = col.push(list);
        }
        let waiting = part(SearchTab::Notes) && self.search.busy || part(SearchTab::People) && busy_people;
        if waiting {
            col = col.push(mascot::loading(tr("Searching…", "Suche läuft …")));
        } else if !any {
            col = col.push(container(text(tr("Nothing found.", "Nichts gefunden.")).size(14).color(style::muted())).center_x(Length::Fill).padding(30));
        }
        col
    }

    fn message_line<'a>(&'a self, h: Hit) -> Element<'a, Message> {
        let (who, face, title, open) = match h.place {
            Place::Direct(peer, mine) => {
                let from = if mine { tr("You", "Du").to_string() } else { self.name(&peer) };
                (from, self.avatar(&peer, 30), self.name(&peer), Message::OpenDm(peer))
            }
            Place::Group(g, author, id) => {
                let name = self.metas.get(&g).map(|m| m.name.clone()).unwrap_or_else(|| g.id.clone());
                (self.name(&author), self.avatar(&author, 30), format!("# {name}"), Message::Search(SearchMsg::OpenChat(g, id)))
            }
        };
        let line = row![
            face,
            column![
                row![clip1(text(title).size(13).font(style::MANROPE_BOLD).wrapping(text::Wrapping::None)), text(crate::time_label(h.at)).size(11).color(style::muted())].spacing(8),
                clip1(text(format!("{who}: {}", excerpt(&self.plain_text(&h.text), 140))).size(13).color(style::muted()).wrapping(text::Wrapping::None)),
            ]
            .width(Length::Fill),
        ]
        .spacing(12)
        .align_y(Alignment::Center);
        button(line).width(Length::Fill).padding([7, 10]).style(style::row(false)).on_press(open).into()
    }
}

/// A message found on this computer.
struct Hit {
    at: Timestamp,
    text: String,
    place: Place,
}

enum Place {
    /// With whom, and whether I wrote it.
    Direct(PublicKey, bool),
    Group(GroupRef, PublicKey, EventId),
}

fn is_note(e: &Event) -> bool {
    matches!(e.kind, Kind::TextNote | Kind::LongFormTextNote)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes() {
        let pk = Keys::generate().public_key();
        let npub = pk.to_bech32().unwrap();
        assert_eq!(target(&npub), Some(Target::Person(pk)));
        assert_eq!(target(&format!(" nostr:{npub} ")), Some(Target::Person(pk)));
        assert_eq!(target(&format!("https://njump.me/{npub}")), Some(Target::Person(pk)));
        assert_eq!(target(&pk.to_hex()), Some(Target::Person(pk)));
        let id = EventId::from_byte_array([7; 32]);
        assert_eq!(target(&id.to_bech32().unwrap()), Some(Target::Note(id, vec![])));
        assert_eq!(target("#Bitcoin"), Some(Target::Tag("bitcoin".into())));
        assert_eq!(target("# two words"), None);
        assert_eq!(target("hello world"), None);
        assert_eq!(target("it's fine"), None);
        assert_eq!(target("name@domain.com"), None);
        assert!(matches!(target("groups.example.com'abc"), Some(Target::Group(g)) if g.id == "abc"));
    }

    #[test]
    fn all_words_count() {
        assert!(has_words("Red Night light", &words("light RED")));
        assert!(!has_words("Red night", &words("red blue")));
        assert!(!has_words("anything", &words("  ")));
    }
}
