//! Answers a nostrconnect:// link the way Kinko (Bunker.kt) does: a connect
//! response with a random id and the secret as result, sent to the link's
//! relays, then get_public_key / sign_event requests on those relays.
//! For checking the QR login without a phone.
//!
//!     cargo run --example kinko_sim -- <user nsec> '<nostrconnect://…>'

use iced::futures::StreamExt;
use nostr_sdk::prelude::*;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let user = Keys::parse(&args[0])?;
    let url = Url::parse(&args[1])?;
    let app = PublicKey::from_hex(url.host_str().ok_or("no app key")?)?;
    let relays: Vec<String> = url.query_pairs().filter(|(k, _)| k == "relay").map(|(_, v)| v.to_string()).collect();
    let secret = url.query_pairs().find(|(k, _)| k == "secret").map(|(_, v)| v.to_string());
    let name = url.query_pairs().find(|(k, _)| k == "name").map(|(_, v)| v.to_string());
    println!("app {name:?}, relays {relays:?}");

    let client = Client::builder().build();
    for r in &relays {
        client.add_relay(r).await?;
    }
    client.connect().and_wait(std::time::Duration::from_secs(5)).await;
    let filter = Filter::new().kind(Kind::NostrConnect).pubkey(user.public_key()).since(Timestamp::now() - 60);
    let mut notes = client.notifications();
    client.subscribe(filter).await?;

    let reply = |msg: serde_json::Value| {
        let content = nip44::encrypt(user.secret_key(), &app, msg.to_string(), nip44::Version::V2).unwrap();
        EventBuilder::new(Kind::NostrConnect, content).tag(Tag::public_key(app)).finalize(&user).unwrap()
    };
    let id = &Keys::generate().public_key().to_hex()[..16];
    let out = client.send_event(&reply(serde_json::json!({"id": id, "result": secret.clone().unwrap_or("ack".into())}))).await?;
    println!("connect answer sent: ok on {:?}, failed on {:?}", out.success, out.failed);

    while let Some(n) = notes.next().await {
        let ClientNotification::Event { event, .. } = n else { continue };
        if event.pubkey != app {
            continue;
        }
        let Ok(plain) = nip44::decrypt(user.secret_key(), &app, &event.content) else { continue };
        let rpc: serde_json::Value = serde_json::from_str(&plain)?;
        let method = rpc["method"].as_str().unwrap_or("");
        println!("request {method}");
        let result = match method {
            "get_public_key" => user.public_key().to_hex(),
            "sign_event" => {
                let unsigned: UnsignedEvent = UnsignedEvent::from_json(rpc["params"][0].as_str().unwrap_or("{}"))?;
                user.sign_event(unsigned)?.as_json()
            }
            "ping" => "pong".into(),
            _ => continue,
        };
        client.send_event(&reply(serde_json::json!({"id": rpc["id"], "result": result}))).await?;
    }
    Ok(())
}
