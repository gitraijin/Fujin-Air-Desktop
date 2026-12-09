//! A one-line text that does not fit scrolls while the pointer rests on it, so
//! the whole name or status can be read (then waits and starts over). Away
//! from the pointer it stands still and is simply cut off.
//!
//! It only redraws while it moves (about 30 times a second) and asks for one
//! wake-up for the next start otherwise: cheap even in long lists.

use std::time::{Duration, Instant};

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{self, Renderer as _};
use iced::advanced::widget::{tree, Operation, Tree, Widget};
use iced::advanced::{mouse, Clipboard, Shell};
use iced::window::RedrawRequest;
use iced::{Element, Event, Length, Rectangle, Size, Vector};

/// Still at the start, then moving, then still at the end.
const WAIT_START: Duration = Duration::from_millis(450);
const WAIT_END: Duration = Duration::from_millis(1800);
/// Pixels per second while moving.
const SPEED: f32 = 32.0;
const FRAME: Duration = Duration::from_millis(33);

pub fn marquee<'a, Message: 'a>(content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    Element::new(Marquee { content: content.into() })
}

struct Marquee<'a, Message> {
    content: Element<'a, Message>,
}

#[derive(Default)]
struct State {
    /// Since when the pointer rests on the text; None = not pointed at.
    start: Option<Instant>,
}

/// How far the text is moved left at `elapsed`, and when the next change is.
fn offset(elapsed: Duration, overflow: f32) -> (f32, Option<Duration>) {
    let moving = Duration::from_secs_f32(overflow / SPEED);
    let cycle = WAIT_START + moving + WAIT_END;
    let t = Duration::from_nanos((elapsed.as_nanos() % cycle.as_nanos().max(1)) as u64);
    if t < WAIT_START {
        (0.0, Some(WAIT_START - t))
    } else if t < WAIT_START + moving {
        ((t - WAIT_START).as_secs_f32() * SPEED, Some(FRAME))
    } else {
        (overflow, Some(cycle - t))
    }
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for Marquee<'_, Message> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Shrink)
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &iced::Renderer, limits: &layout::Limits) -> layout::Node {
        // The text as wide as it wants; this widget as wide as it may be.
        let max = limits.max();
        let child_limits = layout::Limits::new(Size::ZERO, Size::new(f32::INFINITY, max.height));
        let child = self.content.as_widget_mut().layout(&mut tree.children[0], renderer, &child_limits);
        let size = limits.resolve(Length::Fill, Length::Shrink, Size::new(child.size().width.min(max.width), child.size().height));
        layout::Node::with_children(size, vec![child])
    }

    fn operate(&mut self, tree: &mut Tree, layout: Layout<'_>, renderer: &iced::Renderer, operation: &mut dyn Operation) {
        if let Some(child) = layout.children().next() {
            self.content.as_widget_mut().operate(&mut tree.children[0], child, renderer, operation);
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
        let Some(child) = layout.children().next() else { return };
        let overflow = child.bounds().width - layout.bounds().width;
        if overflow > 1.0 {
            let state = tree.state.downcast_mut::<State>();
            let over = cursor.is_over(layout.bounds()) && layout.bounds().intersects(viewport);
            match event {
                Event::Mouse(mouse::Event::CursorMoved { .. } | mouse::Event::CursorLeft) => {
                    if over && state.start.is_none() {
                        state.start = Some(Instant::now());
                        shell.request_redraw();
                    } else if !over && state.start.is_some() {
                        state.start = None;
                        shell.request_redraw();
                    }
                }
                Event::Window(iced::window::Event::RedrawRequested(now)) => {
                    if let Some(start) = state.start {
                        let (_, next) = offset(now.saturating_duration_since(start), overflow);
                        if let Some(next) = next {
                            shell.request_redraw_at(RedrawRequest::At(*now + next));
                        }
                    }
                }
                _ => {}
            }
        }
        self.content.as_widget_mut().update(&mut tree.children[0], event, child, cursor, renderer, clipboard, shell, viewport);
    }

    fn mouse_interaction(&self, tree: &Tree, layout: Layout<'_>, cursor: mouse::Cursor, viewport: &Rectangle, renderer: &iced::Renderer) -> mouse::Interaction {
        let Some(child) = layout.children().next() else { return mouse::Interaction::None };
        self.content.as_widget().mouse_interaction(&tree.children[0], child, cursor, viewport, renderer)
    }

    fn draw(&self, tree: &Tree, renderer: &mut iced::Renderer, theme: &iced::Theme, style: &renderer::Style, layout: Layout<'_>, cursor: mouse::Cursor, viewport: &Rectangle) {
        let Some(child) = layout.children().next() else { return };
        let bounds = layout.bounds();
        let overflow = child.bounds().width - bounds.width;
        if overflow <= 1.0 {
            self.content.as_widget().draw(&tree.children[0], renderer, theme, style, child, cursor, viewport);
            return;
        }
        let state = tree.state.downcast_ref::<State>();
        let dx = state.start.map_or(0.0, |s| offset(s.elapsed(), overflow).0);
        renderer.with_layer(bounds, |renderer| {
            renderer.with_translation(Vector::new(-dx, 0.0), |renderer| {
                let shown = Rectangle { x: viewport.x + dx, ..*viewport };
                self.content.as_widget().draw(&tree.children[0], renderer, theme, style, child, cursor, &shown);
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phases() {
        assert_eq!(offset(Duration::from_millis(100), 64.0).0, 0.0);
        let (mid, next) = offset(WAIT_START + Duration::from_secs(1), 64.0);
        assert!((mid - SPEED).abs() < 0.5 && next == Some(FRAME));
        assert_eq!(offset(WAIT_START + Duration::from_secs(2) + Duration::from_millis(100), 64.0).0, 64.0);
    }
}
