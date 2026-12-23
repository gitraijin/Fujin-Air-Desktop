//! A relay in memory on ws://127.0.0.1:7777, for testing without public relays:
//!
//!     cargo run --example local_relay
//!     FUJIN_BOOTSTRAP=ws://127.0.0.1:7777 cargo run
//!
//! Everything is gone when it stops. With FUJIN_AUTH_DM=1 the relay hands out
//! gift wraps (kind 1059) only after a NIP-42 login by their recipient, like
//! most real DM inbox relays.

use nostr_sdk::prelude::*;

#[tokio::main]
async fn main() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let auth_dm = std::env::var("FUJIN_AUTH_DM").is_ok_and(|v| v == "1");
    let relay = LocalRelay::builder().port(7777).auth_dm(auth_dm).rate_limit(RateLimit { max_reqs: 500, notes_per_minute: 100_000 }).build();
    relay.run().await?;
    println!("listening on {}", relay.url().await);
    tokio::signal::ctrl_c().await?;
    relay.shutdown();
    Ok(())
}
