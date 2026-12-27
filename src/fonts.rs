//! Colour emoji the text renderer can draw, on every system.
//!
//! The renderer (cosmic-text with swash) draws bitmap emoji (CBDT) reliably,
//! but not the COLRv1 vector emoji that Fedora and others ship as "Noto
//! Color Emoji" (they come out blank). The bitmap version of that font ships
//! with the app and takes the system font's place:
//!
//! - Linux: the system "Noto Color Emoji" faces are removed, ours is loaded.
//! - Windows: the renderer looks for emoji only in "Segoe UI Emoji", whose
//!   colour format it may not draw. Our font is renamed to that family (in
//!   memory) and the system face removed, so emoji are always the bitmaps.

use iced::advanced::graphics::text::{cosmic_text::fontdb, font_system};

const EMOJI: &[u8] = include_bytes!("../assets/fonts/NotoColorEmoji.ttf");

/// The family name the renderer's emoji fallback asks for on this system.
fn emoji_family() -> &'static str {
    if cfg!(windows) { "Segoe UI Emoji" } else { "Noto Color Emoji" }
}

pub fn use_bitmap_emoji() {
    let Ok(mut fonts) = font_system().write() else { return };
    let db = fonts.raw().db_mut();
    let system: Vec<fontdb::ID> = db
        .faces()
        .filter(|f| !matches!(f.source, fontdb::Source::Binary(_)))
        .filter(|f| f.families.iter().any(|(name, _)| name == emoji_family()))
        .map(|f| f.id)
        .collect();
    for id in system {
        db.remove_face(id);
    }
    if cfg!(windows) {
        if let Some(renamed) = rename_family(EMOJI, emoji_family()) {
            fonts.load_font(std::borrow::Cow::Owned(renamed));
        }
    } else {
        fonts.load_font(std::borrow::Cow::Borrowed(EMOJI));
    }
}

/// The reading option "Serif" needs a real one: the renderer's own guess
/// (Times New Roman) is missing on most Linux systems, and it then takes any
/// font at all. The first of these that is installed with a bold face of its
/// own (a variable font counts as regular only, bold words would switch font).
pub fn use_real_serif() {
    const SERIFS: [&str; 9] =
        ["Noto Serif", "Georgia", "Source Serif 4", "Libertinus Serif", "Liberation Serif", "DejaVu Serif", "Cambria", "Times New Roman", "FreeSerif"];
    let Ok(mut fonts) = font_system().write() else { return };
    let db = fonts.raw().db_mut();
    let has = |s: &str, weight| db.faces().any(|f| f.weight == weight && f.families.iter().any(|(name, _)| name == s));
    let found = SERIFS.into_iter().find(|s| has(s, fontdb::Weight::NORMAL) && has(s, fontdb::Weight::BOLD));
    if let Some(name) = found {
        db.set_serif_family(name);
    }
}

fn u16_at(data: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(data.get(at..at + 2)?.try_into().ok()?))
}

fn u32_at(data: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(data.get(at..at + 4)?.try_into().ok()?))
}

/// A copy of a TrueType font whose `name` table says `family`: a new name
/// table is appended and the table directory points to it.
pub fn rename_family(font: &[u8], family: &str) -> Option<Vec<u8>> {
    let tables = u16_at(font, 4)? as usize;
    let record = (0..tables).map(|i| 12 + i * 16).find(|&at| font.get(at..at + 4) == Some(b"name"))?;

    // Names for Windows (platform 3, Unicode BMP, US English), in UTF-16BE.
    let postscript: String = family.chars().filter(|c| !c.is_whitespace()).collect();
    let names: [(u16, &str); 4] = [(1, family), (2, "Regular"), (4, family), (6, &postscript)];
    let mut strings: Vec<u8> = Vec::new();
    let mut records: Vec<u8> = Vec::new();
    for (id, value) in names {
        let encoded: Vec<u8> = value.encode_utf16().flat_map(|u| u.to_be_bytes()).collect();
        for field in [3u16, 1, 0x0409, id, encoded.len() as u16, strings.len() as u16] {
            records.extend_from_slice(&field.to_be_bytes());
        }
        strings.extend_from_slice(&encoded);
    }
    let mut table = Vec::new();
    table.extend_from_slice(&0u16.to_be_bytes()); // format 0
    table.extend_from_slice(&(names.len() as u16).to_be_bytes());
    table.extend_from_slice(&((6 + records.len()) as u16).to_be_bytes());
    table.extend_from_slice(&records);
    table.extend_from_slice(&strings);

    let mut out = font.to_vec();
    while !out.len().is_multiple_of(4) {
        out.push(0);
    }
    let offset = out.len() as u32;
    out.extend_from_slice(&table);
    while !out.len().is_multiple_of(4) {
        out.push(0);
    }
    let checksum = table.chunks(4).fold(0u32, |sum, c| {
        let mut word = [0u8; 4];
        word[..c.len()].copy_from_slice(c);
        sum.wrapping_add(u32::from_be_bytes(word))
    });
    out[record + 4..record + 8].copy_from_slice(&checksum.to_be_bytes());
    out[record + 8..record + 12].copy_from_slice(&offset.to_be_bytes());
    out[record + 12..record + 16].copy_from_slice(&(table.len() as u32).to_be_bytes());
    let _ = u32_at(font, 0)?; // a font at all
    Some(out)
}

/// Fedora's Noto Sans CJK is a variable font that registers with one weight
/// only, Thin. The text engine wants an exact match, skips it and takes Droid
/// Sans Fallback, which has no Korean syllables: Korean fell apart into single
/// letters. So the Korean face is registered with the app's weights as well.
///
/// Only the Korean one: harfrust 0.3.2 can take the width of glyphs
/// 0x7F00–0x7FFF for 0 (its empty cache slots look like them), and some Han
/// characters sit there, no Korean syllable does. For the same reason Droid
/// comes first at each weight: Han and kana keep the font they had.
pub fn use_variable_korean() {
    let Ok(mut fonts) = font_system().write() else { return };
    let db = fonts.raw().db_mut();
    for (family, only) in [("Droid Sans Fallback", fontdb::Weight::NORMAL), ("Noto Sans CJK KR", fontdb::Weight::THIN)] {
        let have: Vec<fontdb::FaceInfo> = db.faces().filter(|f| f.families.iter().any(|(n, _)| n == family)).cloned().collect();
        // Several weights: separate files, nothing to do.
        let [face] = have.as_slice() else { continue };
        if face.weight != only {
            continue;
        }
        for weight in [400, 600, 700].map(fontdb::Weight).into_iter().filter(|w| *w != only) {
            db.push_face_info(fontdb::FaceInfo { weight, ..face.clone() });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use iced::advanced::graphics::text::cosmic_text::{Attrs, Buffer, Family, Metrics, Shaping, Weight};

    #[test]
    fn renamed_font_is_found_by_its_new_family() {
        let renamed = rename_family(EMOJI, "Segoe UI Emoji").expect("renamed");
        let mut db = fontdb::Database::new();
        db.load_font_data(renamed.clone());
        let families: Vec<String> = db.faces().flat_map(|f| f.families.iter().map(|(n, _)| n.clone())).collect();
        assert_eq!(families, vec!["Segoe UI Emoji".to_string()]);
        // The colour bitmaps (CBDT/CBLC tables) are untouched.
        let tables = u16_at(&renamed, 4).unwrap() as usize;
        let tags: Vec<&[u8]> = (0..tables).map(|i| &renamed[12 + i * 16..16 + i * 16]).collect();
        assert!(tags.contains(&b"CBDT".as_slice()) && tags.contains(&b"CBLC".as_slice()));
    }

    /// One glyph per syllable, and no two characters on top of each other
    /// (whatever fonts this computer has; nothing to check without the font).
    #[test]
    fn korean_syllables_stay_whole() {
        use_variable_korean();
        let mut fonts = font_system().write().unwrap();
        let raw = fonts.raw();
        let has = |name: &str| raw.db().faces().any(|f| f.families.iter().any(|(n, _)| n == name));
        if !has("Noto Sans CJK KR") {
            return;
        }
        let texts: &[&str] = if has("Droid Sans Fallback") { &["한국어", "설정", "背景", "日本語"] } else { &["한국어", "설정"] };
        for weight in [400, 600, 700] {
            for text in texts {
                let mut b = Buffer::new(raw, Metrics::new(16.0, 20.0));
                b.set_text(raw, text, &Attrs::new().family(Family::Name("Manrope")).weight(Weight(weight)), Shaping::Advanced, None);
                b.shape_until_scroll(raw, false);
                let widths: Vec<f32> = b.layout_runs().flat_map(|r| r.glyphs.iter().map(|g| g.w).collect::<Vec<_>>()).collect();
                assert_eq!(widths.len(), text.chars().count(), "{text} at {weight}: {widths:?}");
                assert!(widths.iter().all(|w| *w > 8.0), "{text} at {weight}: {widths:?}");
            }
        }
    }
}
