//! Fills examples/local_relay with a small made-up world, for looking at the
//! app and for tests without public relays:
//!
//!     cargo run --example demo_seed -- <config dir>
//!
//! Writes fujin-air/accounts.json with a fresh throwaway key below <config
//! dir>; start the app with XDG_CONFIG_HOME=<config dir> and
//! FUJIN_BOOTSTRAP=ws://127.0.0.1:7777.

use std::time::Duration;

use nostr_sdk::prelude::*;

const RELAY: &str = "ws://127.0.0.1:7777";
const PEOPLE: [&str; 12] = ["Aiko", "Benno", "Clara", "Daichi", "Elena", "Finn", "Greta", "Hiro", "Ines", "Jonas", "Kaede", "Luca"];
const LINES: [&str; 8] = [
    "Morning walk along the river, then coffee. #plebchain",
    "Rust 2024 makes async closures so much nicer. #rust",
    "My node has been up for 200 days now. #bitcoin",
    "**Reminder:** back up your keys before you *travel*.",
    "Anyone tried the new drum patterns? The wind in the last bar is great.",
    "Bread out of the oven, still warm. 🍞",
    "Reading about lighthouses again. They used red light to keep night vision. #light",
    "A long note about nothing in particular: it goes on for a while so that line breaks, text size and line spacing can be seen. The second sentence is here for the same reason, and the third one closes the paragraph without adding anything new.",
];

#[tokio::main]
async fn main() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let dir = std::path::PathBuf::from(std::env::args().nth(1).ok_or("usage: demo_seed <config dir>")?).join("fujin-air");
    let client = Client::default();
    client.add_relay(RELAY).await?;
    client.connect().and_wait(Duration::from_secs(4)).await;
    let now = Timestamp::now().as_secs();
    let at = |ago: u64| Timestamp::from(now - ago);
    let me = Keys::generate();
    let people: Vec<Keys> = PEOPLE.iter().map(|_| Keys::generate()).collect();
    let mut events: Vec<Event> = Vec::new();
    let profile = |name: &str, about: &str| format!(r#"{{"name":"{name}","about":"{about}"}}"#);
    events.push(EventBuilder::new(Kind::Metadata, profile("Raiden", "Tester")).finalize(&me)?);
    for (k, n) in people.iter().zip(PEOPLE) {
        events.push(EventBuilder::new(Kind::Metadata, profile(n, "Made up for tests")).finalize(k)?);
    }
    events.push(EventBuilder::new(Kind::ContactList, "").tags(people.iter().take(10).map(|k| Tag::public_key(k.public_key()))).finalize(&me)?);
    events.push(EventBuilder::new(Kind::Custom(10050), "").tag(Tag::custom("relay", [RELAY])).finalize(&me)?);
    events.push(EventBuilder::new(Kind::Custom(10002), "").tag(Tag::custom("r", [RELAY])).finalize(&me)?);
    let mut first = None;
    for i in 0..60u64 {
        let k = &people[(i as usize * 5) % people.len()];
        let line = LINES[i as usize % LINES.len()];
        let tags = line.split(|c: char| c.is_whitespace()).filter_map(|w| w.strip_prefix('#')).map(|t| Tag::hashtag(t.trim_end_matches('.')));
        let e = EventBuilder::new(Kind::TextNote, line).tags(tags).custom_created_at(at(120 + i * 700)).finalize(k)?;
        first.get_or_insert(e.id);
        events.push(e);
    }
    for (i, k) in people.iter().take(4).enumerate() {
        let tag = Tag::custom("e", [first.unwrap().to_hex(), String::new(), "root".into()]);
        events.push(EventBuilder::new(Kind::TextNote, format!("Reply number {}: sounds good to me.", i + 1)).tag(tag).custom_created_at(at(90 - i as u64 * 10)).finalize(k)?);
    }
    let long = "# Night vision\n\nThe eye needs *twenty minutes* to get used to the dark. **Red light** leaves it alone.\n\n## Why red\n\nRods hardly react to long waves.\n\n- Ships use it\n- Observatories too\n\nSo a phone in the tent should be red.";
    events.push(
        EventBuilder::new(Kind::LongFormTextNote, long)
            .tags([Tag::identifier("night"), Tag::custom("title", ["Seeing in the dark"]), Tag::custom("summary", ["Why red light keeps your eyes ready for the night."])])
            .custom_created_at(at(300))
            .finalize(&people[2])?,
    );
    // Two groups with channels; the "relay key" is a throwaway too.
    let relay = Keys::generate();
    for (id, name, about, parent) in [("drums", "Drum circle", "Wind and thunder", None), ("lounge", "Lounge", "Everything else", Some("drums")), ("night", "Night shift", "Red light only", None)] {
        let mut tags = vec![Tag::identifier(id), Tag::custom("name", [name]), Tag::custom("about", [about]), Tag::custom("public", Vec::<String>::new()), Tag::custom("open", Vec::<String>::new())];
        if let Some(p) = parent {
            tags.push(Tag::custom("parent", [p]));
        } else if id == "drums" {
            tags.push(Tag::custom("child", ["lounge"]));
        }
        events.push(EventBuilder::new(Kind::Custom(39000), "").tags(tags).finalize(&relay)?);
        let members = std::iter::once(&me).chain(people.iter()).map(|k| Tag::public_key(k.public_key()));
        events.push(EventBuilder::new(Kind::Custom(39002), "").tag(Tag::identifier(id)).tags(members).finalize(&relay)?);
        for i in 0..40u64 {
            let k = &people[(i as usize * 7) % people.len()];
            events.push(EventBuilder::new(Kind::Custom(9), format!("{name} #{i}: {}", LINES[(i as usize * 3) % LINES.len()])).tag(Tag::custom("h", [id])).custom_created_at(at(9000 - i * 200)).finalize(k)?);
        }
    }
    events.push(EventBuilder::new(Kind::Custom(10009), "").tags([Tag::custom("group", ["drums", RELAY]), Tag::custom("group", ["night", RELAY])]).finalize(&me)?);
    for e in &events {
        if let Err(err) = client.send_event(e).await {
            eprintln!("{}: {err}", e.kind);
        }
    }
    for (i, k) in people.iter().take(3).enumerate() {
        let rumor = EventBuilder::new(Kind::PrivateDirectMessage, format!("Hello from {}! The rehearsal is at eight, bring the small drum.", PEOPLE[i])).tag(Tag::public_key(me.public_key())).finalize_unsigned(k.public_key());
        let wrap = GiftWrapBuilder::new(me.public_key(), rumor).finalize(k)?;
        client.send_event(&wrap).await?;
    }
    std::fs::create_dir_all(&dir)?;
    let (hex, nsec) = (me.public_key().to_hex(), me.secret_key().to_bech32()?);
    std::fs::write(dir.join("accounts.json"), format!(r#"{{"list":[{{"nsec":"{nsec}","pubkey":"{hex}","name":"Raiden"}}],"active":"{hex}"}}"#))?;
    println!("{} events, account in {}", events.len(), dir.display());
    println!("note: {}", first.unwrap().to_bech32()?);
    Ok(())
}
