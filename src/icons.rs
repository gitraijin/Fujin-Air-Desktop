//! Small SVG icons for the player (filled shapes, coloured by the theme).

use iced::widget::svg;
use iced::{Color, Element, Theme};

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
