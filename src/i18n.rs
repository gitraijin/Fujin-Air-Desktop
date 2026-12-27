//! App languages: the same 21 as in the phone apps.
//!
//! Texts are written in the code as `tr("English", "Deutsch")`; the other
//! languages come from i18n/<code>.json (English text → translation), built
//! into the binary. A missing translation shows the English text.
//! `scripts/i18n_extract.py` lists texts that still need translating.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::OnceLock;

/// Code and the language's own name, in picker order.
pub const LANGS: [(&str, &str); 21] = [
    ("en", "English"),
    ("de", "Deutsch"),
    ("es", "Español"),
    ("fr", "Français"),
    ("it", "Italiano"),
    ("pt", "Português"),
    ("nl", "Nederlands"),
    ("sv", "Svenska"),
    ("pl", "Polski"),
    ("cs", "Čeština"),
    ("hr", "Hrvatski"),
    ("ru", "Русский"),
    ("uk", "Українська"),
    ("el", "Ελληνικά"),
    ("tr", "Türkçe"),
    ("id", "Bahasa Indonesia"),
    ("vi", "Tiếng Việt"),
    ("ja", "日本語"),
    ("ko", "한국어"),
    ("zh", "简体中文"),
    ("hi", "हिन्दी"),
];

const FILES: [(&str, &str); 19] = [
    ("es", include_str!("../i18n/es.json")),
    ("fr", include_str!("../i18n/fr.json")),
    ("it", include_str!("../i18n/it.json")),
    ("pt", include_str!("../i18n/pt.json")),
    ("nl", include_str!("../i18n/nl.json")),
    ("sv", include_str!("../i18n/sv.json")),
    ("pl", include_str!("../i18n/pl.json")),
    ("cs", include_str!("../i18n/cs.json")),
    ("hr", include_str!("../i18n/hr.json")),
    ("ru", include_str!("../i18n/ru.json")),
    ("uk", include_str!("../i18n/uk.json")),
    ("el", include_str!("../i18n/el.json")),
    ("tr", include_str!("../i18n/tr.json")),
    ("id", include_str!("../i18n/id.json")),
    ("vi", include_str!("../i18n/vi.json")),
    ("ja", include_str!("../i18n/ja.json")),
    ("ko", include_str!("../i18n/ko.json")),
    ("zh", include_str!("../i18n/zh.json")),
    ("hi", include_str!("../i18n/hi.json")),
];

static CURRENT: AtomicUsize = AtomicUsize::new(usize::MAX);

/// The system's language, if the app has it (else English).
fn system() -> usize {
    let tag = ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty() && v != "C" && v != "POSIX"))
        .or_else(sys_locale::get_locale)
        .unwrap_or_default()
        .to_lowercase();
    from_tag(&tag)
}

/// "hr_hr.utf-8" or "hr-hr" → the language's place in the list. Older
/// systems still say "in" for Indonesian.
fn from_tag(tag: &str) -> usize {
    let lang = match tag.split(['-', '_', '.', '@']).next().unwrap_or_default() {
        "in" => "id",
        l => l,
    };
    LANGS.iter().position(|(c, _)| *c == lang).unwrap_or(0)
}

/// Sets the language by code; None or an unknown code = the system's.
pub fn set(code: Option<&str>) {
    let i = code.and_then(|c| LANGS.iter().position(|(l, _)| *l == c)).unwrap_or_else(system);
    CURRENT.store(i, Ordering::Relaxed);
}

fn index() -> usize {
    let i = CURRENT.load(Ordering::Relaxed);
    if i == usize::MAX {
        let s = system();
        CURRENT.store(s, Ordering::Relaxed);
        s
    } else {
        i
    }
}

/// The code of the language in use ("en", "de", …).
pub fn code() -> &'static str {
    LANGS[index()].0
}

fn table(code: &str) -> Option<&'static HashMap<&'static str, &'static str>> {
    static TABLES: OnceLock<HashMap<&'static str, HashMap<&'static str, &'static str>>> = OnceLock::new();
    TABLES
        .get_or_init(|| {
            FILES
                .iter()
                .map(|(c, json)| {
                    let map: HashMap<String, String> = serde_json::from_str(json).unwrap_or_default();
                    let map = map.into_iter().map(|(k, v)| (&*Box::leak(k.into_boxed_str()), &*Box::leak(v.into_boxed_str()))).collect();
                    (*c, map)
                })
                .collect()
        })
        .get(code)
}

/// A text in the language in use.
pub fn tr(en: &'static str, de: &'static str) -> &'static str {
    match code() {
        "en" => en,
        "de" => de,
        c => table(c).and_then(|t| t.get(en).copied()).unwrap_or(en),
    }
}

/// Short month names (1 = January).
fn month(m: u32) -> &'static str {
    let i = (m.clamp(1, 12) - 1) as usize;
    let names: [&str; 12] = match code() {
        "de" => ["Jan.", "Feb.", "März", "Apr.", "Mai", "Juni", "Juli", "Aug.", "Sep.", "Okt.", "Nov.", "Dez."],
        "es" => ["ene", "feb", "mar", "abr", "may", "jun", "jul", "ago", "sept", "oct", "nov", "dic"],
        "fr" => ["janv.", "févr.", "mars", "avr.", "mai", "juin", "juil.", "août", "sept.", "oct.", "nov.", "déc."],
        "it" => ["gen", "feb", "mar", "apr", "mag", "giu", "lug", "ago", "set", "ott", "nov", "dic"],
        "pt" => ["jan", "fev", "mar", "abr", "mai", "jun", "jul", "ago", "set", "out", "nov", "dez"],
        "ru" => ["янв.", "февр.", "мар.", "апр.", "мая", "июн.", "июл.", "авг.", "сент.", "окт.", "нояб.", "дек."],
        "el" => ["Ιαν", "Φεβ", "Μαρ", "Απρ", "Μαΐ", "Ιουν", "Ιουλ", "Αυγ", "Σεπ", "Οκτ", "Νοε", "Δεκ"],
        "nl" => ["jan", "feb", "mrt", "apr", "mei", "jun", "jul", "aug", "sep", "okt", "nov", "dec"],
        "sv" => ["jan.", "feb.", "mars", "apr.", "maj", "juni", "juli", "aug.", "sep.", "okt.", "nov.", "dec."],
        "pl" => ["sty", "lut", "mar", "kwi", "maj", "cze", "lip", "sie", "wrz", "paź", "lis", "gru"],
        "cs" => ["led", "úno", "bře", "dub", "kvě", "čvn", "čvc", "srp", "zář", "říj", "lis", "pro"],
        "hr" => ["sij", "velj", "ožu", "tra", "svi", "lip", "srp", "kol", "ruj", "lis", "stu", "pro"],
        "uk" => ["січ.", "лют.", "бер.", "квіт.", "трав.", "черв.", "лип.", "серп.", "вер.", "жовт.", "лист.", "груд."],
        "tr" => ["Oca", "Şub", "Mar", "Nis", "May", "Haz", "Tem", "Ağu", "Eyl", "Eki", "Kas", "Ara"],
        "id" => ["Jan", "Feb", "Mar", "Apr", "Mei", "Jun", "Jul", "Agu", "Sep", "Okt", "Nov", "Des"],
        "hi" => ["जन॰", "फ़र॰", "मार्च", "अप्रैल", "मई", "जून", "जुल॰", "अग॰", "सित॰", "अक्टू॰", "नव॰", "दिस॰"],
        "vi" => ["thg 1", "thg 2", "thg 3", "thg 4", "thg 5", "thg 6", "thg 7", "thg 8", "thg 9", "thg 10", "thg 11", "thg 12"],
        _ => ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"],
    };
    names[i]
}

/// "10 Nov", "10. Nov.", "11月10日" (with the year if asked).
pub fn date(d: chrono::NaiveDate, year: bool) -> String {
    use chrono::Datelike;
    let (y, m, day) = (d.year(), d.month(), d.day());
    match (code(), year) {
        ("ja" | "zh", false) => format!("{m}月{day}日"),
        ("ja" | "zh", true) => format!("{y}年{m}月{day}日"),
        ("ko", false) => format!("{m}월 {day}일"),
        ("ko", true) => format!("{y}년 {m}월 {day}일"),
        ("hr", true) => format!("{day}. {} {y}.", month(m)),
        ("vi", true) => format!("{day} {}, {y}", month(m)),
        ("de" | "cs" | "hr", false) => format!("{day}. {}", month(m)),
        ("de" | "cs", true) => format!("{day}. {} {y}", month(m)),
        (_, false) => format!("{day} {}", month(m)),
        (_, true) => format!("{day} {} {y}", month(m)),
    }
}

/// Date and time in numbers, the way the language writes them.
pub fn date_time(t: &chrono::DateTime<chrono::Local>) -> String {
    t.format(match code() {
        "en" => "%b %d, %Y %H:%M",
        "de" | "ru" | "uk" | "pl" | "cs" | "tr" => "%d.%m.%Y %H:%M",
        "hr" => "%d.%m.%Y. %H:%M",
        "nl" => "%d-%m-%Y %H:%M",
        "sv" => "%Y-%m-%d %H:%M",
        "ko" => "%Y. %m. %d. %H:%M",
        "ja" | "zh" => "%Y/%m/%d %H:%M",
        _ => "%d/%m/%Y %H:%M",
    })
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_parse() {
        for (c, json) in FILES {
            let map: Result<HashMap<String, String>, _> = serde_json::from_str(json);
            assert!(map.is_ok(), "{c}.json does not parse");
        }
    }

    /// One test for everything that switches the global language (tests run in parallel).
    #[test]
    fn switching() {
        set(Some("el"));
        assert_eq!(tr("__no such text__", "x"), "__no such text__");
        set(Some("de"));
        assert_eq!(tr("Yes", "Ja"), "Ja");
        let d = chrono::NaiveDate::from_ymd_opt(2026, 12, 8).unwrap();
        set(Some("ja"));
        assert_eq!(date(d, false), "12月8日");
        set(Some("de"));
        assert_eq!(date(d, true), "8. Dez. 2026");
        set(Some("hr"));
        assert_eq!(tr("Yes", "Ja"), "Da");
        assert_eq!(date(d, true), "8. pro 2026.");
        set(Some("ko"));
        assert_eq!(date(d, true), "2026년 12월 8일");
        set(Some("vi"));
        assert_eq!(date(d, true), "8 thg 12, 2026");
        set(Some("en"));
        assert_eq!(date(d, false), "8 Dec");
    }

    #[test]
    fn system_language() {
        let code = |tag| LANGS[from_tag(tag)].0;
        assert_eq!(code("hr_hr.utf-8"), "hr");
        assert_eq!(code("in-id"), "id");
        assert_eq!(code("zh-hans-cn"), "zh");
        assert_eq!(code("fil_ph"), "en");
        assert_eq!(code(""), "en");
    }

    /// Every language has every text of i18n/source.json.
    #[test]
    fn files_complete() {
        let source: HashMap<String, String> = serde_json::from_str(include_str!("../i18n/source.json")).unwrap();
        for (c, _) in &LANGS[2..] {
            let t = table(c).unwrap_or_else(|| panic!("no file for {c}"));
            let missing: Vec<_> = source.keys().filter(|k| !t.contains_key(k.as_str())).collect();
            assert!(missing.is_empty(), "{c}: {missing:?}");
        }
    }
}
