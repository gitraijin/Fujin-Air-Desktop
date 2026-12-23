//! Touchpad scrolling that feels like a phone: the list keeps gliding a
//! little after the fingers leave the pad, and at either end it stretches
//! like a spring and snaps back.
//!
//! `kinetic(scrollable)` wraps a vertical scrollable. Touchpads send pixel
//! deltas (Wayland, Windows, macOS) or fractional lines (X11 smooth
//! scrolling); a normal mouse wheel sends whole lines and stays as it was.
//! Neither Linux nor iced add momentum by themselves, so it is done here:
//! the speed of the last movements is kept and, once the events stop,
//! played back with friction as synthetic wheel events (so the scrollable's
//! own `on_scroll` keeps working, e.g. "load older").
//!
//! The release speed is the average over the last ~100 ms of movement, not
//! the last event alone: fingers slow down while lifting, so the last event
//! undersells the flick. A new flick in the same direction while the list
//! still glides adds to the speed, like on a phone.
//!
//! Far down a list, a round arrow at the bottom right leads back to the top
//! (`kinetic`); in a chat, which starts at its end, back to the newest
//! message (`chat`). The Home key does the same.
//!
//! Test hook: `FUJIN_FAKEPAD=1` treats whole wheel lines as touchpad input
//! (Xvfb + xdotool can only send whole lines).

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer;
use iced::advanced::widget::{self, Operation, Tree, Widget, tree};
use iced::advanced::{Clipboard, Shell, overlay};
use iced::mouse::{self, ScrollDelta};
use iced::time::Instant;
use iced::{Element, Event, Length, Point, Rectangle, Size, Vector, window};
use std::collections::VecDeque;
use std::sync::OnceLock;
use std::time::Duration;

/// After this long without touchpad events the fingers are taken to be off.
const RELEASE_MS: u128 = 70;
/// Speed loss per second while gliding (higher = stops sooner).
const FRICTION: f32 = 2.6;
/// Extra constant braking (px/s²), so the slow end of a glide does not crawl.
const BRAKE: f32 = 160.0;
/// Below this speed (px/s) gliding stops.
const MIN_SPEED: f32 = 20.0;
/// The release speed is measured over this much of the last movement.
const WINDOW: Duration = Duration::from_millis(100);
/// Release speed is multiplied by this (a flick should carry a bit further than the fingers went).
const GAIN: f32 = 1.25;
/// Share of a running glide that a new flick in the same direction keeps.
const CARRY: f32 = 0.8;
/// Fastest glide (px/s).
const MAX_SPEED: f32 = 12000.0;
/// A whole-line event this soon after a fractional one is still the touchpad
/// (X11 smooth scrolling sometimes lands on exactly 1.0 or 2.0 lines).
const PAD_MEMORY: Duration = Duration::from_millis(400);
/// How far the content may stretch at an end.
const MAX_STRETCH: f32 = 110.0;
/// Spring of the snap back: stiffness, critically damped.
const SPRING: f32 = 220.0;

pub fn kinetic<'a, Message: 'a>(content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    Element::new(Kinetic { content: content.into(), jump: Jump::Top, lift: 0.0 })
}

/// A list with its own round button in the corner: the arrow sits above it.
pub fn lifted<'a, Message: 'a>(content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    Element::new(Kinetic { content: content.into(), jump: Jump::Top, lift: 54.0 })
}

/// A list that begins at its end (chats): the arrow leads down to the newest.
pub fn chat<'a, Message: 'a>(content: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    Element::new(Kinetic { content: content.into(), jump: Jump::End, lift: 0.0 })
}

/// Where the round arrow leads.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Jump {
    Top,
    End,
}

/// The arrow shows up this far from there.
const JUMP_AFTER: f32 = 900.0;
const JUMP_SIZE: f32 = 42.0;

struct Kinetic<'a, Message> {
    content: Element<'a, Message>,
    jump: Jump,
    /// How much higher the arrow sits (px).
    lift: f32,
}

/// How far (px, positive = up) the list is from where the arrow leads.
fn jump_way(jump: Jump, bounds: Rectangle, content: Rectangle, translation: Vector) -> f32 {
    match jump {
        Jump::Top => translation.y,
        Jump::End => -((content.height - bounds.height).max(0.0) - translation.y).max(0.0),
    }
}

/// Of the way left, how much to go in one frame of `dt` seconds.
fn jump_step(way: f32, dt: f32) -> f32 {
    if way.abs() < 2.0 { way } else { way * (1.0 - (-11.0 * dt).exp()).max(0.02) + way.signum() }
}

#[derive(Default)]
struct State {
    /// Glide speed in pixels per second (positive = towards the top).
    velocity: f32,
    /// Movements of the current gesture: when, and how far.
    samples: VecDeque<(Instant, f32)>,
    /// Glide speed left over from before this gesture, if it went the same way.
    carry: f32,
    /// When the last fractional (= touchpad) scroll event came.
    pad_seen: Option<Instant>,
    /// The touchpad told us the fingers are off (Wayland axis stop).
    lifted: bool,
    last_input: Option<Instant>,
    last_frame: Option<Instant>,
    /// How far the content is pulled past an end (positive = down).
    stretch: f32,
    stretch_speed: f32,
    /// Where the pointer was last seen over the list.
    cursor: Option<Point>,
    /// The arrow is shown.
    far: bool,
    /// On the way there; when the last step was.
    jumping: Option<Instant>,
}

impl State {
    fn animating(&self) -> bool {
        !self.samples.is_empty() || self.velocity.abs() > MIN_SPEED || self.stretch.abs() > 0.3 || self.stretch_speed.abs() > 1.0
    }
}

/// Finds the outermost scrollable: its viewport, content size and offset.
struct Probe(Option<(Rectangle, Rectangle, Vector)>);

impl Operation for Probe {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        if self.0.is_none() {
            operate(self);
        }
    }

    fn scrollable(&mut self, _id: Option<&widget::Id>, bounds: Rectangle, content: Rectangle, translation: Vector, _state: &mut dyn widget::operation::Scrollable) {
        if self.0.is_none() {
            self.0 = Some((bounds, content, translation));
        }
    }
}

fn fake_pad() -> bool {
    static FAKE: OnceLock<bool> = OnceLock::new();
    *FAKE.get_or_init(|| std::env::var_os("FUJIN_FAKEPAD").is_some())
}

/// Touchpad movement in pixels (positive y = towards the top), if this is a
/// touchpad. `pad_recent`: a touchpad event came a moment ago.
fn touchpad_delta(delta: &ScrollDelta, pad_recent: bool) -> Option<f32> {
    match *delta {
        ScrollDelta::Pixels { y, .. } => Some(y),
        // X11 smooth scrolling: fractional lines. Whole lines are a mouse
        // wheel, unless they come in the middle of touchpad movement.
        ScrollDelta::Lines { y, .. } if y != 0.0 && (y.fract() != 0.0 || pad_recent || fake_pad()) => Some(y * 60.0),
        _ => None,
    }
}

/// Speed in px/s over the last `WINDOW` of the samples (positive = up).
fn release_speed(samples: &VecDeque<(Instant, f32)>) -> f32 {
    let Some(&(last, _)) = samples.back() else { return 0.0 };
    let recent: Vec<&(Instant, f32)> = samples.iter().filter(|(t, _)| last.duration_since(*t) <= WINDOW).collect();
    let distance: f32 = recent.iter().map(|(_, dy)| dy).sum();
    let n = recent.len();
    if n < 2 {
        // A single nudge: a small push only.
        return distance * 20.0;
    }
    let span = last.duration_since(recent[0].0).as_secs_f32();
    // Each sample stands for the time since the one before it, so the span
    // covers n-1 intervals; add one more for the first sample.
    // Events that queued up during a slow frame arrive at the same moment:
    // no touchpad sends faster than ~125 per second, so count 8 ms each at least.
    let span = (span * n as f32 / (n - 1) as f32).max(n as f32 * 0.008).max(0.025);
    distance / span
}

impl<Message> Kinetic<'_, Message> {
    /// Whether the list can still move in the direction of `dy` (positive = up).
    fn can_scroll(&mut self, tree: &mut Tree, layout: Layout<'_>, renderer: &iced::Renderer, dy: f32) -> bool {
        let mut probe = Probe(None);
        self.content.as_widget_mut().operate(&mut tree.children[0], layout, renderer, &mut probe);
        let Some((bounds, content, translation)) = probe.0 else { return false };
        let max = (content.height - bounds.height).max(0.0);
        if dy > 0.0 { translation.y > 0.5 } else { translation.y < max - 0.5 }
    }

    #[allow(clippy::too_many_arguments)]
    fn scroll_child(
        &mut self,
        tree: &mut Tree,
        dy: f32,
        at: Point,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let event = Event::Mouse(mouse::Event::WheelScrolled { delta: ScrollDelta::Pixels { x: 0.0, y: dy } });
        self.content.as_widget_mut().update(&mut tree.children[0], &event, layout, mouse::Cursor::Available(at), renderer, clipboard, shell, viewport);
    }

    fn start_jump(&self, tree: &mut Tree, shell: &mut Shell<'_, Message>) {
        let state = tree.state.downcast_mut::<State>();
        state.velocity = 0.0;
        state.samples.clear();
        state.carry = 0.0;
        state.jumping = Some(Instant::now());
        shell.capture_event();
        shell.request_redraw();
    }

    fn way(&mut self, tree: &mut Tree, layout: Layout<'_>, renderer: &iced::Renderer) -> f32 {
        let mut probe = Probe(None);
        self.content.as_widget_mut().operate(&mut tree.children[0], layout, renderer, &mut probe);
        probe.0.map_or(0.0, |(b, c, t)| jump_way(self.jump, b, c, t))
    }

    /// The round arrow's place.
    fn arrow(&self, bounds: Rectangle) -> Rectangle {
        Rectangle { x: bounds.x + bounds.width - JUMP_SIZE - 20.0, y: bounds.y + bounds.height - JUMP_SIZE - 16.0 - self.lift, width: JUMP_SIZE, height: JUMP_SIZE }
    }

    fn draw_arrow(&self, renderer: &mut iced::Renderer, bounds: Rectangle, cursor: mouse::Cursor) {
        use iced::advanced::Renderer as _;
        let at = self.arrow(bounds);
        let l = crate::style::look();
        let hot = cursor.is_over(at);
        renderer.with_layer(bounds, |renderer| {
            renderer.fill_quad(
                renderer::Quad {
                    bounds: at,
                    border: iced::Border { radius: (JUMP_SIZE / 2.0).into(), width: 1.0, color: if hot { l.accent } else { l.hover } },
                    shadow: iced::Shadow { color: iced::Color { a: 0.35, ..iced::Color::BLACK }, offset: Vector::new(0.0, 2.0), blur_radius: 8.0 },
                    ..Default::default()
                },
                if hot { l.accent } else { l.card },
            );
            let icon = if self.jump == Jump::Top { crate::icons::Line::Top } else { crate::icons::Line::Down };
            let mark = Rectangle { x: at.x + 11.0, y: at.y + 11.0, width: JUMP_SIZE - 22.0, height: JUMP_SIZE - 22.0 };
            crate::icons::draw_line(renderer, icon, mark, if hot { l.on_accent } else { l.accent2 });
        });
    }
}

fn shifted(cursor: mouse::Cursor, stretch: f32) -> mouse::Cursor {
    match cursor {
        mouse::Cursor::Available(p) if stretch != 0.0 => mouse::Cursor::Available(Point::new(p.x, p.y - stretch)),
        other => other,
    }
}

impl<Message> Widget<Message, iced::Theme, iced::Renderer> for Kinetic<'_, Message> {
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
        self.content.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.content.as_widget().size_hint()
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &iced::Renderer, limits: &layout::Limits) -> layout::Node {
        self.content.as_widget_mut().layout(&mut tree.children[0], renderer, limits)
    }

    fn operate(&mut self, tree: &mut Tree, layout: Layout<'_>, renderer: &iced::Renderer, operation: &mut dyn Operation) {
        self.content.as_widget_mut().operate(&mut tree.children[0], layout, renderer, operation);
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
        let bounds = layout.bounds();
        if tree.state.downcast_ref::<State>().far
            && matches!(event, Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)))
            && cursor.is_over(self.arrow(bounds))
        {
            self.start_jump(tree, shell);
            return;
        }
        if let Event::Mouse(mouse::Event::CursorMoved { .. }) = event
            && tree.state.downcast_ref::<State>().far
        {
            // The arrow lights up under the pointer.
            shell.request_redraw();
        }
        match event {
            Event::Mouse(mouse::Event::WheelScrolled { delta }) => {
                if cursor.is_over(bounds) {
                    tree.state.downcast_mut::<State>().jumping = None;
                }
                let over = cursor.position_over(bounds);
                let now = Instant::now();
                let pad = {
                    let state = tree.state.downcast_mut::<State>();
                    let recent = state.pad_seen.is_some_and(|t| now.duration_since(t) < PAD_MEMORY);
                    let pad = touchpad_delta(delta, recent);
                    if pad.is_some() && !matches!(delta, ScrollDelta::Lines { y, .. } if y.fract() == 0.0) {
                        state.pad_seen = Some(now);
                    }
                    pad
                };
                let (Some(at), Some(dy)) = (over, pad) else {
                    // Mouse wheel (or not over us): stop any gliding, pass on.
                    let state = tree.state.downcast_mut::<State>();
                    if over.is_some() {
                        state.velocity = 0.0;
                        state.samples.clear();
                        state.carry = 0.0;
                    }
                    let c = shifted(cursor, state.stretch);
                    self.content.as_widget_mut().update(&mut tree.children[0], event, layout, c, renderer, clipboard, shell, viewport);
                    return;
                };
                if dy == 0.0 {
                    // Wayland: the fingers left the pad. Glide right away.
                    let state = tree.state.downcast_mut::<State>();
                    state.lifted = true;
                    shell.capture_event();
                    shell.request_redraw();
                    return;
                }
                let stretch = {
                    let state = tree.state.downcast_mut::<State>();
                    state.cursor = Some(at);
                    let new_gesture = state.lifted || state.last_input.is_none_or(|t| now.duration_since(t).as_millis() > RELEASE_MS);
                    if new_gesture {
                        // Still gliding the same way: the new flick adds to it.
                        state.carry = if state.velocity.signum() == dy.signum() && state.velocity.abs() > MIN_SPEED { state.velocity } else { 0.0 };
                        state.samples.clear();
                        state.lifted = false;
                    }
                    // While the fingers are on the pad the list follows them only.
                    state.velocity = 0.0;
                    state.stretch
                };
                let pulling_back = stretch != 0.0 && dy.signum() != stretch.signum();
                if stretch != 0.0 && !pulling_back || stretch == 0.0 && !self.can_scroll(tree, layout, renderer, dy) {
                    // At an end: stretch, harder the further it goes.
                    let state = tree.state.downcast_mut::<State>();
                    let resist = (1.0 - state.stretch.abs() / MAX_STRETCH).max(0.0) * 0.5;
                    state.stretch = (state.stretch + dy * resist).clamp(-MAX_STRETCH, MAX_STRETCH);
                    state.samples.clear();
                    state.carry = 0.0;
                    state.stretch_speed = 0.0;
                    shell.capture_event();
                } else if pulling_back {
                    let state = tree.state.downcast_mut::<State>();
                    let s = state.stretch + dy;
                    state.stretch = if s.signum() != stretch.signum() { 0.0 } else { s };
                    state.samples.clear();
                    state.carry = 0.0;
                    shell.capture_event();
                } else {
                    self.content.as_widget_mut().update(&mut tree.children[0], event, layout, cursor, renderer, clipboard, shell, viewport);
                    let state = tree.state.downcast_mut::<State>();
                    state.samples.push_back((now, dy));
                    while state.samples.len() > 32 {
                        state.samples.pop_front();
                    }
                    shell.capture_event();
                }
                let state = tree.state.downcast_mut::<State>();
                state.last_input = Some(now);
                state.last_frame = Some(now);
                shell.request_redraw();
            }
            Event::Window(window::Event::RedrawRequested(now)) => {
                let c = shifted(cursor, tree.state.downcast_ref::<State>().stretch);
                self.content.as_widget_mut().update(&mut tree.children[0], event, layout, c, renderer, clipboard, shell, viewport);

                let way = self.way(tree, layout, renderer);
                if let Some(last) = tree.state.downcast_ref::<State>().jumping {
                    let dt = now.saturating_duration_since(last).as_secs_f32().clamp(0.008, 0.05);
                    let step = if crate::anim::enabled() { jump_step(way, dt) } else { way };
                    if way != 0.0 {
                        self.scroll_child(tree, step, bounds.center(), layout, renderer, clipboard, shell, viewport);
                    }
                    let state = tree.state.downcast_mut::<State>();
                    state.jumping = (way.abs() > 1.0 && step != way).then_some(*now);
                    shell.request_redraw();
                }
                let state = tree.state.downcast_mut::<State>();
                state.far = way.abs() > JUMP_AFTER && bounds.width > 200.0 && bounds.height > 200.0;
                if !state.animating() {
                    return;
                }
                let released = state.lifted || state.last_input.is_none_or(|t| now.duration_since(t).as_millis() > RELEASE_MS);
                let dt = state.last_frame.map(|t| now.duration_since(t).as_secs_f32()).unwrap_or(0.016).clamp(0.001, 0.05);
                state.last_frame = Some(*now);
                if !released {
                    shell.request_redraw();
                    return;
                }
                if !state.samples.is_empty() {
                    // Fingers just left: turn the last movement into a glide.
                    let v = release_speed(&state.samples) * GAIN;
                    let carry = if v.signum() == state.carry.signum() { state.carry * CARRY } else { 0.0 };
                    state.velocity = (v + carry).clamp(-MAX_SPEED, MAX_SPEED);
                    state.samples.clear();
                    state.carry = 0.0;
                    state.lifted = false;
                }
                let velocity = state.velocity;
                if velocity.abs() > MIN_SPEED {
                    let dy = velocity * dt;
                    let at = state.cursor.unwrap_or(bounds.center());
                    if self.can_scroll(tree, layout, renderer, dy) {
                        self.scroll_child(tree, dy, at, layout, renderer, clipboard, shell, viewport);
                        let state = tree.state.downcast_mut::<State>();
                        let v = state.velocity * (-FRICTION * dt).exp();
                        let braked = v.abs() - BRAKE * dt;
                        state.velocity = if braked > 0.0 { braked * v.signum() } else { 0.0 };
                    } else {
                        // Ran into an end while gliding: bounce.
                        let state = tree.state.downcast_mut::<State>();
                        state.stretch_speed = (velocity * 0.35).clamp(-1500.0, 1500.0);
                        state.velocity = 0.0;
                    }
                } else {
                    state.velocity = 0.0;
                }
                let state = tree.state.downcast_mut::<State>();
                if state.stretch != 0.0 || state.stretch_speed != 0.0 {
                    // Critically damped spring back to zero.
                    let damping = 2.0 * SPRING.sqrt();
                    let accel = -SPRING * state.stretch - damping * state.stretch_speed;
                    state.stretch_speed += accel * dt;
                    state.stretch = (state.stretch + state.stretch_speed * dt).clamp(-MAX_STRETCH, MAX_STRETCH);
                    if state.stretch.abs() < 0.3 && state.stretch_speed.abs() < 4.0 {
                        state.stretch = 0.0;
                        state.stretch_speed = 0.0;
                    }
                }
                if state.animating() {
                    shell.request_redraw();
                }
            }
            _ => {
                let c = shifted(cursor, tree.state.downcast_ref::<State>().stretch);
                if let Event::Mouse(mouse::Event::ButtonPressed(_)) = event
                    && cursor.is_over(bounds)
                {
                    // A click stops gliding.
                    let state = tree.state.downcast_mut::<State>();
                    state.velocity = 0.0;
                    state.samples.clear();
                    state.carry = 0.0;
                }
                self.content.as_widget_mut().update(&mut tree.children[0], event, layout, c, renderer, clipboard, shell, viewport);
                // Home (End in a chat): the same as the arrow, unless a text field took it.
                if let Event::Keyboard(iced::keyboard::Event::KeyPressed { key: iced::keyboard::Key::Named(key), .. }) = event {
                    use iced::keyboard::key::Named;
                    let wanted = if self.jump == Jump::Top { Named::Home } else { Named::End };
                    if *key == wanted && !shell.is_event_captured() && cursor.is_over(bounds) {
                        self.start_jump(tree, shell);
                    }
                }
            }
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_ref::<State>();
        let stretch = state.stretch;
        let bounds = layout.bounds();
        if stretch.abs() < 0.3 {
            self.content.as_widget().draw(&tree.children[0], renderer, theme, style, layout, cursor, viewport);
            if state.far {
                self.draw_arrow(renderer, bounds, cursor);
            }
            return;
        }
        use iced::advanced::Renderer as _;
        renderer.with_layer(bounds, |renderer| {
            renderer.with_translation(Vector::new(0.0, stretch.round()), |renderer| {
                self.content.as_widget().draw(&tree.children[0], renderer, theme, style, layout, shifted(cursor, stretch), viewport);
            });
        });
    }

    fn mouse_interaction(&self, tree: &Tree, layout: Layout<'_>, cursor: mouse::Cursor, viewport: &Rectangle, renderer: &iced::Renderer) -> mouse::Interaction {
        let state = tree.state.downcast_ref::<State>();
        let stretch = state.stretch;
        if state.far && cursor.is_over(self.arrow(layout.bounds())) {
            return mouse::Interaction::Pointer;
        }
        self.content.as_widget().mouse_interaction(&tree.children[0], layout, shifted(cursor, stretch), viewport, renderer)
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, iced::Theme, iced::Renderer>> {
        self.content.as_widget_mut().overlay(&mut tree.children[0], layout, renderer, viewport, translation)
    }
}
