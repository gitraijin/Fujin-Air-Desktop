//! Which relays answer NIP-50 profile searches: `people_probe <query>`.
use nostr_sdk::prelude::*;
use std::time::Duration;

#[tokio::main]
async fn main() {
    let q = std::env::args().nth(1).unwrap_or_else(|| "jack".into());
    for relay in ["wss://relay.nostr.band", "wss://search.nos.today", "wss://relay.ditto.pub", "wss://nostr.wine", "wss://relay.noswhere.com", "wss://relay.primal.net", "wss://antiprimal.net", "wss://index.hzrd149.com"] {
        let client = Client::default();
        let _ = client.add_relay(relay).await;
        client.connect().await;
        let t = std::time::Instant::now();
        let f = Filter::new().kind(Kind::Metadata).search(&q).limit(20);
        match client.fetch_events(f).timeout(Duration::from_secs(6)).await {
            Ok(evs) => {
                let names: Vec<String> = evs.iter().take(5).map(|e| Metadata::from_json(&e.content).ok().and_then(|m| m.name.or(m.display_name)).unwrap_or_default()).collect();
                println!("{relay}: {} in {:?} {:?}", evs.len(), t.elapsed(), names);
            }
            Err(e) => println!("{relay}: error {e}"),
        }
        client.shutdown().await;
    }
}
