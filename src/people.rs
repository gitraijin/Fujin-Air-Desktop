//! Finding people on Nostr: by name (NIP-50 search relays), by npub /
//! nprofile / hex key, or by NIP-05 address (name@domain). Shown as cards on
//! the home page ("People" tab) and as a short list under the friends search.

use std::collections::HashSet;
use std::time::Duration;

use iced::widget::{button, column, container, mouse_area, row, text, text_input, Column, Row};
use iced::{Alignment, Element, Length, Task};
use nostr_sdk::prelude::*;

use crate::icons;
use crate::media_ui::MediaMsg;
use crate::{clip1, excerpt, net, short_npub, style, tr, App, Menu, Message};

/// Wait this long after the last key before asking the relays.
const DEBOUNCE: Duration = Duration::from_millis(450);
/// NIP-05 addresses checked per search (each is one HTTPS request).
const NIP05_CHECKS: usize = 12;

#[derive(Default)]
pub struct PeopleState {
    pub query: String,
    seq: u64,
    pub searching: bool,
    /// Results for `found_for`, best first.
    pub hits: Vec<PublicKey>,
    /// Each result with how well its name fits (0 exact … 3 none) and where
    /// the relays had it, for sorting again when a NIP-05 check comes back.
    found: Vec<(PublicKey, u8, usize)>,
    pub found_for: String,
    pub error: Option<String>,
    /// NIP-05 addresses that really point at the key.
    pub nip05_ok: HashSet<PublicKey>,
}

#[derive(Debug, Clone)]
pub enum PeopleMsg {
    Query(String),
    Go(u64),
    Found(String, Result<Vec<net::PersonHit>, String>),
    Nip05Checked((PublicKey, bool)),
}

impl App {
    pub fn update_people(&mut self, msg: PeopleMsg) -> Task<Message> {
        match msg {
            PeopleMsg::Query(q) => {
                self.people.query = q;
                self.people.seq += 1;
                if self.people.query.trim().chars().count() < 2 {
                    self.people.searching = false;
                    self.people.hits.clear();
                    self.people.found_for.clear();
                    self.people.error = None;
                    return Task::none();
                }
                let seq = self.people.seq;
                return Task::perform(tokio::time::sleep(DEBOUNCE), move |_| Message::People(PeopleMsg::Go(seq)));
            }
            PeopleMsg::Go(seq) => {
                if seq != self.people.seq {
                    return Task::none();
                }
                self.people.searching = true;
                let q = self.people.query.trim().to_string();
                return Task::perform(net::search_people(q.clone()), move |r| Message::People(PeopleMsg::Found(q.clone(), r)));
            }
            PeopleMsg::Found(q, result) => {
                if q != self.people.query.trim() {
                    return Task::none();
                }
                self.people.searching = false;
                self.people.found_for = q.clone();
                match result {
                    Err(e) => {
                        self.people.error = Some(e);
                        self.people.hits.clear();
                    }
                    Ok(found) => {
                        self.people.error = None;
                        let needle = q.to_lowercase();
                        let mut checks = Vec::new();
                        self.people.found.clear();
                        for (i, hit) in found.into_iter().enumerate() {
                            if self.muted.contains(&hit.pubkey) {
                                continue;
                            }
                            if hit.nip05_ok {
                                self.people.nip05_ok.insert(hit.pubkey);
                            }
                            let m = &hit.metadata;
                            let names: Vec<String> =
                                [m.display_name.as_deref(), m.name.as_deref()].into_iter().flatten().map(|n| n.trim().to_lowercase()).collect();
                            let fit = if names.iter().any(|n| *n == needle) {
                                0
                            } else if names.iter().any(|n| n.starts_with(&needle)) {
                                1
                            } else if names.iter().any(|n| n.contains(&needle)) {
                                2
                            } else {
                                3
                            };
                            self.people.found.push((hit.pubkey, fit, i));
                            if let Some(addr) = m.nip05.clone().filter(|a| !a.trim().is_empty())
                                && !hit.nip05_ok
                                && checks.len() < NIP05_CHECKS
                                && !self.people.nip05_ok.contains(&hit.pubkey)
                            {
                                checks.push(Task::perform(net::nip05_check(hit.pubkey, addr), |r| Message::People(PeopleMsg::Nip05Checked(r))));
                            }
                            // Search results are newer than nothing; a profile
                            // already loaded stays (it may be newer).
                            if !self.profiles.contains_key(&hit.pubkey) {
                                self.want_profile_picture(&hit.metadata);
                                self.profiles.insert(hit.pubkey, hit.metadata);
                            }
                        }
                        self.rank_people();
                        return Task::batch(checks);
                    }
                }
            }
            PeopleMsg::Nip05Checked((pk, ok)) => {
                if ok {
                    self.people.nip05_ok.insert(pk);
                    self.rank_people();
                }
            }
        }
        Task::none()
    }

    /// Best first: people I follow; then names that fit at all; then real
    /// looking profiles (checked NIP-05, picture, description: spam accounts
    /// rarely have them); then how well the name fits.
    fn rank_people(&mut self) {
        let mut list: Vec<(bool, bool, std::cmp::Reverse<u8>, u8, usize, PublicKey)> = self
            .people
            .found
            .iter()
            .map(|&(pk, fit, i)| {
                let m = self.profiles.get(&pk);
                let has = |v: Option<&String>| v.is_some_and(|s| !s.trim().is_empty());
                let quality = 4 * u8::from(self.people.nip05_ok.contains(&pk))
                    + 3 * u8::from(has(m.and_then(|m| m.picture.as_ref())))
                    + u8::from(has(m.and_then(|m| m.nip05.as_ref())))
                    + u8::from(has(m.and_then(|m| m.about.as_ref())))
                    + u8::from(has(m.and_then(|m| m.banner.as_ref())) || has(m.and_then(|m| m.lud16.as_ref())) || has(m.and_then(|m| m.website.as_ref())));
                (!self.follows(&pk), fit == 3, std::cmp::Reverse(quality), fit, i, pk)
            })
            .collect();
        list.sort();
        self.people.hits = list.into_iter().map(|t| t.5).take(60).collect();
    }

    /// Home page, "People" tab: the search field and result cards.
    pub fn view_people_page(&self) -> Element<'_, Message> {
        let mut col = Column::new().spacing(14);
        col = col.push(
            text_input(tr("Search people: name, npub or name@domain", "Leute suchen: Name, npub oder name@domain"), &self.people.query)
                .id("people_search")
                .on_input(|s| Message::People(PeopleMsg::Query(s)))
                .padding(12)
                .style(style::input),
        );
        col = col.push(self.people_status(true));
        let cards: Vec<Element<'_, Message>> = self.shown_hits().map(|pk| self.person_card(pk)).collect();
        if !cards.is_empty() {
            col = col.push(Row::with_children(cards).spacing(14).wrap().vertical_spacing(14));
        }
        col.into()
    }

    /// Under the friends search in the sidebar: people on Nostr with that name.
    pub fn view_people_side(&self, skip: &HashSet<PublicKey>) -> Element<'_, Message> {
        let mut col = Column::new().spacing(2);
        col = col.push(container(text(tr("On Nostr", "Auf Nostr")).size(12).font(style::MANROPE_BOLD).color(style::muted())).padding([8, 8]));
        col = col.push(self.people_status(false));
        for pk in self.shown_hits().filter(|p| !skip.contains(p)).take(30) {
            col = col.push(self.person_line(pk));
        }
        col.into()
    }

    /// Results for what is typed now (the search page).
    pub fn found_people(&self) -> Vec<PublicKey> {
        self.shown_hits().collect()
    }

    /// One person as a line: picture, name, checked address.
    pub fn person_line(&self, pk: PublicKey) -> Element<'_, Message> {
        let mut label = column![clip1(text(self.name(&pk)).size(14).wrapping(text::Wrapping::None))];
        if let Some(n) = self.nip05_label(&pk) {
            label = label.push(clip1(text(n).size(11).color(style::lilac()).wrapping(text::Wrapping::None)));
        }
        let line = row![self.avatar(&pk, 30), label.width(Length::Fill)].spacing(10).align_y(Alignment::Center);
        mouse_area(button(line).width(Length::Fill).padding([4, 8]).style(style::row(false)).on_press(Message::Media(MediaMsg::ShowProfile(pk))))
            .on_right_press(Message::Context(Menu::User(pk)))
            .into()
    }

    fn shown_hits(&self) -> impl Iterator<Item = PublicKey> + '_ {
        let current = self.people.found_for == self.people.query.trim();
        self.people.hits.iter().copied().filter(move |_| current)
    }

    /// "Searching…", "nobody found", an error or a hint.
    fn people_status(&self, page: bool) -> Element<'_, Message> {
        let q = self.people.query.trim();
        let msg = if q.chars().count() < 2 {
            if !page {
                return Column::new().into();
            }
            tr(
                "Type a name (at least 2 letters), paste an npub, or a NIP-05 address like name@domain.",
                "Gib einen Namen ein (mindestens 2 Buchstaben), füge eine npub ein oder eine NIP-05-Adresse wie name@domain.",
            )
            .to_string()
        } else if self.people.searching || self.people.found_for != q {
            return crate::mascot::loading_small(tr("Searching…", "Suche läuft …"));
        } else if let Some(e) = &self.people.error {
            format!("{} {e}", tr("Search failed:", "Suche fehlgeschlagen:"))
        } else if self.people.hits.is_empty() {
            tr("Nobody found.", "Niemand gefunden.").to_string()
        } else if page {
            tr("Same names can belong to different people: check the ✓ address and the npub.", "Gleiche Namen können verschiedenen Leuten gehören: achte auf die ✓-Adresse und die npub.")
                .to_string()
        } else {
            return Column::new().into();
        };
        container(text(msg).size(13).color(style::muted())).padding([2, 8]).into()
    }

    /// The NIP-05 address, with ✓ when it was checked.
    fn nip05_label(&self, pk: &PublicKey) -> Option<String> {
        let addr = self.profiles.get(pk).and_then(|m| m.nip05.clone()).filter(|n| !n.trim().is_empty())?;
        let addr = addr.trim().trim_start_matches("_@").to_string();
        Some(if self.people.nip05_ok.contains(pk) { format!("✓ {addr}") } else { addr })
    }

    fn person_card(&self, pk: PublicKey) -> Element<'_, Message> {
        let meta = self.profiles.get(&pk);
        let mut names = column![clip1(text(self.name(&pk)).size(16).font(style::MANROPE_BOLD).wrapping(text::Wrapping::None))].spacing(2);
        if let Some(n) = self.nip05_label(&pk) {
            names = names.push(clip1(text(n).size(12).color(style::lilac()).wrapping(text::Wrapping::None)));
        }
        names = names.push(text(short_npub(&pk)).size(11).color(style::muted()));
        let top = row![self.avatar(&pk, 48), names.width(Length::Fill)].spacing(12).align_y(Alignment::Center);
        let about = meta.and_then(|m| m.about.clone()).filter(|a| !a.trim().is_empty()).map(|a| excerpt(&a, 110)).unwrap_or_else(|| tr("No description", "Keine Beschreibung").to_string());
        let following = self.follows(&pk);
        let mine = self.me() == Some(pk);
        let mut buttons = row![].spacing(8);
        if !mine {
            buttons = buttons
                .push(
                    button(text(if following { tr("Following ✓", "Folge ich ✓") } else { tr("Follow", "Folgen") }).size(12).font(style::MANROPE_BOLD))
                        .padding([6, 12])
                        .style(if following { style::ghost_box } else { style::pill })
                        .on_press_maybe((self.contacts.is_some() && self.can_sign()).then_some(Message::ToggleFollow(pk))),
                )
                .push(button(icons::labelled(tr("✉ Message", "✉ Nachricht"), 12.0)).padding([6, 12]).style(style::ghost_box).on_press_maybe(self.can_sign().then_some(Message::OpenDm(pk))));
        }
        let body = column![top, container(text(about).size(13).color(style::soft())).height(36).clip(true), buttons].spacing(10);
        let card = button(body).width(330).padding(16).style(style::tile(false)).on_press(Message::Media(MediaMsg::ShowProfile(pk)));
        mouse_area(card).on_right_press(Message::Context(Menu::User(pk))).into()
    }
}
