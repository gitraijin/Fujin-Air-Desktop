//! A second, independent DM client for testing the app's NIP-17 messages
//! against a relay (usually examples/local_relay):
//!
//!     cargo run --example dm_probe -- inbox  <nsec> <inbox,relays> [<publish,relays>]  # kind 10050
//!     cargo run --example dm_probe -- send   <nsec> <npub> <relay> <text>
//!     cargo run --example dm_probe -- listen <nsec> <relay> <seconds>
//!
//!     cargo run --example dm_probe -- keygen
//!     cargo run --example dm_probe -- publish <nsec> <relay> <kind> <content> '<tags json>'
//!     cargo run --example dm_probe -- dump <nsec> <relay> <kinds,comma>
//!
//! `listen` prints every message it can open, oldest first.

use std::time::Duration;

use nostr_sdk::prelude::*;

#[derive(Debug)]
struct Auth(Keys);

impl Authenticator for Auth {
    fn make_auth_event<'a>(
        &'a self,
        relay_url: &'a RelayUrl,
        challenge: &'a str,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Event, nostr_sdk::error::Error>> + Send + 'a>> {
        Box::pin(async move { SignerAuthenticator::new(self.0.clone()).make_auth_event(relay_url, challenge).await })
    }
}

#[tokio::main]
async fn main() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("keygen") {
        let k = Keys::generate();
        println!("{} {}", k.secret_key().to_bech32()?, k.public_key().to_bech32()?);
        return Ok(());
    }
    let keys = Keys::parse(&args[1])?;
    let client = Client::builder().authenticator(Auth(keys.clone())).build();
    match args[0].as_str() {
        "inbox" => {
            // inbox <nsec> <inbox relays, comma> [relays to publish on, comma]
            let inbox: Vec<&str> = args[2].split(',').collect();
            let publish: Vec<&str> = args.get(3).map(|s| s.split(',').collect()).unwrap_or_else(|| inbox.clone());
            for r in &publish {
                client.add_relay(*r).await?;
            }
            client.connect().and_wait(Duration::from_secs(4)).await;
            let tags = inbox.iter().map(|r| Tag::custom("relay", [r.to_string()]));
            let event = EventBuilder::new(Kind::Custom(10050), "").tags(tags).finalize(&keys)?;
            let out = client.send_event(&event).await?;
            println!("inbox published: ok={} failed={:?}", out.success.len(), out.failed);
        }
        "send" => {
            let peer = PublicKey::parse(&args[2])?;
            let relay = &args[3];
            client.add_relay(relay.as_str()).await?;
            client.connect().and_wait(Duration::from_secs(3)).await;
            let rumor = EventBuilder::new(Kind::PrivateDirectMessage, args[4].clone())
                .tag(Tag::custom("p", [peer.to_hex()]))
                .finalize_unsigned(keys.public_key());
            let wrap = GiftWrapBuilder::new(peer, rumor).finalize(&keys)?;
            let out = client.send_event(&wrap).await?;
            println!("sent: ok={} failed={:?}", out.success.len(), out.failed);
        }
        "listen" => {
            let relay = &args[2];
            let secs: u64 = args[3].parse()?;
            client.add_relay(relay.as_str()).await?;
            client.connect().and_wait(Duration::from_secs(3)).await;
            let filter = Filter::new().kind(Kind::Custom(1059)).pubkey(keys.public_key());
            let found = client.fetch_events(filter).timeout(Duration::from_secs(secs)).await?;
            let mut lines: Vec<(Timestamp, String)> = Vec::new();
            for event in found.iter() {
                match UnwrappedGift::from_gift_wrap(&keys, event) {
                    Ok(g) => lines.push((g.rumor.created_at, format!("{} -> {}: {}", g.sender.to_bech32()?, g.rumor.kind.as_u16(), g.rumor.content))),
                    Err(e) => lines.push((event.created_at, format!("cannot open {}: {e}", event.id))),
                }
            }
            lines.sort();
            println!("{} gift wraps", lines.len());
            for (_, l) in lines {
                println!("{l}");
            }
        }
        "publish" => {
            // publish <nsec> <relay> <kind> <content> <tags as JSON array of arrays>
            let relay = &args[2];
            client.add_relay(relay.as_str()).await?;
            client.connect().and_wait(Duration::from_secs(3)).await;
            let tags: Vec<Vec<String>> = serde_json::from_str(&args[5])?;
            let tags = tags.into_iter().map(|t| Tag::parse(t)).collect::<Result<Vec<_>, _>>()?;
            let event = EventBuilder::new(Kind::Custom(args[3].parse()?), args[4].clone()).tags(tags).finalize(&keys)?;
            let out = client.send_event(&event).await?;
            println!("published {}: ok={} failed={:?}", event.id, out.success.len(), out.failed);
        }
        "repost" => {
            // repost <nsec> <relay> <event id hex>: kind 6 carrying the event as JSON
            let relay = &args[2];
            client.add_relay(relay.as_str()).await?;
            client.connect().and_wait(Duration::from_secs(3)).await;
            let id = EventId::from_hex(&args[3])?;
            let found = client.fetch_events(Filter::new().id(id)).timeout(Duration::from_secs(5)).await?;
            let target = found.into_iter().next().ok_or("event not found")?;
            let event = EventBuilder::new(Kind::Repost, target.as_json())
                .tags([Tag::event(target.id), Tag::public_key(target.pubkey), Tag::custom("k", [target.kind.as_u16().to_string()])])
                .finalize(&keys)?;
            let out = client.send_event(&event).await?;
            println!("reposted {}: ok={}", event.id, out.success.len());
        }
        "dump" => {
            // dump <nsec> <relay> <kind,kind,…>: prints matching events as JSON
            let relay = &args[2];
            client.add_relay(relay.as_str()).await?;
            client.connect().and_wait(Duration::from_secs(3)).await;
            let kinds: Vec<Kind> = args[3].split(',').map(|k| Kind::Custom(k.parse().unwrap())).collect();
            for e in client.fetch_events(Filter::new().kinds(kinds)).timeout(Duration::from_secs(4)).await?.iter() {
                println!("{} {}", e.kind.as_u16(), serde_json::to_string(&e.tags)?);
            }
        }
        other => return Err(format!("unknown command {other}").into()),
    }
    Ok(())
}
