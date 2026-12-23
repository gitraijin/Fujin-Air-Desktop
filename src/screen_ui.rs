//! Screen sharing in the UI: choosing a screen or window, the small picture
//! of what I share, and the page that shows theirs (also fullscreen).

use std::time::Instant;

use iced::widget::{Column, button, column, container, image, mouse_area, row, text};
use iced::{Alignment, Element, Length, Task, Theme};
use nostr_sdk::prelude::PublicKey;

use crate::call_ui::{CallMsg, CallTarget};
use crate::calls::{self, Command, Share, ShareSource, Status};
use crate::icons::{self, Icon, Line};
use crate::{App, Message, Overlay, Section, style, tr, vscroll};

#[derive(Default)]
pub struct ScreenUi {
    /// Their app can do it.
    possible: bool,
    /// What can be shared (None: still looking).
    sources: Option<Vec<ShareSource>>,
    /// What I chose, by name.
    mine: Option<String>,
    /// They see it.
    live: bool,
    preview: Option<image::Handle>,
    pub theirs: bool,
    frame: Option<image::Handle>,
    /// Keeps the picture on the graphics card.
    alloc: Option<image::Allocation>,
    seq: u64,
    pending: bool,
    pub full: bool,
}

#[derive(Debug, Clone)]
pub enum ScreenMsg {
    Choose,
    Sources(Vec<ShareSource>),
    Start(ShareSource, String),
    Stop,
    Event(Share),
    Open,
    Leave,
    Fullscreen,
    FrameTick,
    FrameReady(Option<image::Allocation>),
}

fn msg(m: ScreenMsg) -> Message {
    Message::Call(CallMsg::Screen(m))
}

impl App {
    pub fn update_screen(&mut self, m: ScreenMsg) -> Task<Message> {
        match m {
            ScreenMsg::Choose => {
                if !self.can_share() {
                    return Task::none();
                }
                self.menu = None;
                self.call.screen.sources = None;
                self.overlay = Some(Overlay::ShareScreen);
                return Task::perform(async { tokio::task::spawn_blocking(calls::share_sources).await.unwrap_or_default() }, |s| msg(ScreenMsg::Sources(s)));
            }
            ScreenMsg::Sources(list) => {
                if !matches!(self.overlay, Some(Overlay::ShareScreen)) {
                    return Task::none();
                }
                // Wayland: the desktop has its own question, one is enough.
                if let [one] = list.as_slice()
                    && one.window.is_none()
                {
                    let one = one.clone();
                    return self.update_screen(ScreenMsg::Start(one, tr("Screen", "Bildschirm").into()));
                }
                self.call.screen.sources = Some(list);
            }
            ScreenMsg::Start(source, name) => {
                if matches!(self.overlay, Some(Overlay::ShareScreen)) {
                    self.overlay = None;
                }
                if self.can_share() {
                    self.call.screen.mine = Some(name);
                    self.call.screen.live = false;
                    self.call.screen.preview = None;
                    calls::command(Command::Share(Some(source)));
                }
            }
            ScreenMsg::Stop => {
                self.call.screen.mine = None;
                self.call.screen.live = false;
                self.call.screen.preview = None;
                calls::command(Command::Share(None));
            }
            ScreenMsg::Event(e) => return self.on_share(e),
            ScreenMsg::Open => {
                if !self.call.screen.theirs {
                    return Task::none();
                }
                self.menu = None;
                self.overlay = None;
                if self.section != Section::Screen {
                    self.media.back = Some(self.section);
                    self.leave_dm();
                    self.section = Section::Screen;
                }
            }
            ScreenMsg::Leave => {
                let window = self.screen_window_back();
                return Task::batch([window, self.leave_screen_page()]);
            }
            ScreenMsg::Fullscreen => {
                if self.call.screen.full {
                    return self.screen_window_back();
                }
                if !self.call.screen.theirs {
                    return Task::none();
                }
                let open = self.update_screen(ScreenMsg::Open);
                self.call.screen.full = true;
                let mode = self.window.map(|w| iced::window::set_mode(w, iced::window::Mode::Fullscreen)).unwrap_or_else(Task::none);
                return Task::batch([open, mode]);
            }
            ScreenMsg::FrameTick => {
                if self.call.screen.pending {
                    return Task::none();
                }
                if let Some(p) = calls::screen_picture(false, self.call.screen.seq) {
                    self.call.screen.seq = p.seq;
                    self.call.screen.pending = true;
                    return image::allocate(image::Handle::from_rgba(p.width, p.height, p.rgba)).map(|r| msg(ScreenMsg::FrameReady(r.ok())));
                }
            }
            ScreenMsg::FrameReady(alloc) => {
                self.call.screen.pending = false;
                // Stopped meanwhile: keep it empty.
                if let Some(a) = alloc.filter(|_| self.call.screen.theirs) {
                    self.call.screen.frame = Some(a.handle().clone());
                    self.call.screen.alloc = Some(a);
                }
            }
        }
        Task::none()
    }

    fn on_share(&mut self, e: Share) -> Task<Message> {
        match e {
            Share::Possible => self.call.screen.possible = true,
            Share::Mine(on, why) => {
                // "Off" without a reason only answers what I did myself.
                self.call.screen.live = on;
                if let Some(why) = why {
                    self.call.screen.mine = None;
                    self.call.screen.preview = None;
                    self.toast = Some((format!("🖥 {why}"), Instant::now()));
                    self.notice = Some(why);
                }
            }
            Share::Theirs(on) => {
                self.call.screen.theirs = on;
                self.call.screen.frame = None;
                self.call.screen.alloc = None;
                if !on {
                    return self.update_screen(ScreenMsg::Leave);
                }
                let Some(peer) = self.call_peer() else { return Task::none() };
                // In our conversation it opens by itself; anywhere else I may
                // be in the middle of something: the call panel has a button.
                if self.section == Section::Direct && self.dm_peer == Some(peer) && self.overlay.is_none() {
                    return self.update_screen(ScreenMsg::Open);
                }
                let name = self.name(&peer);
                self.toast = Some((format!("🖥 {name} {}", tr("shares a screen", "teilt den Bildschirm")), Instant::now()));
            }
        }
        Task::none()
    }

    /// The call is over: nothing of the screens stays.
    pub fn end_screens(&mut self) -> Task<Message> {
        let window = self.screen_window_back();
        if matches!(self.overlay, Some(Overlay::ShareScreen)) {
            self.overlay = None;
        }
        let seq = self.call.screen.seq;
        self.call.screen = ScreenUi { seq, pending: self.call.screen.pending, ..Default::default() };
        Task::batch([window, self.leave_screen_page()])
    }

    /// Every second: the small picture of what I share.
    pub fn refresh_preview(&mut self) {
        if self.call.screen.mine.is_some()
            && let Some(p) = calls::screen_picture(true, 0)
        {
            self.call.screen.preview = Some(image::Handle::from_rgba(p.width, p.height, p.rgba));
        }
    }

    pub fn screen_visible(&self) -> bool {
        self.call.screen.theirs && self.section == Section::Screen && self.window.is_some()
    }

    fn leave_screen_page(&mut self) -> Task<Message> {
        if self.section == Section::Screen { self.update(Message::Media(crate::media_ui::MediaMsg::Back)) } else { Task::none() }
    }

    fn screen_window_back(&mut self) -> Task<Message> {
        if !std::mem::take(&mut self.call.screen.full) {
            return Task::none();
        }
        self.window.map(|w| iced::window::set_mode(w, iced::window::Mode::Windowed)).unwrap_or_else(Task::none)
    }

    fn call_peer(&self) -> Option<PublicKey> {
        match &self.call.target {
            Some(CallTarget::Direct { peer, .. }) => Some(*peer),
            _ => None,
        }
    }

    fn can_share(&self) -> bool {
        self.call.screen.possible && self.call.status == Some(Status::Live) && self.call_peer().is_some()
    }

    /// Share or stop, in the call panel and the conversation's header; None
    /// outside a direct call.
    pub fn share_button(&self) -> Option<Element<'_, Message>> {
        self.call_peer().filter(|_| self.call.status == Some(Status::Live))?;
        let on = self.call.screen.mine.is_some();
        let tip = if on {
            tr("Stop sharing", "Teilen beenden")
        } else if self.call.screen.possible {
            tr("Share your screen", "Bildschirm teilen")
        } else {
            tr("Their app is too old for screen sharing.", "Die App der anderen Seite ist zu alt für Bildschirmteilen.")
        };
        let b = button(icons::line(Line::Tray, 18.0))
            .padding([5, 8])
            .style(style::row(on))
            .on_press_maybe(if on { Some(msg(ScreenMsg::Stop)) } else { self.can_share().then(|| msg(ScreenMsg::Choose)) });
        Some(crate::ui::tip_below(b.into(), tip.to_string()))
    }

    /// In the call panel: their screen, and what they see of mine.
    pub fn view_share_state(&self) -> Option<Element<'_, Message>> {
        let s = &self.call.screen;
        let mut col = Column::new().spacing(6);
        if s.theirs && self.section != Section::Screen {
            col = col.push(
                button(container(icons::labelled_bold(tr("🖥 Watch their screen", "🖥 Bildschirm ansehen"), 12.0)).center_x(Length::Fill)).width(Length::Fill).padding([6, 10]).style(style::good_pill).on_press(msg(ScreenMsg::Open)),
            );
        }
        if let Some(name) = &s.mine {
            let label = if s.live { tr("They see:", "Sichtbar:") } else { tr("Starting:", "Startet:") };
            col = col.push(crate::clip1(text(format!("{label} {name}")).size(11).color(if s.live { style::good() } else { style::muted() }).wrapping(text::Wrapping::None)));
            if let Some(p) = &s.preview {
                col = col.push(container(image(p.clone()).width(Length::Fill).content_fit(iced::ContentFit::Contain)).max_height(130).clip(true));
            }
            col = col.push(button(container(text(tr("Stop sharing", "Teilen beenden")).size(12).font(style::MANROPE_BOLD)).center_x(Length::Fill)).width(Length::Fill).padding([6, 10]).style(style::danger_pill).on_press(msg(ScreenMsg::Stop)));
        }
        (s.mine.is_some() || (s.theirs && self.section != Section::Screen)).then(|| col.into())
    }

    /// Choosing what to share.
    pub fn view_share_dialog(&self) -> Element<'_, Message> {
        let mut col = column![
            text(tr("Share your screen", "Bildschirm teilen")).size(20).font(style::MANROPE_BOLD),
            text(tr(
                "Everything on it is visible, also messages that pop up. They can only watch.",
                "Alles darauf ist sichtbar, auch Nachrichten, die aufgehen. Die andere Seite kann nur zusehen.",
            ))
            .size(13)
            .color(style::muted()),
        ]
        .spacing(10);
        match &self.call.screen.sources {
            None => col = col.push(text(tr("Looking for screens and windows …", "Suche Bildschirme und Fenster …")).size(13)),
            Some(list) if list.is_empty() => col = col.push(text(tr("Nothing found that can be shared.", "Nichts gefunden, das geteilt werden kann.")).size(13)),
            Some(list) => {
                let mut items = Column::new().spacing(3);
                let screens = list.iter().filter(|s| s.window != Some(true)).count();
                for (i, s) in list.iter().enumerate() {
                    if i == 0 && screens > 0 {
                        items = items.push(crate::settings_heading(tr("Whole screen", "Ganzer Bildschirm")));
                    }
                    if i == screens {
                        items = items.push(crate::settings_heading(tr("One window", "Ein Fenster")));
                    }
                    let (icon, name) = if s.window == Some(true) {
                        (Line::Sidebar, s.title.clone())
                    } else {
                        let nr = format!("{} {}", tr("Screen", "Bildschirm"), i + 1);
                        (Line::Tray, if s.title.is_empty() { nr } else { format!("{nr} · {}", s.title) })
                    };
                    items = items.push(
                        button(row![icons::line(icon, 17.0), crate::clip1(text(name.clone()).size(14).wrapping(text::Wrapping::None))].spacing(10).align_y(Alignment::Center))
                            .width(Length::Fill)
                            .padding([9, 12])
                            .style(style::row(false))
                            .on_press(msg(ScreenMsg::Start(s.clone(), name))),
                    );
                }
                col = col.push(container(vscroll(items)).max_height(380));
            }
        }
        col = col.push(row![button(text(tr("Cancel", "Abbrechen")).size(13)).padding([8, 16]).style(style::ghost_box).on_press(Message::CloseOverlay)]);
        container(col.width(480)).padding(22).style(style::dialog).into()
    }

    /// Their screen as a page (or as the whole window).
    pub fn view_screen(&self) -> Element<'_, Message> {
        let s = &self.call.screen;
        let white = iced::Color::WHITE;
        let picture: Element<'_, Message> = match &s.frame {
            Some(f) => image(f.clone()).width(Length::Fill).height(Length::Fill).content_fit(iced::ContentFit::Contain).into(),
            None => container(text(tr("Waiting for the picture …", "Warte auf das Bild …")).size(13).color(white)).center(Length::Fill).into(),
        };
        let picture = container(mouse_area(picture).on_double_click(msg(ScreenMsg::Fullscreen))).width(Length::Fill).height(Length::Fill).clip(true).style(|_: &Theme| container::Style {
            background: Some(iced::Color::BLACK.into()),
            ..Default::default()
        });
        let name = self.call_peer().map(|p| self.name(&p)).unwrap_or_default();
        let tool = |icon: Icon, tip: &'static str, m: ScreenMsg| crate::ui::tip_below(button(container(icons::icon(icon, 15.0, style::text_c())).center(28)).padding(0).style(style::ghost).on_press(msg(m)).into(), tip.to_string());
        let tools = row![
            if s.full { tool(Icon::Shrink, tr("Exit fullscreen", "Vollbild beenden"), ScreenMsg::Fullscreen) } else { tool(Icon::Expand, tr("Fullscreen", "Vollbild"), ScreenMsg::Fullscreen) },
            tool(Icon::Close, tr("Close (the call goes on)", "Schließen (der Anruf läuft weiter)"), ScreenMsg::Leave),
        ]
        .spacing(4);
        let head = row![
            icons::line(Line::Tray, 19.0),
            crate::clip1(text(format!("{} {name}", tr("Screen of", "Bildschirm von"))).size(16).font(style::MANROPE_BOLD).wrapping(text::Wrapping::None)),
            tools
        ]
        .spacing(10)
        .align_y(Alignment::Center);
        let head = container(head).padding([10, 18]).height(52).align_y(Alignment::Center).width(Length::Fill).style(style::header_bg);
        container(column![head, picture]).width(Length::Fill).height(Length::Fill).style(style::main_bg).into()
    }
}
