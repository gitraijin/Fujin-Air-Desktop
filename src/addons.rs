//! Add-ons: extra console commands (later also panels and themes).
//!
//! Add-ons come only from RaijinHub and are part of the app: nothing is
//! downloaded or run from elsewhere. Whoever wants one opens a pull request
//! with a new entry here (and its commands in `run`). In the app they are
//! switched on and off with `addons on <id>` / `addons off <id>`; the list of
//! switched-on ones is `addons` in settings.json.

use nostr_sdk::prelude::*;

use crate::tr;

pub struct Addon {
    pub id: &'static str,
    pub name: &'static str,
    pub about: &'static str,
    /// (command, what it does)
    pub commands: Vec<(&'static str, &'static str)>,
}

/// Every add-on there is.
pub fn all() -> Vec<Addon> {
    vec![
        Addon {
            id: "keys",
            name: tr("Key tools", "Schlüssel-Werkzeuge"),
            about: tr("Turn npub, note, nevent, nprofile and naddr into hex and back.", "npub, note, nevent, nprofile und naddr in Hex umwandeln und zurück."),
            commands: vec![
                ("decode <npub|note|nevent|nprofile|naddr>", tr("show what is inside", "zeigen, was drinsteckt")),
                ("encode <hex> <npub|note>", tr("hex to npub or note", "Hex in npub oder note")),
            ],
        },
        Addon {
            id: "inspect",
            name: tr("Event inspector", "Event-Inspektor"),
            about: tr("Fetch events and profiles from the relays and show them raw (JSON).", "Events und Profile von den Relays holen und roh zeigen (JSON)."),
            commands: vec![
                ("event <note|nevent|hex>", tr("one event as JSON", "ein Event als JSON")),
                ("profile <npub|nprofile|hex>", tr("someone's profile event (kind 0)", "das Profil-Event von jemandem (Kind 0)")),
            ],
        },
        Addon {
            id: "nostr",
            name: tr("Nostr reference", "Nostr-Nachschlagewerk"),
            about: tr("NIP specifications and NIP-05 identity files.", "NIP-Spezifikationen und NIP-05-Identitätsdateien."),
            commands: vec![
                ("nip <number>", tr("a NIP specification in a side panel (e.g. nip 29)", "eine NIP-Spezifikation im Seitenpanel (z. B. nip 29)")),
                ("nip05 [user@domain.com]", tr("the nostr.json for a domain (current account)", "die nostr.json für eine Domain (aktuelles Konto)")),
            ],
        },
        Addon {
            id: "publish",
            name: tr("Raw publish", "Roh-Senden"),
            about: tr("Sign and send an event of any kind.", "Events jeder Art signieren und senden."),
            commands: vec![
                (PUBLISH_USAGE, tr("(dry-run: sign only, nothing is sent)", "(dry-run: nur signieren, nichts wird gesendet)")),
            ],
        },
    ]
}

/// The add-on a command belongs to.
pub fn owner(cmd: &str) -> Option<&'static str> {
    match cmd {
        "decode" | "encode" => Some("keys"),
        "event" | "profile" => Some("inspect"),
        "nip" | "nip05" => Some("nostr"),
        "publish" => Some("publish"),
        _ => None,
    }
}

pub const PUBLISH_USAGE: &str = "publish <kind> <content> [--tag k=v] … [--dry-run]";

/// Parsed `publish` command: a kind, a content and plain tags.
pub struct Publish {
    pub kind: u16,
    pub content: String,
    pub tags: Vec<(String, String)>,
    pub dry: bool,
}

/// Splits a `publish` line. Everything that is not a flag is content,
/// in the order typed (spaces restored).
pub fn parse_publish(words: &[&str]) -> Result<Publish, &'static str> {
    let Some((&first, rest)) = words.split_first() else {
        return Err(PUBLISH_USAGE);
    };
    let Ok(kind) = first.parse::<u16>() else {
        return Err(PUBLISH_USAGE);
    };
    let mut content = String::new();
    let mut typed = false;
    let mut tags = Vec::new();
    let mut dry = false;
    let mut i = 0;
    while i < rest.len() {
        let w = rest[i];
        if w == "--dry-run" || w == "--dry" {
            dry = true;
        } else if w == "--tag" {
            let Some(v) = rest.get(i + 1) else { return Err("publish: --tag needs a tag") };
            match v.split_once('=') {
                Some((k, val)) => tags.push((k.to_string(), val.to_string())),
                None => tags.push((v.to_string(), String::new())),
            }
            i += 1;
        } else if let Some(v) = w.strip_prefix("--tag=") {
            match v.split_once('=') {
                Some((k, val)) => tags.push((k.to_string(), val.to_string())),
                None => tags.push((v.to_string(), String::new())),
            }
        } else {
            if typed {
                content.push(' ');
            }
            content.push_str(w);
            typed = true;
        }
        i += 1;
    }
    Ok(Publish { kind, content, tags, dry })
}

/// `decode`: what a NIP-19 code holds. Secret keys are never shown.
pub fn decode(code: &str) -> Vec<String> {
    let code = code.trim().trim_start_matches("nostr:");
    if code.starts_with("nsec") || code.starts_with("ncryptsec") {
        return vec![tr("That is a secret key: not shown here (and better not pasted anywhere).", "Das ist ein geheimer Schlüssel: wird hier nicht gezeigt (und besser nirgends einfügen).").into()];
    }
    match Nip19::from_bech32(code) {
        Ok(Nip19::Pubkey(pk)) => vec![format!("npub → pubkey {}", pk.to_hex())],
        Ok(Nip19::Profile(p)) => {
            let mut out = vec![format!("nprofile → pubkey {}", p.public_key.to_hex())];
            out.extend(p.relays.iter().map(|r| format!("  relay {r}")));
            out
        }
        Ok(Nip19::EventId(id)) => vec![format!("note → id {}", id.to_hex())],
        Ok(Nip19::Event(e)) => {
            let mut out = vec![format!("nevent → id {}", e.event_id.to_hex())];
            if let Some(a) = e.author {
                out.push(format!("  author {}", a.to_hex()));
            }
            if let Some(k) = e.kind {
                out.push(format!("  kind {}", k.as_u16()));
            }
            out.extend(e.relays.iter().map(|r| format!("  relay {r}")));
            out
        }
        Ok(Nip19::Coordinate(c)) => {
            let mut out = vec![format!("naddr → {}:{}:{}", c.kind.as_u16(), c.public_key.to_hex(), c.identifier)];
            out.extend(c.relays.iter().map(|r| format!("  relay {r}")));
            out
        }
        Ok(_) => vec![tr("A secret: not shown.", "Ein Geheimnis: wird nicht gezeigt.").into()],
        Err(e) => vec![format!("{} {e}", tr("Not a NIP-19 code:", "Kein NIP-19-Code:"))],
    }
}

/// `encode <hex> <npub|note>`.
pub fn encode(args: &[&str]) -> Vec<String> {
    let (Some(hex), kind) = (args.first(), args.get(1).copied().unwrap_or("npub")) else {
        return vec!["encode <hex> <npub|note>".into()];
    };
    let out = match kind {
        "note" => EventId::from_hex(hex).map_err(|e| e.to_string()).map(|id| id.to_bech32().unwrap_or_default()),
        _ => PublicKey::from_hex(hex).map_err(|e| e.to_string()).map(|pk| pk.to_bech32().unwrap_or_default()),
    };
    vec![out.unwrap_or_else(|e| format!("{} {e}", tr("Does not work:", "Geht nicht:")))]
}

/// What `event` / `profile` should fetch: filter and extra relays from the code.
pub fn target(cmd: &str, code: &str) -> Result<(Filter, Vec<String>), String> {
    let code = code.trim().trim_start_matches("nostr:");
    let relays_of = |r: &[RelayUrl]| r.iter().map(|u| u.to_string()).collect::<Vec<_>>();
    match cmd {
        "event" => match Nip19::from_bech32(code) {
            Ok(Nip19::EventId(id)) => Ok((Filter::new().id(id), vec![])),
            Ok(Nip19::Event(e)) => Ok((Filter::new().id(e.event_id), relays_of(&e.relays))),
            _ => EventId::from_hex(code).map(|id| (Filter::new().id(id), vec![])).map_err(|_| "event <note|nevent|hex>".to_string()),
        },
        _ => match Nip19::from_bech32(code) {
            Ok(Nip19::Pubkey(pk)) => Ok((Filter::new().author(pk).kind(Kind::Metadata).limit(1), vec![])),
            Ok(Nip19::Profile(p)) => Ok((Filter::new().author(p.public_key).kind(Kind::Metadata).limit(1), relays_of(&p.relays))),
            _ => PublicKey::from_hex(code).map(|pk| (Filter::new().author(pk).kind(Kind::Metadata).limit(1), vec![])).map_err(|_| "profile <npub|nprofile|hex>".to_string()),
        },
    }
}

/// The events as pretty JSON lines (the newest first).
pub fn show(mut events: Vec<Event>) -> Vec<String> {
    if events.is_empty() {
        return vec![tr("Nothing found on the relays.", "Auf den Relays nichts gefunden.").into()];
    }
    events.sort_by_key(|e| std::cmp::Reverse(e.created_at));
    events.truncate(1);
    let json = serde_json::to_string_pretty(&events[0]).unwrap_or_default();
    json.lines().map(str::to_string).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn publish_parsing() {
        let p = parse_publish(&["1", "hello", "world", "--tag", "t=nostr", "--dry-run"]).unwrap();
        assert_eq!((p.kind, p.content.as_str(), p.dry), (1, "hello world", true));
        assert_eq!(p.tags, vec![("t".to_string(), "nostr".to_string())]);

        let p = parse_publish(&["10002", "--tag=relay", "wss://x"]).unwrap();
        assert_eq!((p.kind, p.content.as_str()), (10002, "wss://x"));
        assert_eq!(p.tags, vec![("relay".to_string(), String::new())]);

        let p = parse_publish(&["7", "+"]).unwrap();
        assert_eq!((p.kind, p.content.as_str(), p.dry), (7, "+", false));

        assert!(parse_publish(&[]).is_err());
        assert!(parse_publish(&["abc"]).is_err());
        assert!(parse_publish(&["1", "--tag"]).is_err());
        let p = parse_publish(&["1", "--tag", "relay"]).unwrap();
        assert_eq!(p.tags, vec![("relay".to_string(), String::new())]);
    }
}
