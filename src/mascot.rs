//! The Fujin Air mascot: a small wind spirit in pixels, as in the phone app.
//! He trots with the wind blowing past while something loads.
//!
//! Drawn as rows of letters, one per pixel: P body, L light (bag, belt),
//! H horns, K dark, W glint, C cheeks. Every run of the same letter is one
//! rectangle, so both renderers draw him alike, without pictures. He asks for
//! new frames by himself, only while he is on screen and animations are on.

use std::time::{Duration, Instant};

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{self, Quad};
use iced::advanced::widget::{Tree, Widget, tree};
use iced::advanced::{Clipboard, Shell};
use iced::widget::{column, container, text};
use iced::{Alignment, Color, Element, Event, Length, Rectangle, Size, mouse};

use crate::{anim, style};

const COLS: f32 = 18.0;
const ROWS: f32 = 16.0;
/// Room beside him for the wind, in pixels of the figure.
const SIDE: f32 = 12.0;

const BAG: [&str; 4] = ["....LLLLLLLLLL....", "..LLLLLLLLLLLLLL..", ".LLLL........LLLL.", ".LL............LL."];
const BODY: [&str; 10] = [
    ".P..H........H..P.",
    ".P..HH......HH..P.",
    ".PP..PPPPPPPP..PP.",
    "..PPPPPPPPPPPPPP..",
    "...PPPPPPPPPPPP...",
    "...PPPPPPPPPPPP...",
    "...PPPPPPPPPPPP...",
    "...PCCPPKKPPCCP...",
    "...PPPPPPPPPPPP...",
    "....LLLLLLLLLL....",
];
const EYES_OPEN: [&str; 3] = [".....KW....KW.....", ".....KK....KK.....", ".....KK....KK....."];
const EYES_SHUT: [&str; 3] = ["..................", "..................", "....KKK....KKK...."];
const FEET_STAND: [&str; 2] = ["....PPP....PPP....", "....PPP....PPP...."];
const FEET_LEFT: [&str; 2] = ["....PPP....PPP....", "...........PPP...."];
const FEET_RIGHT: [&str; 2] = ["....PPP....PPP....", "....PPP..........."];

/// One trot, and one blink, in seconds.
const TROT: f32 = 0.46;
const BLINK: f32 = 2.6;
const FRAME: Duration = Duration::from_millis(40);

fn mix(a: Color, b: Color, t: f32) -> Color {
    let m = |x: f32, y: f32| x + (y - x) * t;
    Color { r: m(a.r, b.r), g: m(a.g, b.g), b: m(a.b, b.b), a: 1.0 }
}

fn ink(letter: u8, accent: Color) -> Color {
    match letter {
        b'L' => mix(accent, Color::WHITE, 0.45),
        b'H' => mix(accent, Color::WHITE, 0.8),
        b'K' => mix(accent, Color::BLACK, 0.86),
        b'W' => Color::WHITE,
        b'C' => mix(accent, iced::color!(0xFF8AB4), 0.75),
        _ => accent,
    }
}

/// Runs of the same letter in a row: (letter, start, length).
fn runs(row: &str) -> Vec<(u8, usize, usize)> {
    let mut out: Vec<(u8, usize, usize)> = Vec::new();
    for (x, c) in row.bytes().enumerate() {
        if c == b'.' {
            continue;
        }
        match out.last_mut() {
            Some((l, start, n)) if *l == c && *start + *n == x => *n += 1,
            _ => out.push((c, x, 1)),
        }
    }
    out
}

fn wave(t: f32, points: &[(f32, f32)]) -> f32 {
    for w in points.windows(2) {
        if t <= w[1].0 {
            return w[0].1 + (w[1].1 - w[0].1) * (t - w[0].0) / (w[1].0 - w[0].0).max(0.0001);
        }
    }
    points.last().map(|p| p.1).unwrap_or(0.0)
}

struct Mascot {
    /// Width of the figure itself (without the wind).
    width: f32,
}

struct State {
    start: Instant,
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for Mascot {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State { start: Instant::now() })
    }

    fn size(&self) -> Size<Length> {
        let px = self.width / COLS;
        Size::new(Length::Fixed(px * (COLS + 2.0 * SIDE)), Length::Fixed(px * (ROWS + 1.0)))
    }

    fn layout(&mut self, _: &mut Tree, _: &iced::Renderer, limits: &layout::Limits) -> layout::Node {
        let size = <Self as Widget<Message, iced::Theme, iced::Renderer>>::size(self);
        layout::atomic(limits, size.width, size.height)
    }

    fn update(
        &mut self,
        _: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        _: mouse::Cursor,
        _: &iced::Renderer,
        _: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        if let Event::Window(iced::window::Event::RedrawRequested(now)) = event
            && anim::enabled()
            && layout.bounds().intersects(viewport)
        {
            shell.request_redraw_at(*now + FRAME);
        }
    }

    fn draw(&self, tree: &Tree, renderer: &mut iced::Renderer, _: &iced::Theme, _: &renderer::Style, layout: Layout<'_>, _: mouse::Cursor, viewport: &Rectangle) {
        use iced::advanced::Renderer as _;
        let bounds = layout.bounds();
        if !bounds.intersects(viewport) {
            return;
        }
        let moving = anim::enabled();
        let t = tree.state.downcast_ref::<State>().start.elapsed().as_secs_f32();
        let step = if moving { (t / TROT).fract() } else { 0.0 };
        let blink = (t / BLINK).fract();
        let px = self.width / COLS;
        let (left, top) = (bounds.x + SIDE * px, bounds.y + px);
        let accent = style::look().accent;
        let mut fill = |x: f32, y: f32, w: f32, h: f32, c: Color| {
            renderer.fill_quad(Quad { bounds: Rectangle { x, y, width: w, height: h }, ..Quad::default() }, c);
        };

        if moving {
            // The wind he lets out: short lines blowing off to both sides.
            let wind = style::muted();
            let alpha = wave(step, &[(0.0, 0.0), (0.3, 0.9), (1.0, 0.0)]);
            for (i, y) in [3.0, 7.5, 12.0].into_iter().enumerate() {
                let w = if i == 1 { 4.0 } else { 3.0 };
                let gone = step * (4.0 + i as f32);
                let c = Color { a: alpha, ..wind };
                fill(left - (4.0 + gone) * px, top + y * px, w * px, (px * 0.7).max(1.0), c);
                fill(left + (COLS + 1.0 + gone) * px, top + y * px, w * px, (px * 0.7).max(1.0), c);
            }
        }

        let hop = if moving { wave(step, &[(0.0, 0.0), (0.25, -px), (0.5, 0.0), (0.75, -px), (1.0, 0.0)]) } else { 0.0 };
        let top = top + hop;
        // The bag breathes, growing upwards out of his hands.
        let full = if moving { wave(step, &[(0.0, 1.0), (0.5, 0.8), (1.0, 1.0)]) } else { 1.0 };
        let mut layer = |rows: &[&str], row: f32, scale: f32| {
            let bottom = top + (row + rows.len() as f32) * px;
            for (y, line) in rows.iter().enumerate() {
                let at = bottom - (rows.len() - y) as f32 * px * scale;
                for (l, x, n) in runs(line) {
                    // A hair taller, so no seams show between the rows.
                    fill(left + x as f32 * px, at, n as f32 * px, px * scale + 0.15, ink(l, accent));
                }
            }
        };
        layer(&BAG, 0.0, full);
        layer(&BODY, 4.0, 1.0);
        layer(if moving && (0.9..0.96).contains(&blink) { &EYES_SHUT } else { &EYES_OPEN }, 8.0, 1.0);
        let feet = match (moving, step < 0.5) {
            (false, _) => &FEET_STAND,
            (true, true) => &FEET_LEFT,
            (true, false) => &FEET_RIGHT,
        };
        layer(feet, 14.0, 1.0);
    }
}

/// Just him, `width` pixels wide (plus the room for the wind).
pub fn mascot<'a, Message: 'a>(width: f32) -> Element<'a, Message> {
    Element::new(Mascot { width })
}

/// A loading place: the trotting mascot with a line below, centred.
pub fn loading<'a, Message: 'a>(label: impl text::IntoFragment<'a>) -> Element<'a, Message> {
    container(column![mascot(72.0), text(label).size(13).color(style::muted())].spacing(14).align_x(Alignment::Center)).center_x(Length::Fill).padding([36, 12]).into()
}

/// Small, for side columns and dialogs.
pub fn loading_small<'a, Message: 'a>(label: impl text::IntoFragment<'a>) -> Element<'a, Message> {
    container(column![mascot(40.0), text(label).size(12).color(style::muted())].spacing(8).align_x(Alignment::Center)).center_x(Length::Fill).padding([14, 8]).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_fit_the_figure() {
        let all = [&BAG[..], &BODY, &EYES_OPEN, &EYES_SHUT, &FEET_STAND, &FEET_LEFT, &FEET_RIGHT].concat();
        assert!(all.iter().all(|r| r.len() == COLS as usize));
        assert_eq!(runs("..PPK.P"), vec![(b'P', 2, 2), (b'K', 4, 1), (b'P', 6, 1)]);
    }

    #[test]
    fn waves() {
        let w = [(0.0, 0.0), (0.5, 1.0), (1.0, 0.0)];
        assert_eq!(wave(0.0, &w), 0.0);
        assert!((wave(0.25, &w) - 0.5).abs() < 0.001);
        assert_eq!(wave(1.0, &w), 0.0);
    }
}
