//! A NIP-46 remote signer for testing the signer-app login without a phone.
//! Approves everything and prints each request.
//!
//!     cargo run --example test_bunker -- bunker  <user nsec> <relay,relay…> # prints a bunker:// link
//!     cargo run --example test_bunker -- connect <user nsec> '<nostrconnect://…>'
//!
//! `connect` plays the phone that scanned the app's QR code.

use nostr_connect::prelude::*;

struct ApproveAll;

impl NostrConnectSignerActions for ApproveAll {
    fn approve(&self, public_key: &PublicKey, req: &NostrConnectRequest) -> bool {
        let short = &public_key.to_hex()[..8];
        println!("approve {short}…: {:?}", req.method());
        true
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let user = Keys::parse(&args[1])?;
    let keys = NostrConnectKeys::new(Keys::generate(), user);
    let signer = match args[0].as_str() {
        "bunker" => NostrConnectRemoteSigner::new(keys, args[2].split(','), Some("testsecret".into()), None)?,
        "connect" => NostrConnectRemoteSigner::from_uri(NostrConnectUri::parse(&args[2])?, keys, None)?,
        other => return Err(format!("unknown command {other}").into()),
    };
    println!("{}", signer.bunker_uri());
    signer.serve(ApproveAll).await?;
    Ok(())
}
