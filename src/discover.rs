//! Live streams (NIP-53) and music/podcasts, read as the phone app reads them.

use nostr_sdk::prelude::*;

/// Where live streams are announced (as in the phone app).
pub const LIVE_RELAYS: [&str; 4] = ["wss://relay.zap.stream", "wss://nos.lol", "wss://relay.damus.io", "wss://relay.primal.net"];
/// Podcast episodes and music are mostly here.
pub const AUDIO_RELAYS: [&str; 3] = ["wss://relay.primal.net", "wss://relay.damus.io", "wss://nos.lol"];

pub const LIVE: u16 = 30311;
pub const LIVE_CHAT: u16 = 1311;
pub const MUSIC: u16 = 31337;
pub const EPISODE_KINDS: [u16; 3] = [54, 30054, 30055];
/// NIP-38 user status.
pub const STATUS: u16 = 30315;

fn tag<'a>(e: &'a Event, name: &str) -> Option<&'a str> {
    e.tags.iter().map(|t| t.as_slice()).find(|t| t.len() >= 2 && t[0] == name).map(|t| t[1].as_str()).filter(|v| !v.trim().is_empty())
}

#[derive(Debug, Clone)]
pub struct Live {
    pub addr: String,
    pub title: String,
    pub summary: String,
    pub image: Option<String>,
    pub stream: Option<String>,
    pub recording: Option<String>,
    pub status: String,
    pub viewers: Option<u64>,
    pub starts: Option<u64>,
    /// The host (p tag with role host), else the author.
    pub host: PublicKey,
    pub updated: u64,
    pub relays: Vec<String>,
}

pub fn parse_live(e: &Event) -> Option<Live> {
    if e.kind != Kind::Custom(LIVE) {
        return None;
    }
    let d = tag(e, "d")?;
    let host = e
        .tags
        .iter()
        .map(|t| t.as_slice())
        .find(|t| t.len() >= 4 && t[0] == "p" && t[3].eq_ignore_ascii_case("host"))
        .and_then(|t| PublicKey::from_hex(&t[1]).ok())
        .unwrap_or(e.pubkey);
    let relays = e
        .tags
        .iter()
        .map(|t| t.as_slice())
        .filter(|t| t.first().is_some_and(|n| n == "relays"))
        .flat_map(|t| t[1..].iter().filter_map(|r| crate::groups::normalize_relay(r)))
        .take(4)
        .collect();
    Some(Live {
        addr: format!("{LIVE}:{}:{d}", e.pubkey.to_hex()),
        title: tag(e, "title").unwrap_or("Live").to_string(),
        summary: tag(e, "summary").unwrap_or("").to_string(),
        image: tag(e, "thumb").or_else(|| tag(e, "image")).map(str::to_string),
        stream: tag(e, "streaming").map(str::to_string),
        recording: tag(e, "recording").map(str::to_string),
        status: tag(e, "status").unwrap_or("").to_string(),
        viewers: tag(e, "current_participants").and_then(|v| v.parse().ok()),
        starts: tag(e, "starts").and_then(|v| v.parse().ok()),
        host,
        updated: e.created_at.as_secs(),
        relays,
    })
}

impl Live {
    /// Really live: marked live, with a stream, updated in the last 4 hours
    /// (services refresh the event while streaming; older ones are leftovers).
    pub fn is_live(&self) -> bool {
        self.status == "live" && self.stream.is_some() && Timestamp::now().as_secs().saturating_sub(self.updated) < 4 * 3600
    }

    pub fn is_planned(&self) -> bool {
        self.status == "planned" && self.starts.is_some_and(|s| s > Timestamp::now().as_secs())
    }
}

#[derive(Debug, Clone)]
pub struct Episode {
    pub id: EventId,
    pub title: String,
    pub description: String,
    pub audio: String,
    pub image: Option<String>,
    pub artist: Option<String>,
    pub duration: Option<u64>,
    pub published: u64,
    pub author: PublicKey,
}

pub fn parse_episode(e: &Event) -> Option<Episode> {
    let k = e.kind.as_u16();
    let url_ok = k == MUSIC || k == 30055;
    let audio = tag(e, "audio").or_else(|| tag(e, "media")).or_else(|| url_ok.then(|| tag(e, "url")).flatten())?;
    if !audio.starts_with("http") {
        return None;
    }
    Some(Episode {
        id: e.id,
        title: tag(e, "title").unwrap_or(if k == MUSIC { "Track" } else { "Episode" }).to_string(),
        description: tag(e, "description").or_else(|| tag(e, "summary")).unwrap_or("").to_string(),
        audio: audio.to_string(),
        image: tag(e, "image").map(str::to_string),
        artist: tag(e, "artist").map(str::to_string),
        // Seconds, but some publishers write milliseconds: nothing lasts 10 hours.
        duration: tag(e, "duration").and_then(|v| v.parse::<f64>().ok()).map(|v| if v > 36_000.0 { v / 1000.0 } else { v } as u64),
        published: tag(e, "published_at").and_then(|v| v.parse().ok()).unwrap_or(e.created_at.as_secs()),
        author: e.pubkey,
    })
}

/// Someone's NIP-38 status: presence (our "presence" tag) and the text.
#[derive(Debug, Clone, Default)]
pub struct Status {
    pub presence: Option<String>,
    pub text: String,
    pub at: u64,
}

pub fn parse_status(e: &Event) -> Option<Status> {
    if e.kind != Kind::Custom(STATUS) || tag(e, "d") != Some("general") {
        return None;
    }
    if let Some(exp) = tag(e, "expiration").and_then(|v| v.parse::<u64>().ok())
        && exp < Timestamp::now().as_secs()
    {
        return Some(Status { presence: Some("offline".into()), text: String::new(), at: e.created_at.as_secs() });
    }
    Some(Status { presence: tag(e, "presence").map(str::to_string), text: e.content.trim().to_string(), at: e.created_at.as_secs() })
}

/// mm:ss or h:mm:ss.
pub fn clock(secs: f64) -> String {
    let s = secs.max(0.0) as u64;
    if s >= 3600 { format!("{}:{:02}:{:02}", s / 3600, (s / 60) % 60, s % 60) } else { format!("{}:{:02}", s / 60, s % 60) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_and_music() {
        let keys = Keys::generate();
        let e = EventBuilder::new(Kind::Custom(LIVE), "")
            .tags([Tag::identifier("abc"), Tag::custom("title", ["Hi"]), Tag::custom("status", ["live"]), Tag::custom("streaming", ["https://x/y.m3u8"])])
            .finalize(&keys)
            .unwrap();
        let l = parse_live(&e).unwrap();
        assert!(l.is_live() && l.title == "Hi" && l.addr.ends_with(":abc"));
        let m = EventBuilder::new(Kind::Custom(MUSIC), "").tags([Tag::identifier("t"), Tag::custom("url", ["https://x/a.mp3"])]).finalize(&keys).unwrap();
        assert_eq!(parse_episode(&m).unwrap().audio, "https://x/a.mp3");
        assert_eq!(clock(3725.0), "1:02:05");
    }
}
