//! Notes (kind 1) and reposts (kind 6) for the feeds "My circle" and "All",
//! and threads (NIP-10).

use nostr_sdk::prelude::*;

/// Which feed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Tab {
    /// People I follow (and me).
    #[default]
    Circle,
    /// Everything the bootstrap relays carry.
    All,
}

/// The `e` tags of a note that point to other notes as thread parents
/// (NIP-10): marked "root"/"reply", or old positional ones. Mentions are not.
fn thread_tags(event: &Event) -> Vec<&[String]> {
    event
        .tags
        .iter()
        .map(|t| t.as_slice())
        .filter(|t| t.first().is_some_and(|n| n == "e") && t.len() >= 2)
        .filter(|t| t.get(3).is_none_or(|m| m != "mention"))
        .collect()
}

/// Is this note a reply in a thread?
pub fn is_reply(event: &Event) -> bool {
    event.kind == Kind::TextNote && !thread_tags(event).is_empty()
}

/// The thread's root and the direct parent of a reply.
pub fn thread_refs(event: &Event) -> (Option<EventId>, Option<EventId>) {
    let tags = thread_tags(event);
    let id = |t: &&[String]| EventId::from_hex(&t[1]).ok();
    let marked = |m: &str| tags.iter().find(|t| t.get(3).is_some_and(|x| x == m)).and_then(id);
    let (root, reply) = (marked("root"), marked("reply"));
    if root.is_some() || reply.is_some() {
        return (root.or(reply), reply.or(root));
    }
    // Positional (deprecated): first = root, last = parent.
    (tags.first().and_then(id), tags.last().and_then(id))
}

/// A reply to `parent` (NIP-10 marked tags): root and reply `e` tags, and
/// `p` tags for the parent's author and everyone it already tagged.
pub fn reply_builder(parent: &Event, text: &str, relay_hint: &str, extra: Vec<Tag>) -> EventBuilder {
    let (root, _) = thread_refs(parent);
    let mut tags = Vec::new();
    match root {
        Some(root) if root != parent.id => {
            tags.push(Tag::custom("e", [root.to_hex(), relay_hint.to_string(), "root".to_string()]));
            tags.push(Tag::custom("e", [parent.id.to_hex(), relay_hint.to_string(), "reply".to_string()]));
        }
        _ => tags.push(Tag::custom("e", [parent.id.to_hex(), relay_hint.to_string(), "root".to_string()])),
    }
    let mut people = vec![parent.pubkey];
    for p in crate::groups::parse_people(parent) {
        if !people.contains(&p) {
            people.push(p);
        }
    }
    tags.extend(people.iter().map(|p| Tag::custom("p", [p.to_hex()])));
    tags.extend(extra);
    EventBuilder::new(Kind::TextNote, text).tags(tags)
}

/// The note inside a repost (kind 6 carries it as JSON), if its signature holds.
pub fn reposted(event: &Event) -> Option<Event> {
    if event.kind != Kind::Repost || event.content.trim().is_empty() {
        return None;
    }
    let inner = Event::from_json(&event.content).ok()?;
    (inner.verify().is_ok() && SHOWN_KINDS.contains(&inner.kind.as_u16())).then_some(inner)
}

/// Kinds a feed card can show: notes, pictures (NIP-68), videos (NIP-71),
/// articles. Reposts of them carry the event as JSON.
pub const SHOWN_KINDS: [u16; 7] = [1, 20, 21, 22, 34235, 34236, 30023];

/// NIP-71 video events (normal, short, and the older addressable ones).
pub fn is_video_kind(kind: Kind) -> bool {
    matches!(kind.as_u16(), 21 | 22 | 34235 | 34236)
}

/// A web page that plays a video (YouTube, Twitch …), not a media file: the
/// app's player cannot open it (the page needs JavaScript), the browser can.
pub fn is_video_page(url: &str) -> bool {
    let host = url.split("://").nth(1).unwrap_or("").split(['/', '?', '#']).next().unwrap_or("").to_ascii_lowercase();
    let host = host.strip_prefix("www.").or_else(|| host.strip_prefix("m.")).unwrap_or(&host).to_string();
    ["youtube.com", "youtu.be", "twitch.tv", "kick.com", "rumble.com", "vimeo.com", "odysee.com", "music.youtube.com"].iter().any(|h| host == *h || host.ends_with(&format!(".{h}")))
}

/// Notes quoted with `nostr:note1…` / `nostr:nevent1…`: id and relay hints.
pub fn quoted_refs(text: &str) -> Vec<(EventId, Vec<String>)> {
    let mut out: Vec<(EventId, Vec<String>)> = Vec::new();
    for word in text.split_whitespace() {
        let Some(at) = word.find("nostr:") else { continue };
        let code: String = word[at + 6..].chars().take_while(|c| c.is_ascii_alphanumeric()).collect();
        let found = if code.starts_with("note1") {
            EventId::from_bech32(&code).ok().map(|id| (id, Vec::new()))
        } else if code.starts_with("nevent1") {
            Nip19Event::from_bech32(&code).ok().map(|e| (e.event_id, e.relays.iter().map(|r| r.to_string()).collect()))
        } else {
            None
        };
        if let Some((id, relays)) = found
            && !out.iter().any(|(i, _)| *i == id)
        {
            out.push((id, relays));
        }
    }
    out
}

/// The text without `nostr:note1…` / `nostr:nevent1…` words (shown as quote cards).
pub fn without_quotes(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (i, line) in text.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        let kept: Vec<&str> = line.split(' ').filter(|w| !(w.contains("nostr:note1") || w.contains("nostr:nevent1"))).collect();
        out.push_str(kept.join(" ").trim_end());
    }
    out.trim_end().to_string()
}

/// Script code meant for web apps (`javascript:` links, `eval`): an attack on
/// clients that embed links or HTML. Fujin Air never runs it; it warns.
pub fn looks_like_script(text: &str) -> bool {
    let t = text.to_ascii_lowercase();
    t.contains("javascript:") || (t.contains("eval(") && (t.contains("fetch(") || t.contains("atob("))) || t.contains("<script")
}

/// "YouTube", "Twitch" …: the site of a video page, for its card.
pub fn video_site(url: &str) -> Option<&'static str> {
    let u = url.to_ascii_lowercase();
    [("youtu", "YouTube"), ("twitch.tv", "Twitch"), ("kick.com", "Kick"), ("rumble.com", "Rumble"), ("vimeo.com", "Vimeo"), ("odysee.com", "Odysee")]
        .iter()
        .find(|(k, _)| u.contains(k))
        .map(|(_, v)| *v)
        .filter(|_| is_video_page(url))
}

/// The video id of a YouTube link (watch, Shorts, live, youtu.be).
pub fn youtube_id(url: &str) -> Option<&str> {
    let (_, rest) = url.split_once("://")?;
    let (host, path) = rest.split_once('/')?;
    let host = host.to_ascii_lowercase();
    let host = ["www.", "m.", "music."].iter().find_map(|p| host.strip_prefix(p)).unwrap_or(&host);
    let start = match host {
        "youtu.be" => path,
        "youtube.com" => match path.strip_prefix("watch?") {
            Some(query) => query.split('#').next()?.split('&').find_map(|p| p.strip_prefix("v="))?,
            None => ["shorts/", "live/", "embed/"].iter().find_map(|p| path.strip_prefix(p))?,
        },
        _ => return None,
    };
    let id = start.split(['?', '&', '#', '/']).next()?;
    (id.len() == 11 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')).then_some(id)
}

/// The preview picture of a YouTube video.
pub fn youtube_picture(id: &str) -> String {
    format!("https://i.ytimg.com/vi/{id}/hqdefault.jpg")
}

/// Title and channel of a YouTube video (YouTube's oEmbed service, no key needed).
pub async fn youtube_title(id: String) -> Option<(String, String)> {
    let url = format!("https://www.youtube.com/oembed?format=json&url=https%3A%2F%2Fwww.youtube.com%2Fwatch%3Fv%3D{id}");
    let res = crate::media::http().get(url).send().await.ok()?.error_for_status().ok()?;
    let body: serde_json::Value = res.json().await.ok()?;
    let field = |name: &str| body.get(name).and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
    Some((field("title"), field("author_name"))).filter(|(title, _)| !title.is_empty())
}

/// Videos of an event: links in the text and NIP-92/NIP-71 imeta entries
/// with a video type or file ending.
pub fn event_videos(event: &Event) -> Vec<String> {
    let mut out = video_links(&event.content);
    for t in event.tags.iter().map(|t| t.as_slice()).filter(|t| t.first().is_some_and(|n| n == "imeta")) {
        let url = t.iter().find_map(|v| v.strip_prefix("url ")).map(|u| u.trim().to_string());
        let is_video = t.iter().any(|v| v.starts_with("m video/") || v.starts_with("m application/x-mpegurl"));
        let local = |u: &String| cfg!(debug_assertions) && u.starts_with("http://127.0.0.1");
        if let Some(url) = url.filter(|u| u.starts_with("https://") || local(u))
            && (is_video || !video_links(&url).is_empty())
            && !out.contains(&url)
        {
            out.push(url);
        }
    }
    out
}

pub fn repost_builder(target: &Event, relay_hint: &str) -> EventBuilder {
    EventBuilder::new(Kind::Repost, target.as_json()).tags([
        Tag::custom("e", [target.id.to_hex(), relay_hint.to_string()]),
        Tag::custom("p", [target.pubkey.to_hex()]),
    ])
}

/// A reaction (NIP-25) with any emoji; a custom one (":code:") carries its picture.
pub fn like_builder(target: &Event, glyph: &str, custom: Option<&str>) -> EventBuilder {
    let mut tags = vec![
        Tag::custom("e", [target.id.to_hex()]),
        Tag::custom("p", [target.pubkey.to_hex()]),
        Tag::custom("k", [target.kind.as_u16().to_string()]),
    ];
    // Articles are addressed by kind:author:d as well.
    if target.kind == Kind::LongFormTextNote {
        let d = target.tags.identifier().unwrap_or_default();
        tags.push(Tag::custom("a", [format!("30023:{}:{d}", target.pubkey.to_hex())]));
    }
    if let Some(url) = custom {
        tags.push(Tag::custom("emoji", [glyph.trim_matches(':').to_string(), url.to_string()]));
    }
    EventBuilder::new(Kind::Reaction, glyph).tags(tags)
}

/// Takes a reaction back (NIP-09 deletion of my kind 7).
pub fn unlike_builder(reaction: &EventId) -> EventBuilder {
    EventBuilder::new(Kind::EventDeletion, "").tags([Tag::custom("e", [reaction.to_hex()]), Tag::custom("k", ["7".to_string()])])
}

/* Articles (NIP-23, kind 30023). */

fn tag_value(event: &Event, name: &str) -> Option<String> {
    event
        .tags
        .iter()
        .map(|t| t.as_slice())
        .find(|t| t.first().is_some_and(|n| n == name) && t.len() >= 2)
        .map(|t| t[1].trim().to_string())
        .filter(|v| !v.is_empty())
}

pub fn article_title(event: &Event) -> Option<String> {
    tag_value(event, "title")
}

pub fn article_image(event: &Event) -> Option<String> {
    tag_value(event, "image").filter(|u| u.starts_with("https://"))
}

/// The summary tag, or the start of the text without Markdown marks.
pub fn article_summary(event: &Event) -> String {
    if let Some(s) = tag_value(event, "summary") {
        return s;
    }
    let plain: String = event
        .content
        .lines()
        .map(|l| l.trim_start_matches(['#', '>', '*', '-', ' ']))
        .filter(|l| !l.is_empty() && !l.starts_with("![") && !l.starts_with("```"))
        .take(6)
        .collect::<Vec<_>>()
        .join(" ");
    let short: String = plain.chars().take(280).collect();
    if short.len() < plain.len() { format!("{short}…") } else { short }
}

/// Video links in a text (shown as video cards, played outside the app).
pub fn video_links(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        let bare = word.trim_end_matches([',', ')', '.']);
        // Debug builds also take local test servers (http://127.0.0.1:…).
        let local = cfg!(debug_assertions) && bare.starts_with("http://127.0.0.1");
        if !bare.starts_with("https://") && !local {
            continue;
        }
        let path = bare.split(['?', '#']).next().unwrap_or("").to_ascii_lowercase();
        let video = [".mp4", ".webm", ".mov", ".m4v", ".m3u8"].iter().any(|e| path.ends_with(e))
            || youtube_id(bare).is_some()
            || path.starts_with("https://www.twitch.tv/")
            || path.starts_with("https://twitch.tv/");
        if video && !out.iter().any(|u| u == bare) {
            out.push(bare.to_string());
        }
    }
    out
}

/// A preview picture for a video from the note's NIP-92 imeta tag ("image …").
/// Not for YouTube links: their picture comes with the card (see `youtube_picture`).
pub fn video_preview(event: &Event, url: &str) -> Option<String> {
    if youtube_id(url).is_some() {
        return None;
    }
    event.tags.iter().map(|t| t.as_slice()).filter(|t| t.first().is_some_and(|n| n == "imeta")).find_map(|t| {
        let has = t.iter().any(|v| v.strip_prefix("url ").is_some_and(|u| u.trim() == url));
        if !has {
            return None;
        }
        t.iter().find_map(|v| v.strip_prefix("image ").map(|u| u.trim().to_string())).filter(|u| u.starts_with("https://"))
    })
}

/// Notes of the circle: follows and me, in filters of at most 300 authors
/// (relays refuse bigger ones).
pub fn circle_filters(authors: &[PublicKey], limit: usize) -> Vec<Filter> {
    authors
        .chunks(300)
        .map(|chunk| Filter::new().kinds([Kind::TextNote, Kind::Repost, Kind::LongFormTextNote, Kind::Custom(21), Kind::Custom(22)]).authors(chunk.to_vec()).limit(limit))
        .collect()
}

pub fn all_filters(limit: usize) -> Vec<Filter> {
    vec![Filter::new().kinds([Kind::TextNote, Kind::Repost, Kind::LongFormTextNote, Kind::Custom(21), Kind::Custom(22)]).limit(limit)]
}

/// Bot junk: a long unbroken string that is not a link (base64 dumps,
/// encrypted blobs posted as notes), or nothing at all.
pub fn looks_like_junk(content: &str) -> bool {
    let text = content.trim();
    if text.is_empty() {
        return true;
    }
    // Machine data posted as a note.
    if text.starts_with('{') && text.ends_with('}') && serde_json::from_str::<serde_json::Value>(text).is_ok() {
        return true;
    }
    text.split_whitespace().any(|w| w.chars().count() > 120 && !w.starts_with("http") && !w.starts_with("nostr:"))
}

#[cfg(test)]
mod tests {
    #[test]
    fn youtube_links() {
        for url in [
            "https://www.youtube.com/watch?v=aqz-KE-bpKQ",
            "https://m.youtube.com/watch?app=desktop&v=aqz-KE-bpKQ&t=65",
            "https://youtu.be/aqz-KE-bpKQ?si=x",
            "https://youtube.com/shorts/aqz-KE-bpKQ",
            "https://www.youtube.com/live/aqz-KE-bpKQ?feature=share",
        ] {
            assert_eq!(youtube_id(url), Some("aqz-KE-bpKQ"), "{url}");
            assert_eq!(video_links(&format!("look: {url}")), [url]);
        }
        for url in [
            "https://www.youtube.com/@name",
            "https://www.youtube.com/playlist?list=PL123",
            "https://evil.com/?u=https://youtu.be/aqz-KE-bpKQ",
            "https://youtu.be/aqz-KE-bpKQextra",
        ] {
            assert_eq!(youtube_id(url), None, "{url}");
            assert!(video_links(url).is_empty(), "{url}");
        }
    }

    #[test]
    fn junk() {
        use super::looks_like_junk;
        assert!(looks_like_junk(&"QUFB".repeat(50)));
        assert!(looks_like_junk("   "));
        assert!(looks_like_junk(r#"{"id":"p1796184625025089","n":"x","ts":1796184625025}"#));
        assert!(!looks_like_junk("{not json} but text"));
        assert!(!looks_like_junk("How can I invest in flock drones?"));
        assert!(!looks_like_junk(&format!("see https://example.com/{}", "a".repeat(200))));
        assert!(!looks_like_junk(&format!("nostr:nevent1{}", "q".repeat(150))));
    }

    use super::*;

    #[test]
    fn replies_and_threads() {
        let keys = Keys::generate();
        let root = EventBuilder::new(Kind::TextNote, "root").finalize(&keys).unwrap();
        assert!(!is_reply(&root));

        let first = reply_builder(&root, "first", "", vec![]).finalize(&keys).unwrap();
        assert!(is_reply(&first));
        assert_eq!(thread_refs(&first), (Some(root.id), Some(root.id)));

        let second = reply_builder(&first, "second", "", vec![]).finalize(&keys).unwrap();
        assert_eq!(thread_refs(&second), (Some(root.id), Some(first.id)));

        let mention = EventBuilder::new(Kind::TextNote, "see")
            .tag(Tag::custom("e", [root.id.to_hex(), String::new(), "mention".to_string()]))
            .finalize(&keys)
            .unwrap();
        assert!(!is_reply(&mention), "a mention is not a reply");
    }

    #[test]
    fn likes_and_videos() {
        let keys = Keys::generate();
        let note = EventBuilder::new(Kind::TextNote, "clip https://x.org/a.mp4?x=1 and https://x.org/b.png").finalize(&keys).unwrap();
        let like = like_builder(&note, ":wave:", Some("https://x.org/w.png")).finalize(&keys).unwrap();
        assert_eq!(like.content, ":wave:");
        assert!(like.tags.iter().any(|t| t.as_slice() == ["emoji", "wave", "https://x.org/w.png"]));
        let undo = unlike_builder(&like.id).finalize(&keys).unwrap();
        assert_eq!(undo.tags.event_ids().next(), Some(like.id));
        assert_eq!(video_links(&note.content), vec!["https://x.org/a.mp4?x=1".to_string()]);
    }

    #[test]
    fn reposts() {
        let keys = Keys::generate();
        let note = EventBuilder::new(Kind::TextNote, "hello").finalize(&keys).unwrap();
        let repost = repost_builder(&note, "").finalize(&Keys::generate()).unwrap();
        assert_eq!(reposted(&repost).map(|e| e.id), Some(note.id));
        let forged = EventBuilder::new(Kind::Repost, note.as_json().replace("hello", "bye")).finalize(&keys).unwrap();
        assert!(reposted(&forged).is_none(), "changed content breaks the signature");
    }
}

#[cfg(test)]
mod quote_tests {
    use super::*;

    #[test]
    fn quotes_and_scripts() {
        let keys = Keys::generate();
        let target = EventBuilder::new(Kind::TextNote, "hi").finalize(&keys).unwrap();
        let nevent = Nip19Event::new(target.id).to_bech32().unwrap();
        let text = format!("look nostr:{nevent}, and more\nnostr:{}", target.id.to_bech32().unwrap());
        assert_eq!(quoted_refs(&text).len(), 1, "same note twice counts once");
        assert_eq!(without_quotes(&format!("look nostr:{nevent}\nok")), "look\nok");
        assert!(looks_like_script("javascript:fetch('//x').then(function(t){eval(t)})"));
        assert!(!looks_like_script("I like java and scripts"));
    }
}
