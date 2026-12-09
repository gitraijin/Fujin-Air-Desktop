//! Small movements: dialogs and menus slide in, pages glide up, the toast
//! drops down. A wrapper lays its content out a little off its place for the
//! first few hundred milliseconds after `start`, asking for new layouts only
//! meanwhile (the view itself is not rebuilt). Off in Settings > Appearance.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer;
use iced::advanced::widget::{tree, Operation, Tree, Widget};
use iced::advanced::{mouse, overlay, Clipboard, Shell};
use iced::{Element, Event, Length, Rectangle, Size, Vector};

static OFF: AtomicBool = AtomicBool::new(false);

pub fn enabled() -> bool {
    !OFF.load(Ordering::Relaxed)
}

pub fn set_enabled(on: bool) {
    OFF.store(!on, Ordering::Relaxed);
}

#[derive(Debug, Clone, Copy)]
pub enum Kind {
    /// Slides up 10 px into place (dialogs, menus, floating windows).
    Pop,
    /// Comes up from 14 px lower (pages).
    Rise,
    /// Comes down from 20 px higher (the toast).
    Drop,
}

impl Kind {
    fn duration(self) -> Duration {
        match self {
            Kind::Pop => Duration::from_millis(190),
            Kind::Rise => Duration::from_millis(230),
            Kind::Drop => Duration::from_millis(260),
        }
    }
}

/// 0 → 1, fast at first and gently at the end.
fn ease(t: f32) -> f32 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

/// How far along an animation that began at `start` is (1 = done or off).
pub fn progress(start: Option<Instant>, kind: Kind) -> f32 {
    match start {
        Some(s) if enabled() => ease(s.elapsed().as_secs_f32() / kind.duration().as_secs_f32()),
        _ => 1.0,
    }
}

/// `content` moving in since `start` (None = still).
pub fn appear<'a, Message: 'a>(content: impl Into<Element<'a, Message>>, start: Option<Instant>, kind: Kind) -> Element<'a, Message> {
    Element::new(Appear { content: content.into(), start, kind })
}

struct Appear<'a, Message> {
    content: Element<'a, Message>,
    start: Option<Instant>,
    kind: Kind,
}

impl<Message> Appear<'_, Message> {
    /// How far the content is moved now.
    fn offset(&self) -> Vector {
        let t = progress(self.start, self.kind);
        if t >= 1.0 {
            return Vector::ZERO;
        }
        match self.kind {
            Kind::Pop => Vector::new(0.0, 10.0 * (1.0 - t)),
            Kind::Rise => Vector::new(0.0, 16.0 * (1.0 - t)),
            Kind::Drop => Vector::new(0.0, -22.0 * (1.0 - t)),
        }
    }
}

// The content is moved by laying it out a little off its place (and laying
// out again each frame while it moves): plain positions, so both renderers
// redraw it cleanly (a drawing transformation left smears in tiny-skia).
impl<Message> Widget<Message, iced::Theme, iced::Renderer> for Appear<'_, Message> {
    fn tag(&self) -> tree::Tag {
        self.content.as_widget().tag()
    }
    fn state(&self) -> tree::State {
        self.content.as_widget().state()
    }
    fn children(&self) -> Vec<Tree> {
        self.content.as_widget().children()
    }
    fn diff(&self, tree: &mut Tree) {
        self.content.as_widget().diff(tree);
    }
    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }
    fn size_hint(&self) -> Size<Length> {
        self.content.as_widget().size_hint()
    }
    fn layout(&mut self, tree: &mut Tree, renderer: &iced::Renderer, limits: &layout::Limits) -> layout::Node {
        let child = self.content.as_widget_mut().layout(tree, renderer, limits);
        let size = child.size();
        layout::Node::with_children(size, vec![child.translate(self.offset())])
    }
    fn operate(&mut self, tree: &mut Tree, layout: Layout<'_>, renderer: &iced::Renderer, operation: &mut dyn Operation) {
        if let Some(child) = layout.children().next() {
            self.content.as_widget_mut().operate(tree, child, renderer, operation);
        }
    }
    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        if let Event::Window(iced::window::Event::RedrawRequested(_)) = event
            && let Some(child) = layout.children().next()
        {
            // Still moving, or the last frame was laid out mid-way: lay out again.
            let off = self.offset();
            let laid = child.position() - layout.position();
            if off != Vector::ZERO || laid != Vector::ZERO {
                shell.invalidate_layout();
                shell.request_redraw();
            }
        }
        if let Some(child) = layout.children().next() {
            self.content.as_widget_mut().update(tree, event, child, cursor, renderer, clipboard, shell, viewport);
        }
    }
    fn mouse_interaction(&self, tree: &Tree, layout: Layout<'_>, cursor: mouse::Cursor, viewport: &Rectangle, renderer: &iced::Renderer) -> mouse::Interaction {
        let Some(child) = layout.children().next() else { return mouse::Interaction::None };
        self.content.as_widget().mouse_interaction(tree, child, cursor, viewport, renderer)
    }
    fn draw(&self, tree: &Tree, renderer: &mut iced::Renderer, theme: &iced::Theme, style: &renderer::Style, layout: Layout<'_>, cursor: mouse::Cursor, viewport: &Rectangle) {
        if let Some(child) = layout.children().next() {
            self.content.as_widget().draw(tree, renderer, theme, style, child, cursor, viewport);
        }
    }
    fn overlay<'b>(&'b mut self, tree: &'b mut Tree, layout: Layout<'b>, renderer: &iced::Renderer, viewport: &Rectangle, translation: Vector) -> Option<overlay::Element<'b, Message, iced::Theme, iced::Renderer>> {
        let child = layout.children().next()?;
        self.content.as_widget_mut().overlay(tree, child, renderer, viewport, translation)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eases_to_one() {
        assert_eq!(ease(0.0), 0.0);
        assert_eq!(ease(1.0), 1.0);
        assert!(ease(0.5) > 0.8);
        assert_eq!(progress(None, Kind::Pop), 1.0);
    }
}
