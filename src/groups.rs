//! Relay-based groups (NIP-29), ported from the phone app's `src/nostr/groups.ts`.
//!
//! A group lives on exactly one relay and is addressed as relay + id. The relay
//! keeps members and admins and signs the group's metadata (kinds 39000–39003)
//! with its own key.

use nostr_sdk::prelude::*;

pub const GROUP_LIST: u16 = 10009;
pub const CHAT: u16 = 9;
/// Forum-style threads (NIP-7D) and comments on them (NIP-22).
pub const THREAD: u16 = 11;
pub const COMMENT: u16 = 1111;
pub const REACTION: u16 = 7;
pub const JOIN: u16 = 9021;
pub const LEAVE: u16 = 9022;
pub const META: u16 = 39000;
pub const EMOJI_LIST: u16 = 10030;
pub const EMOJI_SET: u16 = 30030;
pub const ADMINS: u16 = 39001;
pub const MEMBERS: u16 = 39002;
pub const ROLES: u16 = 39003;
/* Moderation (sent by admins, checked by the relay). */
pub const PUT_USER: u16 = 9000;
pub const REMOVE_USER: u16 = 9001;
pub const EDIT_META: u16 = 9002;
pub const DELETE_EVENT: u16 = 9005;
pub const CREATE_GROUP: u16 = 9007;
pub const DELETE_GROUP: u16 = 9008;
pub const CREATE_INVITE: u16 = 9009;

/// Relays known to host public groups (checked 2026-11-30).
pub const SUGGESTED_RELAYS: [&str; 2] = ["wss://pyramid.fiatjaf.com", "wss://groups.hzrd149.com"];

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct GroupRef {
    pub relay: String,
    pub id: String,
}

impl GroupRef {
    pub fn new(relay: impl Into<String>, id: impl Into<String>) -> Self {
        Self { relay: relay.into(), id: id.into() }
    }

    /// The shareable group code (host'id), as Nostrord, Chachi and Flotilla use it.
    pub fn code(&self) -> String {
        let host = self.relay.strip_prefix("wss://").unwrap_or(&self.relay);
        format!("{host}'{}", self.id)
    }
}

#[derive(Debug, Clone)]
pub struct GroupMeta {
    pub id: String,
    pub name: String,
    pub picture: Option<String>,
    pub about: Option<String>,
    /// Only members may read.
    pub is_private: bool,
    /// Joining needs an admin (or an invite code).
    pub is_closed: bool,
    /// Only members may write.
    pub restricted: bool,
    /// Not listed for non-members.
    pub hidden: bool,
    pub parent: Option<String>,
    /// Subgroups ("channels") in the order the admins chose.
    pub children: Vec<String>,
    pub created_at: u64,
    /// Who signed it: must be the relay's own key when the relay names one.
    pub signer: PublicKey,
}

/// `wss://Host/` → `wss://host`; None for anything that is not a websocket URL.
pub fn normalize_relay(url: &str) -> Option<String> {
    let parsed = RelayUrl::parse(url.trim()).ok()?;
    Some(parsed.to_string().trim_end_matches('/').to_string())
}

/// Group codes as Nostrord, Chachi and Flotilla share them: "host'id" or "wss://host'id".
pub fn parse_group_code(code: &str) -> Option<GroupRef> {
    let (host, id) = code.trim().split_once('\'')?;
    let id_ok = !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    if host.is_empty() || !id_ok {
        return None;
    }
    let url = if host.starts_with("ws://") || host.starts_with("wss://") { host.to_string() } else { format!("wss://{host}") };
    Some(GroupRef::new(normalize_relay(&url)?, id))
}

fn tag<'a>(event: &'a Event, name: &str) -> Option<&'a [String]> {
    event.tags.iter().map(|t| t.as_slice()).find(|t| t.first().is_some_and(|n| n == name))
}

fn tag_value(event: &Event, name: &str) -> Option<String> {
    tag(event, name).and_then(|t| t.get(1)).map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

/// The group an event belongs to (its `h` tag).
pub fn group_of(event: &Event) -> Option<String> {
    tag_value(event, "h")
}

/// Groups in a NIP-51 kind 10009 list: ["group", id, relay, name?].
pub fn parse_group_list(event: &Event) -> Vec<GroupRef> {
    let mut out: Vec<GroupRef> = Vec::new();
    for t in event.tags.iter().map(|t| t.as_slice()) {
        let [name, id, url, ..] = t else { continue };
        if name != "group" || id.is_empty() {
            continue;
        }
        let Some(relay) = normalize_relay(url) else { continue };
        let group = GroupRef::new(relay, id.clone());
        if !out.contains(&group) {
            out.push(group);
        }
    }
    out
}

pub fn parse_group_meta(event: &Event) -> Option<GroupMeta> {
    let id = tag_value(event, "d")?;
    Some(GroupMeta {
        name: tag_value(event, "name").unwrap_or_else(|| id.clone()),
        picture: tag_value(event, "picture"),
        about: tag_value(event, "about"),
        is_private: tag(event, "private").is_some(),
        is_closed: tag(event, "closed").is_some(),
        restricted: tag(event, "restricted").is_some(),
        hidden: tag(event, "hidden").is_some(),
        parent: tag_value(event, "parent"),
        children: event
            .tags
            .iter()
            .map(|t| t.as_slice())
            .filter(|t| t.first().is_some_and(|n| n == "child"))
            .filter_map(|t| t.get(1).cloned())
            .collect(),
        created_at: event.created_at.as_secs(),
        signer: event.pubkey,
        id,
    })
}

/// Pubkeys in a member (39002) or admin (39001) list.
pub fn parse_people(event: &Event) -> Vec<PublicKey> {
    event
        .tags
        .iter()
        .map(|t| t.as_slice())
        .filter(|t| t.first().is_some_and(|n| n == "p"))
        .filter_map(|t| t.get(1).and_then(|p| PublicKey::from_hex(p).ok()))
        .collect()
}

/// The reply target of a chat message (its q tag), if any.
pub fn reply_target(event: &Event) -> Option<EventId> {
    tag(event, "q").and_then(|t| t.get(1)).and_then(|id| EventId::from_hex(id).ok())
}

/// Message text without the leading quote reference a reply carries.
pub fn chat_text(event: &Event) -> String {
    let text = event.content.trim_start();
    if reply_target(event).is_some() && (text.starts_with("nostr:nevent1") || text.starts_with("nostr:note1")) {
        let rest = text.split_once(char::is_whitespace).map(|(_, r)| r).unwrap_or("");
        return rest.trim_start().to_string();
    }
    event.content.clone()
}

/// The reacted-to event of a reaction (NIP-25: the last e tag).
pub fn reaction_target(event: &Event) -> Option<EventId> {
    event
        .tags
        .iter()
        .map(|t| t.as_slice())
        .rfind(|t| t.first().is_some_and(|n| n == "e"))
        .and_then(|t| t.get(1))
        .and_then(|id| EventId::from_hex(id).ok())
}

/// NIP-29 timeline references: the first 8 hex characters of up to three
/// recent events by others, so a message cannot be replayed out of context.
fn previous_tag<'a>(recent_newest_first: impl Iterator<Item = &'a Event>, me: &PublicKey) -> Option<Tag> {
    let refs: Vec<String> =
        recent_newest_first.filter(|e| &e.pubkey != me).take(3).map(|e| e.id.to_hex()[..8].to_string()).collect();
    (!refs.is_empty()).then(|| Tag::custom("previous", refs))
}

/// A chat message, optionally as a reply (NIP-C7: q tag plus the quoted event in the text).
pub fn chat_builder<'a>(
    group: &GroupRef,
    text: &str,
    recent_newest_first: impl Iterator<Item = &'a Event>,
    me: &PublicKey,
    reply_to: Option<&Event>,
    extra: Vec<Tag>,
) -> EventBuilder {
    let mut tags = vec![Tag::custom("h", [group.id.clone()])];
    tags.extend(extra);
    let mut content = text.to_string();
    if let Some(parent) = reply_to {
        tags.push(Tag::custom(
            "q",
            [parent.id.to_hex(), group.relay.clone(), parent.pubkey.to_hex()],
        ));
        let relays: Vec<RelayUrl> = RelayUrl::parse(&group.relay).into_iter().collect();
        let nevent = Nip19Event::new(parent.id).author(parent.pubkey).kind(parent.kind).relays(relays);
        if let Ok(code) = nevent.to_bech32() {
            content = format!("nostr:{code}\n{text}");
        }
    }
    tags.extend(previous_tag(recent_newest_first, me));
    EventBuilder::new(Kind::Custom(CHAT), content).tags(tags)
}

/// A reaction; `custom` is the picture of a custom emoji (`emoji` = ":code:").
pub fn reaction_builder(group: &GroupRef, target: &Event, emoji: &str, custom: Option<&str>) -> EventBuilder {
    let code = emoji.strip_prefix(':').and_then(|e| e.strip_suffix(':'));
    let emoji_tag = code.zip(custom).map(|(code, url)| Tag::custom("emoji", [code.to_string(), url.to_string()]));
    EventBuilder::new(Kind::Custom(REACTION), emoji).tags(emoji_tag).tags([
        Tag::custom("e", [target.id.to_hex(), group.relay.clone()]),
        Tag::custom("p", [target.pubkey.to_hex()]),
        Tag::custom("k", [target.kind.as_u16().to_string()]),
        Tag::custom("h", [group.id.clone()]),
    ])
}

/// A join request; `code` is an invite code for closed groups.
pub fn join_builder(group: &GroupRef, code: Option<&str>) -> EventBuilder {
    let code = code.map(str::trim).filter(|c| !c.is_empty()).map(|c| Tag::custom("code", [c.to_string()]));
    EventBuilder::new(Kind::Custom(JOIN), "").tag(Tag::custom("h", [group.id.clone()])).tags(code)
}

fn moderation(kind: u16, group: &GroupRef) -> EventBuilder {
    EventBuilder::new(Kind::Custom(kind), "").tag(Tag::custom("h", [group.id.clone()]))
}

/// Adds someone to the group, optionally with roles (e.g. "admin").
pub fn put_user_builder(group: &GroupRef, who: &PublicKey, roles: &[String]) -> EventBuilder {
    let mut tag = vec![who.to_hex()];
    tag.extend(roles.iter().cloned());
    moderation(PUT_USER, group).tag(Tag::custom("p", tag))
}

pub fn remove_user_builder(group: &GroupRef, who: &PublicKey) -> EventBuilder {
    moderation(REMOVE_USER, group).tag(Tag::custom("p", [who.to_hex()]))
}

/// What an admin can set about a group.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MetaEdit {
    pub name: String,
    pub about: String,
    pub picture: String,
    pub is_private: bool,
    pub is_closed: bool,
    /// Only members may write.
    pub restricted: bool,
    /// Not listed for non-members.
    pub hidden: bool,
}

/// New metadata. Both spellings of the flags go along: relay29 reads
/// public/private and open/closed, newer relays only look for private/closed.
pub fn edit_meta_builder(group: &GroupRef, m: &MetaEdit) -> EventBuilder {
    let mut b = moderation(EDIT_META, group).tag(Tag::custom("name", [m.name.trim().to_string()]));
    b = b.tag(Tag::custom("about", [m.about.trim().to_string()]));
    if !m.picture.trim().is_empty() {
        b = b.tag(Tag::custom("picture", [m.picture.trim().to_string()]));
    }
    b = b.tag(Tag::custom(if m.is_private { "private" } else { "public" }, Vec::<String>::new()));
    b = b.tag(Tag::custom(if m.is_closed { "closed" } else { "open" }, Vec::<String>::new()));
    if m.restricted {
        b = b.tag(Tag::custom("restricted", Vec::<String>::new()));
    }
    if m.hidden {
        b = b.tag(Tag::custom("hidden", Vec::<String>::new()));
    }
    b
}

pub fn delete_event_builder(group: &GroupRef, id: &EventId) -> EventBuilder {
    moderation(DELETE_EVENT, group).tag(Tag::custom("e", [id.to_hex()]))
}

pub fn create_group_builder(group: &GroupRef) -> EventBuilder {
    moderation(CREATE_GROUP, group)
}

pub fn delete_group_builder(group: &GroupRef) -> EventBuilder {
    moderation(DELETE_GROUP, group)
}

pub fn create_invite_builder(group: &GroupRef, code: &str) -> EventBuilder {
    moderation(CREATE_INVITE, group).tag(Tag::custom("code", [code.to_string()]))
}

/// Role names a relay offers (kind 39003: ["role", name, description?]).
pub fn parse_roles(event: &Event) -> Vec<String> {
    event
        .tags
        .iter()
        .map(|t| t.as_slice())
        .filter(|t| t.len() >= 2 && t[0] == "role" && !t[1].trim().is_empty())
        .map(|t| t[1].trim().to_string())
        .collect()
}

/// A pronounceable random word like "tabomi", from fresh random bytes:
/// for new group ids ("tabomi-keruna") and invite codes.
pub fn random_word(syllables: usize) -> String {
    const C: &[u8] = b"bdfgklmnprstvz";
    const V: &[u8] = b"aeiou";
    let bytes = Keys::generate().secret_key().to_secret_bytes();
    (0..syllables)
        .flat_map(|i| [C[bytes[2 * i] as usize % C.len()] as char, V[bytes[2 * i + 1] as usize % V.len()] as char])
        .collect()
}

pub fn new_group_id() -> String {
    format!("{}-{}", random_word(3), random_word(3))
}

pub fn leave_builder(group: &GroupRef) -> EventBuilder {
    EventBuilder::new(Kind::Custom(LEAVE), "").tag(Tag::custom("h", [group.id.clone()]))
}

/// A new version of a list event (kind 3 follows, 10000 mutes) with `target`
/// added or removed as a `p` tag. Everything else (other tags, the content,
/// which may hold encrypted entries) stays as it was.
pub fn toggle_person(base: Option<&Event>, kind: Kind, target: &PublicKey, add: bool) -> EventBuilder {
    let hex = target.to_hex();
    let mut tags: Vec<Tag> = base
        .map(|e| {
            e.tags
                .iter()
                .filter(|t| {
                    let t = t.as_slice();
                    !(t.first().is_some_and(|n| n == "p") && t.get(1) == Some(&hex))
                })
                .cloned()
                .collect()
        })
        .unwrap_or_default();
    if add {
        tags.push(Tag::custom("p", [hex]));
    }
    EventBuilder::new(kind, base.map(|e| e.content.clone()).unwrap_or_default()).tags(tags)
}

/// Relay answers to a join request: already a member counts as success.
pub enum JoinOutcome {
    Member,
    Pending,
    Failed(String),
}

pub fn join_outcome(reason: &str) -> JoinOutcome {
    let lower = reason.to_lowercase();
    if lower.starts_with("duplicate") {
        JoinOutcome::Member
    } else if ["pending", "review", "approval", "await"].iter().any(|w| lower.contains(w)) {
        JoinOutcome::Pending
    } else {
        JoinOutcome::Failed(reason.to_string())
    }
}

/// Is this a relay's answer that means "log in first" or "members only"?
pub fn is_auth_reason(reason: &str) -> bool {
    reason.starts_with("auth-required") || reason.starts_with("restricted")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moderation_events() {
        let keys = Keys::generate();
        let group = GroupRef::new("wss://groups.example.com", "abc");
        let m = MetaEdit { name: "Tea".into(), about: "".into(), picture: "".into(), is_private: true, is_closed: false, ..MetaEdit::default() };
        let e = edit_meta_builder(&group, &m).finalize(&keys).unwrap();
        assert_eq!(e.kind, Kind::Custom(EDIT_META));
        assert_eq!(group_of(&e).as_deref(), Some("abc"));
        assert!(tag(&e, "private").is_some() && tag(&e, "open").is_some() && tag(&e, "picture").is_none());
        let who = Keys::generate().public_key();
        let e = put_user_builder(&group, &who, &["admin".into()]).finalize(&keys).unwrap();
        assert_eq!(tag(&e, "p").unwrap(), &["p".to_string(), who.to_hex(), "admin".into()]);
        let id = new_group_id();
        assert_eq!(id.len(), 13);
        assert!(parse_group_code(&format!("groups.example.com'{id}")).is_some());
        let e = join_builder(&group, Some(" xyz ")).finalize(&keys).unwrap();
        assert_eq!(tag_value(&e, "code").as_deref(), Some("xyz"));
    }

    #[test]
    fn codes() {
        let g = parse_group_code("groups.hzrd149.com'abc_1").unwrap();
        assert_eq!(g.relay, "wss://groups.hzrd149.com");
        assert_eq!(g.code(), "groups.hzrd149.com'abc_1");
        assert!(parse_group_code("wss://pyramid.fiatjaf.com'x").is_some());
        assert!(parse_group_code("nohost").is_none());
        assert!(parse_group_code("host'bad id").is_none());
    }

    #[test]
    fn list_toggle() {
        let keys = Keys::generate();
        let a = Keys::generate().public_key();
        let b = Keys::generate().public_key();
        let base = EventBuilder::new(Kind::ContactList, "{\"relay\":1}")
            .tags([Tag::custom("p", [a.to_hex()]), Tag::custom("t", ["nostr"])])
            .finalize(&keys)
            .unwrap();
        let added = toggle_person(Some(&base), Kind::ContactList, &b, true).finalize(&keys).unwrap();
        assert_eq!(parse_people(&added), vec![a, b]);
        assert_eq!(added.content, base.content);
        assert!(added.tags.iter().any(|t| t.as_slice()[0] == "t"));
        let removed = toggle_person(Some(&added), Kind::ContactList, &a, false).finalize(&keys).unwrap();
        assert_eq!(parse_people(&removed), vec![b]);
    }

    #[test]
    fn reply_text() {
        let keys = Keys::generate();
        let parent = EventBuilder::new(Kind::Custom(CHAT), "hi").finalize(&keys).unwrap();
        let group = GroupRef::new("wss://groups.hzrd149.com", "g");
        let reply = chat_builder(&group, "hello", std::iter::once(&parent), &Keys::generate().public_key(), Some(&parent), vec![])
            .finalize(&keys)
            .unwrap();
        assert_eq!(reply_target(&reply), Some(parent.id));
        assert_eq!(chat_text(&reply), "hello");
        assert!(reply.tags.iter().any(|t| t.as_slice()[0] == "previous"));
    }
}
