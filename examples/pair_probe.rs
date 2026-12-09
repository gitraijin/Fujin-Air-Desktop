//! Plays the desktop app's side of the QR-code login against real relays:
//! prints a nostrconnect:// link (scan it with Kinko, or hand it to
//! `test_bunker connect`), then waits for the signer like the app does.
//!
//!     cargo run --example pair_probe -- [relay,relay…]

use std::time::{Duration, Instant};

use nostr_connect::prelude::*;

fn enc(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let relays = std::env::args().nth(1).unwrap_or_else(|| "wss://relay.nsec.app,wss://relay.damus.io".into());
    let keys = Keys::generate();
    let secret = &Keys::generate().secret_key().to_secret_hex()[..16];
    let mut uri = format!("nostrconnect://{}?", keys.public_key().to_hex());
    for r in relays.split(',') {
        uri.push_str(&format!("relay={}&", enc(r.trim())));
    }
    uri.push_str(&format!("secret={secret}&name={}&metadata={}", enc("Pair Probe"), enc("{\"name\":\"Pair Probe\"}")));
    println!("{uri}");
    let started = Instant::now();
    let connect = NostrConnect::new(NostrConnectUri::parse(&uri)?, keys, Duration::from_secs(180), None)?;
    let pubkey = connect.get_public_key_async().await?;
    println!("logged in as {} after {:?}", pubkey.to_bech32()?, started.elapsed());
    let ev = EventBuilder::new(Kind::TextNote, "pair probe").finalize_async(&connect).await?;
    println!("signed {} after {:?}", ev.id, started.elapsed());
    Ok(())
}
