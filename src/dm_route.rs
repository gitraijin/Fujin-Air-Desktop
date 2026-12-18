//! The way a private message took (as in the phone app): for my own messages
//! which relays took the envelope for the other person (their inbox, kind
//! 10050) and my own copy, with answer time or reason; for messages from
//! others the relays it came from. Shown as a line above each message in the
//! DM chat, with details on a click. Kept per account in the config folder
//! (routes-<pubkey prefix>.json), without any content.
//!
//! "Accepted" is a relay's OK to the upload; "is there" a later check.
//! Nostr has no read receipts: nothing here says the other person read it.

use std::collections::HashMap;
use std::path::PathBuf;

use nostr_sdk::prelude::*;
use serde::{Deserialize, Serialize};

use crate::net::{DeliveryReport, Hop};

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Route {
    pub out: bool,
    pub legacy: bool,
    /// The envelope for the other person / my own copy (hex ids).
    pub wrap: Option<String>,
    pub own_wrap: Option<String>,
    pub peer_inbox: Vec<String>,
    pub from_10050: bool,
    pub to_peer: Vec<Hop>,
    pub to_me: Vec<Hop>,
    /// Incoming: the relays the envelope came from.
    pub seen_on: Vec<String>,
    /// When it was sent / first seen here, and last checked (seconds).
    pub at: u64,
    pub checked_at: Option<u64>,
}

/// Tick marks like other messengers.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Ticks {
    Sending,
    Sent,
    Delivered,
    Failed,
}

impl Route {
    pub fn ticks(&self) -> Option<Ticks> {
        if !self.out || self.to_peer.is_empty() {
            return None;
        }
        let took = |h: &Hop| h.ok == Some(true) || h.present == Some(true);
        if self.from_10050 && self.to_peer.iter().any(|h| took(h) && self.peer_inbox.contains(&h.relay)) {
            return Some(Ticks::Delivered);
        }
        if self.to_peer.iter().any(took) {
            return Some(Ticks::Sent);
        }
        if self.to_peer.iter().any(|h| h.ok.is_none()) {
            return Some(Ticks::Sending);
        }
        Some(Ticks::Failed)
    }

    /// The relays for the middle of the line: those that took it (or brought it).
    pub fn shown_relays(&self) -> Vec<&str> {
        if self.out {
            let took: Vec<&str> = self.to_peer.iter().filter(|h| h.ok == Some(true) || h.present == Some(true)).map(|h| h.relay.as_str()).collect();
            if took.is_empty() { self.to_peer.iter().map(|h| h.relay.as_str()).collect() } else { took }
        } else {
            self.seen_on.iter().map(String::as_str).collect()
        }
    }

    pub fn apply_report(&mut self, r: &DeliveryReport) {
        self.out = true;
        self.wrap = r.wrap_id.map(|i| i.to_hex());
        self.own_wrap = r.own_wrap_id.map(|i| i.to_hex());
        self.peer_inbox = r.peer_inbox.clone();
        self.from_10050 = r.from_10050;
        if !r.to_peer.is_empty() {
            self.to_peer = merge(&self.to_peer, &r.to_peer);
        }
        if !r.to_me.is_empty() {
            self.to_me = merge(&self.to_me, &r.to_me);
        }
    }
}

/// Newer answers replace older ones per relay; a "present" from a check stays.
pub fn merge(old: &[Hop], new: &[Hop]) -> Vec<Hop> {
    let mut out: Vec<Hop> = old.to_vec();
    for h in new {
        match out.iter_mut().find(|o| o.relay == h.relay) {
            Some(o) => {
                if h.ok.is_some() {
                    o.ok = h.ok;
                    o.error = h.error.clone();
                    o.ms = h.ms;
                }
                if h.present.is_some() || h.ok.is_none() {
                    o.present = h.present;
                    if h.present.is_none() && h.error.is_some() && h.ok.is_none() {
                        o.error = h.error.clone();
                    }
                }
            }
            None => out.push(h.clone()),
        }
    }
    out.sort_by(|a, b| a.relay.cmp(&b.relay));
    out
}

/// "relay.damus.io" from "wss://relay.damus.io/".
pub fn host(url: &str) -> &str {
    url.trim_start_matches("wss://").trim_start_matches("ws://").trim_end_matches('/')
}

fn file(me: &PublicKey) -> Option<PathBuf> {
    let hex = me.to_hex();
    directories::ProjectDirs::from("com", "raijin", "fujin-air").map(|d| d.config_dir().join(format!("routes-{}.json", &hex[..16])))
}

pub fn load(me: &PublicKey) -> HashMap<EventId, Route> {
    let Some(text) = file(me).and_then(|p| std::fs::read_to_string(p).ok()) else { return HashMap::new() };
    let raw: HashMap<String, Route> = serde_json::from_str(&text).unwrap_or_default();
    raw.into_iter().filter_map(|(k, v)| EventId::from_hex(&k).ok().map(|id| (id, v))).collect()
}

/// Saves the newest 5000 routes.
pub fn save(me: &PublicKey, routes: &HashMap<EventId, Route>) {
    let Some(path) = file(me) else { return };
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let mut list: Vec<(&EventId, &Route)> = routes.iter().collect();
    list.sort_by_key(|(_, r)| std::cmp::Reverse(r.at));
    let raw: HashMap<String, &Route> = list.into_iter().take(5000).map(|(k, v)| (k.to_hex(), v)).collect();
    if let Ok(text) = serde_json::to_string(&raw) {
        let _ = std::fs::write(path, text);
    }
}

/// The emojis of a text that is nothing but 1–3 emojis (shown large and
/// moving), else None.
pub fn emoji_only(text: &str) -> Option<Vec<String>> {
    let t: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    if t.is_empty() || t.chars().count() > 30 {
        return None;
    }
    let is_mod = |c: char| matches!(c as u32, 0xFE0F | 0x1F3FB..=0x1F3FF | 0xE0020..=0xE007F | 0x20E3);
    let is_pict = |c: char| matches!(c as u32, 0x1F000..=0x1FAFF | 0x2600..=0x27BF | 0x2B00..=0x2BFF | 0x2190..=0x21FF | 0x2300..=0x23FF | 0x3030 | 0x303D | 0x3297 | 0x3299 | 0xA9 | 0xAE | 0x2122 | 0x2139);
    let is_flag = |c: char| matches!(c as u32, 0x1F1E6..=0x1F1FF);
    let chars: Vec<char> = t.chars().collect();
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let mut piece = String::new();
        if is_flag(c) && i + 1 < chars.len() && is_flag(chars[i + 1]) {
            piece.push(c);
            piece.push(chars[i + 1]);
            i += 2;
        } else if is_pict(c) {
            piece.push(c);
            i += 1;
            while i < chars.len() && is_mod(chars[i]) {
                piece.push(chars[i]);
                i += 1;
            }
            while i + 1 < chars.len() && chars[i] as u32 == 0x200D && is_pict(chars[i + 1]) {
                piece.push(chars[i]);
                piece.push(chars[i + 1]);
                i += 2;
                while i < chars.len() && is_mod(chars[i]) {
                    piece.push(chars[i]);
                    i += 1;
                }
            }
        } else {
            return None;
        }
        out.push(piece);
        if out.len() > 3 {
            return None;
        }
    }
    (!out.is_empty()).then_some(out)
}

/// How an emoji moves (as in the phone app).
#[derive(Debug, Clone, Copy)]
pub enum Motion {
    Beat,
    Shake,
    Wave,
    Pop,
    Flicker,
    Launch,
    Drip,
    Jolt,
    Bounce,
}

pub fn motion_of(emoji: &str) -> Motion {
    let base: String = emoji.chars().filter(|c| !matches!(*c as u32, 0x1F3FB..=0x1F3FF)).collect();
    let has = |list: &str| list.contains(base.as_str());
    if has("❤️🧡💛💚💙💜🖤🤍🤎💖💗💓💞💕💘💝❣️♥️😍🥰😘💋🫶") {
        Motion::Beat
    } else if has("😂🤣😆😹😁😄😅🙈🤪😜😝😛") {
        Motion::Shake
    } else if has("👋🤚✋🖐️🙋💃🕺") {
        Motion::Wave
    } else if has("👍👎👏🙌💪🤝👌✌️🤞🫡✅💯🎯🎉🥳🎊🍾🥂🎂🎁") {
        Motion::Pop
    } else if has("🔥⚡✨💥🌟⭐💫🎆🎇") {
        Motion::Flicker
    } else if has("🚀🛸✈️🎈🕊️") {
        Motion::Launch
    } else if has("😢😭🥺😿💧😓😥") {
        Motion::Drip
    } else if has("😮😱🤯😲😳🙀‼️❗⁉️") {
        Motion::Jolt
    } else {
        Motion::Bounce
    }
}

/// Where an emoji is at time `ms` (its own start shifted by `delay`): extra
/// size, and shift right/up in pixels. One cycle, then a pause, again.
pub fn pose(motion: Motion, ms: u64, delay: u64) -> (f32, f32, f32) {
    let cycle = 1100u64;
    let pause = 1700u64;
    let t = ms.saturating_sub(delay) % (cycle + pause);
    if t >= cycle {
        return (0.0, 0.0, 0.0);
    }
    let p = t as f32 / cycle as f32;
    let wave = |n: f32| (p * std::f32::consts::PI * n).sin();
    let fade = 1.0 - p;
    match motion {
        Motion::Beat => (if p < 0.5 { 10.0 * wave(4.0).abs() * fade } else { 0.0 }, 0.0, 0.0),
        Motion::Shake => (0.0, 7.0 * wave(8.0) * fade, 3.0 * wave(4.0).abs() * fade),
        Motion::Wave => (0.0, 6.0 * wave(6.0) * fade, 0.0),
        Motion::Pop => (if p < 0.4 { 14.0 * wave(2.5).max(0.0) } else { 0.0 }, 0.0, if p < 0.3 { 10.0 * wave(3.3).max(0.0) } else { 0.0 }),
        Motion::Flicker => (5.0 * wave(10.0).abs() * fade, 2.0 * wave(12.0) * fade, 0.0),
        Motion::Launch => {
            if p < 0.45 {
                (-p * 10.0, p * 40.0, p * 90.0)
            } else if p < 0.7 {
                let q = (p - 0.45) / 0.25;
                (0.0, -15.0 * (1.0 - q), -20.0 * (1.0 - q))
            } else {
                (0.0, 0.0, 0.0)
            }
        }
        Motion::Drip => (0.0, 0.0, -3.0 * wave(4.0).abs()),
        Motion::Jolt => (if p < 0.25 { 16.0 * wave(4.0).max(0.0) } else { 0.0 }, if p < 0.2 { 4.0 * wave(10.0) } else { 0.0 }, 0.0),
        Motion::Bounce => (0.0, 0.0, if p < 0.5 { 12.0 * wave(2.0).max(0.0) } else { 4.0 * wave(4.0).max(0.0) * fade }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn emoji_only_finds_pieces() {
        assert_eq!(emoji_only("❤️").unwrap(), vec!["❤️"]);
        assert_eq!(emoji_only("😂 😂").unwrap().len(), 2);
        assert_eq!(emoji_only("👍🏽").unwrap(), vec!["👍🏽"]);
        assert_eq!(emoji_only("👨‍👩‍👧").unwrap().len(), 1);
        assert_eq!(emoji_only("🇩🇪").unwrap().len(), 1);
        assert!(emoji_only("hi 😀").is_none());
        assert!(emoji_only("🔥🔥🔥🔥").is_none());
        assert!(emoji_only("").is_none());
    }

    #[test]
    fn ticks_follow_the_relays() {
        let hop = |r: &str, ok: Option<bool>| Hop { relay: r.into(), ok, ..Default::default() };
        let mut r = Route { out: true, from_10050: true, peer_inbox: vec!["wss://inbox/".into()], ..Default::default() };
        r.to_peer = vec![hop("wss://inbox/", None)];
        assert_eq!(r.ticks(), Some(Ticks::Sending));
        r.to_peer = vec![hop("wss://inbox/", Some(false))];
        assert_eq!(r.ticks(), Some(Ticks::Failed));
        r.to_peer = vec![hop("wss://inbox/", Some(true))];
        assert_eq!(r.ticks(), Some(Ticks::Delivered));
        r.from_10050 = false;
        assert_eq!(r.ticks(), Some(Ticks::Sent));
    }
}
