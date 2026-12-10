//! Looks at live streams (30311) with odd stream links and NIP-71 video events.
use nostr_sdk::prelude::*;
use std::time::Duration;

#[tokio::main]
async fn main() {
    let client = Client::default();
    for r in ["wss://relay.damus.io", "wss://nos.lol", "wss://relay.primal.net", "wss://relay.zap.stream"] {
        let _ = client.add_relay(r).await;
    }
    client.connect().await;
    let live = client.fetch_events(Filter::new().kind(Kind::Custom(30311)).limit(300)).timeout(Duration::from_secs(8)).await.unwrap();
    for e in live.iter() {
        let s: Vec<String> = e.tags.iter().map(|t| t.as_slice()).filter(|t| t.len() >= 2 && t[0] == "streaming").map(|t| t[1].clone()).collect();
        if s.iter().any(|u| !u.contains(".m3u8")) {
            let status = e.tags.iter().map(|t| t.as_slice()).find(|t| t.len() >= 2 && t[0] == "status").map(|t| t[1].clone()).unwrap_or_default();
            println!("LIVE {status} {:?}", s);
        }
    }
    let vids = client.fetch_events(Filter::new().kinds([Kind::Custom(21), Kind::Custom(22), Kind::Custom(34235), Kind::Custom(34236)]).limit(6)).timeout(Duration::from_secs(8)).await.unwrap();
    for e in vids.iter().take(4) {
        println!("VIDEO kind {} content={:.120} tags={:.300}", e.kind, e.content.replace('\n', " "), format!("{:?}", e.tags.iter().map(|t| t.as_slice().to_vec()).collect::<Vec<_>>()));
    }
}
