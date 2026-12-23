//! Writing and reading mentions and custom emoji.
//!
//! - While typing: the word at the end of the composer, if it starts with `@`
//!   or `:`, becomes a search for people or emoji ([`token_at_end`]).
//! - When sending: `@Name` picked from the suggestions becomes `nostr:npub…`
//!   plus a `p` tag; `:code:` of a known emoji gets its `emoji` tag (NIP-30).
//! - When reading: message text is split into words, custom emoji and
//!   mentions ([`pieces`]), and [`mentions_me`] says whether a message is for me.

use nostr_sdk::prelude::*;

/// What the word being typed is looking for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Token {
    /// `@query`: a person.
    Mention(String),
    /// `:query`: a custom emoji.
    Emoji(String),
}

/// The token at the end of `text` and where it starts (byte offset).
pub fn token_at_end(text: &str) -> Option<(usize, Token)> {
    let start = text.char_indices().rev().find(|(_, c)| c.is_whitespace()).map(|(i, c)| i + c.len_utf8()).unwrap_or(0);
    let word = &text[start..];
    if let Some(query) = word.strip_prefix('@') {
        return Some((start, Token::Mention(query.to_string())));
    }
    if let Some(query) = word.strip_prefix(':') {
        // ":" alone or a finished ":code:" is no search; two letters at least.
        let ok = query.chars().count() >= 2 && query.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '-');
        if ok {
            return Some((start, Token::Emoji(query.to_string())));
        }
    }
    None
}

/// Replaces the token at the end with `replacement` and a space.
pub fn replace_token(text: &str, start: usize, replacement: &str) -> String {
    format!("{}{replacement} ", &text[..start])
}

/// Turns picked `@Name`s into `nostr:npub…`. Returns the text and the people
/// actually mentioned (for `p` tags). Longer names first, so "@Ann" does not
/// eat the start of "@Anna".
pub fn apply_mentions(text: &str, picked: &[(String, PublicKey)]) -> (String, Vec<PublicKey>) {
    let mut picked: Vec<&(String, PublicKey)> = picked.iter().collect();
    picked.sort_by_key(|(name, _)| std::cmp::Reverse(name.len()));
    let mut out = text.to_string();
    let mut people = Vec::new();
    for (name, pubkey) in picked {
        let handle = format!("@{name}");
        if !out.contains(&handle) {
            continue;
        }
        let npub = pubkey.to_bech32().unwrap_or_else(|e| match e {});
        out = out.replace(&handle, &format!("nostr:{npub}"));
        if !people.contains(pubkey) {
            people.push(*pubkey);
        }
    }
    (out, people)
}

/// The known emoji whose `:code:` appears in `text`, once each.
pub fn used_emoji<'a>(text: &str, known: impl Iterator<Item = (&'a str, &'a str)>) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for (code, url) in known {
        if text.contains(&format!(":{code}:")) && !out.iter().any(|(c, _)| c == code) {
            out.push((code.to_string(), url.to_string()));
        }
    }
    out
}

/// A piece of message text.
#[derive(Debug, Clone, PartialEq)]
pub enum Piece<'a> {
    Text(&'a str),
    Emoji { code: &'a str, url: &'a str },
    /// `nostr:npub1…` or `nostr:nprofile1…`.
    Mention(PublicKey),
}

/// Splits message text into plain text, custom emoji and mentions.
pub fn pieces<'a>(text: &'a str, emoji: &[(&'a str, &'a str)]) -> Vec<Piece<'a>> {
    let mut out = Vec::new();
    for piece in crate::media::split(text, emoji) {
        match piece {
            crate::media::Piece::Emoji { code, url } => out.push(Piece::Emoji { code, url }),
            crate::media::Piece::Text(t) => split_mentions(t, &mut out),
        }
    }
    out
}

fn split_mentions<'a>(text: &'a str, out: &mut Vec<Piece<'a>>) {
    let mut rest = text;
    while let Some(at) = rest.find("nostr:") {
        let after = &rest[at + 6..];
        let end = after.find(|c: char| !c.is_ascii_alphanumeric()).unwrap_or(after.len());
        let code = &after[..end];
        let pubkey = if code.starts_with("npub1") {
            PublicKey::from_bech32(code).ok()
        } else if code.starts_with("nprofile1") {
            Nip19Profile::from_bech32(code).ok().map(|p| p.public_key)
        } else {
            None
        };
        match pubkey {
            Some(pubkey) => {
                if at > 0 {
                    out.push(Piece::Text(&rest[..at]));
                }
                out.push(Piece::Mention(pubkey));
                rest = &after[end..];
            }
            None => {
                // Not a person (note, nevent, …): keep it as text.
                let keep = at + 6 + end;
                out.push(Piece::Text(&rest[..keep]));
                rest = &rest[keep..];
            }
        }
    }
    if !rest.is_empty() {
        out.push(Piece::Text(rest));
    }
}

/// Is this message for me: a `p` tag, a reply to my message, or my npub in the text?
pub fn mentions_me(event: &Event, me: &PublicKey) -> bool {
    if &event.pubkey == me {
        return false;
    }
    let hex = me.to_hex();
    let tagged = event.tags.iter().map(|t| t.as_slice()).any(|t| {
        (t.first().is_some_and(|n| n == "p") && t.get(1) == Some(&hex))
            // NIP-C7 reply: ["q", id, relay, author]
            || (t.first().is_some_and(|n| n == "q") && t.get(3) == Some(&hex))
    });
    tagged || pieces(&event.content, &[]).iter().any(|p| matches!(p, Piece::Mention(p) if p == me))
}

/// The hashtag a word is ("#Nostr," → "Nostr"); "#1" or "#" is none.
pub fn hashtag(word: &str) -> Option<&str> {
    let tag = word.trim().strip_prefix('#')?;
    let end = tag.find(|c: char| !c.is_alphanumeric() && c != '_' && c != '-').unwrap_or(tag.len());
    let rest = &tag[end..];
    let tag = &tag[..end];
    // "#a/b" or "#a#b" is something else.
    (tag.chars().any(char::is_alphabetic) && rest.chars().all(|c| c.is_ascii_punctuation() && c != '#' && c != '/')).then_some(tag)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hashtags_in_texts() {
        assert_eq!(hashtag("#Nostr, "), Some("Nostr"));
        assert_eq!(hashtag("#grün."), Some("grün"));
        assert_eq!(hashtag("#1"), None);
        assert_eq!(hashtag("#"), None);
        assert_eq!(hashtag("a#b"), None);
        assert_eq!(hashtag("#a/b"), None);
    }

    #[test]
    fn tokens() {
        assert_eq!(token_at_end("hi @an"), Some((3, Token::Mention("an".into()))));
        assert_eq!(token_at_end("@"), Some((0, Token::Mention(String::new()))));
        assert_eq!(token_at_end("so :lo"), Some((3, Token::Emoji("lo".into()))));
        assert_eq!(token_at_end("so :l"), None);
        assert_eq!(token_at_end("at 10:30"), None);
        assert_eq!(token_at_end("done :love: "), None);
        assert_eq!(token_at_end("hi there"), None);
        assert_eq!(replace_token("hi @an", 3, "@Anna"), "hi @Anna ");
    }

    #[test]
    fn mentions_round_trip() {
        let anna = Keys::generate().public_key();
        let ann = Keys::generate().public_key();
        let picked = vec![("Ann".to_string(), ann), ("Anna".to_string(), anna)];
        let (text, people) = apply_mentions("hey @Anna and @Ann!", &picked);
        assert_eq!(people, vec![anna, ann]);
        let parts = pieces(&text, &[]);
        assert_eq!(parts[0], Piece::Text("hey "));
        assert_eq!(parts[1], Piece::Mention(anna));
        assert_eq!(parts[3], Piece::Mention(ann));
        assert_eq!(parts[4], Piece::Text("!"));
    }

    #[test]
    fn mention_detection() {
        let me = Keys::generate();
        let other = Keys::generate();
        let npub = me.public_key().to_bech32().unwrap();
        let by_text = EventBuilder::new(Kind::Custom(9), format!("hi nostr:{npub}")).finalize(&other).unwrap();
        let by_tag = EventBuilder::new(Kind::Custom(9), "hi")
            .tag(Tag::custom("p", [me.public_key().to_hex()]))
            .finalize(&other)
            .unwrap();
        let plain = EventBuilder::new(Kind::Custom(9), "hi nostr:nevent1xyz").finalize(&other).unwrap();
        assert!(mentions_me(&by_text, &me.public_key()));
        assert!(mentions_me(&by_tag, &me.public_key()));
        assert!(!mentions_me(&plain, &me.public_key()));
    }

    #[test]
    fn emoji_in_text() {
        let known = [("love", "https://x/l.png"), ("ok", "https://x/o.png")];
        let used = used_emoji("so :love: :love:", known.iter().copied());
        assert_eq!(used, vec![("love".to_string(), "https://x/l.png".to_string())]);
    }
}

/// Inline formatting state while walking through a message word by word.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Fmt {
    pub bold: bool,
    pub italic: bool,
    pub code: bool,
    pub strike: bool,
    pub spoiler: bool,
}

impl Fmt {
    pub fn any(&self) -> bool {
        self.bold || self.italic || self.code || self.strike || self.spoiler
    }
}

/// Splits a word at formatting marks (**, *, _, `, ~~, ||), switching the
/// state; returns the pieces with the format each has. Inside `code` only
/// the closing backtick counts. Underscores count only at the start or end
/// of a word (snake_case stays as it is).
pub fn format_word(word: &str, fmt: &mut Fmt) -> Vec<(String, Fmt)> {
    let mut out: Vec<(String, Fmt)> = Vec::new();
    let mut cur = String::new();
    let chars: Vec<char> = word.chars().collect();
    let core_end = chars.iter().rposition(|c| !c.is_whitespace()).map(|i| i + 1).unwrap_or(0);
    let mut i = 0;
    let push = |out: &mut Vec<(String, Fmt)>, cur: &mut String, f: Fmt| {
        if !cur.is_empty() {
            out.push((std::mem::take(cur), f));
        }
    };
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        let toggle = |out: &mut Vec<(String, Fmt)>, cur: &mut String, fmt: &mut Fmt, f: fn(&mut Fmt)| {
            push(out, cur, *fmt);
            f(fmt);
        };
        if c == '`' {
            toggle(&mut out, &mut cur, fmt, |f| f.code = !f.code);
            i += 1;
            continue;
        }
        if fmt.code {
            cur.push(c);
            i += 1;
            continue;
        }
        match (c, next) {
            ('*', Some('*')) => {
                toggle(&mut out, &mut cur, fmt, |f| f.bold = !f.bold);
                i += 2;
            }
            ('~', Some('~')) => {
                toggle(&mut out, &mut cur, fmt, |f| f.strike = !f.strike);
                i += 2;
            }
            ('|', Some('|')) => {
                toggle(&mut out, &mut cur, fmt, |f| f.spoiler = !f.spoiler);
                i += 2;
            }
            ('*', _) if word.trim() != "*" => {
                toggle(&mut out, &mut cur, fmt, |f| f.italic = !f.italic);
                i += 1;
            }
            ('_', _) if (i == 0 || i + 1 == core_end) && word.trim().len() > 1 => {
                toggle(&mut out, &mut cur, fmt, |f| f.italic = !f.italic);
                i += 1;
            }
            _ => {
                cur.push(c);
                i += 1;
            }
        }
    }
    push(&mut out, &mut cur, *fmt);
    out
}

#[cfg(test)]
mod format_tests {
    use super::*;

    #[test]
    fn bold_across_words() {
        let mut f = Fmt::default();
        let a = format_word("**very ", &mut f);
        assert_eq!(a, vec![("very ".to_string(), Fmt { bold: true, ..Fmt::default() })]);
        let b = format_word("bold** ", &mut f);
        assert_eq!(b[0].0, "bold");
        assert!(b[0].1.bold && !f.bold);
        assert_eq!(b[1], (" ".to_string(), Fmt::default()));
    }

    #[test]
    fn code_and_snake_case() {
        let mut f = Fmt::default();
        let a = format_word("`a*b` ", &mut f);
        assert_eq!(a[0], ("a*b".to_string(), Fmt { code: true, ..Fmt::default() }));
        let mut f = Fmt::default();
        let b = format_word("snake_case ", &mut f);
        assert_eq!(b, vec![("snake_case ".to_string(), Fmt::default())]);
    }
}
