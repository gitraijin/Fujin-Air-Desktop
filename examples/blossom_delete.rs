//! Deletes a blob from a Blossom server (BUD-02), signed with the key that
//! uploaded it: `blossom_delete <nsec> <server> <sha256>`. For cleaning up
//! test uploads.
use base64::Engine;
use nostr_sdk::prelude::*;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    let (keys, server, hash) = (Keys::parse(&args[1])?, args[2].trim_end_matches('/').to_string(), args[3].clone());
    let expires = Timestamp::now().as_secs() + 300;
    let auth = EventBuilder::new(Kind::Custom(24242), format!("Delete {hash}"))
        .tags([Tag::custom("t", ["delete"]), Tag::custom("x", [hash.clone()]), Tag::custom("expiration", [expires.to_string()])])
        .finalize(&keys)?;
    let header = format!("Nostr {}", base64::engine::general_purpose::STANDARD.encode(auth.as_json()));
    let res = reqwest::Client::new().delete(format!("{server}/{hash}")).header("Authorization", header).send().await?;
    println!("DELETE {} → {}", hash, res.status());
    let check = reqwest::Client::new().head(format!("{server}/{hash}")).send().await?;
    println!("HEAD afterwards → {}", check.status());
    Ok(())
}
