//! Small SVG icons, coloured by the theme: filled shapes for the player
//! (`Icon`) and round line icons for the rest of the app (`Line`), the same
//! ones as in the phone app.

use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer;
use iced::advanced::widget::{Tree, Widget};
use iced::widget::svg;
use iced::{Color, Element, Length, Rectangle, Size, Theme, mouse};

#[derive(Debug, Clone, Copy)]
pub enum Icon {
    Play,
    Pause,
    Stop,
    Back,
    Forward,
    Volume,
    Mute,
    Close,
    Expand,
    Minimize,
    Shrink,
    Chat,
    Grip,
}

fn path(icon: Icon) -> &'static str {
    match icon {
        Icon::Play => "M8 5.14v13.72a1 1 0 0 0 1.52.85l10.96-6.86a1 1 0 0 0 0-1.7L9.52 4.29A1 1 0 0 0 8 5.14z",
        // Two slim bars: thick ones look heavy at small sizes.
        Icon::Pause => "M7.25 5h2.5a.75.75 0 0 1 .75.75v12.5a.75.75 0 0 1-.75.75h-2.5a.75.75 0 0 1-.75-.75V5.75A.75.75 0 0 1 7.25 5zm7 0h2.5a.75.75 0 0 1 .75.75v12.5a.75.75 0 0 1-.75.75h-2.5a.75.75 0 0 1-.75-.75V5.75A.75.75 0 0 1 14.25 5z",
        Icon::Stop => "M7 6h10a1 1 0 0 1 1 1v10a1 1 0 0 1-1 1H7a1 1 0 0 1-1-1V7a1 1 0 0 1 1-1z",
        // Circular arrows with a gap, like the phone players' "15 s back / 30 s on".
        Icon::Back => "M12 5V2L7 6l5 4V7a6 6 0 1 1-6 6H4a8 8 0 1 0 8-8z",
        Icon::Forward => "M12 5V2l5 4-5 4V7a6 6 0 1 0 6 6h2a8 8 0 1 1-8-8z",
        Icon::Volume => "M3 9v6h4l5 5V4L7 9H3zm13.5 3A4.5 4.5 0 0 0 14 7.97v8.05A4.48 4.48 0 0 0 16.5 12zM14 3.23v2.06a7 7 0 0 1 0 13.42v2.06a9 9 0 0 0 0-17.54z",
        Icon::Mute => "M3 9v6h4l5 5V4L7 9H3zm13.59 3L19 9.59 17.59 8.17 15.17 10.6 12.76 8.17l-1.41 1.42L13.76 12l-2.41 2.41 1.41 1.42 2.41-2.42 2.42 2.42L19 14.41 16.59 12z",
        Icon::Close => "M18.3 5.71 12 12.01l-6.3-6.3-1.42 1.42 6.3 6.3-6.3 6.29 1.42 1.42 6.3-6.3 6.29 6.3 1.42-1.42-6.3-6.29 6.3-6.3z",
        Icon::Expand => "M14 3h7v7h-2V6.41l-5.29 5.3-1.42-1.42L17.59 5H14V3zM5 14h2v3.59l5.29-5.3 1.42 1.42L8.41 19H12v2H3v-9h2v2z",
        Icon::Minimize => "M5 17h14v2.5H5z",
        // The Expand icon turned inwards: leaving the fullscreen.
        Icon::Shrink => "M5 16h3v3h2v-5H5v2zm3-8H5v2h5V5H8v3zm6 11h2v-3h3v-2h-5v5zm2-11V5h-2v5h5V8h-3z",
        Icon::Chat => "M20 2H4a2 2 0 0 0-2 2v18l4-4h14a2 2 0 0 0 2-2V4a2 2 0 0 0-2-2z",
        Icon::Grip => "M9 4a2 2 0 1 1 0 4 2 2 0 0 1 0-4zm6 0a2 2 0 1 1 0 4 2 2 0 0 1 0-4zM9 10a2 2 0 1 1 0 4 2 2 0 0 1 0-4zm6 0a2 2 0 1 1 0 4 2 2 0 0 1 0-4zM9 16a2 2 0 1 1 0 4 2 2 0 0 1 0-4zm6 0a2 2 0 1 1 0 4 2 2 0 0 1 0-4z",
    }
}

/// The icon at `size` pixels in `color`.
pub fn icon<'a, M: 'a>(icon: Icon, size: f32, color: Color) -> Element<'a, M> {
    let doc = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="black" d="{}"/></svg>"#, path(icon));
    svg(svg::Handle::from_memory(doc.into_bytes()))
        .width(size)
        .height(size)
        .style(move |_: &Theme, _| svg::Style { color: Some(color) })
        .into()
}

/// Line icons in a 24 box (round 2.0 stroke), as in Fujin Air on the phone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Line {
    Account,
    Accounts,
    Attach,
    Bell,
    BellOff,
    Bookmark,
    Check,
    ChevronLeft,
    Chat,
    Close,
    Console,
    Copy,
    Deaf,
    Design,
    Down,
    Edit,
    Expand,
    Eye,
    Heart,
    Home,
    Info,
    Key,
    Language,
    Leave,
    Link,
    Live,
    Mail,
    Media,
    Mention,
    Mic,
    MicOff,
    Minus,
    Music,
    Notes,
    People,
    Phone,
    PhoneOff,
    Pin,
    Plus,
    Reactions,
    Read,
    Refresh,
    Relays,
    Reply,
    Repost,
    Save,
    Send,
    Snip,
    Search,
    Settings,
    Shield,
    Sidebar,
    Sound,
    SoundOff,
    Tag,
    Text,
    Thread,
    ThumbUp,
    Top,
    Trash,
    Tray,
    World,
    Zap,
}

/// Each icon as SVG path data (circles written as arcs).
fn line_path(icon: Line) -> &'static str {
    match icon {
        Line::Account => "M8.2 8.5a3.8 3.8 0 1 0 7.6 0a3.8 3.8 0 1 0-7.6 0M4.5 20C5.5 15.5 8.5 13.5 12 13.5C15.5 13.5 18.5 15.5 19.5 20",
        Line::Accounts => "M11.5 7.5a3 3 0 1 0 6 0a3 3 0 1 0-6 0M17 13.2C19.2 13.8 20.6 15.6 21 18M5.6 10a3.4 3.4 0 1 0 6.8 0a3.4 3.4 0 1 0-6.8 0M3 20.5C3.8 16.6 6.1 14.8 9 14.8C11.9 14.8 14.2 16.6 15 20.5",
        Line::Attach => "M19 11.5L12 18.5A4.6 4.6 0 0 1 5.5 12L13 4.5A3.1 3.1 0 0 1 17.4 8.9L10 16.3A1.5 1.5 0 0 1 7.9 14.2L14.5 7.6",
        Line::Check => "M4.5 12.5L10 18L20 6.5",
        Line::Close => "M6 6L18 18M18 6L6 18",
        Line::Copy => "M9 8.5H19.5V20.5H9ZM15 8.5V3.5H4.5V15.5H9",
        Line::Deaf => "M4.5 15V12.5C4.5 8.3 7.8 5 12 5C13.6 5 15 5.5 16.2 6.3M18.6 9C19.2 10.1 19.5 11.2 19.5 12.5V20H16.5V14.5M4.5 14.5H7.5V20H4.5ZM4 20.5L20 4.5",
        Line::Edit => "M4.5 19.5L5.5 15L16 4.5L19.5 8L9 18.5ZM13.5 7L17 10.5",
        Line::Expand => "M14 4.5H19.5V10M19.5 4.5L13.5 10.5M10 19.5H4.5V14M4.5 19.5L10.5 13.5",
        Line::Eye => "M2.8 12C5 8 8.2 6 12 6C15.8 6 19 8 21.2 12C19 16 15.8 18 12 18C8.2 18 5 16 2.8 12ZM9.4 12a2.6 2.6 0 1 0 5.2 0a2.6 2.6 0 1 0-5.2 0",
        Line::Leave => "M14 4.5H5V19.5H14M10 12H20.5M16.5 8L20.5 12L16.5 16",
        Line::MicOff => "M9 9V6.5A3 3 0 0 1 15 6.5V11.5C15 12 14.9 12.5 14.7 12.9M12.3 14.5C10.5 14.5 9 13.2 9 11.5M5.5 11.5A6.5 6.5 0 0 0 16.5 16.2M18.5 11.5C18.5 12.3 18.4 13 18.1 13.7M12 18V21M9 21H15M4 4L20 20",
        Line::Minus => "M5 12H19",
        Line::PhoneOff => "M3.2 13.5C8 8.8 16 8.8 20.8 13.5L19.2 16.3L15.2 14.8V12.6C13.2 12 10.8 12 8.8 12.6V14.8L4.8 16.3Z",
        Line::Save => "M12 4V15M7 10.5L12 15.5L17 10.5M4.5 16V20H19.5V16",
        Line::Send => "M4 5L20.5 12L4 19L6.5 12ZM6.5 12H13",
        Line::Snip => "M4 7a2.6 2.6 0 1 0 5.2 0a2.6 2.6 0 1 0-5.2 0M4 17a2.6 2.6 0 1 0 5.2 0a2.6 2.6 0 1 0-5.2 0M8.8 8.6L20 17M8.8 15.4L20 7",
        Line::Trash => "M4.5 6.5H19.5M9 6.5V4H15V6.5M6.5 6.5L7.5 20.5H16.5L17.5 6.5M10.3 10V17M13.7 10V17",
        Line::Zap => "M13.5 3L5.5 13.5H11.5L10.5 21L18.5 10.5H12.5Z",
        Line::Bell => "M6 16.5V11a6 6 0 0 1 12 0V16.5L19.5 18.5H4.5ZM10 21H14",
        Line::BellOff => "M6 16.5V11a6 6 0 0 1 9.5-4.9M18 11V16.5L19.5 18.5H8M4 20.5L20 4.5",
        Line::Bookmark => "M6.5 3.5H17.5V20.5L12 16L6.5 20.5Z",
        Line::ChevronLeft => "M14.5 5.5L8 12L14.5 18.5",
        Line::Chat => "M4 5.5H20V15.5H11L6.5 19.5V15.5H4Z",
        Line::Console => "M5 7L10 12L5 17M12.5 17.5H19",
        Line::Design => "M12 3.5C7 3.5 3.5 7 3.5 11.5C3.5 16 7 19.5 11 19.5C12.5 19.5 13 18.5 12.5 17.3C12 16 13 15 14.3 15H16.5C18.8 15 20.5 13.3 20.5 11C20.5 6.8 16.8 3.5 12 3.5ZM7.5 11.2H8M11 7.4H11.5M15.4 8.6H15.9",
        Line::Down => "M12 5V19M5.5 12.5L12 19L18.5 12.5",
        Line::Heart => "M12 20C6 15.8 3.5 12.6 3.5 9A4.6 4.6 0 0 1 12 6.6A4.6 4.6 0 0 1 20.5 9C20.5 12.6 18 15.8 12 20Z",
        Line::Home => "M3.5 11L12 4L20.5 11M6 9.5V20H18V9.5M10 20V14.5H14V20",
        Line::Info => "M3.5 12a8.5 8.5 0 1 0 17 0a8.5 8.5 0 1 0-17 0M12 11V16.5M12 7.6V7.8",
        Line::Key => "M4 15.5a4 4 0 1 0 8 0a4 4 0 1 0-8 0M11 12.7L19.5 4.2M16 7.7L19 10.7",
        Line::Language => "M3 6H12M7.5 4V6M5 6C5.5 9 8 12 11 13M10 6C9.5 9 7 12 4 13.5M12.5 20L16.5 10.5L20.5 20M13.8 17H19.2",
        Line::Link => "M10 14A4 4 0 0 0 15.7 14L19 10.7A4 4 0 0 0 13.3 5L11.8 6.5M14 10A4 4 0 0 0 8.3 10L5 13.3A4 4 0 0 0 10.7 19L12.2 17.5",
        Line::Live => "M9.8 12a2.2 2.2 0 1 0 4.4 0a2.2 2.2 0 1 0-4.4 0M8 8C6 10.2 6 13.8 8 16M16 8C18 10.2 18 13.8 16 16M5 5C1.5 8.8 1.5 15.2 5 19M19 5C22.5 8.8 22.5 15.2 19 19",
        Line::Mail => "M3.5 6H20.5V18.5H3.5ZM4 6.8L12 13L20 6.8",
        Line::Media => "M6.5 5H17.5A3 3 0 0 1 20.5 8V16A3 3 0 0 1 17.5 19H6.5A3 3 0 0 1 3.5 16V8A3 3 0 0 1 6.5 5ZM7.4 10a1.6 1.6 0 1 0 3.2 0a1.6 1.6 0 1 0-3.2 0M4.5 17.5L10 13L13.5 16L16 14L20 17",
        Line::Mention => "M8.2 12a3.8 3.8 0 1 0 7.6 0a3.8 3.8 0 1 0-7.6 0M15.8 8.2V13.2A2.4 2.4 0 0 0 20.5 13V12A8.5 8.5 0 1 0 16.8 19",
        Line::Mic => "M9 6.5A3 3 0 0 1 15 6.5V11.5A3 3 0 0 1 9 11.5ZM5.5 11.5A6.5 6.5 0 0 0 18.5 11.5M12 18V21M9 21H15",
        Line::Music => "M4.5 15V12.5C4.5 8.3 7.8 5 12 5C16.2 5 19.5 8.3 19.5 12.5V15M4.5 14.5H7.5V20H4.5ZM16.5 14.5H19.5V20H16.5Z",
        Line::Notes => "M6 3.5H14.5L19 8V20.5H6ZM14 3.5V8.5H19M9 12H16M9 15.5H16",
        Line::People => "M5.8 8.5a3.2 3.2 0 1 0 6.4 0a3.2 3.2 0 1 0-6.4 0M3 19.5C3.8 15.5 6.2 13.5 9 13.5C11.8 13.5 14.2 15.5 15 19.5M13.9 7.5a2.6 2.6 0 1 0 5.2 0a2.6 2.6 0 1 0-5.2 0M16 12.2C18.6 12.2 20.4 14 21 17",
        Line::Phone => "M7.5 3.8L10 8.3L8 10.3C9 12.6 11.4 15 13.7 16L15.7 14L20.2 16.5V19A1.6 1.6 0 0 1 18.5 20.5C11 20 4 13 3.5 5.5A1.6 1.6 0 0 1 5 3.8Z",
        Line::Pin => "M12 14.5V21M7 14.5H17L15.5 11V4.5H8.5V11Z",
        Line::Plus => "M12 5V19M5 12H19",
        Line::Reactions => "M3.5 12a8.5 8.5 0 1 0 17 0a8.5 8.5 0 1 0-17 0M8.5 14C9.5 15.6 10.6 16.2 12 16.2C13.4 16.2 14.5 15.6 15.5 14M9.2 9.5V10M14.8 9.5V10",
        Line::Read => "M12 6.5C10 5 7 4.5 3.5 4.8V18.3C7 18 10 18.5 12 20C14 18.5 17 18 20.5 18.3V4.8C17 4.5 14 5 12 6.5ZM12 6.5V20",
        Line::Refresh => "M19.5 12A7.5 7.5 0 1 1 17 6.4M17.5 3V7H13.5",
        Line::Relays => "M9.8 12a2.2 2.2 0 1 0 4.4 0a2.2 2.2 0 1 0-4.4 0M12 9.8V4M12 14.2V20M10.1 13.1L5 16M13.9 13.1L19 16M10.1 10.9L5 8M13.9 10.9L19 8",
        Line::Reply => "M9.5 6L4 11.5L9.5 17M4.5 11.5H14A6 6 0 0 1 20 17.5V18.5",
        Line::Repost => "M4 12V9.5A3 3 0 0 1 7 6.5H18M15 3.5L18 6.5L15 9.5M20 12V14.5A3 3 0 0 1 17 17.5H6M9 14.5L6 17.5L9 20.5",
        Line::Search => "M4.5 10.5a6 6 0 1 0 12 0a6 6 0 1 0-12 0M15 15L20 20",
        Line::Settings => "M8.8 12a3.2 3.2 0 1 0 6.4 0a3.2 3.2 0 1 0-6.4 0M12 2.8L13.6 5.3L16.5 4.6L17.2 7.5L20 8.6L19.1 11.4L21 13.6L18.7 15.4L19.2 18.3L16.3 18.6L14.8 21.2L12 20L9.2 21.2L7.7 18.6L4.8 18.3L5.3 15.4L3 13.6L4.9 11.4L4 8.6L6.8 7.5L7.5 4.6L10.4 5.3Z",
        Line::Shield => "M12 3.5L19 6V11.5C19 16 16 19.2 12 20.8C8 19.2 5 16 5 11.5V6Z",
        Line::Sidebar => "M6 4.5H18A2.5 2.5 0 0 1 20.5 7V17A2.5 2.5 0 0 1 18 19.5H6A2.5 2.5 0 0 1 3.5 17V7A2.5 2.5 0 0 1 6 4.5ZM9.5 4.5V19.5",
        Line::Sound => "M4 9.5H7.5L12 5.5V18.5L7.5 14.5H4ZM15.5 9C16.8 10.6 16.8 13.4 15.5 15M18.3 6.5C21 9.6 21 14.4 18.3 17.5",
        Line::SoundOff => "M4 9.5H7.5L12 5.5V18.5L7.5 14.5H4ZM16 9.5L21 14.5M21 9.5L16 14.5",
        Line::Tag => "M9.5 4L7.5 20M16.5 4L14.5 20M4.5 9H20M4 15H19.5",
        Line::Text => "M3 18.5L7.5 6.5L12 18.5M4.6 14.5H10.4M14 15.2a2.9 2.9 0 1 0 5.8 0a2.9 2.9 0 1 0-5.8 0M20 11.8V18.5",
        Line::Thread => "M4 4.5H17V12.5H9.5L6.5 15.5V12.5H4ZM9.5 16H13L16.5 19.5V16H20V8",
        Line::ThumbUp => "M4 11H7.5V20H4ZM7.5 11L11.5 3.8A2.2 2.2 0 0 1 13.8 6L13 9.5H18.5A1.8 1.8 0 0 1 20.2 11.8L18.6 18.5A2 2 0 0 1 16.7 20H7.5",
        Line::Top => "M12 19V5M5.5 11.5L12 5L18.5 11.5",
        Line::Tray => "M5 4.5H19A1.5 1.5 0 0 1 20.5 6V15A1.5 1.5 0 0 1 19 16.5H5A1.5 1.5 0 0 1 3.5 15V6A1.5 1.5 0 0 1 5 4.5ZM12 16.5V20M8 20H16",
        Line::World => "M3.5 12a8.5 8.5 0 1 0 17 0a8.5 8.5 0 1 0-17 0M3.5 12H20.5M12 3.5C9.5 6 8.5 9 8.5 12C8.5 15 9.5 18 12 20.5C14.5 18 15.5 15 15.5 12C15.5 9 14.5 6 12 3.5",
    }
}

/// The icon's file, built once: the same handle every frame keeps the
/// renderer's drawn copy.
fn line_handle(icon: Line) -> svg::Handle {
    static MADE: std::sync::Mutex<Vec<(Line, svg::Handle)>> = std::sync::Mutex::new(Vec::new());
    let mut made = MADE.lock().unwrap();
    if let Some((_, h)) = made.iter().find(|(i, _)| *i == icon) {
        return h.clone();
    }
    let doc = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><path fill="none" stroke="black" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" d="{}"/></svg>"#,
        line_path(icon)
    );
    let h = svg::Handle::from_memory(doc.into_bytes());
    made.push((icon, h.clone()));
    h
}

/// A line icon in the colour of the text around it: in a button it follows
/// the button (selected, pointed at) by itself.
pub fn line<'a, M: 'a>(icon: Line, size: f32) -> Element<'a, M> {
    Element::new(LineIcon { icon, size, color: None })
}

/// A line icon in a fixed colour.
pub fn line_in<'a, M: 'a>(icon: Line, size: f32, color: Color) -> Element<'a, M> {
    Element::new(LineIcon { icon, size, color: Some(color) })
}

/// Draws an icon straight away (for widgets that paint their own buttons).
pub fn draw_line(renderer: &mut iced::Renderer, icon: Line, bounds: Rectangle, color: Color) {
    use iced::advanced::svg::{Renderer as _, Svg};
    renderer.draw_svg(Svg::new(line_handle(icon)).color(color), bounds, bounds);
}

struct LineIcon {
    icon: Line,
    size: f32,
    color: Option<Color>,
}

impl<M> Widget<M, Theme, iced::Renderer> for LineIcon {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fixed(self.size), Length::Fixed(self.size))
    }
    fn layout(&mut self, _: &mut Tree, _: &iced::Renderer, limits: &layout::Limits) -> layout::Node {
        layout::atomic(limits, self.size, self.size)
    }
    fn draw(&self, _: &Tree, renderer: &mut iced::Renderer, _: &Theme, style: &renderer::Style, layout: Layout<'_>, _: mouse::Cursor, viewport: &Rectangle) {
        if layout.bounds().intersects(viewport) {
            draw_line(renderer, self.icon, layout.bounds(), self.color.unwrap_or(style.text_color));
        }
    }
}

/// The emoji that texts of the app start with, and the icon shown instead.
const FROM_EMOJI: &[(&str, Line)] = &[
    ("👤", Line::Account),
    ("👥", Line::People),
    ("✉", Line::Mail),
    ("@ ", Line::Mention),
    ("🔔", Line::Bell),
    ("🔕", Line::BellOff),
    ("🔇", Line::SoundOff),
    ("🔊", Line::Sound),
    ("🎙", Line::Mic),
    ("🎤", Line::Mic),
    ("🎧", Line::Music),
    ("🎵", Line::Music),
    ("🌐", Line::World),
    ("🌍", Line::World),
    ("💬", Line::Chat),
    ("🧵", Line::Thread),
    ("💜", Line::Heart),
    ("🔁", Line::Repost),
    ("🔖", Line::Bookmark),
    ("🔗", Line::Link),
    ("↪", Line::Reply),
    ("↩", Line::Reply),
    ("😊", Line::Reactions),
    ("ⓘ", Line::Info),
    ("⚙", Line::Settings),
    ("🖼", Line::Media),
    ("🔑", Line::Key),
    ("🎨", Line::Design),
    ("🖥", Line::Tray),
    ("🛰", Line::Relays),
    ("🛡", Line::Shield),
    ("📖", Line::Read),
    ("📰", Line::Notes),
    ("📞", Line::Phone),
    ("🔴", Line::Live),
    ("🏠", Line::Home),
    ("👍", Line::ThumbUp),
    ("🔍", Line::Search),
    ("📌", Line::Pin),
    ("➕", Line::Plus),
    ("↻", Line::Refresh),
    ("#", Line::Tag),
    ("📋", Line::Copy),
    ("✂", Line::Snip),
    ("⤢", Line::Expand),
    ("🗑", Line::Trash),
    ("⎋", Line::Leave),
    ("➖", Line::Minus),
    ("＋", Line::Plus),
    ("+ ", Line::Plus),
    ("✓", Line::Check),
    ("✕", Line::Close),
    ("✏", Line::Edit),
    ("💾", Line::Save),
    ("⬆", Line::Top),
    ("▲", Line::Top),
    ("▼", Line::Down),
    ("←", Line::ChevronLeft),
    ("↰", Line::ChevronLeft),
    ("➤", Line::Send),
    ("👁", Line::Eye),
    ("⚡", Line::Zap),
    ("📎", Line::Attach),
    ("📵", Line::PhoneOff),
    ("📱", Line::Phone),
    ("◇", Line::Tag),
];

/// "💬 Open thread" → the chat icon and "Open thread".
pub fn split_emoji(label: &str) -> (Option<Line>, &str) {
    for &(e, icon) in FROM_EMOJI {
        if let Some(rest) = label.strip_prefix(e) {
            return (Some(icon), rest.trim_start_matches('\u{fe0f}').trim_start());
        }
    }
    (None, label)
}

/// A text of the app with its leading emoji drawn as a line icon.
pub fn labelled<'a, M: 'a>(label: impl AsRef<str>, size: f32) -> iced::widget::Row<'a, M> {
    labelled_as(label.as_ref(), size, crate::style::MANROPE, None)
}

/// The same in bold (buttons).
pub fn labelled_bold<'a, M: 'a>(label: impl AsRef<str>, size: f32) -> iced::widget::Row<'a, M> {
    labelled_as(label.as_ref(), size, crate::style::MANROPE_BOLD, None)
}

/// The same in a colour of its own.
pub fn labelled_in<'a, M: 'a>(label: impl AsRef<str>, size: f32, color: Color) -> iced::widget::Row<'a, M> {
    labelled_as(label.as_ref(), size, crate::style::MANROPE, Some(color))
}

fn labelled_as<'a, M: 'a>(label: &str, size: f32, font: iced::Font, color: Option<Color>) -> iced::widget::Row<'a, M> {
    let (icon, rest) = split_emoji(label);
    let mut r = iced::widget::Row::new().spacing(size * 0.5).align_y(iced::Alignment::Center);
    if let Some(icon) = icon {
        r = r.push(Element::new(LineIcon { icon, size: (size * 1.2).round(), color }));
    }
    if rest.is_empty() { r } else { r.push(iced::widget::text(rest.to_string()).size(size).font(font).color_maybe(color)) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emoji_become_icons() {
        assert_eq!(split_emoji("💬 Open thread"), (Some(Line::Chat), "Open thread"));
        assert_eq!(split_emoji("🖼\u{fe0f} Picture"), (Some(Line::Media), "Picture"));
        assert_eq!(split_emoji("Plain"), (None, "Plain"));
    }
}
