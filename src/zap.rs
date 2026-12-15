//! Zaps (NIP-57) and how the invoice gets paid.
//!
//! The payment chain, in order:
//! 1. the account's signer app (Kinko) over NIP-46: its `pay_invoice`
//!    extension method (a Kinko extension, not a NIP). Kinko keeps the
//!    user's own wallets and pays within the budget the user gave this
//!    app there.
//! 2. the Nostr Wallet Connect string set in this app (NIP-47), if any.
//! 3. else the invoice is handed to a wallet app (lightning: link).
//!
//! When the signer says "no" or does not answer, the invoice is not paid
//! through another way: the payment may already be running there, and
//! paying twice would cost money.

use std::str::FromStr;
use std::time::Duration;

use nostr::event::SignEvent;
use nostr::nips::nip44;
use nostr_sdk::prelude::*;
use sha2::Digest;

use crate::net;
use crate::tr;

/// The sats amount of a bolt11 invoice from its prefix, or None when it
/// has no amount (the payer must supply one).
pub fn bolt11_sats(invoice: &str) -> Option<u64> {
    let lower = invoice.to_lowercase();
    let rest = lower.strip_prefix("lnbc").or_else(|| lower.strip_prefix("lntb"))?;
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    let amount: u64 = digits.parse().ok()?;
    let unit = rest.chars().nth(digits.len())?;
    // BTC → sats: m = 1e-3, u = 1e-6, n = 1e-9, p = 1e-12.
    Some(match unit {
        'm' => amount * 100_000,
        'u' => amount * 100,
        'n' => amount / 10,
        'p' => amount / 10_000,
        _ => return None,
    })
}

/* ------------------------------------------------------------------ LNURL */

/// A profile's LNURL-pay endpoint that accepts Nostr zaps (NIP-57).
#[derive(Debug, Clone)]
pub struct ZapEndpoint {
    pub callback: String,
    pub min_sats: u64,
    pub max_sats: u64,
    /// bech32 "lnurl1…" of the endpoint URL, for the zap request's lnurl tag.
    pub lnurl: String,
    pub comment_allowed: u32,
    /// The key that signs the endpoint's 9735 receipts (NIP-57
    /// `nostrPubkey`). Zaps to a Lightning address must name this key in
    /// the 9734's "p" tag, not the profile's key.
    pub nostr_pubkey: Option<PublicKey>,
}

/// Who a zap goes to (the 9734's "p" tag): the endpoint's `nostrPubkey`
/// (the address operator, NIP-57) when it provides one, else the
/// profile's own key.
pub fn recipient(endpoint: &ZapEndpoint, profile: PublicKey) -> PublicKey {
    endpoint.nostr_pubkey.unwrap_or(profile)
}

/// The endpoint URL of a profile that accepts Nostr zaps: the Lightning
/// address as a well-known URL, or the profile's LNURL (lud06) decoded.
pub fn endpoint_url(lud16: Option<&str>, lud06: Option<&str>) -> Option<String> {
    if let Some(addr) = lud16.map(str::trim).filter(|a| !a.is_empty()) {
        let (name, domain) = addr.split_once('@')?;
        if name.is_empty() || domain.is_empty() {
            return None;
        }
        return Some(format!("https://{domain}/.well-known/lnurlp/{}", url_encode(name)));
    }
    let lnurl = lud06.map(str::trim).filter(|a| !a.is_empty())?;
    let lower = lnurl.to_lowercase();
    let (_hrp, bytes) = bech32::decode(&lower).ok()?;
    String::from_utf8(bytes).ok()
}

async fn http_json(url: &str) -> Result<serde_json::Value, String> {
    let res = crate::media::http()
        .get(url)
        .send()
        .await
        .map_err(|_| tr("Could not reach the zap endpoint.", "Zap-Endpunkt nicht erreichbar.").to_string())?;
    let status = res.status();
    let body: serde_json::Value = res.json().await.map_err(|e| e.to_string())?;
    if body.get("status").and_then(|s| s.as_str()) == Some("ERROR") {
        return Err(body
            .get("reason")
            .and_then(|r| r.as_str())
            .unwrap_or("LNURL error")
            .to_string());
    }
    if !status.is_success() {
        return Err(tr(
            "The zap endpoint answered with an error.",
            "Der Zap-Endpunkt hat einen Fehler geliefert."
        )
        .to_string());
    }
    Ok(body)
}

/// Asks the profile's LNURL server for zap support (NIP-57).
pub async fn zap_endpoint(profile: &Metadata) -> Result<ZapEndpoint, String> {
    let url = endpoint_url(profile.lud16.as_deref(), profile.lud06.as_deref())
        .ok_or_else(|| tr("The profile has no Lightning address.", "Das Profil hat keine Lightning-Adresse.").to_string())?;
    let body = http_json(&url).await?;
    if body.get("tag").and_then(|t| t.as_str()) != Some("payRequest") {
        return Err(tr(
            "The address is not a zap (LNURL-pay) endpoint.",
            "Die Adresse ist kein Zap- (LNURL-pay-)Endpunkt."
        )
        .to_string());
    }
    if body.get("allowsNostr").and_then(|v| v.as_bool()) != Some(true) {
        return Err(tr("This wallet does not accept Nostr zaps.", "Diese Wallet akzeptiert keine Nostr-Zaps.").to_string());
    }
    let callback = body
        .get("callback")
        .and_then(|c| c.as_str())
        .ok_or_else(|| tr("The wallet server gives no payment callback.", "Die Wallet liefert keinen Zahlungs-Callback.").to_string())?
        .to_string();
    // LNURL-pay amounts are in millisats.
    let min = body.get("minSendable").and_then(|v| v.as_u64()).unwrap_or(1000);
    let max = body.get("maxSendable").and_then(|v| v.as_u64()).unwrap_or(100_000_000_000);
    let hrp = bech32::Hrp::parse("lnurl").map_err(|e| e.to_string())?;
    let lnurl = bech32::encode::<bech32::Bech32>(hrp, url.as_bytes()).map_err(|e| e.to_string())?;
    // The key that signs this endpoint's 9735 receipts; an invalid value
    // is treated as absent (the profile's key is used).
    let nostr_pubkey = body
        .get("nostrPubkey")
        .and_then(|v| v.as_str())
        .and_then(|h| h.parse().ok());
    Ok(ZapEndpoint {
        callback,
        min_sats: min.div_ceil(1000),
        max_sats: max / 1000,
        lnurl,
        comment_allowed: body.get("commentAllowed").and_then(|c| c.as_u64()).unwrap_or(0) as u32,
        nostr_pubkey,
    })
}

/* ------------------------------------------------------- the zap request */

/// A zap request (kind 9734) and the invoice the recipient's LNURL server
/// makes for it. The invoice amount is checked before it is returned, so a
/// wrong server cannot make the user pay more than chosen.
pub struct ZapInvoice {
    /// Who gets the zap (the "p" tag): the address operator
    /// (`ZapEndpoint::nostr_pubkey`) for Lightning addresses, else the
    /// profile's key.
    pub to: PublicKey,
    pub sats: u64,
    pub comment: String,
    /// Where the 9735 receipt goes: at most six are used.
    pub relays: Vec<String>,
    /// The account's signer (a local key, or the signer app over NIP-46).
    pub signer: net::Signer,
    /// The account's own key (the request's author).
    pub me: PublicKey,
    pub endpoint: ZapEndpoint,
}

/// Signs the 9734 request, asks the endpoint for the invoice and checks its
/// amount. Returns the bolt11.
pub async fn zap_invoice(zap: &ZapInvoice) -> Result<String, String> {
    let e = &zap.endpoint;
    if zap.sats < e.min_sats || zap.sats > e.max_sats {
        return Err(format!(
            "{} {} – {} {}",
            tr("Amount must be between", "Betrag muss zwischen"),
            e.min_sats,
            e.max_sats,
            tr("sats", "Sats")
        ));
    }
    let msats = zap.sats * 1000;
    // The endpoint may limit the comment length (0 = no limit said).
    let comment = if e.comment_allowed > 0 {
        zap.comment.chars().take(e.comment_allowed.min(320) as usize).collect::<String>()
    } else {
        zap.comment.clone()
    };
    let tag = |parts: Vec<String>| Tag::parse(parts).map_err(|e| e.to_string());
    let mut tags: Vec<Tag> = vec![
        tag(vec!["p".into(), zap.to.to_string()])?,
        tag(vec!["amount".into(), msats.to_string()])?,
        tag(vec!["lnurl".into(), e.lnurl.clone()])?,
    ];
    if !zap.relays.is_empty() {
        let mut relays = vec!["relays".to_string()];
        relays.extend(zap.relays.iter().take(6).cloned());
        tags.push(tag(relays)?);
    }
    let unsigned = UnsignedEvent::new(
        zap.me,
        Timestamp::now(),
        Kind::Custom(9734),
        tags,
        comment,
    );
    let event = zap
        .signer
        .sign_event_async(unsigned)
        .await
        .map_err(|e| e.to_string())?;
    // The callback wants the signed request as JSON; a wrong server cannot
    // make the user pay more, the invoice amount is checked below.
    let url = format!(
        "{}?amount={msats}&nostr={}&lnurl={}",
        e.callback,
        url_encode(&serde_json::to_string(&event).map_err(|e| e.to_string())?),
        url_encode(&e.lnurl)
    );
    let body = http_json(&url).await?;
    let invoice = body.get("pr").and_then(|p| p.as_str()).unwrap_or("").to_string();
    if invoice.is_empty() {
        return Err(tr("No invoice from the wallet server.", "Keine Rechnung von der Wallet-Server.").to_string());
    }
    if bolt11_sats(&invoice) != Some(zap.sats) {
        return Err(tr(
            "The invoice amount does not match the zap.",
            "Der Rechnungsbetrag passt nicht zum Zap."
        )
        .to_string());
    }
    Ok(invoice)
}

/* ------------------------------------------------- pay over the signer app */

/// What the signer app (NIP-46 `pay_invoice`) did with the invoice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignerPay {
    /// The signer's wallet paid; the preimage.
    Paid(String),
    /// The signer does not know the method (an older Kinko, Amber, …).
    /// The app can fall back to its own wallet.
    Unsupported,
    /// The signer knows it, but has no wallet set up there.
    /// The app can fall back to its own wallet.
    NoWallet,
    /// The user declined in the signer app (or the kill switch is on):
    /// do not pay the invoice again through another way.
    Declined(String),
    /// No answer in time (the user did not act in the signer app). The
    /// payment may still go through there: do not pay it again.
    NoAnswer,
}

/// Classify the signer's error string (Kinko's rejection reasons).
fn classify_signer_error(err: &str) -> SignerPay {
    if err.contains("unsupported method") {
        SignerPay::Unsupported
    } else if err == "rejected: no wallet" {
        SignerPay::NoWallet
    } else {
        SignerPay::Declined(err.to_string())
    }
}

/// A unique-enough id for the NIP-46 request (Kinko matches the answer on it).
fn rpc_id(signer: &PublicKey, invoice: &str) -> String {
    let now = Timestamp::now().as_secs();
    let mut h = sha2::Sha256::new();
    h.update(now.to_be_bytes());
    h.update(signer.to_bytes());
    h.update(invoice.as_bytes());
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// The Kinko extension `pay_invoice` over NIP-46: the same kind-24133
/// round trip the bunker login already uses (NIP-44 encrypted, the bunker's
/// relays from the saved link).
///
/// `Err`: the request could not even be sent (the relays are unreachable) —
/// safe to fall back to the app's own wallet.
pub async fn pay_signer(
    connect: &nostr_connect::prelude::NostrConnect,
    invoice: &str,
    msats: u64,
) -> Result<SignerPay, String> {
    use nostr_connect::prelude::NostrConnectUri;

    let uri = connect.bunker_uri().await.map_err(|e| e.to_string())?;
    let (signer, relays) = match &uri {
        NostrConnectUri::Bunker { remote_signer_public_key, relays, .. } => {
            (remote_signer_public_key.to_owned(), relays.clone())
        }
        _ => return Ok(SignerPay::Unsupported),
    };
    if relays.is_empty() {
        return Err(tr("No relay for the signer app.", "Kein Relay für die Signer-App.").to_string());
    }
    let keys = connect.local_keys();
    let id = rpc_id(&signer, invoice);
    let rpc = serde_json::json!({
        "id": id,
        "method": "pay_invoice",
        "params": [invoice, msats.to_string()],
    });
    let content = nip44::encrypt(keys.secret_key(), &signer, &rpc.to_string(), nip44::Version::V2)
        .map_err(|e| e.to_string())?;
    // NIP-46 request: the client key is the author (it signs the event),
    // the signer only appears in the p tag — same as the crate's
    // NostrConnectEventBuilder. Named as the signer, the event fails
    // signature verification and is rejected.
    let unsigned = UnsignedEvent::new(
        keys.public_key(),
        Timestamp::now(),
        Kind::NostrConnect,
        [Tag::public_key(signer)],
        content,
    );
    let event = keys.sign_event(unsigned).map_err(|e| e.to_string())?;

    // A short-lived pool over the bunker's relays; the Tor settings apply.
    let client = net::fresh_pool();
    let mut added = 0;
    for url in &relays {
        if client.add_relay(url.clone()).await.is_ok() {
            added += 1;
        }
    }
    if added == 0 {
        return Err(tr("No relay for the signer app.", "Kein Relay für die Signer-App.").to_string());
    }
    let _ = client.connect().and_wait(Duration::from_secs(5)).await;
    // Subscribe before sending: the signer may answer faster than the
    // subscription is up, and a lost answer looks like "no answer" (and the
    // invoice may still be paid there).
    let filter = Filter::new().kind(Kind::NostrConnect).author(signer).since(Timestamp::from(Timestamp::now().as_secs().saturating_sub(10)));
    client.subscribe(filter).await.map_err(|e| e.to_string())?;
    if client.send_event(&event).await.is_err() {
        return Err(tr("Could not reach the signer app.", "Die Signer-App ist nicht erreichbar.").to_string());
    }
    // The signer may wait for the user (the approval screen, the wallet):
    // up to 90 s there, a little more here.
    let wait = tokio::time::timeout(Duration::from_secs(110), async {
        let mut n = client.notifications();
        while let Some(ClientNotification::Event { event, .. }) = n.next().await {
            if event.kind != Kind::NostrConnect || event.pubkey != signer {
                continue;
            }
            let Ok(plain) = nip44::decrypt(keys.secret_key(), &signer, &event.content) else {
                continue;
            };
            let Ok(v) = serde_json::from_str::<serde_json::Value>(&plain) else {
                continue;
            };
            if v.get("id").and_then(|i| i.as_str()) != Some(id.as_str()) {
                continue;
            }
            if let Some(err) = v.get("error").and_then(|e| e.as_str()) {
                return Err(err.to_string());
            }
            return Ok(v.get("result").and_then(|r| r.as_str()).unwrap_or("").to_string());
        }
        Err(String::new())
    })
    .await;
    match wait {
        Ok(Ok(preimage)) => Ok(SignerPay::Paid(preimage)),
        Ok(Err(e)) if e.is_empty() => Ok(SignerPay::NoAnswer),
        Ok(Err(e)) => Ok(classify_signer_error(&e)),
        Err(_) => Ok(SignerPay::NoAnswer),
    }
}

/* ------------------------------------------------------ pay over NWC */

/// Parses and checks a Nostr Wallet Connect string (NIP-47).
pub fn nwc_check(text: &str) -> Result<nostr::nips::nip47::NostrWalletConnectUri, String> {
    nostr::nips::nip47::NostrWalletConnectUri::parse(text.trim())
        .map_err(|_| tr("Not a nostr+walletconnect:// link.", "Kein nostr+walletconnect://-Link.").to_string())
}

/// Pays an invoice with the app's own Nostr Wallet Connect string (NIP-47).
/// The wallet's info event (kind 13194) tells which encryption it uses;
/// without one, NIP-04 is tried first, then NIP-44.
pub async fn pay_nwc(uri_text: &str, invoice: &str) -> Result<String, String> {
    use nostr::nips::nip47::Nip47Ciphers;

    let uri = nwc_check(uri_text)?;
    let client = net::fresh_pool();
    for url in &uri.relays {
        let _ = client.add_relay(url.clone()).await;
    }
    let _ = client.connect().and_wait(Duration::from_secs(5)).await;

    // The wallet's info: its methods and encryption schemes.
    let mut info: Option<(Vec<String>, Option<Nip47Ciphers>)> = None;
    if !uri.relays.is_empty() {
        let filter = Filter::new().kind(Kind::WalletConnectInfo).author(uri.public_key).limit(1);
        let target: std::collections::HashMap<&str, Vec<Filter>> =
            uri.relays.iter().map(|r| (r.as_str(), vec![filter.clone()])).collect();
        if let Ok(events) = client.fetch_events(target).timeout(Duration::from_secs(12)).await {
            if let Some(event) = events.iter().max_by_key(|e| e.created_at) {
                let methods: Vec<String> = event
                    .content
                    .split([' ', ','])
                    .map(|m| m.trim().to_string())
                    .filter(|m| !m.is_empty())
                    .collect();
                let ciphers = event
                    .tags
                    .iter()
                    .find_map(|t| {
                        let s = t.as_slice();
                        if s.first().is_some_and(|k| k == "encryption") {
                            s.get(1).and_then(|v| Nip47Ciphers::from_str(v).ok())
                        } else {
                            None
                        }
                    });
                info = Some((methods, ciphers));
            }
        }
    }

    if let Some((methods, _)) = &info
        && !methods.is_empty()
        && !methods.iter().any(|m| m == "pay_invoice")
    {
        return Err(tr("This wallet connection cannot pay.", "Diese Wallet-Verbindung kann nicht zahlen.").to_string());
    }
    let ciphers: Vec<Nip47Ciphers> = match info {
        Some((_, Some(c))) => vec![c.latest()],
        // No info (or it named no encryption): a wallet of the other
        // encryption never answers, so try both.
        _ => vec![Nip47Ciphers::NIP04, Nip47Ciphers::NIP44V2],
    };
    let mut last = String::new();
    for (i, cipher) in ciphers.iter().enumerate() {
        match nwc_once(&client, &uri, invoice, *cipher).await {
            Ok(preimage) => return Ok(preimage),
            Err(e) => {
                last = e;
                if i + 1 == ciphers.len() {
                    break;
                }
            }
        }
    }
    Err(last)
}

/// One NIP-47 pay_invoice round trip with one cipher: send kind 23194, wait
/// for the matching 23195 (the wallet answers on its relays).
async fn nwc_once(
    client: &Client,
    uri: &nostr::nips::nip47::NostrWalletConnectUri,
    invoice: &str,
    cipher: nostr::nips::nip47::Nip47Ciphers,
) -> Result<String, String> {
    use nostr::nips::nip47::{PayInvoiceRequest, Request, Response, ResponseResult};

    let req = Request::pay_invoice(PayInvoiceRequest::new(invoice));
    let event = req.to_event(uri, cipher).map_err(|e| e.to_string())?;
    // Subscribe before sending (the "e" tag only matches this request's
    // answer), then send: a fast answer cannot be missed.
    let filter = Filter::new()
        .kind(Kind::WalletConnectResponse)
        .author(uri.public_key)
        .event(event.id);
    client.subscribe(filter).await.map_err(|e| e.to_string())?;
    client.send_event(&event).await.map_err(|e| e.to_string())?;
    const TIMEOUT: &str = "timeout";
    let wait = tokio::time::timeout(Duration::from_secs(90), async {
        let mut n = client.notifications();
        while let Some(ClientNotification::Event { event, .. }) = n.next().await {
            if event.kind != Kind::WalletConnectResponse || event.pubkey != uri.public_key {
                continue;
            }
            // from_event checks the "e" tag: only the answer to our request.
            let Ok(resp) = Response::from_event(uri, &event, cipher) else {
                continue;
            };
            if let Some(err) = resp.error {
                return Err(err.message);
            }
            if let Some(ResponseResult::PayInvoice(p)) = resp.result {
                return Ok(p.preimage);
            }
        }
        Err(TIMEOUT.to_string())
    })
    .await;
    match wait {
        Ok(r) => r,
        Err(_) => Err(tr(
            "The wallet did not answer in time.",
            "Die Wallet hat nicht rechtzeitig geantwortet."
        )
        .to_string()),
    }
}

/* --------------------------------------------------------- the chain */

/// How a paid zap ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PayOutcome {
    /// Paid: by the signer app's wallet ("signer") or this app's NWC ("nwc").
    Paid(&'static str),
    /// Nothing here can pay (no NWC string, the signer has no wallet): hand
    /// the invoice to a wallet app.
    External(String),
    /// The signer said no, or did not answer, or the wallet connection
    /// failed: not paid through another way. The user-facing reason.
    Stopped(String),
}

/// The zap's payment chain: the signer app (NIP-46 `pay_invoice`) first,
/// then this app's Nostr Wallet Connect string (NIP-47), then the invoice
/// goes to a wallet app.
pub async fn pay(
    signer: Option<&net::Signer>,
    nwc: &str,
    invoice: &str,
    msats: u64,
) -> PayOutcome {
    if let Some(net::Signer::Remote(connect)) = signer {
        match pay_signer(connect, invoice, msats).await {
            Ok(SignerPay::Paid(_)) => return PayOutcome::Paid("signer"),
            Ok(SignerPay::Unsupported) | Ok(SignerPay::NoWallet) => {
                // The signer cannot pay this one: fall through to the app's
                // own wallet (the own NWC string stays the fallback).
            }
            Ok(SignerPay::Declined(e)) => {
                return PayOutcome::Stopped(format!(
                    "{} — {e}",
                    tr("The signer app declined the payment.", "Die Signer-App hat die Zahlung abgelehnt.")
                ));
            }
            Ok(SignerPay::NoAnswer) => {
                return PayOutcome::Stopped(tr(
                    "No answer from the signer app. It may still pay there — not paid again here.",
                    "Keine Antwort der Signer-App. Vielleicht zahlt sie dort trotzdem — hier nicht noch einmal bezahlt."
                )
                .to_string());
            }
            // The request did not even go out: safe to try the own wallet.
            Err(_) => {}
        }
    }
    if !nwc.trim().is_empty() {
        match pay_nwc(nwc, invoice).await {
            Ok(_) => return PayOutcome::Paid("nwc"),
            Err(e) => {
                return PayOutcome::Stopped(format!(
                    "{} — {e}",
                    tr("The wallet connection did not pay.", "Die Wallet-Verbindung hat nicht gezahlt.")
                ));
            }
        }
    }
    PayOutcome::External(invoice.to_string())
}

/* ------------------------------------------------------------------ util */

/// Percent-encode (for the LNURL callback's query string).
pub(crate) fn url_encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

#[cfg(test)]
mod test {
    use super::*;

    #[test]
    fn bolt11() {
        assert_eq!(bolt11_sats("lnbc210n1p..."), Some(21));
        assert_eq!(bolt11_sats("lnbc1u1p..."), Some(100));
        assert_eq!(bolt11_sats("lnbc5m1p..."), Some(500_000));
        // 10 nanobitcoin = 1 satoshi.
        assert_eq!(bolt11_sats("lnbc10n1p..."), Some(1));
        assert_eq!(bolt11_sats("lnbc..."), None);
        assert_eq!(bolt11_sats("nope"), None);
    }

    #[test]
    fn endpoint_urls() {
        assert_eq!(
            endpoint_url(Some("bob@example.com"), None),
            Some("https://example.com/.well-known/lnurlp/bob".to_string())
        );
        assert_eq!(endpoint_url(Some("bob"), None), None);
        assert_eq!(endpoint_url(Some("bob@"), None), None);
        let hrp = bech32::Hrp::parse("lnurl").unwrap();
        let lnurl = bech32::encode::<bech32::Bech32>(hrp, b"https://pay.example.com/nostr").unwrap();
        assert_eq!(
            endpoint_url(None, Some(&lnurl)),
            Some("https://pay.example.com/nostr".to_string())
        );
        assert_eq!(endpoint_url(None, Some("lnurl1zzzz")), None);
        assert_eq!(endpoint_url(None, None), None);
    }

    #[test]
    fn encoding() {
        assert_eq!(url_encode("a b/c?d=1"), "a%20b%2Fc%3Fd%3D1");
        assert_eq!(url_encode("ab-_.~"), "ab-_.~");
    }

    #[test]
    fn signer_errors() {
        assert_eq!(classify_signer_error("unsupported method: pay_invoice"), SignerPay::Unsupported);
        assert_eq!(classify_signer_error("rejected: no wallet"), SignerPay::NoWallet);
        assert_eq!(classify_signer_error("rejected"), SignerPay::Declined("rejected".into()));
        assert_eq!(
            classify_signer_error("rejected: invoice expired"),
            SignerPay::Declined("rejected: invoice expired".into())
        );
    }

    #[test]
    fn zap_recipient() {
        let endpoint = ZapEndpoint {
            callback: "https://example.com/callback".into(),
            min_sats: 1,
            max_sats: 1000,
            lnurl: "lnurl1test".into(),
            comment_allowed: 0,
            nostr_pubkey: Some(PublicKey::from_str("0000000000000000000000000000000000000000000000000000000000000002").unwrap()),
        };
        let profile = PublicKey::from_str("0000000000000000000000000000000000000000000000000000000000000001").unwrap();
        // The address operator's key names the zap request…
        assert_eq!(recipient(&endpoint, profile), endpoint.nostr_pubkey.unwrap());
        // …else the profile's key.
        let plain = ZapEndpoint {
            nostr_pubkey: None,
            ..endpoint.clone()
        };
        assert_eq!(recipient(&plain, profile), profile);
    }

    #[test]
    fn nwc_links() {
        let uri = "nostr+walletconnect://02eec7da57cd1255759ea9a5d4b463b139a3bf8aaa95b52ff41054a2618180ab3a?relay=wss%3A%2F%2Frelayset1.getalby.com%2Fv1&relay=wss%3A%2F%2Frelayset2.getalby.com%2Fv1&secret=888598350f3728a9007896a996f3faabfd40f93e6b56d1f4c991d6afe08fddc9";
        let u = nwc_check(uri).unwrap();
        assert_eq!(u.relays.len(), 2);
        assert!(nwc_check("nostr+walletconnect://xyz").is_err());
        assert!(nwc_check("https://example.com").is_err());
    }
}
