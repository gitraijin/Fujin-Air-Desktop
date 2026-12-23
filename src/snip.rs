//! Snipping tool: a picture of the app window, a rectangle drawn with the
//! mouse, if wanted drawn on and written on (see snip_edit), then into the
//! open chat (uploaded via Blossom) or saved as a file.

use iced::widget::{button, column, container, image, mouse_area, row, space, text, text_input};
use iced::{Alignment, Element, Length, Point, Rectangle, Task, Theme};

use crate::icons::{self, Line};
use crate::snip_edit::{self, Editor, Tool};
use crate::{net, style, tr, App, Message, Overlay};

#[derive(Debug, Clone)]
pub enum SnipMsg {
    /// Ctrl+Shift+S or ✂: take the picture.
    Start,
    Shot(iced::window::Screenshot),
    Press,
    Move(Point),
    Release,
    /// Into the chat that was open.
    Insert,
    Save,
    Saved(Result<Option<String>, String>),
    Cancel,
    /// Draw and write on the marked part.
    Edit,
    /// Back to marking another part.
    EditBack,
    Tool(Tool),
    Color(usize),
    Size(usize),
    Undo,
    ClearAll,
    BoardPress(Point),
    BoardMove(Point),
    BoardRelease,
    TextInput(String),
    TextDone,
    TextCancel,
}

pub struct Snip {
    shot: iced::window::Screenshot,
    handle: image::Handle,
    from: Option<Point>,
    to: Option<Point>,
    dragging: bool,
    /// The marked part, bright (made when the mouse is let go).
    preview: Option<image::Handle>,
    /// Drawing on the marked part.
    edit: Option<Editor>,
}

impl Snip {
    /// A text is being typed on the picture.
    pub fn typing(&self) -> bool {
        self.edit.as_ref().is_some_and(|e| e.text_at.is_some())
    }
}

impl App {
    pub fn update_snip(&mut self, msg: SnipMsg) -> Task<Message> {
        match msg {
            SnipMsg::Start => {
                self.menu = None;
                self.picker = None;
                // The picture first (without the dialog), then the overlay.
                return iced::window::latest().and_then(iced::window::screenshot).map(|s| Message::Snip(SnipMsg::Shot(s)));
            }
            SnipMsg::Shot(shot) => {
                let handle = image::Handle::from_rgba(shot.size.width, shot.size.height, shot.rgba.clone());
                self.snip = Some(Snip { shot, handle, from: None, to: None, dragging: false, preview: None, edit: None });
                self.overlay = Some(Overlay::Snip);
            }
            SnipMsg::Press => {
                if let Some(s) = &mut self.snip {
                    let p = crate::cursor::last();
                    s.from = Some(p);
                    s.to = Some(p);
                    s.dragging = true;
                    s.preview = None;
                }
            }
            SnipMsg::Move(p) => {
                if let Some(s) = self.snip.as_mut().filter(|s| s.dragging) {
                    s.to = Some(p);
                }
            }
            SnipMsg::Release => {
                if let Some(s) = &mut self.snip {
                    s.dragging = false;
                }
                let part = self.snip_part();
                if let Some(s) = &mut self.snip {
                    s.preview = part.map(|p| image::Handle::from_rgba(p.size.width, p.size.height, p.rgba));
                }
            }
            SnipMsg::Cancel => {
                self.snip = None;
                if matches!(self.overlay, Some(Overlay::Snip)) {
                    self.overlay = None;
                }
            }
            SnipMsg::Insert => {
                let Some(png) = self.snip_png() else { return Task::none() };
                self.snip = None;
                self.overlay = None;
                let path = std::env::temp_dir().join(format!("fujin-snip-{}.png", nostr_sdk::prelude::Timestamp::now().as_secs()));
                // Test hook: write the snip there instead of uploading it.
                if let Ok(test) = std::env::var("FUJIN_SNIP_FILE") {
                    let _ = std::fs::write(test, png);
                    return Task::none();
                }
                if let Err(e) = std::fs::write(&path, png) {
                    self.toast = Some((format!("⚠ {e}"), std::time::Instant::now()));
                    return Task::none();
                }
                self.attaching = true;
                self.toast = Some((tr("Uploading the snip …", "Ausschnitt wird hochgeladen …").into(), std::time::Instant::now()));
                return Task::perform(net::upload_file(self.blossom(), path), Message::Attached);
            }
            SnipMsg::Save => {
                let Some(png) = self.snip_png() else { return Task::none() };
                self.snip = None;
                self.overlay = None;
                return Task::perform(
                    async move {
                        let name = format!("fujin-{}.png", chrono::Local::now().format("%Y-%m-%d-%H%M%S"));
                        let Some(file) = rfd::AsyncFileDialog::new().set_file_name(&name).save_file().await else { return Ok(None) };
                        let path = file.path().to_path_buf();
                        std::fs::write(&path, png).map_err(|e| e.to_string())?;
                        Ok(Some(path.display().to_string()))
                    },
                    |r| Message::Snip(SnipMsg::Saved(r)),
                );
            }
            SnipMsg::Saved(res) => return self.update(Message::PictureSaved(res)),
            SnipMsg::Edit => {
                let Some(part) = self.snip_part() else { return Task::none() };
                let k = self.snip.as_ref().map_or(1.0, |s| s.shot.size.width as f32 / self.layout_width().max(1.0));
                if let Some(s) = &mut self.snip {
                    s.edit = Some(Editor::new(part.rgba.to_vec(), part.size.width, part.size.height, k));
                }
            }
            SnipMsg::EditBack => {
                if let Some(s) = &mut self.snip {
                    s.edit = None;
                }
            }
            SnipMsg::TextCancel => {
                if let Some(e) = self.snip.as_mut().and_then(|s| s.edit.as_mut()) {
                    e.text_at = None;
                    e.text.clear();
                }
            }
            other => {
                let Some(e) = self.snip.as_mut().and_then(|s| s.edit.as_mut()) else { return Task::none() };
                match other {
                    SnipMsg::Tool(t) => {
                        e.commit_text();
                        e.tool = t;
                    }
                    SnipMsg::Color(c) => e.color = c,
                    SnipMsg::Size(z) => e.size = z,
                    SnipMsg::Undo => e.undo(),
                    SnipMsg::ClearAll => {
                        e.shapes.clear();
                        e.text_at = None;
                    }
                    SnipMsg::BoardPress(p) => {
                        e.press(p);
                        if e.text_at.is_some() {
                            return iced::widget::operation::focus("snip_text");
                        }
                    }
                    SnipMsg::BoardMove(p) => e.drag(p),
                    SnipMsg::BoardRelease => e.release(),
                    SnipMsg::TextInput(t) => e.text = t,
                    SnipMsg::TextDone => e.commit_text(),
                    _ => {}
                }
            }
        }
        Task::none()
    }

    /// The marked rectangle in layout coordinates (None until one is drawn).
    fn snip_rect(&self) -> Option<Rectangle> {
        let s = self.snip.as_ref()?;
        let (a, b) = (s.from?, s.to?);
        let r = Rectangle::new(Point::new(a.x.min(b.x), a.y.min(b.y)), iced::Size::new((a.x - b.x).abs(), (a.y - b.y).abs()));
        (r.width >= 4.0 && r.height >= 4.0).then_some(r)
    }

    /// The marked part of the picture as PNG (with what was drawn on it).
    fn snip_png(&self) -> Option<Vec<u8>> {
        let img = match self.snip.as_ref().and_then(|s| s.edit.as_ref()) {
            Some(e) => {
                let mut e2 = Editor { rgba: e.rgba.clone(), handle: e.handle.clone(), shapes: e.shapes.clone(), current: None, text_at: e.text_at, text: e.text.clone(), ..*e };
                e2.commit_text();
                e2.render()?
            }
            None => {
                let part = self.snip_part()?;
                ::image::RgbaImage::from_raw(part.size.width, part.size.height, part.rgba.to_vec())?
            }
        };
        let mut out = std::io::Cursor::new(Vec::new());
        img.write_to(&mut out, ::image::ImageFormat::Png).ok()?;
        Some(out.into_inner())
    }

    /// The marked part of the picture, in its pixels.
    fn snip_part(&self) -> Option<iced::window::Screenshot> {
        let s = self.snip.as_ref()?;
        let r = self.snip_rect()?;
        // Layout units → pixels of the picture (zoom and screen scaling in one).
        let k = s.shot.size.width as f32 / self.layout_width().max(1.0);
        let region = Rectangle {
            x: (r.x * k).max(0.0) as u32,
            y: (r.y * k).max(0.0) as u32,
            width: ((r.width * k) as u32).min(s.shot.size.width.saturating_sub((r.x * k) as u32)),
            height: ((r.height * k) as u32).min(s.shot.size.height.saturating_sub((r.y * k) as u32)),
        };
        s.shot.crop(region).ok()
    }

    pub fn view_snip(&self) -> Element<'_, Message> {
        let Some(s) = &self.snip else { return space().into() };
        if let Some(e) = &s.edit {
            return self.view_snip_edit(e);
        }
        let picture = image(s.handle.clone()).width(Length::Fill).height(Length::Fill).content_fit(iced::ContentFit::Fill);
        let dim = container(space()).width(Length::Fill).height(Length::Fill).style(|_: &Theme| container::Style {
            background: Some(iced::Color { a: 0.35, ..iced::Color::BLACK }.into()),
            ..Default::default()
        });
        let mut layers = iced::widget::Stack::new().push(picture).push(dim);
        let rect = self.snip_rect();
        if let Some(r) = rect {
            // The marked part bright again, with a frame.
            // The marked part undimmed.
            if let Some(p) = &s.preview {
                layers = layers.push(iced::widget::pin(image(p.clone()).width(r.width).height(r.height).content_fit(iced::ContentFit::Fill)).x(r.x).y(r.y));
            }
            let frame = container(space().width(r.width).height(r.height)).style(|_: &Theme| container::Style {
                border: iced::Border { color: style::look().accent, width: 2.0, radius: 2.0.into() },
                ..Default::default()
            });
            layers = layers.push(iced::widget::pin(frame).x(r.x).y(r.y));
            layers = layers.push(
                iced::widget::pin(container(text(format!("{} × {}", r.width.round(), r.height.round())).size(11).color(iced::Color::WHITE)).padding([2, 6]).style(|_: &Theme| style::chip_solid(iced::Color { a: 0.7, ..iced::Color::BLACK })))
                    .x(r.x)
                    .y((r.y - 22.0).max(0.0)),
            );
        }
        let area = mouse_area(layers)
            .on_press(Message::Snip(SnipMsg::Press))
            .on_move(|p| Message::Snip(SnipMsg::Move(p)))
            .on_release(Message::Snip(SnipMsg::Release))
            .interaction(iced::mouse::Interaction::Crosshair);
        let mut bar = row![icons::labelled(tr("✂ Draw a rectangle with the mouse", "✂ Bereich mit der Maus aufziehen"), 13.0)].spacing(8).align_y(Alignment::Center);
        let ready = rect.is_some() && !s.dragging;
        bar = bar
            .push(button(icons::labelled(tr("✏ Draw & write", "✏ Zeichnen & Text"), 13.0)).padding([6, 12]).style(style::ghost_box).on_press_maybe(ready.then_some(Message::Snip(SnipMsg::Edit))))
            .push(button(text(tr("Into the chat", "In den Chat")).size(13).font(style::MANROPE_BOLD)).padding([6, 14]).style(style::pill).on_press_maybe(ready.then_some(Message::Snip(SnipMsg::Insert))))
            .push(button(icons::labelled(tr("💾 Save", "💾 Speichern"), 13.0)).padding([6, 12]).style(style::ghost_box).on_press_maybe(ready.then_some(Message::Snip(SnipMsg::Save))))
            .push(button(text(tr("Cancel (Esc)", "Abbrechen (Esc)")).size(13)).padding([6, 12]).style(style::ghost).on_press(Message::Snip(SnipMsg::Cancel)));
        let bar = container(container(bar).padding([8, 14]).style(style::dialog)).center_x(Length::Fill).padding(iced::Padding { top: 14.0, ..iced::Padding::ZERO });
        iced::widget::stack![area, column![bar]].into()
    }
}

impl App {
    /// Drawing on the snip: tools on top, the picture as big as fits below.
    fn view_snip_edit<'a>(&'a self, e: &'a Editor) -> Element<'a, Message> {
        let m = |x: SnipMsg| Message::Snip(x);
        let tool = |glyph: &'static str, tip: &'static str, t: Tool| -> Element<'a, Message> {
            crate::ui::tip_below(button(text(glyph).size(16)).padding([6, 10]).style(style::row(e.tool == t)).on_press(m(SnipMsg::Tool(t))).into(), tip.to_string())
        };
        let mut bar = row![
            tool("✏", tr("Pen", "Stift"), Tool::Pen),
            tool("➚", tr("Arrow", "Pfeil"), Tool::Arrow),
            tool("▭", tr("Frame", "Rahmen"), Tool::Frame),
            tool("T", tr("Text: click where it goes", "Text: dorthin klicken"), Tool::Text),
            space().width(10),
        ]
        .spacing(3)
        .align_y(Alignment::Center);
        for (i, [r, g, b]) in snip_edit::COLORS.iter().enumerate() {
            let c = iced::Color::from_rgb8(*r, *g, *b);
            let chosen = e.color == i;
            bar = bar.push(
                button(container(space()).width(18).height(18).style(move |_: &Theme| container::Style {
                    background: Some(c.into()),
                    border: iced::Border { radius: 9.0.into(), width: if chosen { 3.0 } else { 1.0 }, color: if chosen { style::look().accent } else { iced::Color { a: 0.4, ..iced::Color::WHITE } } },
                    ..Default::default()
                }))
                .padding(3)
                .style(style::ghost)
                .on_press(m(SnipMsg::Color(i))),
            );
        }
        bar = bar.push(space().width(10));
        for (i, label) in ["S", "M", "L"].into_iter().enumerate() {
            bar = bar.push(button(text(label).size(13).font(style::MANROPE_BOLD)).padding([6, 9]).style(style::row(e.size == i)).on_press(m(SnipMsg::Size(i))));
        }
        bar = bar
            .push(space().width(10))
            .push(crate::ui::tip_below(button(text("↶").size(16)).padding([6, 10]).style(style::ghost).on_press_maybe((!e.shapes.is_empty() || e.text_at.is_some()).then_some(m(SnipMsg::Undo))).into(), tr("Undo", "Rückgängig").to_string()))
            .push(crate::ui::tip_below(button(icons::line(Line::Trash, 17.0)).padding([6, 10]).style(style::ghost).on_press_maybe((!e.shapes.is_empty()).then_some(m(SnipMsg::ClearAll))).into(), tr("Remove all drawing", "Alles Gezeichnete weg").to_string()))
            .push(space().width(14))
            .push(button(text(tr("Into the chat", "In den Chat")).size(13).font(style::MANROPE_BOLD)).padding([6, 14]).style(style::pill).on_press(m(SnipMsg::Insert)))
            .push(button(icons::labelled(tr("💾 Save", "💾 Speichern"), 13.0)).padding([6, 12]).style(style::ghost_box).on_press(m(SnipMsg::Save)))
            .push(button(icons::labelled(tr("← Other part", "← Anderer Ausschnitt"), 13.0)).padding([6, 12]).style(style::ghost).on_press(m(SnipMsg::EditBack)))
            .push(button(text(tr("Cancel", "Abbrechen")).size(13)).padding([6, 12]).style(style::ghost).on_press(m(SnipMsg::Cancel)));
        let bar = container(container(bar).padding([8, 12]).style(style::dialog)).center_x(Length::Fill).padding(iced::Padding { top: 14.0, ..iced::Padding::ZERO });

        // As big as fits, at most its real size (small snips up to twice).
        let (aw, ah) = ((self.layout_width() - 60.0).max(100.0), (self.layout_height() - 130.0).max(100.0));
        let real = 1.0 / e.k;
        let most = if (e.w as f32 * real) < 320.0 && (e.h as f32 * real) < 240.0 { 2.0 * real } else { real };
        let scale = (aw / e.w as f32).min(ah / e.h as f32).min(most);
        let (dw, dh) = (e.w as f32 * scale, e.h as f32 * scale);
        let board = iced::widget::canvas(snip_edit::Board {
            editor: e,
            scale,
            on_press: |p| Message::Snip(SnipMsg::BoardPress(p)),
            on_move: |p| Message::Snip(SnipMsg::BoardMove(p)),
            on_release: Message::Snip(SnipMsg::BoardRelease),
        })
        .width(dw)
        .height(dh);
        let mut picture = iced::widget::Stack::new().push(image(e.handle.clone()).width(dw).height(dh).content_fit(iced::ContentFit::Fill)).push(board);
        if let Some(at) = e.text_at {
            let [r, g, b] = snip_edit::COLORS[e.color];
            let size = snip_edit::TEXT_SIZES[e.size] * e.k * scale;
            let input = text_input(tr("Type, Enter", "Tippen, Enter"), &e.text)
                .id("snip_text")
                .on_input(|t| Message::Snip(SnipMsg::TextInput(t)))
                .on_submit(Message::Snip(SnipMsg::TextDone))
                .size(size)
                .font(style::MANROPE_BOLD)
                .padding(0)
                .width(((dw - at.x * scale).max(80.0)).min(dw))
                .style(move |_: &Theme, _| iced::widget::text_input::Style {
                    background: iced::Color { a: 0.25, ..iced::Color::BLACK }.into(),
                    border: iced::Border { radius: 3.0.into(), width: 1.0, color: iced::Color { a: 0.6, ..iced::Color::WHITE } },
                    icon: iced::Color::WHITE,
                    placeholder: iced::Color { a: 0.6, ..iced::Color::WHITE },
                    value: iced::Color::from_rgb8(r, g, b),
                    selection: iced::Color { a: 0.4, ..style::look().accent },
                });
            picture = picture.push(iced::widget::pin(input).x(at.x * scale).y(at.y * scale));
        }
        let framed = container(picture).padding(2).style(|_: &Theme| container::Style {
            border: iced::Border { color: style::look().accent, width: 2.0, radius: 2.0.into() },
            shadow: iced::Shadow { color: iced::Color { a: 0.6, ..iced::Color::BLACK }, offset: iced::Vector::new(0.0, 6.0), blur_radius: 30.0 },
            ..Default::default()
        });
        let backdrop = container(column![bar, container(framed).center(Length::Fill)].spacing(10)).width(Length::Fill).height(Length::Fill).style(|_: &Theme| container::Style {
            background: Some(iced::Color { a: 0.92, ..iced::color!(0x0B0B10) }.into()),
            ..Default::default()
        });
        backdrop.into()
    }
}
