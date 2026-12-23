//! Fujin Air's look on the desktop: themes (colours plus a little design:
//! gradients, roundness, glow), Manrope, rounded pills and cards.
//!
//! The chosen theme lives in a global so every style function can read it
//! without threading it through all views.

use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicUsize, Ordering};

use iced::widget::{button, container, scrollable, text_input};
use iced::{Background, Border, Color, Font, Gradient, Radians, Shadow, Theme, Vector, color, font, gradient};

pub const MANROPE: Font = Font::with_name("Manrope");
pub const MANROPE_BOLD: Font = Font { weight: font::Weight::Semibold, ..Font::with_name("Manrope") };

/// One theme: colours and how things are drawn.
#[derive(Clone, Copy)]
pub struct Look {
    /// Stable id, saved in settings.json.
    pub id: &'static str,
    pub name_en: &'static str,
    pub name_de: &'static str,
    pub light: bool,
    pub bg: Color,
    /// Server rail, darker than the rest.
    pub rail: Color,
    pub panel: Color,
    pub card: Color,
    pub hover: Color,
    pub accent: Color,
    pub accent2: Color,
    /// Text on an accent-coloured button.
    pub on_accent: Color,
    pub text: Color,
    pub muted: Color,
    pub danger: Color,
    /// Mentions of me and the "new" line.
    pub pink: Color,
    /// Names of groups without anything new.
    pub soft: Color,
    /// Rail top → bottom.
    pub rail_grad: Option<(Color, Color)>,
    /// Chat/feed background top → bottom.
    pub main_grad: Option<(Color, Color)>,
    /// Corner rounding: 1.0 normal, less = sharper.
    pub round: f32,
    /// Cards get a thin accent border and a soft glow.
    pub glow: bool,
}

pub static LOOKS: [Look; 18] = [
    Look {
        id: "fujin",
        name_en: "Fujin",
        name_de: "Fujin",
        light: false,
        bg: color!(0x0A0614),
        rail: color!(0x07040F),
        panel: color!(0x120A22),
        card: color!(0x1B1030),
        hover: color!(0x24163F),
        accent: color!(0x9B4DFF),
        accent2: color!(0xC4A0FF),
        on_accent: color!(0xFFFFFF),
        text: color!(0xECE6F8),
        muted: color!(0x9A8FB5),
        danger: color!(0xFF5C7A),
        pink: color!(0xFF7AC8),
        soft: color!(0xC9C0DC),
        rail_grad: None,
        main_grad: None,
        round: 1.0,
        glow: false,
    },
    Look {
        id: "aurora",
        name_en: "Aurora",
        name_de: "Polarlicht",
        light: false,
        bg: color!(0x070B18),
        rail: color!(0x050812),
        panel: color!(0x0D1426),
        card: color!(0x142038),
        hover: color!(0x1D2C4D),
        accent: color!(0x2EE6A8),
        accent2: color!(0x7FB8FF),
        on_accent: color!(0x04121F),
        text: color!(0xE6F0FF),
        muted: color!(0x8496B8),
        danger: color!(0xFF5C7A),
        pink: color!(0xFF7AC8),
        soft: color!(0xC2CEE6),
        rail_grad: Some((color!(0x0B3B3A), color!(0x120A30))),
        main_grad: Some((color!(0x0A1426), color!(0x07101C))),
        round: 1.0,
        glow: false,
    },
    Look {
        id: "neon",
        name_en: "Neon night",
        name_de: "Neon-Nacht",
        light: false,
        bg: color!(0x0D0221),
        rail: color!(0x090118),
        panel: color!(0x140632),
        card: color!(0x1C0A45),
        hover: color!(0x2A1262),
        accent: color!(0xFF2E97),
        accent2: color!(0x00E5FF),
        on_accent: color!(0xFFFFFF),
        text: color!(0xF4EAFF),
        muted: color!(0xA592D6),
        danger: color!(0xFF4D6D),
        pink: color!(0xFFD23F),
        soft: color!(0xD6C8F5),
        rail_grad: Some((color!(0x3A0868), color!(0x0D0221))),
        main_grad: Some((color!(0x12042E), color!(0x0D0221))),
        round: 0.45,
        glow: true,
    },
    Look {
        id: "ember",
        name_en: "Ember",
        name_de: "Glut",
        light: false,
        bg: color!(0x140A08),
        rail: color!(0x0E0605),
        panel: color!(0x1E0F0B),
        card: color!(0x2A1510),
        hover: color!(0x3A1E16),
        accent: color!(0xFF7A3D),
        accent2: color!(0xFFB38A),
        on_accent: color!(0x1A0A04),
        text: color!(0xF8E9E2),
        muted: color!(0xB59486),
        danger: color!(0xFF4D4D),
        pink: color!(0xFFC94D),
        soft: color!(0xE2CBC0),
        rail_grad: Some((color!(0x3A1208), color!(0x0E0605))),
        main_grad: None,
        round: 1.0,
        glow: false,
    },
    Look {
        id: "matcha",
        name_en: "Matcha",
        name_de: "Matcha",
        light: false,
        bg: color!(0x0C1410),
        rail: color!(0x07100B),
        panel: color!(0x111D17),
        card: color!(0x182A20),
        hover: color!(0x21392C),
        accent: color!(0x4ADE80),
        accent2: color!(0xA7F3C0),
        on_accent: color!(0x062012),
        text: color!(0xE4F4EA),
        muted: color!(0x88A897),
        danger: color!(0xFF6B6B),
        pink: color!(0xF9D35B),
        soft: color!(0xC3DCCD),
        rail_grad: None,
        main_grad: Some((color!(0x0F1C15), color!(0x0A110D))),
        round: 1.6,
        glow: false,
    },
    Look {
        id: "glacier",
        name_en: "Glacier",
        name_de: "Gletscher",
        light: false,
        bg: color!(0x2E3440),
        rail: color!(0x242933),
        panel: color!(0x3B4252),
        card: color!(0x434C5E),
        hover: color!(0x4C566A),
        accent: color!(0x88C0D0),
        accent2: color!(0x8FBCBB),
        on_accent: color!(0x1E2430),
        text: color!(0xECEFF4),
        muted: color!(0xA9B3C6),
        danger: color!(0xBF616A),
        pink: color!(0xEBCB8B),
        soft: color!(0xD8DEE9),
        rail_grad: None,
        main_grad: None,
        round: 0.8,
        glow: false,
    },
    Look {
        id: "amoled",
        name_en: "Pure black",
        name_de: "Tiefschwarz",
        light: false,
        bg: color!(0x000000),
        rail: color!(0x000000),
        panel: color!(0x080808),
        card: color!(0x121212),
        hover: color!(0x1E1E1E),
        accent: color!(0xB57BFF),
        accent2: color!(0xD9C2FF),
        on_accent: color!(0x000000),
        text: color!(0xF2F2F2),
        muted: color!(0x8E8E8E),
        danger: color!(0xFF5C7A),
        pink: color!(0xFF7AC8),
        soft: color!(0xCFCFCF),
        rail_grad: None,
        main_grad: None,
        round: 1.0,
        glow: false,
    },
    Look {
        id: "sakura",
        name_en: "Sakura",
        name_de: "Kirschblüte",
        light: true,
        bg: color!(0xFFF7FA),
        rail: color!(0xF3D3E0),
        panel: color!(0xFFEEF4),
        card: color!(0xFFFFFF),
        hover: color!(0xF9DCE7),
        accent: color!(0xD63A75),
        accent2: color!(0xA82A63),
        on_accent: color!(0xFFFFFF),
        text: color!(0x2A1520),
        muted: color!(0x86606F),
        danger: color!(0xC9243F),
        pink: color!(0x8B3BD6),
        soft: color!(0x4D3540),
        rail_grad: Some((color!(0xF8C8DA), color!(0xE8D6F5))),
        main_grad: Some((color!(0xFFFAFC), color!(0xFFEFF5))),
        round: 1.5,
        glow: false,
    },
    Look {
        id: "paper",
        name_en: "Paper",
        name_de: "Papier",
        light: true,
        bg: color!(0xF7F5F0),
        rail: color!(0xE7E2D8),
        panel: color!(0xEFEBE3),
        card: color!(0xFFFFFF),
        hover: color!(0xE2DCD0),
        accent: color!(0x5B4BDB),
        accent2: color!(0x4636B8),
        on_accent: color!(0xFFFFFF),
        text: color!(0x1F1D1A),
        muted: color!(0x6F6A60),
        danger: color!(0xC62E3C),
        pink: color!(0xC2307A),
        soft: color!(0x3C3934),
        rail_grad: None,
        main_grad: None,
        round: 0.7,
        glow: false,
    },    Look {
        id: "ocean",
        name_en: "Deep ocean",
        name_de: "Tiefsee",
        light: false,
        bg: color!(0x061520),
        rail: color!(0x041019),
        panel: color!(0x0A1E2E),
        card: color!(0x10293D),
        hover: color!(0x173650),
        accent: color!(0x22B8E8),
        accent2: color!(0x8FE3FF),
        on_accent: color!(0x03141F),
        text: color!(0xE2F4FB),
        muted: color!(0x7FA3B8),
        danger: color!(0xFF5C7A),
        pink: color!(0xFFB547),
        soft: color!(0xBFD8E4),
        rail_grad: Some((color!(0x06334A), color!(0x041019))),
        main_grad: Some((color!(0x08202F), color!(0x061520))),
        round: 1.0,
        glow: false,
    },
    Look {
        id: "sunset",
        name_en: "Sunset",
        name_de: "Abendrot",
        light: false,
        bg: color!(0x170A14),
        rail: color!(0x10060E),
        panel: color!(0x22101D),
        card: color!(0x2E1527),
        hover: color!(0x3D1D34),
        accent: color!(0xFF7A45),
        accent2: color!(0xFFC371),
        on_accent: color!(0x1A0A05),
        text: color!(0xFBEDEA),
        muted: color!(0xB8919F),
        danger: color!(0xFF4D6D),
        pink: color!(0xFF6FB5),
        soft: color!(0xE8CFD6),
        rail_grad: Some((color!(0x5A1E3C), color!(0x1F0A26))),
        main_grad: Some((color!(0x1E0C1A), color!(0x140812))),
        round: 1.2,
        glow: true,
    },
    Look {
        id: "forest",
        name_en: "Forest",
        name_de: "Wald",
        light: false,
        bg: color!(0x0B120D),
        rail: color!(0x070C08),
        panel: color!(0x111C14),
        card: color!(0x17261B),
        hover: color!(0x203424),
        accent: color!(0x7BC96F),
        accent2: color!(0xC6E5A3),
        on_accent: color!(0x0A1A08),
        text: color!(0xE7F2E4),
        muted: color!(0x8FA88F),
        danger: color!(0xF06A6A),
        pink: color!(0xE9B949),
        soft: color!(0xC8D9C5),
        rail_grad: Some((color!(0x163A1E), color!(0x070C08))),
        main_grad: None,
        round: 0.9,
        glow: false,
    },
    Look {
        id: "graphite",
        name_en: "Graphite",
        name_de: "Graphit",
        light: false,
        bg: color!(0x121214),
        rail: color!(0x0C0C0E),
        panel: color!(0x18181B),
        card: color!(0x1F1F23),
        hover: color!(0x2A2A30),
        accent: color!(0xE4E4E7),
        accent2: color!(0xA1A1AA),
        on_accent: color!(0x111113),
        text: color!(0xF4F4F5),
        muted: color!(0x8E8E96),
        danger: color!(0xF87171),
        pink: color!(0xF0ABFC),
        soft: color!(0xD4D4D8),
        rail_grad: None,
        main_grad: None,
        round: 0.35,
        glow: false,
    },
    Look {
        id: "terminal",
        name_en: "Terminal",
        name_de: "Terminal",
        light: false,
        bg: color!(0x020604),
        rail: color!(0x010302),
        panel: color!(0x06100A),
        card: color!(0x0A170F),
        hover: color!(0x102417),
        accent: color!(0x33FF88),
        accent2: color!(0x9CFFC6),
        on_accent: color!(0x021208),
        text: color!(0xCFFFE0),
        muted: color!(0x5FA37A),
        danger: color!(0xFF5555),
        pink: color!(0xFFE066),
        soft: color!(0xA8E6BE),
        rail_grad: None,
        main_grad: None,
        round: 0.15,
        glow: true,
    },
    Look {
        id: "bordeaux",
        name_en: "Bordeaux",
        name_de: "Bordeaux",
        light: false,
        bg: color!(0x14070B),
        rail: color!(0x0E0408),
        panel: color!(0x1E0B12),
        card: color!(0x2A0F19),
        hover: color!(0x3A1623),
        accent: color!(0xE0475E),
        accent2: color!(0xF4A6B4),
        on_accent: color!(0xFFFFFF),
        text: color!(0xF7E6EA),
        muted: color!(0xB08891),
        danger: color!(0xFF6B6B),
        pink: color!(0xFFB86B),
        soft: color!(0xE2C6CD),
        rail_grad: Some((color!(0x4A0F22), color!(0x14070B))),
        main_grad: Some((color!(0x1A0910), color!(0x12060A))),
        round: 1.0,
        glow: false,
    },
    Look {
        id: "lavender",
        name_en: "Lavender",
        name_de: "Lavendel",
        light: true,
        bg: color!(0xF7F4FD),
        rail: color!(0xE3DAF7),
        panel: color!(0xEFE9FB),
        card: color!(0xFFFFFF),
        hover: color!(0xE4DBF6),
        accent: color!(0x7C4DDB),
        accent2: color!(0x5A32B8),
        on_accent: color!(0xFFFFFF),
        text: color!(0x221A33),
        muted: color!(0x6E6388),
        danger: color!(0xC62E4A),
        pink: color!(0xC2307A),
        soft: color!(0x3B3150),
        rail_grad: Some((color!(0xDCCFF7), color!(0xCFE0F7))),
        main_grad: Some((color!(0xFBF9FE), color!(0xF2EDFC))),
        round: 1.3,
        glow: false,
    },
    Look {
        id: "dunes",
        name_en: "Dunes",
        name_de: "Dünen",
        light: true,
        bg: color!(0xFAF4EA),
        rail: color!(0xEBDCC3),
        panel: color!(0xF4EADA),
        card: color!(0xFFFDF8),
        hover: color!(0xEADBC2),
        accent: color!(0xC2672B),
        accent2: color!(0x9A4E1C),
        on_accent: color!(0xFFFFFF),
        text: color!(0x2B2116),
        muted: color!(0x7C6A55),
        danger: color!(0xB8322E),
        pink: color!(0xA8456E),
        soft: color!(0x4A3B2A),
        rail_grad: Some((color!(0xF0D9B5), color!(0xE9CDB0))),
        main_grad: Some((color!(0xFCF8F1), color!(0xF6EDDF))),
        round: 1.1,
        glow: false,
    },
    Look {
        id: "arctic",
        name_en: "Arctic",
        name_de: "Arktis",
        light: true,
        bg: color!(0xF3F8FC),
        rail: color!(0xD8E6F2),
        panel: color!(0xE8F1F8),
        card: color!(0xFFFFFF),
        hover: color!(0xD6E5F1),
        accent: color!(0x1E78C8),
        accent2: color!(0x145A99),
        on_accent: color!(0xFFFFFF),
        text: color!(0x142333),
        muted: color!(0x5E7388),
        danger: color!(0xC72E3E),
        pink: color!(0x8A4BD6),
        soft: color!(0x2E4054),
        rail_grad: Some((color!(0xCFE3F5), color!(0xE2ECF7))),
        main_grad: Some((color!(0xF7FBFE), color!(0xEBF3FA))),
        round: 0.8,
        glow: false,
    },
];

/// Reading backgrounds for the whole app, over the chosen theme (as in the
/// phone app). "red" is the red night light: shades of red on black only.
static READING_LOOKS: [Look; 4] = [
    Look {
        id: "light",
        name_en: "Light",
        name_de: "Hell",
        light: true,
        bg: color!(0xFFFFFF),
        rail: color!(0xE9EBEF),
        panel: color!(0xF4F5F7),
        card: color!(0xFFFFFF),
        hover: color!(0xE3E6EB),
        accent: color!(0x6D28D9),
        accent2: color!(0x5B21B6),
        on_accent: color!(0xFFFFFF),
        text: color!(0x1F2328),
        muted: color!(0x656D76),
        danger: color!(0xC62E3C),
        pink: color!(0xC2307A),
        soft: color!(0x3A4048),
        rail_grad: None,
        main_grad: None,
        round: 1.0,
        glow: false,
    },
    Look {
        id: "sepia",
        name_en: "Sepia",
        name_de: "Sepia",
        light: true,
        bg: color!(0xF4ECD8),
        rail: color!(0xE2D6B9),
        panel: color!(0xECE2C9),
        card: color!(0xFAF4E4),
        hover: color!(0xDFD2B4),
        accent: color!(0x8B4513),
        accent2: color!(0x74390F),
        on_accent: color!(0xFFFFFF),
        text: color!(0x4A382B),
        muted: color!(0x7D6A55),
        danger: color!(0xB3261E),
        pink: color!(0xA8326B),
        soft: color!(0x5B4636),
        rail_grad: None,
        main_grad: None,
        round: 1.0,
        glow: false,
    },
    Look {
        id: "night",
        name_en: "Night",
        name_de: "Nacht",
        light: false,
        bg: color!(0x000000),
        rail: color!(0x000000),
        panel: color!(0x080808),
        card: color!(0x101010),
        hover: color!(0x1E1E1E),
        accent: color!(0x9B6DE0),
        accent2: color!(0xB794F4),
        on_accent: color!(0x000000),
        text: color!(0xC9C9C9),
        muted: color!(0x858585),
        danger: color!(0xE0566F),
        pink: color!(0xDB6BAC),
        soft: color!(0xB0B0B0),
        rail_grad: None,
        main_grad: None,
        round: 1.0,
        glow: false,
    },
    Look {
        id: "red",
        name_en: "Red",
        name_de: "Rot",
        light: false,
        bg: color!(0x000000),
        rail: color!(0x000000),
        panel: color!(0x0C0000),
        card: color!(0x1A0000),
        hover: color!(0x340000),
        accent: color!(0xD00000),
        accent2: color!(0xF00000),
        on_accent: color!(0x000000),
        text: color!(0xFF0000),
        muted: color!(0xC80000),
        danger: color!(0xFF0000),
        pink: color!(0xFF0000),
        soft: color!(0xE00000),
        rail_grad: None,
        main_grad: None,
        round: 1.0,
        glow: false,
    },
];

static CURRENT: AtomicUsize = AtomicUsize::new(0);
/// The chosen theme with an accent colour of one's own; null = as it comes.
static TINTED: AtomicPtr<Look> = AtomicPtr::new(std::ptr::null_mut());

/// Accent colours to put on top of any theme, the same as in the phone app.
pub const ACCENTS: [&str; 8] = ["#9B4DFF", "#F7931A", "#00F0FF", "#00FF66", "#FF2E97", "#FFB000", "#3D8BFF", "#FF3B3B"];

/// "#RRGGBB" as a colour.
pub fn hex(s: &str) -> Option<Color> {
    let digits = s.strip_prefix('#').filter(|d| d.len() == 6 && d.is_ascii())?;
    let v = u32::from_str_radix(digits, 16).ok()?;
    Some(Color::from_rgb8((v >> 16) as u8, (v >> 8) as u8, v as u8))
}

/// Mixes two colours: t = 0 gives `a`, t = 1 gives `b`.
pub fn mix(a: Color, b: Color, t: f32) -> Color {
    let m = |x: f32, y: f32| x + (y - x) * t;
    Color { r: m(a.r, b.r), g: m(a.g, b.g), b: m(a.b, b.b), a: 1.0 }
}

/// Black or white, whichever reads better on `c`.
pub fn readable_on(c: Color) -> Color {
    let lin = |v: f32| if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
    if 0.2126 * lin(c.r) + 0.7152 * lin(c.g) + 0.0722 * lin(c.b) > 0.4 { Color::BLACK } else { Color::WHITE }
}

/// A theme with another accent: the second accent (links, highlights)
/// becomes a shade of it, the text on it black or white.
fn tint(base: &Look, accent: Color) -> Look {
    let accent2 = if base.light { mix(accent, Color::BLACK, 0.25) } else { mix(accent, Color::WHITE, 0.45) };
    Look { accent, accent2, on_accent: readable_on(accent), ..*base }
}
/// 0 = the app's theme, else a reading background (index + 1).
static READING: AtomicUsize = AtomicUsize::new(0);

/// Choose the theme by id (unknown ids fall back to Fujin) and, if wanted,
/// an accent colour of one's own ("#RRGGBB").
pub fn set_look(id: &str, accent: Option<&str>) {
    let at = LOOKS.iter().position(|l| l.id == id).unwrap_or(0);
    CURRENT.store(at, Ordering::Relaxed);
    // Never freed: styles hold `&'static Look`, and a choice is a few bytes.
    let tinted = accent.and_then(hex).map_or(std::ptr::null_mut(), |c| Box::into_raw(Box::new(tint(&LOOKS[at], c))));
    TINTED.store(tinted, Ordering::Release);
}

/// The theme chosen in the settings, whatever the reading background.
pub fn chosen() -> &'static Look {
    // SAFETY: null or a Look leaked in set_look, never changed or freed.
    unsafe { TINTED.load(Ordering::Acquire).as_ref() }.unwrap_or(&LOOKS[CURRENT.load(Ordering::Relaxed)])
}

/// The drum logo in the accent colour (as on the phone: ring and face in the
/// accent, ticks lighter, the skin almost black).
pub fn mark() -> iced::widget::svg::Handle {
    const SVG: &str = include_str!("../assets/images/mark.svg");
    let accent = look().accent;
    let code = |c: Color| {
        let [r, g, b, _] = c.into_rgba8();
        format!("#{r:02X}{g:02X}{b:02X}")
    };
    if code(accent) == "#9B4DFF" {
        return iced::widget::svg::Handle::from_memory(SVG.as_bytes());
    }
    let skin = mix(mix(accent, Color::BLACK, 0.86), color!(0x0A0A0A), 0.3);
    let drawn = SVG.replace("#C4A0FF", &code(mix(accent, Color::WHITE, 0.45))).replace("#160D28", &code(skin)).replace("#9B4DFF", &code(accent));
    iced::widget::svg::Handle::from_memory(drawn.into_bytes())
}

/// Reading background by id; "app" (or anything unknown) = the app's theme.
pub fn set_reading(mode: &str) {
    READING.store(READING_LOOKS.iter().position(|l| l.id == mode).map_or(0, |i| i + 1), Ordering::Relaxed);
}

/// The colours of a reading background, for its preview.
pub fn reading_look(mode: &str) -> &'static Look {
    READING_LOOKS.iter().find(|l| l.id == mode).unwrap_or_else(|| chosen())
}

pub fn look() -> &'static Look {
    match READING.load(Ordering::Relaxed) {
        0 => chosen(),
        i => &READING_LOOKS[i - 1],
    }
}

/// Only red light: no other hue anywhere.
pub fn is_red() -> bool {
    look().id == "red"
}

/* How texts of notes, articles and messages are set (reading options). */

static READ_SIZE: AtomicUsize = AtomicUsize::new(100);
static READ_SERIF: AtomicBool = AtomicBool::new(false);
static READ_WIDE: AtomicBool = AtomicBool::new(false);

pub fn set_text(size: f32, serif: bool, wide: bool) {
    READ_SIZE.store((size * 100.0).round() as usize, Ordering::Relaxed);
    READ_SERIF.store(serif, Ordering::Relaxed);
    READ_WIDE.store(wide, Ordering::Relaxed);
}

/// A text size with the reader's scale.
pub fn read_px(px: f32) -> f32 {
    px * READ_SIZE.load(Ordering::Relaxed) as f32 / 100.0
}

pub fn read_font() -> Font {
    if READ_SERIF.load(Ordering::Relaxed) { Font { family: font::Family::Serif, ..Font::DEFAULT } } else { MANROPE }
}

pub fn read_line() -> iced::widget::text::LineHeight {
    iced::widget::text::LineHeight::Relative(if READ_WIDE.load(Ordering::Relaxed) { 1.65 } else { 1.3 })
}

pub fn bg() -> Color { look().bg }
pub fn rail() -> Color { look().rail }
pub fn panel() -> Color { look().panel }
pub fn hover() -> Color { look().hover }
pub fn lilac() -> Color { look().accent2 }
pub fn text_c() -> Color { look().text }
pub fn muted() -> Color { look().muted }
pub fn danger() -> Color { look().danger }
pub fn pink() -> Color { look().pink }
pub fn soft() -> Color { look().soft }

/// Scaled corner radius.
pub fn r(px: f32) -> f32 {
    if px >= 999.0 { px } else { px * look().round }
}

pub fn theme() -> Theme {
    let l = look();
    Theme::custom(
        l.name_en,
        iced::theme::Palette {
            background: l.bg,
            text: l.text,
            primary: l.accent,
            success: color!(0x4ADE80),
            warning: color!(0xFBBF24),
            danger: l.danger,
        },
    )
}

fn vertical(top: Color, bottom: Color) -> Background {
    Background::Gradient(Gradient::Linear(
        gradient::Linear::new(Radians(std::f32::consts::PI)).add_stop(0.0, top).add_stop(1.0, bottom),
    ))
}

pub fn fill(c: Color) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style { background: Some(Background::Color(c)), ..container::Style::default() }
}

pub fn rail_bg(_: &Theme) -> container::Style {
    let l = look();
    let background = match l.rail_grad {
        Some((a, b)) => vertical(a, b),
        None => Background::Color(l.rail),
    };
    container::Style { background: Some(background), ..container::Style::default() }
}

pub fn main_bg(_: &Theme) -> container::Style {
    let l = look();
    let background = match l.main_grad {
        Some((a, b)) => vertical(a, b),
        None => Background::Color(l.bg),
    };
    container::Style { background: Some(background), ..container::Style::default() }
}

/// Side panels, with a hairline towards the content.
pub fn panel_bg(_: &Theme) -> container::Style {
    container::Style { background: Some(Background::Color(panel())), ..container::Style::default() }
}

/// Headers above chats.
pub fn header_bg(_: &Theme) -> container::Style {
    let l = look();
    container::Style {
        background: Some(Background::Color(l.panel)),
        border: Border { width: 0.0, ..Border::default() },
        shadow: Shadow { color: Color { a: if l.light { 0.08 } else { 0.35 }, ..Color::BLACK }, offset: Vector::new(0.0, 2.0), blur_radius: 6.0 },
        ..container::Style::default()
    }
}

pub fn card(_: &Theme) -> container::Style {
    let l = look();
    container::Style {
        background: Some(Background::Color(l.card)),
        border: Border {
            radius: r(14.0).into(),
            width: if l.glow || l.light { 1.0 } else { 0.0 },
            color: if l.glow { Color { a: 0.45, ..l.accent2 } } else { l.hover },
        },
        shadow: if l.glow {
            Shadow { color: Color { a: 0.35, ..l.accent }, offset: Vector::ZERO, blur_radius: 14.0 }
        } else if l.light {
            Shadow { color: Color { a: 0.08, ..Color::BLACK }, offset: Vector::new(0.0, 2.0), blur_radius: 8.0 }
        } else {
            Shadow::default()
        },
        ..container::Style::default()
    }
}

/// Dialogs: like a card, but always lifted off the page.
pub fn dialog(t: &Theme) -> container::Style {
    let l = look();
    container::Style {
        shadow: Shadow { color: Color { a: if l.glow { 0.5 } else { 0.45 }, ..if l.glow { l.accent } else { Color::BLACK } }, offset: Vector::new(0.0, 8.0), blur_radius: 32.0 },
        border: Border { radius: r(18.0).into(), width: 1.0, color: if l.glow { Color { a: 0.5, ..l.accent2 } } else { l.hover } },
        ..card(t)
    }
}

/// A list row: transparent, highlighted on hover, filled when selected.
pub fn row(selected: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let l = look();
        let bg = match (selected, status) {
            (true, _) => Some(l.hover),
            (false, button::Status::Hovered) => Some(Color { a: 0.6, ..l.hover }),
            _ => None,
        };
        button::Style {
            background: bg.map(Background::Color),
            text_color: if selected { l.text } else { l.muted },
            border: Border {
                radius: r(8.0).into(),
                width: if selected && l.glow { 1.0 } else { 0.0 },
                color: Color { a: 0.5, ..l.accent },
            },
            ..button::Style::default()
        }
    }
}

/// Round server icon in the rail; the selected one turns into a rounded square.
pub fn rail_icon(selected: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let l = look();
        let active = selected || status == button::Status::Hovered;
        button::Style {
            background: Some(Background::Color(if active { l.accent } else { l.card })),
            text_color: if active { l.on_accent } else { l.accent2 },
            border: Border { radius: (if active { 16.0 * l.round.min(1.2) } else { 24.0 }).into(), ..Border::default() },
            shadow: if active && l.glow {
                Shadow { color: Color { a: 0.6, ..l.accent }, offset: Vector::ZERO, blur_radius: 12.0 }
            } else {
                Shadow::default()
            },
            ..button::Style::default()
        }
    }
}

pub fn pill(_: &Theme, status: button::Status) -> button::Style {
    let l = look();
    let bg = match status {
        button::Status::Hovered => l.accent2,
        button::Status::Disabled => l.hover,
        _ => l.accent,
    };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: match status {
            button::Status::Hovered if l.light => Color::WHITE,
            button::Status::Hovered => l.bg,
            // Not on the accent colour here: its text colour could vanish.
            button::Status::Disabled => muted(),
            _ => l.on_accent,
        },
        border: Border { radius: 999.0.into(), ..Border::default() },
        shadow: if l.glow && status != button::Status::Disabled {
            Shadow { color: Color { a: 0.5, ..bg }, offset: Vector::ZERO, blur_radius: 10.0 }
        } else {
            Shadow::default()
        },
        ..button::Style::default()
    }
}

pub fn ghost(_: &Theme, status: button::Status) -> button::Style {
    let l = look();
    button::Style {
        background: (status == button::Status::Hovered).then_some(Background::Color(l.hover)),
        text_color: if status == button::Status::Hovered { l.text } else { l.muted },
        border: Border { radius: 999.0.into(), ..Border::default() },
        ..button::Style::default()
    }
}

/// A tab in the settings window.
pub fn tab(selected: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let l = look();
        let bg = match (selected, status) {
            (true, _) => Some(l.accent),
            (false, button::Status::Hovered) => Some(l.hover),
            _ => None,
        };
        button::Style {
            background: bg.map(Background::Color),
            text_color: if selected { l.on_accent } else { l.muted },
            border: Border { radius: r(10.0).into(), ..Border::default() },
            ..button::Style::default()
        }
    }
}

/// A theme preview tile: framed in the accent when chosen.
pub fn tile(selected: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let l = look();
        button::Style {
            background: Some(Background::Color(if status == button::Status::Hovered { l.hover } else { l.card })),
            text_color: l.text,
            border: Border {
                radius: r(12.0).into(),
                width: if selected { 2.0 } else { 1.0 },
                color: if selected { l.accent } else { l.hover },
            },
            ..button::Style::default()
        }
    }
}

pub fn input(_: &Theme, status: text_input::Status) -> text_input::Style {
    let l = look();
    let focused = matches!(status, text_input::Status::Focused { .. });
    text_input::Style {
        background: Background::Color(l.card),
        border: Border { radius: r(12.0).into(), width: 1.0, color: if focused { l.accent } else { l.hover } },
        icon: l.muted,
        placeholder: l.muted,
        value: l.text,
        selection: Color { a: 0.4, ..l.accent },
    }
}

/// Thin scrollbars that only show their colour when used.
pub fn scrollbar(_: &Theme, status: scrollable::Status) -> scrollable::Style {
    let l = look();
    let (hovered, dragged) = match status {
        scrollable::Status::Hovered { is_vertical_scrollbar_hovered, .. } => (is_vertical_scrollbar_hovered, false),
        scrollable::Status::Dragged { is_vertical_scrollbar_dragged, .. } => (true, is_vertical_scrollbar_dragged),
        scrollable::Status::Active { .. } => (false, false),
    };
    let scroller = if dragged {
        l.accent
    } else if hovered {
        l.accent2
    } else {
        Color { a: 0.55, ..l.hover }
    };
    let rail = scrollable::Rail {
        background: None,
        border: Border::default(),
        scroller: scrollable::Scroller { background: Background::Color(scroller), border: Border { radius: 3.0.into(), ..Border::default() } },
    };
    scrollable::Style {
        container: container::Style::default(),
        vertical_rail: rail,
        horizontal_rail: rail,
        gap: None,
        auto_scroll: scrollable::AutoScroll {
            background: Background::Color(l.card),
            border: Border { radius: 999.0.into(), width: 1.0, color: l.hover },
            shadow: Shadow::default(),
            icon: l.text,
        },
    }
}

/// A stable colour per person (for letters instead of profile pictures).
pub fn person_color(seed: &[u8]) -> Color {
    const COLORS: [Color; 8] = [
        color!(0x9B4DFF),
        color!(0xC4A0FF),
        color!(0xFF7AB6),
        color!(0x5EC8FF),
        color!(0x4ADE80),
        color!(0xFBBF24),
        color!(0xFF8F5C),
        color!(0x7C83FF),
    ];
    if is_red() {
        // Told apart by brightness only.
        return Color { r: 0.7 + 0.3 * (seed.first().copied().unwrap_or(0) % 4) as f32 / 3.0, g: 0.0, b: 0.0, a: 1.0 };
    }
    let c = COLORS[seed.first().copied().unwrap_or(0) as usize % COLORS.len()];
    if look().light {
        // Darker on light backgrounds, so names stay readable.
        Color { r: c.r * 0.7, g: c.g * 0.7, b: c.b * 0.7, a: 1.0 }
    } else {
        c
    }
}

/// The small unread dot on a relay icon.
pub fn dot(_: &Theme) -> container::Style {
    let l = look();
    container::Style {
        background: Some(Background::Color(l.text)),
        border: Border { radius: 5.0.into(), width: 2.0, color: l.rail },
        ..container::Style::default()
    }
}

/// A message that mentions me.
pub fn mention(_: &Theme) -> container::Style {
    let p = pink();
    container::Style {
        background: Some(Background::Color(Color { a: 0.10, ..p })),
        border: Border { radius: r(8.0).into(), width: 1.0, color: Color { a: 0.35, ..p } },
        ..container::Style::default()
    }
}

/// Dims everything behind a card or dialog.
pub fn backdrop(_: &Theme) -> container::Style {
    container::Style { background: Some(Background::Color(Color { a: 0.6, ..color!(0x000000) })), ..container::Style::default() }
}

/// Multi-line fields, like `input`.
pub fn editor(_: &Theme, status: iced::widget::text_editor::Status) -> iced::widget::text_editor::Style {
    let l = look();
    let focused = matches!(status, iced::widget::text_editor::Status::Focused { .. });
    iced::widget::text_editor::Style {
        background: Background::Color(l.card),
        border: Border { radius: r(12.0).into(), width: 1.0, color: if focused { l.accent } else { l.hover } },
        placeholder: l.muted,
        value: l.text,
        selection: Color { a: 0.4, ..l.accent },
    }
}

/// Small swatch of a theme's colour, for the theme picker.
pub fn swatch(c: Color, radius: f32) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(Background::Color(c)),
        border: Border { radius: radius.into(), ..Border::default() },
        ..container::Style::default()
    }
}

/// A round accent colour to pick; the chosen one wears a ring.
pub fn accent_dot(fill: Color, selected: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let ring = if selected {
            look().text
        } else if matches!(status, button::Status::Hovered) {
            look().muted
        } else {
            Color::TRANSPARENT
        };
        button::Style { background: Some(Background::Color(fill)), border: Border { radius: 19.0.into(), width: 2.0, color: ring }, ..button::Style::default() }
    }
}

/// Like `rail_bg` but for any theme (the picker shows all of them).
pub fn preview_bg(l: &'static Look) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(match l.main_grad {
            Some((a, b)) => vertical(a, b),
            None => Background::Color(l.bg),
        }),
        border: Border { radius: (8.0 * l.round).into(), width: 1.0, color: l.hover },
        ..container::Style::default()
    }
}

/* Nostrord-like shell -------------------------------------------------- */

/// Green: online, "public", the call is live.
pub fn good() -> Color {
    if is_red() {
        return look().accent2;
    }
    if look().light { color!(0x15803D) } else { color!(0x4ADE80) }
}

/// A secondary button with a soft filled box (Nostrord's "Join group").
pub fn ghost_box(_: &Theme, status: button::Status) -> button::Style {
    let l = look();
    button::Style {
        background: Some(Background::Color(if status == button::Status::Hovered { l.hover } else { Color { a: 0.7, ..l.hover } })),
        text_color: l.text,
        border: Border { radius: r(10.0).into(), ..Border::default() },
        ..button::Style::default()
    }
}

/// A thin ring in the page colour around stacked avatars.
pub fn ring(_: &Theme) -> container::Style {
    let l = look();
    container::Style { border: Border { radius: 999.0.into(), width: 2.0, color: l.card }, ..container::Style::default() }
}

/// Colours of a group's banner, from its id (stable per group).
fn banner_colors(seed: &[u8]) -> (Color, Color) {
    let a = person_color(seed);
    let b = person_color(&[seed.get(1).copied().unwrap_or(3).wrapping_add(3)]);
    let dark = |c: Color, f: f32| Color { r: c.r * f, g: c.g * f, b: c.b * f, a: 1.0 };
    (dark(a, 0.55), dark(b, 0.35))
}

fn diagonal(a: Color, b: Color) -> Background {
    Background::Gradient(Gradient::Linear(gradient::Linear::new(Radians(2.4)).add_stop(0.0, a).add_stop(1.0, b)))
}

/// The group header in the sidebar: a gradient banner (clickable: group info).
pub fn banner(seed: &[u8]) -> impl Fn(&Theme, button::Status) -> button::Style + use<> {
    let (a, b) = banner_colors(seed);
    move |_, status| button::Style {
        background: Some(diagonal(if status == button::Status::Hovered { Color { a: 0.85, ..a } } else { a }, b)),
        text_color: Color::WHITE,
        border: Border::default(),
        ..button::Style::default()
    }
}

pub fn banner_box(seed: &[u8]) -> impl Fn(&Theme) -> container::Style + use<> {
    let (a, b) = banner_colors(seed);
    move |_| container::Style { background: Some(diagonal(a, b)), border: Border { radius: r(12.0).into(), ..Border::default() }, ..container::Style::default() }
}

pub fn online(_: &Theme) -> container::Style {
    container::Style { background: Some(Background::Color(good())), border: Border { radius: 999.0.into(), width: 2.0, color: panel() }, ..container::Style::default() }
}

pub fn unread_dot(_: &Theme) -> container::Style {
    container::Style { background: Some(Background::Color(look().accent)), border: Border { radius: 999.0.into(), ..Border::default() }, ..container::Style::default() }
}

/// A light box for settings rows and key caps.
pub fn soft_box(_: &Theme) -> container::Style {
    let l = look();
    container::Style { background: Some(Background::Color(Color { a: 0.6, ..l.hover })), border: Border { radius: r(10.0).into(), ..Border::default() }, ..container::Style::default() }
}

pub fn chip_style(c: Color) -> container::Style {
    container::Style { background: Some(Background::Color(Color { a: 0.15, ..c })), border: Border { radius: 999.0.into(), ..Border::default() }, ..container::Style::default() }
}

/// A message being jumped to or found by search.
pub fn flash(_: &Theme) -> container::Style {
    let l = look();
    container::Style {
        background: Some(Background::Color(Color { a: 0.16, ..l.accent })),
        border: Border { radius: r(8.0).into(), width: 1.0, color: Color { a: 0.5, ..l.accent } },
        ..container::Style::default()
    }
}

/// A quoted message above a reply: a bar on the left.
pub fn quote(_: &Theme) -> container::Style {
    let l = look();
    container::Style {
        background: Some(Background::Color(Color { a: 0.45, ..l.hover })),
        border: Border { radius: r(6.0).into(), ..Border::default() },
        ..container::Style::default()
    }
}

/// The hover tool bar on a message (top right, Discord-like).
pub fn toolbar(_: &Theme) -> container::Style {
    let l = look();
    container::Style {
        background: Some(Background::Color(l.card)),
        border: Border { radius: r(8.0).into(), width: 1.0, color: l.hover },
        shadow: Shadow { color: Color { a: 0.25, ..Color::BLACK }, offset: Vector::new(0.0, 2.0), blur_radius: 6.0 },
        ..container::Style::default()
    }
}

/// A level meter bar: green, then yellow, red near clipping.
pub fn meter(level: f32, gate_open: bool) -> impl Fn(&Theme) -> container::Style {
    move |_| {
        let c = if !gate_open { look().muted } else if level > 0.9 { color!(0xF87171) } else if level > 0.7 { color!(0xFBBF24) } else { good() };
        container::Style { background: Some(Background::Color(c)), border: Border { radius: 3.0.into(), ..Border::default() }, ..container::Style::default() }
    }
}

/// A green ring around someone who is speaking in a call.
pub fn speaking(_: &Theme) -> container::Style {
    container::Style { border: Border { radius: 999.0.into(), width: 2.0, color: good() }, ..container::Style::default() }
}

fn solid_pill(c: Color, status: button::Status) -> button::Style {
    let bg = if status == button::Status::Hovered { Color { a: 0.85, ..c } } else { c };
    button::Style { background: Some(Background::Color(bg)), text_color: Color::WHITE, border: Border { radius: 999.0.into(), ..Border::default() }, ..button::Style::default() }
}

pub fn danger_pill(_: &Theme, status: button::Status) -> button::Style {
    solid_pill(color!(0xDC2626), status)
}

pub fn good_pill(_: &Theme, status: button::Status) -> button::Style {
    solid_pill(color!(0x16A34A), status)
}

/// A rounded box around tab buttons (Friends/Saved, home tabs).
pub fn segment(_: &Theme) -> container::Style {
    let l = look();
    container::Style { background: Some(Background::Color(Color { a: 0.8, ..l.hover })), border: Border { radius: r(12.0).into(), ..Border::default() }, ..container::Style::default() }
}

pub fn chip_solid(c: Color) -> container::Style {
    container::Style { background: Some(Background::Color(c)), border: Border { radius: 999.0.into(), ..Border::default() }, ..container::Style::default() }
}

/// A presence dot on an avatar.
pub fn presence(c: Color) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style { background: Some(Background::Color(c)), border: Border { radius: 999.0.into(), width: 2.0, color: panel() }, ..container::Style::default() }
}

/// The big round play/pause button.
pub fn play_button(_: &Theme, status: button::Status) -> button::Style {
    let l = look();
    let bg = if status == button::Status::Hovered { l.accent2 } else { l.accent };
    button::Style {
        background: Some(Background::Color(bg)),
        text_color: l.on_accent,
        border: Border { radius: 999.0.into(), ..Border::default() },
        shadow: Shadow { color: Color { a: 0.35, ..l.accent }, offset: Vector::new(0.0, 2.0), blur_radius: 10.0 },
        ..button::Style::default()
    }
}

/// A round, flat icon button (lights up on hover).
/// A round button floating over a list.
pub fn float_button(_: &Theme, status: button::Status) -> button::Style {
    let hot = matches!(status, button::Status::Hovered | button::Status::Pressed);
    button::Style {
        background: Some(Background::Color(if hot { hover() } else { look().card })),
        text_color: text_c(),
        border: Border { radius: 999.0.into(), width: 1.0, color: if hot { look().accent } else { hover() } },
        shadow: iced::Shadow { color: Color { a: 0.35, ..Color::BLACK }, offset: iced::Vector::new(0.0, 2.0), blur_radius: 8.0 },
        ..button::Style::default()
    }
}

pub fn icon_button(_: &Theme, status: button::Status) -> button::Style {
    let l = look();
    button::Style {
        background: (status == button::Status::Hovered).then_some(Background::Color(Color { a: 0.8, ..l.hover })),
        text_color: l.text,
        border: Border { radius: 999.0.into(), ..Border::default() },
        ..button::Style::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accent_on_top_of_a_theme() {
        for code in ACCENTS {
            assert!(hex(code).is_some(), "{code}");
        }
        assert!(hex("9B4DFF").is_none() && hex("#12345").is_none() && hex("#äöü").is_none());
        let orange = hex("#F7931A").unwrap();
        let l = tint(&LOOKS[0], orange);
        assert_eq!((l.accent, l.bg, l.id), (orange, LOOKS[0].bg, "fujin"));
        assert_ne!(l.accent2, LOOKS[0].accent2);
        assert_eq!(readable_on(hex("#00FF66").unwrap()), Color::BLACK);
        assert_eq!(readable_on(hex("#9B4DFF").unwrap()), Color::WHITE);
    }
}
