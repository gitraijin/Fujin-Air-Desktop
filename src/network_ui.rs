//! Settings > Network: my relays (NIP-65, kind 10002) with read/write and
//! their state, the start relays, and Tor.

use std::collections::HashMap;
use std::time::Duration;

use iced::widget::{button, column, container, row, text, text_input, Column};
use iced::{Alignment, Element, Length, Task};

use crate::icons::{self, Line};
use crate::store::{self, TorMode};
use crate::{groups, net, settings_heading, settings_hint, style, tr, App, Message, SettingsTab};

#[derive(Default)]
pub struct NetState {
    /// My relay list being edited: (url, read, write); None = not touched.
    pub draft: Option<Vec<(String, bool, bool)>>,
    pub add: String,
    pub start_add: String,
    pub error: Option<String>,
    pub saving: bool,
    pub saved: bool,
    /// url → (state, ping ms) of the general relays.
    pub states: HashMap<String, (String, Option<u128>)>,
    /// Did the Tor address answer? None = not checked yet.
    pub tor_ok: Option<bool>,
}

#[derive(Debug, Clone)]
pub enum NetMsg {
    Add(String),
    AddRelay,
    Remove(String),
    Toggle(String, bool),
    Save,
    Saved(Result<nostr_sdk::prelude::Event, String>),
    StartAdd(String),
    StartAddRelay,
    StartRemove(String),
    StartReset,
    Tor(TorMode),
    TorProxy(String),
    TorCheck,
    TorChecked(bool),
    Restart,
    Refresh,
    States(Vec<(String, String, Option<u128>)>),
}

impl App {
    /// My relays: the draft, or what kind 10002 said.
    fn my_relays(&self) -> Vec<(String, bool, bool)> {
        if let Some(d) = &self.network.draft {
            return d.clone();
        }
        let mut list: Vec<(String, bool, bool)> = Vec::new();
        for r in self.read_relays.iter().chain(self.write_relays.iter()) {
            if !list.iter().any(|(u, _, _)| u == r) {
                list.push((r.clone(), self.read_relays.contains(r), self.write_relays.contains(r)));
            }
        }
        list
    }

    pub fn network_open(&self) -> bool {
        matches!(self.overlay, Some(crate::Overlay::Settings(SettingsTab::Network)))
    }

    pub fn update_network(&mut self, msg: NetMsg) -> Task<Message> {
        let n = |m: NetMsg| Message::Network(m);
        match msg {
            NetMsg::Add(s) => self.network.add = s,
            NetMsg::AddRelay => {
                let input = self.network.add.trim();
                let input = if input.contains("://") { input.to_string() } else { format!("wss://{input}") };
                match groups::normalize_relay(&input) {
                    Some(url) => {
                        let mut list = self.my_relays();
                        if !list.iter().any(|(u, _, _)| *u == url) {
                            list.push((url.clone(), true, true));
                        }
                        self.network.draft = Some(list);
                        self.network.add.clear();
                        self.network.error = None;
                        self.network.saved = false;
                        return Task::done(Message::Network(NetMsg::Refresh));
                    }
                    None => self.network.error = Some(tr("That is not a relay address (wss://…).", "Das ist keine Relay-Adresse (wss://…).").into()),
                }
            }
            NetMsg::Remove(url) => {
                let mut list = self.my_relays();
                list.retain(|(u, _, _)| *u != url);
                self.network.draft = Some(list);
                self.network.saved = false;
            }
            NetMsg::Toggle(url, write) => {
                let mut list = self.my_relays();
                if let Some(e) = list.iter_mut().find(|(u, _, _)| *u == url) {
                    if write {
                        e.2 = !e.2;
                    } else {
                        e.1 = !e.1;
                    }
                    // Neither read nor write makes no sense: keep one.
                    if !e.1 && !e.2 {
                        if write { e.1 = true } else { e.2 = true }
                    }
                }
                self.network.draft = Some(list);
                self.network.saved = false;
            }
            NetMsg::Save => {
                if !self.can_sign() || self.network.saving {
                    return Task::none();
                }
                self.network.saving = true;
                self.network.error = None;
                return Task::perform(net::publish_relay_list(self.my_relays()), move |r| n(NetMsg::Saved(r)));
            }
            NetMsg::Saved(r) => {
                self.network.saving = false;
                match r {
                    Ok(_) => {
                        let list = self.my_relays();
                        self.read_relays = list.iter().filter(|(_, r, _)| *r).map(|(u, _, _)| u.clone()).collect();
                        self.write_relays = list.iter().filter(|(_, _, w)| *w).map(|(u, _, _)| u.clone()).collect();
                        self.network.draft = None;
                        self.network.saved = true;
                    }
                    Err(e) => self.network.error = Some(e),
                }
            }
            NetMsg::StartAdd(s) => self.network.start_add = s,
            NetMsg::StartAddRelay => {
                let input = self.network.start_add.trim();
                let input = if input.contains("://") { input.to_string() } else { format!("wss://{input}") };
                match groups::normalize_relay(&input) {
                    Some(url) => {
                        if self.settings.start_relays.is_empty() {
                            self.settings.start_relays = net::default_start_relays();
                        }
                        if !self.settings.start_relays.contains(&url) {
                            self.settings.start_relays.push(url);
                        }
                        self.network.start_add.clear();
                        self.network.error = None;
                        self.save_start_relays();
                    }
                    None => self.network.error = Some(tr("That is not a relay address (wss://…).", "Das ist keine Relay-Adresse (wss://…).").into()),
                }
            }
            NetMsg::StartRemove(url) => {
                if self.settings.start_relays.is_empty() {
                    self.settings.start_relays = net::default_start_relays();
                }
                self.settings.start_relays.retain(|u| *u != url);
                // An empty list would mean "built-in" again: keep at least one.
                if self.settings.start_relays.is_empty() {
                    self.network.error = Some(tr("At least one start relay is needed.", "Mindestens ein Start-Relay ist nötig.").into());
                    self.settings.start_relays = vec![url];
                }
                self.save_start_relays();
            }
            NetMsg::StartReset => {
                self.settings.start_relays.clear();
                self.save_start_relays();
            }
            NetMsg::Tor(mode) => {
                self.settings.tor = mode;
                store::save_settings(&self.settings);
                if mode != TorMode::Off {
                    return self.update_network(NetMsg::TorCheck);
                }
            }
            NetMsg::TorProxy(s) => {
                self.settings.tor_proxy = Some(s).filter(|s| !s.trim().is_empty());
                self.network.tor_ok = None;
                store::save_settings(&self.settings);
            }
            NetMsg::TorCheck => {
                let Some(addr) = self.settings.tor_addr() else {
                    self.network.tor_ok = Some(false);
                    return Task::none();
                };
                self.network.tor_ok = None;
                return Task::perform(net::tor_reachable(addr), move |ok| n(NetMsg::TorChecked(ok)));
            }
            NetMsg::TorChecked(ok) => self.network.tor_ok = Some(ok),
            NetMsg::Restart => {
                if let Ok(exe) = std::env::current_exe() {
                    let _ = std::process::Command::new(exe).spawn();
                }
                return self.quit();
            }
            NetMsg::Refresh => return Task::perform(net::relay_states(), move |s| n(NetMsg::States(s))),
            NetMsg::States(list) => {
                self.network.states = list.into_iter().map(|(u, s, p)| (u, (s, p))).collect();
            }
        }
        Task::none()
    }

    fn save_start_relays(&mut self) {
        store::save_settings(&self.settings);
        net::set_start_relays(&self.settings.start_relays);
    }

    /// Every few seconds while the page is open: relay states.
    pub fn network_subscription(&self) -> Option<iced::Subscription<Message>> {
        self.network_open().then(|| iced::time::every(Duration::from_secs(3)).map(|_| Message::Network(NetMsg::Refresh)))
    }

    fn state_dot(&self, url: &str) -> Element<'_, Message> {
        let (color, label) = match self.network.states.get(url) {
            Some((s, ping)) if s.eq_ignore_ascii_case("connected") => {
                (style::good(), ping.map(|p| format!("{p} ms")).unwrap_or_else(|| tr("connected", "verbunden").to_string()))
            }
            Some((s, _)) if s.eq_ignore_ascii_case("connecting") || s.eq_ignore_ascii_case("pending") || s.eq_ignore_ascii_case("initialized") => {
                (style::lilac(), tr("connecting…", "verbindet …").to_string())
            }
            Some((s, _)) => (style::danger(), s.to_lowercase()),
            None => (style::muted(), tr("not in use", "nicht in Benutzung").to_string()),
        };
        row![text("●").size(11).color(color), text(label).size(11).color(style::muted())].spacing(5).align_y(Alignment::Center).width(110).into()
    }

    pub fn settings_network(&self) -> Element<'_, Message> {
        let n = Message::Network;
        let mut col = Column::new().spacing(12);

        // --- My relays (NIP-65) ---
        col = col.push(settings_heading(tr("My relays", "Meine Relays")));
        col = col.push(settings_hint(tr(
            "Your relay list (NIP-65, kind 10002): others find your posts on the \"write\" relays and send you things on the \"read\" relays.",
            "Deine Relay-Liste (NIP-65, kind 10002): Andere finden deine Beiträge auf den „Schreiben“-Relays und schicken dir Dinge über die „Lesen“-Relays.",
        )));
        let list = self.my_relays();
        if list.is_empty() {
            col = col.push(settings_hint(tr("No relay list yet: add relays below and save.", "Noch keine Relay-Liste: unten Relays hinzufügen und speichern.")));
        }
        let chip = |on: bool, label: &'static str, msg: Message| -> Element<'_, Message> {
            button(text(label).size(12)).padding([3, 10]).style(style::tab(on)).on_press(msg).into()
        };
        for (url, read, write) in list {
            col = col.push(
                container(
                    row![
                        text(url.trim_start_matches("wss://").to_string()).size(13).width(Length::Fill),
                        self.state_dot(&url),
                        chip(read, tr("Read", "Lesen"), n(NetMsg::Toggle(url.clone(), false))),
                        chip(write, tr("Write", "Schreiben"), n(NetMsg::Toggle(url.clone(), true))),
                        button(icons::line(Line::Close, 14.0)).padding([3, 9]).style(style::ghost).on_press(n(NetMsg::Remove(url.clone()))),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                )
                .padding([6, 10])
                .style(style::card),
            );
        }
        col = col.push(
            row![
                text_input("wss://relay.example.com", &self.network.add).on_input(move |s| n(NetMsg::Add(s))).on_submit(n(NetMsg::AddRelay)).padding(8).style(style::input),
                button(text(tr("Add", "Hinzufügen")).size(13)).padding([8, 14]).style(style::ghost_box).on_press(n(NetMsg::AddRelay)),
            ]
            .spacing(8),
        );
        let can_save = self.can_sign() && self.network.draft.is_some() && !self.network.saving;
        let mut save_row = row![button(text(if self.network.saving { tr("Saving…", "Speichert …") } else { tr("Save relay list", "Relay-Liste speichern") }).size(13).font(style::MANROPE_BOLD))
            .padding([8, 16])
            .style(style::pill)
            .on_press_maybe(can_save.then_some(n(NetMsg::Save)))]
        .spacing(12)
        .align_y(Alignment::Center);
        if self.network.saved {
            save_row = save_row.push(text(tr("✓ Published", "✓ Veröffentlicht")).size(13).color(style::good()));
        } else if !self.can_sign() {
            save_row = save_row.push(settings_hint(tr("Read-only account: cannot publish.", "Nur-Lesen-Konto: kann nicht veröffentlichen.")));
        }
        col = col.push(save_row);
        if let Some(e) = &self.network.error {
            col = col.push(text(e.clone()).size(12).color(style::danger()));
        }

        // --- Start relays ---
        col = col.push(settings_heading(tr("Start relays", "Start-Relays")));
        col = col.push(settings_hint(tr(
            "Where Fujin Air looks for profiles, lists and feeds first.",
            "Wo Fujin Air zuerst nach Profilen, Listen und Feeds sucht.",
        )));
        let start = if self.settings.start_relays.is_empty() { net::default_start_relays() } else { self.settings.start_relays.clone() };
        for url in start {
            col = col.push(
                container(
                    row![
                        text(url.trim_start_matches("wss://").to_string()).size(13).width(Length::Fill),
                        self.state_dot(&url),
                        button(icons::line(Line::Close, 14.0)).padding([3, 9]).style(style::ghost).on_press(n(NetMsg::StartRemove(url.clone()))),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                )
                .padding([6, 10])
                .style(style::card),
            );
        }
        let mut start_row = row![
            text_input("wss://relay.example.com", &self.network.start_add).on_input(move |s| n(NetMsg::StartAdd(s))).on_submit(n(NetMsg::StartAddRelay)).padding(8).style(style::input),
            button(text(tr("Add", "Hinzufügen")).size(13)).padding([8, 14]).style(style::ghost_box).on_press(n(NetMsg::StartAddRelay)),
        ]
        .spacing(8);
        if !self.settings.start_relays.is_empty() {
            start_row = start_row.push(button(text(tr("Built-in ones", "Eingebaute")).size(13)).padding([8, 14]).style(style::ghost).on_press(n(NetMsg::StartReset)));
        }
        col = col.push(start_row);

        // --- Tor ---
        col = col.push(settings_heading("Tor"));
        col = col.push(settings_hint(tr(
            "Connects through Tor (SOCKS5). Needs Tor running on this computer: the Tor service (port 9050) or Tor Browser (port 9150).",
            "Verbindet über Tor (SOCKS5). Dafür muss Tor auf diesem Computer laufen: der Tor-Dienst (Port 9050) oder der Tor Browser (Port 9150).",
        )));
        let mode = |m: TorMode, title: &'static str, about: &'static str| -> Element<'_, Message> {
            button(column![text(title).size(13).font(style::MANROPE_BOLD), text(about).size(12).color(style::muted())].spacing(2))
                .width(Length::Fill)
                .padding([8, 12])
                .style(style::tile(self.settings.tor == m))
                .on_press(n(NetMsg::Tor(m)))
                .into()
        };
        col = col.push(mode(TorMode::Off, tr("Off", "Aus"), tr("Direct connections.", "Direkte Verbindungen.")));
        col = col.push(mode(TorMode::Onion, tr("Only .onion relays", "Nur .onion-Relays"), tr("Relays with a .onion address go through Tor, all others directly.", "Relays mit .onion-Adresse gehen über Tor, alle anderen direkt.")));
        col = col.push(mode(
            TorMode::All,
            tr("Everything through Tor", "Alles über Tor"),
            tr(
                "All relays, pictures, uploads and other web requests. Slower. Videos, streams and calls still connect directly.",
                "Alle Relays, Bilder, Uploads und andere Web-Anfragen. Langsamer. Videos, Streams und Anrufe verbinden weiter direkt.",
            ),
        ));
        if self.settings.tor != TorMode::Off {
            let status: Element<'_, Message> = match self.network.tor_ok {
                Some(true) => text(tr("✓ Tor answers", "✓ Tor antwortet")).size(12).color(style::good()).into(),
                Some(false) => text(tr("✗ Nothing answers there: is Tor running?", "✗ Dort antwortet nichts: Läuft Tor?")).size(12).color(style::danger()).into(),
                None => text(tr("Not checked", "Nicht geprüft")).size(12).color(style::muted()).into(),
            };
            col = col.push(
                row![
                    text_input(store::TOR_DEFAULT, self.settings.tor_proxy.as_deref().unwrap_or("")).on_input(move |s| n(NetMsg::TorProxy(s))).padding(8).width(220).style(style::input),
                    button(text(tr("Check", "Prüfen")).size(13)).padding([8, 14]).style(style::ghost_box).on_press(n(NetMsg::TorCheck)),
                    status,
                ]
                .spacing(10)
                .align_y(Alignment::Center),
            );
        }
        let now = net::tor_in_use().map(|(_, all)| if all { TorMode::All } else { TorMode::Onion }).unwrap_or(TorMode::Off);
        let wanted = if self.settings.tor_addr().is_some() { self.settings.tor } else { TorMode::Off };
        if now != wanted {
            col = col.push(
                row![
                    settings_hint(tr("The Tor setting takes effect after a restart.", "Die Tor-Einstellung gilt nach einem Neustart.")),
                    button(text(tr("Restart now", "Jetzt neu starten")).size(13)).padding([6, 14]).style(style::pill).on_press(n(NetMsg::Restart)),
                ]
                .spacing(12)
                .align_y(Alignment::Center),
            );
        } else if now != TorMode::Off {
            col = col.push(text(tr("🧅 Tor is in use.", "🧅 Tor ist in Benutzung.")).size(12).color(style::good()));
        }
        col.into()
    }
}
