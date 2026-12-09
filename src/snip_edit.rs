//! Drawing on a snip before it goes out: pen, arrow, frame and text in a few
//! colours, undo. Shapes are kept in the picture's own pixels; the view scales
//! them, and `render` paints them into the picture (tiny-skia for lines,
//! ab_glyph with Manrope for text).

use iced::mouse;
use iced::widget::canvas::{self, Frame, Geometry, Path, Stroke};
use iced::{Color, Point, Rectangle, Renderer, Theme};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    Pen,
    Arrow,
    Frame,
    Text,
}

/// Red, yellow, green, blue, white, black.
pub const COLORS: [[u8; 3]; 6] = [[239, 68, 68], [250, 204, 21], [34, 197, 94], [59, 130, 246], [255, 255, 255], [17, 17, 17]];
/// Line widths and text sizes (in logical pixels; times the screen scale).
pub const WIDTHS: [f32; 3] = [3.0, 6.0, 11.0];
pub const TEXT_SIZES: [f32; 3] = [20.0, 32.0, 50.0];

#[derive(Debug, Clone)]
pub enum Shape {
    Pen { points: Vec<Point>, color: usize, width: f32 },
    Arrow { from: Point, to: Point, color: usize, width: f32 },
    Frame { from: Point, to: Point, color: usize, width: f32 },
    Text { at: Point, text: String, color: usize, size: f32 },
}

pub struct Editor {
    /// The cut-out picture (RGBA) and its size in pixels.
    pub rgba: Vec<u8>,
    pub w: u32,
    pub h: u32,
    pub handle: iced::widget::image::Handle,
    /// Picture pixels per layout unit (zoom and screen scale).
    pub k: f32,
    pub shapes: Vec<Shape>,
    pub current: Option<Shape>,
    pub tool: Tool,
    pub color: usize,
    pub size: usize,
    /// A text being typed at this spot (picture pixels).
    pub text_at: Option<Point>,
    pub text: String,
}

impl Editor {
    pub fn new(rgba: Vec<u8>, w: u32, h: u32, k: f32) -> Self {
        let handle = iced::widget::image::Handle::from_rgba(w, h, rgba.clone());
        Self { rgba, w, h, handle, k, shapes: Vec::new(), current: None, tool: Tool::Pen, color: 0, size: 1, text_at: None, text: String::new() }
    }

    fn width(&self) -> f32 {
        WIDTHS[self.size] * self.k
    }

    pub fn press(&mut self, p: Point) {
        self.commit_text();
        let (color, width) = (self.color, self.width());
        self.current = match self.tool {
            Tool::Pen => Some(Shape::Pen { points: vec![p], color, width }),
            Tool::Arrow => Some(Shape::Arrow { from: p, to: p, color, width }),
            Tool::Frame => Some(Shape::Frame { from: p, to: p, color, width }),
            Tool::Text => {
                self.text_at = Some(p);
                self.text.clear();
                None
            }
        };
    }

    pub fn drag(&mut self, p: Point) {
        match &mut self.current {
            Some(Shape::Pen { points, .. }) => {
                if points.last().is_none_or(|l| l.distance(p) >= 1.5) {
                    points.push(p);
                }
            }
            Some(Shape::Arrow { to, .. } | Shape::Frame { to, .. }) => *to = p,
            _ => {}
        }
    }

    pub fn release(&mut self) {
        if let Some(s) = self.current.take() {
            let tiny = match &s {
                Shape::Arrow { from, to, .. } | Shape::Frame { from, to, .. } => from.distance(*to) < 3.0,
                _ => false,
            };
            if !tiny {
                self.shapes.push(s);
            }
        }
    }

    /// The typed text becomes a shape (empty text is dropped).
    pub fn commit_text(&mut self) {
        if let Some(at) = self.text_at.take() {
            let text = std::mem::take(&mut self.text);
            if !text.trim().is_empty() {
                self.shapes.push(Shape::Text { at, text, color: self.color, size: TEXT_SIZES[self.size] * self.k });
            }
        }
    }

    pub fn undo(&mut self) {
        if self.text_at.take().is_none() {
            self.shapes.pop();
        }
    }

    /// The picture with everything drawn into it.
    pub fn render(&self) -> Option<::image::RgbaImage> {
        let mut pix = tiny_skia::Pixmap::from_vec(self.rgba.clone(), tiny_skia::IntSize::from_wh(self.w, self.h)?)?;
        for s in &self.shapes {
            match s {
                Shape::Pen { points, color, width } => {
                    let mut pb = tiny_skia::PathBuilder::new();
                    let first = points.first()?;
                    pb.move_to(first.x, first.y);
                    if points.len() == 1 {
                        pb.line_to(first.x + 0.1, first.y);
                    }
                    for p in &points[1..] {
                        pb.line_to(p.x, p.y);
                    }
                    stroke(&mut pix, pb.finish(), *color, *width);
                }
                Shape::Arrow { from, to, color, width } => {
                    let mut pb = tiny_skia::PathBuilder::new();
                    pb.move_to(from.x, from.y);
                    pb.line_to(to.x, to.y);
                    for h in arrow_head(*from, *to, *width) {
                        pb.move_to(to.x, to.y);
                        pb.line_to(h.x, h.y);
                    }
                    stroke(&mut pix, pb.finish(), *color, *width);
                }
                Shape::Frame { from, to, color, width } => {
                    if let Some(r) = tiny_skia::Rect::from_ltrb(from.x.min(to.x), from.y.min(to.y), from.x.max(to.x), from.y.max(to.y)) {
                        stroke(&mut pix, Some(tiny_skia::PathBuilder::from_rect(r)), *color, *width);
                    }
                }
                Shape::Text { at, text, color, size } => draw_text(&mut pix, *at, text, *color, *size),
            }
        }
        ::image::RgbaImage::from_raw(self.w, self.h, pix.take())
    }
}

/// The two short lines of an arrow's tip.
fn arrow_head(from: Point, to: Point, width: f32) -> [Point; 2] {
    let len = (width * 4.0).max(14.0);
    let angle = (to.y - from.y).atan2(to.x - from.x);
    let spread = 0.5_f32;
    [angle + std::f32::consts::PI - spread, angle + std::f32::consts::PI + spread].map(|a| Point::new(to.x + len * a.cos(), to.y + len * a.sin()))
}

fn stroke(pix: &mut tiny_skia::Pixmap, path: Option<tiny_skia::Path>, color: usize, width: f32) {
    let Some(path) = path else { return };
    let [r, g, b] = COLORS[color];
    let mut paint = tiny_skia::Paint::default();
    paint.set_color_rgba8(r, g, b, 255);
    paint.anti_alias = true;
    let stroke = tiny_skia::Stroke { width, line_cap: tiny_skia::LineCap::Round, line_join: tiny_skia::LineJoin::Round, ..Default::default() };
    pix.stroke_path(&path, &paint, &stroke, tiny_skia::Transform::identity(), None);
}

const FONT: &[u8] = include_bytes!("../assets/fonts/Manrope_700Bold.ttf");

/// Text with a thin dark (or light) outline so it reads on any background.
fn draw_text(pix: &mut tiny_skia::Pixmap, at: Point, text: &str, color: usize, size: f32) {
    use ab_glyph::{Font, FontRef, ScaleFont};
    let Ok(font) = FontRef::try_from_slice(FONT) else { return };
    let scaled = font.as_scaled(size);
    let [r, g, b] = COLORS[color];
    let dark = (r as u32 + g as u32 + b as u32) > 380;
    let outline = if dark { [0u8, 0, 0] } else { [255u8, 255, 255] };
    let (w, h) = (pix.width() as i32, pix.height() as i32);
    let data = pix.data_mut();
    let mut blend = |x: i32, y: i32, c: [u8; 3], a: f32| {
        if x < 0 || y < 0 || x >= w || y >= h || a <= 0.0 {
            return;
        }
        let i = ((y * w + x) * 4) as usize;
        for k in 0..3 {
            data[i + k] = (data[i + k] as f32 * (1.0 - a) + c[k] as f32 * a).round() as u8;
        }
    };
    let mut glyphs = Vec::new();
    for (line_no, line) in text.lines().enumerate() {
        let mut x = at.x;
        let y = at.y + scaled.ascent() + line_no as f32 * scaled.height() * 1.15;
        let mut last = None;
        for ch in line.chars() {
            let id = font.glyph_id(ch);
            if let Some(prev) = last {
                x += scaled.kern(prev, id);
            }
            glyphs.push(id.with_scale_and_position(size, ab_glyph::point(x, y)));
            x += scaled.h_advance(id);
            last = Some(id);
        }
    }
    let ring = (size / 16.0).max(1.0).round() as i32;
    for pass in 0..2 {
        for glyph in &glyphs {
            let Some(o) = font.outline_glyph(glyph.clone()) else { continue };
            let bb = o.px_bounds();
            o.draw(|gx, gy, cov| {
                let (x, y) = (bb.min.x as i32 + gx as i32, bb.min.y as i32 + gy as i32);
                if pass == 0 {
                    for dy in -ring..=ring {
                        for dx in -ring..=ring {
                            blend(x + dx, y + dy, outline, cov * 0.55);
                        }
                    }
                } else {
                    blend(x, y, [r, g, b], cov);
                }
            });
        }
    }
}

/* ---------------- on screen ---------------- */

pub struct Board<'a, M> {
    pub editor: &'a Editor,
    /// Layout units per picture pixel.
    pub scale: f32,
    pub on_press: fn(Point) -> M,
    pub on_move: fn(Point) -> M,
    pub on_release: M,
}

fn ic(c: usize) -> Color {
    let [r, g, b] = COLORS[c];
    Color::from_rgb8(r, g, b)
}

impl<M: Clone> canvas::Program<M> for Board<'_, M> {
    type State = bool;

    fn update(&self, dragging: &mut bool, event: &canvas::Event, bounds: Rectangle, cursor: mouse::Cursor) -> Option<canvas::Action<M>> {
        let at = |p: Point| Point::new(p.x / self.scale, p.y / self.scale);
        match event {
            canvas::Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                let p = cursor.position_in(bounds)?;
                *dragging = true;
                Some(canvas::Action::publish((self.on_press)(at(p))).and_capture())
            }
            canvas::Event::Mouse(mouse::Event::CursorMoved { position }) if *dragging => {
                let p = Point::new((position.x - bounds.x).clamp(0.0, bounds.width), (position.y - bounds.y).clamp(0.0, bounds.height));
                Some(canvas::Action::publish((self.on_move)(at(p))).and_capture())
            }
            canvas::Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) if *dragging => {
                *dragging = false;
                Some(canvas::Action::publish(self.on_release.clone()).and_capture())
            }
            _ => None,
        }
    }

    fn draw(&self, _: &bool, renderer: &Renderer, _: &Theme, bounds: Rectangle, _: mouse::Cursor) -> Vec<Geometry> {
        let mut frame = Frame::new(renderer, bounds.size());
        let s = self.scale;
        let sp = |p: &Point| Point::new(p.x * s, p.y * s);
        let line = |c: usize, w: f32| Stroke::default().with_color(ic(c)).with_width((w * s).max(1.0)).with_line_cap(canvas::LineCap::Round).with_line_join(canvas::LineJoin::Round);
        for shape in self.editor.shapes.iter().chain(self.editor.current.iter()) {
            match shape {
                Shape::Pen { points, color, width } => {
                    let path = Path::new(|b| {
                        if let Some(f) = points.first() {
                            b.move_to(sp(f));
                            if points.len() == 1 {
                                b.line_to(Point::new(f.x * s + 0.1, f.y * s));
                            }
                            for p in &points[1..] {
                                b.line_to(sp(p));
                            }
                        }
                    });
                    frame.stroke(&path, line(*color, *width));
                }
                Shape::Arrow { from, to, color, width } => {
                    let heads = arrow_head(*from, *to, *width);
                    let path = Path::new(|b| {
                        b.move_to(sp(from));
                        b.line_to(sp(to));
                        for h in &heads {
                            b.move_to(sp(to));
                            b.line_to(sp(h));
                        }
                    });
                    frame.stroke(&path, line(*color, *width));
                }
                Shape::Frame { from, to, color, width } => {
                    let tl = Point::new(from.x.min(to.x) * s, from.y.min(to.y) * s);
                    let size = iced::Size::new((from.x - to.x).abs() * s, (from.y - to.y).abs() * s);
                    frame.stroke(&Path::rectangle(tl, size), line(*color, *width));
                }
                Shape::Text { at, text, color, size } => {
                    frame.fill_text(canvas::Text {
                        content: text.clone(),
                        position: sp(at),
                        color: ic(*color),
                        size: iced::Pixels(size * s),
                        font: crate::style::MANROPE_BOLD,
                        ..canvas::Text::default()
                    });
                }
            }
        }
        vec![frame.into_geometry()]
    }

    fn mouse_interaction(&self, _: &bool, bounds: Rectangle, cursor: mouse::Cursor) -> mouse::Interaction {
        if !cursor.is_over(bounds) {
            return mouse::Interaction::default();
        }
        if self.editor.tool == Tool::Text { mouse::Interaction::Text } else { mouse::Interaction::Crosshair }
    }
}
