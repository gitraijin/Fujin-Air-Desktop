//! Network layer: two nostr-sdk clients and the async operations the UI starts.
//!
//! - `general`: profiles and the account's lists on ordinary relays. Never logs in.
//! - `groups`: group relays only. Answers NIP-42 AUTH with the account key, so
//!   private groups work — and the key is never offered to ordinary relays.
//!
//! Everything that arrives live (chat, metadata, member lists) comes through
//! [`events`], one stream for both clients, which the UI subscribes to.

use std::collections::HashSet;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, OnceLock, RwLock};
use std::time::Duration;

use iced::futures::{Stream, StreamExt, stream};
use nostr_connect::prelude::{NostrConnect, NostrConnectUri};
use nostr_sdk::prelude::*;

use crate::groups::{self, GroupRef};

/// Who signs: the key itself, or a signer app over NIP-46 (Kinko, Amber,
/// nsec.app …), which keeps the key on the phone.
#[derive(Debug, Clone)]
pub enum Signer {
    Local(Keys),
    Remote(Arc<NostrConnect>),
}

#[derive(Debug)]
pub struct SignErr(String);

impl std::fmt::Display for SignErr {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for SignErr {}

fn sign_err(e: impl std::fmt::Display) -> SignErr {
    SignErr(e.to_string())
}

type Fut<'a, T> = Pin<Box<dyn Future<Output = Result<T, SignErr>> + Send + 'a>>;

impl AsyncGetPublicKey for Signer {
    type Error = SignErr;
    fn get_public_key_async(&self) -> Fut<'_, PublicKey> {
        Box::pin(async move {
            match self {
                Signer::Local(k) => Ok(k.public_key()),
                Signer::Remote(c) => c.get_public_key_async().await.map_err(sign_err),
            }
        })
    }
}

impl AsyncSignEvent for Signer {
    type Error = SignErr;
    fn sign_event_async(&self, unsigned: UnsignedEvent) -> Fut<'_, Event> {
        Box::pin(async move {
            match self {
                Signer::Local(k) => k.sign_event_async(unsigned).await.map_err(sign_err),
                Signer::Remote(c) => c.sign_event_async(unsigned).await.map_err(sign_err),
            }
        })
    }
}

impl AsyncNip44 for Signer {
    type Error = SignErr;
    fn nip44_encrypt_async<'a>(&'a self, public_key: &'a PublicKey, content: &'a str) -> Fut<'a, String> {
        Box::pin(async move {
            match self {
                Signer::Local(k) => k.nip44_encrypt_async(public_key, content).await.map_err(sign_err),
                Signer::Remote(c) => c.nip44_encrypt_async(public_key, content).await.map_err(sign_err),
            }
        })
    }
    fn nip44_decrypt_async<'a>(&'a self, public_key: &'a PublicKey, payload: &'a str) -> Fut<'a, String> {
        Box::pin(async move {
            match self {
                Signer::Local(k) => k.nip44_decrypt_async(public_key, payload).await.map_err(sign_err),
                Signer::Remote(c) => c.nip44_decrypt_async(public_key, payload).await.map_err(sign_err),
            }
        })
    }
}

impl AsyncNip04 for Signer {
    type Error = SignErr;
    fn nip04_encrypt_async<'a>(&'a self, public_key: &'a PublicKey, content: &'a str) -> Fut<'a, String> {
        Box::pin(async move {
            match self {
                Signer::Local(k) => k.nip04_encrypt_async(public_key, content).await.map_err(sign_err),
                Signer::Remote(c) => c.nip04_encrypt_async(public_key, content).await.map_err(sign_err),
            }
        })
    }
    fn nip04_decrypt_async<'a>(&'a self, public_key: &'a PublicKey, payload: &'a str) -> Fut<'a, String> {
        Box::pin(async move {
            match self {
                Signer::Local(k) => k.nip04_decrypt_async(public_key, payload).await.map_err(sign_err),
                Signer::Remote(c) => c.nip04_decrypt_async(public_key, payload).await.map_err(sign_err),
            }
        })
    }
}

/// Relays for profiles and lists until the account's own (kind 10002) are known.
const BOOTSTRAP: [&str; 4] =
    ["wss://relay.damus.io", "wss://nos.lol", "wss://relay.primal.net", "wss://purplepag.es"];

/// The bootstrap relays, or the ones in FUJIN_BOOTSTRAP (comma-separated):
/// for one's own relays, and for tests against a local relay.
pub fn bootstrap() -> Vec<String> {
    match std::env::var("FUJIN_BOOTSTRAP") {
        Ok(list) if !list.trim().is_empty() => list.split(',').filter_map(|r| groups::normalize_relay(r.trim())).collect(),
        _ => {
            let own = START_RELAYS.read().map(|l| l.clone()).unwrap_or_default();
            if own.is_empty() { default_start_relays() } else { own }
        }
    }
}

/// The built-in start relays.
pub fn default_start_relays() -> Vec<String> {
    BOOTSTRAP.iter().map(|s| s.to_string()).collect()
}

/// Start relays chosen in Settings > Network (empty = the built-in ones).
static START_RELAYS: RwLock<Vec<String>> = RwLock::new(Vec::new());

pub fn set_start_relays(list: &[String]) {
    if let Ok(mut l) = START_RELAYS.write() {
        *l = list.to_vec();
    }
}

/// Tor for relay connections: the SOCKS address and whether all relays use
/// it (else only .onion ones). Set once before the first connection; a
/// change needs a restart.
static TOR: OnceLock<Option<(std::net::SocketAddr, bool)>> = OnceLock::new();

pub fn set_tor(tor: Option<(std::net::SocketAddr, bool)>) {
    let _ = TOR.set(tor);
}

/// The Tor setting in use for this run.
pub fn tor_in_use() -> Option<(std::net::SocketAddr, bool)> {
    TOR.get().copied().flatten()
}

fn builder() -> ClientBuilder {
    let b = Client::builder();
    match tor_in_use() {
        Some((addr, true)) => b.proxy(Proxy::all(addr)),
        Some((addr, false)) => b.proxy(Proxy::onion(addr)),
        None => b,
    }
}

/// A short-lived client outside the two app clients (zap payments, NWC):
/// no subscriptions stay behind, the Tor settings apply.
pub fn fresh_pool() -> Client {
    builder().build()
}

/// The logged-in signer (a local key, or a signer app over NIP-46);
/// None = read-only (npub).
pub fn signer_opt() -> Option<Signer> {
    net().keys.read().unwrap().clone().map(|(s, _)| s)
}

/// Whether something answers at the Tor SOCKS address.
pub async fn tor_reachable(addr: std::net::SocketAddr) -> bool {
    tokio::time::timeout(Duration::from_secs(3), tokio::net::TcpStream::connect(addr)).await.is_ok_and(|r| r.is_ok())
}

/// Connection state and ping of the general relays (Settings > Network).
pub async fn relay_states() -> Vec<(String, String, Option<u128>)> {
    let relays = net().general.relays().await;
    relays.into_iter().map(|(url, r)| (url.to_string().trim_end_matches('/').to_string(), r.status().to_string(), r.stats().latency().map(|d| d.as_millis()))).collect()
}

/// Publishes my relay list (kind 10002, NIP-65): (url, read, write).
pub async fn publish_relay_list(list: Vec<(String, bool, bool)>) -> Result<Event, String> {
    let general = &net().general;
    let mut targets: Vec<String> = list.iter().filter(|(_, _, w)| *w).map(|(u, _, _)| u.clone()).collect();
    targets.extend(bootstrap());
    ensure(general, &targets).await;
    let tags: Vec<Tag> = list
        .iter()
        .filter_map(|(url, read, write)| {
            let marker = match (read, write) {
                (true, true) => None,
                (true, false) => Some("read"),
                (false, true) => Some("write"),
                (false, false) => return None,
            };
            let mut t = vec!["r".to_string(), url.clone()];
            t.extend(marker.map(str::to_string));
            Tag::parse(t).ok()
        })
        .collect();
    let event = sign(EventBuilder::new(Kind::RelayList, "").tags(tags)).await?;
    let to: Vec<&str> = targets.iter().map(String::as_str).collect();
    let out = general.send_event(&event).to(to).await.map_err(|e| e.to_string())?;
    if out.success.is_empty() {
        return Err(out.failed.into_values().next().unwrap_or_else(|| "no relay accepted it".into()));
    }
    Ok(event)
}

struct Net {
    general: Client,
    groups: Client,
    /// Direct messages: the inbox relays (kind 10050) often want a NIP-42 login
    /// before they hand out gift wraps, so this one answers AUTH too.
    dm: Client,
    /// The account's signer and public key; None = read-only (npub).
    keys: Arc<RwLock<Option<(Signer, PublicKey)>>>,
    /// Extra accounts for messages only, and the channel their events come over.
    mail: RwLock<std::collections::HashMap<PublicKey, MailAccount>>,
    mail_events: tokio::sync::broadcast::Sender<NetEvent>,
}

/// The logged-in signer, or why there is none.
fn signer() -> Result<(Signer, PublicKey), String> {
    net().keys.read().unwrap().clone().ok_or_else(|| "read-only account".to_string())
}

/// Signs with the account's signer (a signer app may ask its user first).
async fn sign(builder: EventBuilder) -> Result<Event, String> {
    let (signer, _) = signer()?;
    builder.finalize_async(&signer).await.map_err(|e| e.to_string())
}

static NET: OnceLock<Net> = OnceLock::new();

fn net() -> &'static Net {
    NET.get_or_init(|| {
        let keys = Arc::new(RwLock::new(None));
        let groups = builder().authenticator(SharedAuth(keys.clone())).build();
        let dm = builder().authenticator(SharedAuth(keys.clone())).build();
        Net { general: builder().build(), groups, dm, keys, mail: Default::default(), mail_events: tokio::sync::broadcast::channel(8192).0 }
    })
}

/// Signs NIP-42 login events with whatever key is logged in right now.
#[derive(Debug)]
struct SharedAuth(Arc<RwLock<Option<(Signer, PublicKey)>>>);

impl Authenticator for SharedAuth {
    fn make_auth_event<'a>(
        &'a self,
        relay_url: &'a RelayUrl,
        challenge: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<Event, nostr_sdk::error::Error>> + Send + 'a>> {
        let account = self.0.read().unwrap().clone();
        Box::pin(async move {
            let Some((signer, _)) = account else {
                return Err(std::io::Error::other("read-only account: cannot log in").into());
            };
            SignerAuthenticator::new(signer).make_auth_event(relay_url, challenge).await
        })
    }
}

/// What the UI hears from the network.
#[derive(Debug, Clone)]
pub enum NetEvent {
    Event { relay: String, sub: SubscriptionId, event: Box<Event> },
    /// End of stored events for a subscription.
    Eose { sub: SubscriptionId },
    /// A relay ended a subscription, often "auth-required: …" or "restricted: …".
    Closed { sub: SubscriptionId, reason: String },
    /// A private envelope (gift wrap or NIP-04) came from this relay; also
    /// the copies the pool drops as duplicates (for a message's route).
    Seen { relay: String, id: EventId },
    /// The same, from the message relays of an extra account (mailbox.rs).
    Mail(PublicKey, Box<NetEvent>),
}

fn net_event(note: ClientNotification) -> Option<NetEvent> {
    match note {
        ClientNotification::Event { relay_url, subscription_id, event } => {
            let relay = groups::normalize_relay(relay_url.as_str()).unwrap_or_else(|| relay_url.to_string());
            Some(NetEvent::Event { relay, sub: subscription_id, event })
        }
        ClientNotification::Message { message, relay_url } => match *message {
            RelayMessage::Event { event, .. } if is_dm_kind(event.kind) => {
                let relay = groups::normalize_relay(relay_url.as_str()).unwrap_or_else(|| relay_url.to_string());
                Some(NetEvent::Seen { relay, id: event.id })
            }
            RelayMessage::EndOfStoredEvents(sub) => Some(NetEvent::Eose { sub: sub.into_owned() }),
            RelayMessage::Closed { subscription_id, message } => {
                Some(NetEvent::Closed { sub: subscription_id.into_owned(), reason: message.into_owned() })
            }
            _ => None,
        },
        ClientNotification::Shutdown => None,
    }
}

/// One stream for all clients.
pub fn events() -> impl Stream<Item = NetEvent> {
    let n = net();
    let all = stream::select(stream::select(n.general.notifications(), n.groups.notifications()), n.dm.notifications());
    let main = all.filter_map(|note| {
        let out = net_event(note);
        async move { out }
    });
    // The extra accounts come and go: their events arrive over one channel.
    let extra = stream::unfold(n.mail_events.subscribe(), |mut rx| async move {
        loop {
            match rx.recv().await {
                Ok(event) => return Some((event, rx)),
                Err(tokio::sync::broadcast::error::RecvError::Lagged(n)) => crate::console::warn("mail", format!("{n} events of extra accounts were dropped")),
                Err(tokio::sync::broadcast::error::RecvError::Closed) => return None,
            }
        }
    });
    stream::select(main, extra)
}

/* ------------------------------------------------------------------ */
/* Extra accounts, for private messages only (mailbox.rs)              */
/* ------------------------------------------------------------------ */

/// Whose key and connections: None = the main account.
pub type Who = Option<PublicKey>;

/// An extra account: its key and connections of its own. Relays remember a
/// NIP-42 login per connection, so a shared one would tie the accounts together.
struct MailAccount {
    signer: Signer,
    client: Client,
    forward: tokio::task::JoinHandle<()>,
}

/// What signing in an extra account finds out.
#[derive(Debug, Clone, Default)]
pub struct MailInfo {
    pub inbox: Vec<String>,
    pub read_relays: Vec<String>,
    pub profile: Option<Metadata>,
}

fn signer_for(who: Who) -> Result<(Signer, PublicKey), String> {
    match who {
        None => signer(),
        Some(p) => net().mail.read().unwrap().get(&p).map(|m| (m.signer.clone(), p)).ok_or_else(|| "this account is not signed in".to_string()),
    }
}

fn dm_client(who: Who) -> Result<Client, String> {
    match who {
        None => Ok(net().dm.clone()),
        Some(p) => net().mail.read().unwrap().get(&p).map(|m| m.client.clone()).ok_or_else(|| "this account is not signed in".to_string()),
    }
}

/// Signs in an account for messages only, next to the main one.
pub async fn open_mailbox(who: PublicKey, saved: crate::store::SavedAccount) -> Result<MailInfo, String> {
    close_mailbox(who).await;
    let signer = match saved {
        crate::store::SavedAccount { bunker: Some(uri), client_secret: Some(client_secret), .. } => {
            let (connect, pubkey, _) = connect_remote(RemoteLogin { uri, client_secret }, Duration::from_secs(45)).await?;
            if pubkey != who {
                return Err("the signer app answered for another account".into());
            }
            Signer::Remote(Arc::new(connect))
        }
        crate::store::SavedAccount { nsec: Some(nsec), .. } => {
            let keys = Keys::parse(nsec.trim()).map_err(|e| e.to_string())?;
            if keys.public_key() != who {
                return Err("the saved key belongs to another account".into());
            }
            Signer::Local(keys)
        }
        _ => return Err("read-only account".into()),
    };
    let auth = SharedAuth(Arc::new(RwLock::new(Some((signer.clone(), who)))));
    let client = builder().authenticator(auth).build();
    let (mut notes, to) = (Box::pin(client.notifications()), net().mail_events.clone());
    let forward = tokio::spawn(async move {
        while let Some(note) = notes.next().await {
            if let Some(event) = net_event(note) {
                let _ = to.send(NetEvent::Mail(who, Box::new(event)));
            }
        }
    });
    net().mail.write().unwrap().insert(who, MailAccount { signer, client, forward });
    // Its profile and relay lists are public: asked over the ordinary relays.
    let general = &net().general;
    let start = bootstrap();
    ensure(general, &start).await;
    let filter = Filter::new().author(who).kinds([Kind::Metadata, Kind::RelayList, Kind::Custom(DM_INBOX)]);
    let mut found = fetch(general, &start, filter.clone()).await;
    let own: Vec<String> = newest(&found, Kind::RelayList).map(|e| relay_list(e, "write")).unwrap_or_default().into_iter().filter(|r| !start.contains(r)).take(4).collect();
    if !own.is_empty() {
        ensure(general, &own).await;
        found.extend(fetch(general, &own, filter).await);
    }
    Ok(MailInfo {
        inbox: newest(&found, Kind::Custom(DM_INBOX)).map(inbox_relays).unwrap_or_default(),
        read_relays: newest(&found, Kind::RelayList).map(|e| relay_list(e, "read")).unwrap_or_default().into_iter().take(4).collect(),
        profile: newest(&found, Kind::Metadata).and_then(|e| Metadata::from_json(&e.content).ok()),
    })
}

/// Signs an extra account out: its connections close.
pub async fn close_mailbox(who: PublicKey) {
    let old = net().mail.write().unwrap().remove(&who);
    if let Some(m) = old {
        m.forward.abort();
        m.client.shutdown().await;
        if let Signer::Remote(connect) = m.signer
            && let Ok(c) = Arc::try_unwrap(connect)
        {
            c.shutdown().await;
        }
    }
}

/// "npub1abcd…wxyz" for logs.
pub fn short(p: &PublicKey) -> String {
    let n = p.to_bech32().unwrap_or_default();
    if n.len() > 16 { format!("{}…{}", &n[..10], &n[n.len() - 4..]) } else { n }
}

/* ------------------------------------------------------------------ */
/* Account                                                             */
/* ------------------------------------------------------------------ */

#[derive(Debug, Clone)]
pub struct Session {
    pub pubkey: PublicKey,
    pub can_sign: bool,
}

/// Logs in with an nsec (can write) or an npub (read-only).
pub fn login(secret: Option<&str>, pubkey: Option<&str>) -> Result<Session, String> {
    let n = net();
    if let Some(secret) = secret {
        let keys = Keys::parse(secret.trim()).map_err(|e| e.to_string())?;
        let session = Session { pubkey: keys.public_key(), can_sign: true };
        *n.keys.write().unwrap() = Some((Signer::Local(keys.clone()), keys.public_key()));
        return Ok(session);
    }
    let pubkey = PublicKey::parse(pubkey.unwrap_or("").trim()).map_err(|e| e.to_string())?;
    *n.keys.write().unwrap() = None;
    Ok(Session { pubkey, can_sign: false })
}

pub fn logout() {
    let old = net().keys.write().unwrap().take();
    if let Some((Signer::Remote(connect), _)) = old {
        tokio::spawn(async move {
            if let Ok(c) = Arc::try_unwrap(connect) {
                c.shutdown().await;
            }
        });
    }
}

/// Before switching accounts: forgets the key, drops every relay
/// connection with its subscriptions, and clears the seen-events cache. Relays remember a NIP-42 login per
/// connection, so a kept connection would still count as the old account.
pub async fn reset() {
    logout();
    let n = net();
    let extra: Vec<PublicKey> = n.mail.read().unwrap().keys().copied().collect();
    for who in extra {
        close_mailbox(who).await;
    }
    let _ = n.general.remove_all_relays().force().await;
    let _ = n.groups.remove_all_relays().force().await;
    let _ = n.dm.remove_all_relays().force().await;
    // The clients pass on each event only the first time they see it; the
    // next account must get everything again.
    for client in [&n.general, &n.groups, &n.dm] {
        if let Err(e) = client.database().wipe().await {
            crate::console::warn("net", format!("could not clear the event cache: {e}"));
        }
    }
}

/// A signer app login in progress or saved: the link and this app's own key
/// for talking to the signer (not the account key).
#[derive(Debug, Clone)]
pub struct RemoteLogin {
    pub uri: String,
    pub client_secret: String,
}

/// The relay Fujin Air offers signer apps for nostrconnect:// pairing.
/// Relays for the QR-code pairing. Not relay.nsec.app: it was unreachable
/// (2026-12-07), and every request waits 10 s for a dead relay's OK.
pub const CONNECT_RELAYS: [&str; 3] = ["wss://relay.raijinhub.com", "wss://relay.primal.net", "wss://relay.damus.io"];

/// A fresh nostrconnect:// link for pairing (shown as QR code), with the app key.
pub fn new_pairing() -> RemoteLogin {
    let keys = Keys::generate();
    // FUJIN_CONNECT_RELAYS (comma-separated) for tests against a local relay.
    let list = std::env::var("FUJIN_CONNECT_RELAYS").unwrap_or_else(|_| CONNECT_RELAYS.join(","));
    let relays: Vec<RelayUrl> = list.split(',').filter_map(|r| RelayUrl::parse(r.trim()).ok()).collect();
    RemoteLogin { uri: pairing_uri(&keys.public_key(), &relays, &random_secret()), client_secret: keys.secret_key().to_secret_hex() }
}

/// The nostrconnect:// link, every value percent-encoded. nostr-sdk's own
/// Display puts the metadata JSON in raw (spaces, quotes, braces), which QR
/// scanners and Android's Uri parser do not all accept. `name` is what
/// signers like Kinko and Amber show; `metadata` is what nostr-sdk parses.
fn pairing_uri(app: &PublicKey, relays: &[RelayUrl], secret: &str) -> String {
    const NAME: &str = "Fujin Air Desktop";
    let mut uri = format!("nostrconnect://{}?", app.to_hex());
    for r in relays {
        uri.push_str(&format!("relay={}&", url_encode(r.as_str_without_trailing_slash())));
    }
    let metadata = format!("{{\"name\":\"{NAME}\"}}");
    uri.push_str(&format!("secret={secret}&name={}&metadata={}", url_encode(NAME), url_encode(&metadata)));
    uri
}

fn random_secret() -> String {
    Keys::generate().secret_key().to_secret_hex()[..16].to_string()
}

fn url_encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// Logs in through a signer app: a bunker:// link from the app, or a
/// nostrconnect:// link it scanned. Waits until the signer answered (up to
/// `wait`), then returns the session and a bunker:// link to reconnect with
/// next time without asking again.
pub async fn login_remote(login: RemoteLogin, wait: Duration) -> Result<(Session, RemoteLogin), String> {
    let (connect, pubkey, again) = connect_remote(login, wait).await?;
    *net().keys.write().unwrap() = Some((Signer::Remote(Arc::new(connect)), pubkey));
    Ok((Session { pubkey, can_sign: true }, again))
}

/// The connection to a signer app, whose account it signs for, and the link for next time.
async fn connect_remote(login: RemoteLogin, wait: Duration) -> Result<(NostrConnect, PublicKey, RemoteLogin), String> {
    let uri = NostrConnectUri::parse(login.uri.trim()).map_err(|e| e.to_string())?;
    let (secret, all_relays) = match &uri {
        NostrConnectUri::Bunker { secret, relays, .. } => (secret.clone(), relays.clone()),
        NostrConnectUri::Client { secret, relays, .. } => (Some(secret.clone()), relays.clone()),
    };
    let keys = Keys::parse(&login.client_secret).map_err(|e| e.to_string())?;
    let uri = drop_dead_relays(uri).await;
    let connect = NostrConnect::new(uri, keys, wait, None).map_err(|e| e.to_string())?;
    let pubkey = connect.get_public_key_async().await.map_err(|e| e.to_string())?;
    // For next time: the signer and its relays, with the first secret. Signers
    // that know this app answer "ack" (Kinko), others echo the secret: both pass.
    // All relays, also the ones that were down just now.
    let again = match connect.bunker_uri().await {
        Ok(NostrConnectUri::Bunker { remote_signer_public_key, .. }) => {
            NostrConnectUri::Bunker { remote_signer_public_key, relays: all_relays, secret }.to_string()
        }
        _ => login.uri.clone(),
    };
    Ok((connect, pubkey, RemoteLogin { uri: again, client_secret: login.client_secret }))
}

/// Leaves out relays that cannot even be reached: nostr-sdk waits up to 10 s
/// for every relay's OK on each request, so one dead relay in the signer's
/// list makes every signature 10 s slower. The signer still answers on all
/// of them; if none answers here, all are kept.
async fn drop_dead_relays(uri: NostrConnectUri) -> NostrConnectUri {
    async fn reachable(relay: RelayUrl) -> Option<RelayUrl> {
        let url = Url::parse(relay.as_str()).ok()?;
        let addr = (url.host_str()?.to_string(), url.port_or_known_default()?);
        match tokio::time::timeout(Duration::from_secs(5), tokio::net::TcpStream::connect(addr)).await {
            Ok(Ok(_)) => Some(relay),
            _ => None,
        }
    }
    let filter = |relays: Vec<RelayUrl>| async move {
        let alive: Vec<RelayUrl> =
            iced::futures::future::join_all(relays.iter().cloned().map(reachable)).await.into_iter().flatten().collect();
        if alive.is_empty() { relays } else { alive }
    };
    match uri {
        NostrConnectUri::Bunker { remote_signer_public_key, relays, secret } => {
            NostrConnectUri::Bunker { remote_signer_public_key, relays: filter(relays).await, secret }
        }
        NostrConnectUri::Client { public_key, relays, metadata, secret } => {
            NostrConnectUri::Client { public_key, relays: filter(relays).await, metadata, secret }
        }
    }
}

/// Logged in through a signer app (decrypting is slower then).
pub fn is_remote() -> bool {
    matches!(net().keys.read().unwrap().as_ref(), Some((Signer::Remote(_), _)))
}

#[derive(Debug, Clone, Default)]
pub struct AccountData {
    pub profile: Option<Metadata>,
    pub groups: Vec<GroupRef>,
    /// The list event itself: saving keeps its other tags.
    pub group_list: Option<Event>,
    /// Custom emoji the account can use (kind 10030 and the sets it names).
    pub emoji: Vec<EmojiSet>,
    /// Follow list (kind 3) and mute list (kind 10000): saving keeps their other tags.
    pub contacts: Option<Event>,
    pub mutes: Option<Event>,
    /// Relays from kind 10002 (read / write) and the DM inbox (kind 10050).
    pub read_relays: Vec<String>,
    pub write_relays: Vec<String>,
    pub inbox: Vec<String>,
    /// Groups kept on the list privately (encrypted to myself).
    pub private_groups: Vec<GroupRef>,
    /// Saved notes (kind 10003).
    pub bookmarks: Option<Event>,
}

#[derive(Debug, Clone)]
pub struct EmojiSet {
    pub name: String,
    /// (shortcode, picture URL)
    pub emoji: Vec<(String, String)>,
}

async fn ensure(client: &Client, relays: &[String]) {
    for url in relays {
        let _ = client.add_relay(url.as_str()).await;
        let _ = client.connect_relay(url.as_str()).await;
    }
}

/// The account's profile and saved groups (kind 10009), looked up on the
/// bootstrap relays and then on the account's own write relays (kind 10002).
pub async fn load_account(pubkey: PublicKey) -> AccountData {
    let general = &net().general;
    let bootstrap: Vec<String> = bootstrap();
    ensure(general, &bootstrap).await;
    general.connect().and_wait(Duration::from_secs(4)).await;

    let filter = Filter::new().author(pubkey).kinds([
        Kind::Metadata,
        Kind::RelayList,
        Kind::Custom(groups::GROUP_LIST),
        Kind::Custom(groups::EMOJI_LIST),
        Kind::ContactList,
        Kind::MuteList,
        Kind::Custom(DM_INBOX),
        Kind::Bookmarks,
    ]);
    let mut found = fetch(general, &bootstrap, filter.clone()).await;

    // The account's own write relays hold the newest lists.
    let own: Vec<String> = newest(&found, Kind::RelayList)
        .map(|e| {
            e.tags
                .iter()
                .map(|t| t.as_slice())
                .filter(|t| t.first().is_some_and(|n| n == "r") && t.get(2).is_none_or(|m| m == "write"))
                .filter_map(|t| t.get(1).and_then(|u| groups::normalize_relay(u)))
                .filter(|u| !bootstrap.contains(u))
                .take(4)
                .collect()
        })
        .unwrap_or_default();
    if !own.is_empty() {
        ensure(general, &own).await;
        found.extend(fetch(general, &own, filter).await);
    }

    // Custom emoji: the list's own emoji tags, then the emoji sets (30030) it points to.
    let mut emoji = Vec::new();
    if let Some(list) = newest(&found, Kind::Custom(groups::EMOJI_LIST)) {
        let own_emoji = crate::media::emoji_tags(list);
        if !own_emoji.is_empty() {
            let name = crate::tr("My emoji", "Meine Emoji").to_string();
            emoji.push(EmojiSet { name, emoji: own_emoji.iter().map(|(c, u)| (c.to_string(), u.to_string())).collect() });
        }
        let coords: Vec<Coordinate> = list
            .tags
            .iter()
            .map(|t| t.as_slice())
            .filter(|t| t.first().is_some_and(|n| n == "a"))
            .filter_map(|t| t.get(1).and_then(|c| Coordinate::parse(c).ok()))
            .filter(|c| c.kind == Kind::Custom(groups::EMOJI_SET))
            .take(30)
            .collect();
        if !coords.is_empty() {
            let mut relays = bootstrap.clone();
            relays.extend(own.iter().cloned());
            emoji.extend(fetch_emoji_sets(general, &relays, &coords).await);
        }
    }

    // Groups kept private on the list: NIP-44 to myself in the content.
    let mut private_groups = Vec::new();
    if let Some(list) = newest(&found, Kind::Custom(groups::GROUP_LIST)).filter(|e| !e.content.trim().is_empty())
        && let Ok((signer, me)) = signer()
        && me == pubkey
    {
        let plain = match signer.nip44_decrypt_async(&me, &list.content).await {
            Ok(p) => Ok(p),
            Err(_) => signer.nip04_decrypt_async(&me, &list.content).await,
        };
        if let Ok(plain) = plain
            && let Ok(tags) = serde_json::from_str::<Vec<Vec<String>>>(&plain)
        {
            for t in tags {
                if t.len() >= 3 && t[0] == "group"
                    && let Some(relay) = groups::normalize_relay(&t[2])
                {
                    let g = GroupRef::new(relay, t[1].clone());
                    if !private_groups.contains(&g) {
                        private_groups.push(g);
                    }
                }
            }
        }
    }

    AccountData {
        private_groups,
        bookmarks: newest(&found, Kind::Bookmarks).cloned(),
        profile: newest(&found, Kind::Metadata).and_then(|e| Metadata::from_json(&e.content).ok()),
        groups: newest(&found, Kind::Custom(groups::GROUP_LIST)).map(groups::parse_group_list).unwrap_or_default(),
        group_list: newest(&found, Kind::Custom(groups::GROUP_LIST)).cloned(),
        emoji,
        contacts: newest(&found, Kind::ContactList).cloned(),
        mutes: newest(&found, Kind::MuteList).cloned(),
        read_relays: newest(&found, Kind::RelayList).map(|e| relay_list(e, "read")).unwrap_or_default(),
        write_relays: newest(&found, Kind::RelayList).map(|e| relay_list(e, "write")).unwrap_or_default(),
        inbox: newest(&found, Kind::Custom(DM_INBOX)).map(inbox_relays).unwrap_or_default(),
    }
}

/// Relays of a kind 10002 list for one direction ("read" or "write"); no marker = both.
fn relay_list(event: &Event, marker: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for t in event.tags.iter().map(|t| t.as_slice()) {
        if t.first().is_some_and(|n| n == "r") && t.get(2).is_none_or(|m| m == marker)
            && let Some(url) = t.get(1).and_then(|u| groups::normalize_relay(u))
                && !out.contains(&url) {
                    out.push(url);
                }
    }
    out.truncate(8);
    out
}

/// Relays of a kind 10050 DM inbox list: ["relay", url].
fn inbox_relays(event: &Event) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for t in event.tags.iter().map(|t| t.as_slice()) {
        if t.first().is_some_and(|n| n == "relay")
            && let Some(url) = t.get(1).and_then(|u| groups::normalize_relay(u))
                && !out.contains(&url) {
                    out.push(url);
                }
    }
    out.truncate(6);
    out
}

async fn fetch_emoji_sets(client: &Client, relays: &[String], coords: &[Coordinate]) -> Vec<EmojiSet> {
    let mut sets = Vec::new();
    for coord in coords {
        let filter = Filter::new().kind(coord.kind).author(coord.public_key).identifier(coord.identifier.clone());
        let found = fetch(client, relays, filter).await;
        let Some(event) = found.iter().max_by_key(|e| e.created_at) else { continue };
        let emoji: Vec<(String, String)> =
            crate::media::emoji_tags(event).into_iter().map(|(c, u)| (c.to_string(), u.to_string())).collect();
        if emoji.is_empty() {
            continue;
        }
        let tag = |name: &str| {
            event.tags.iter().map(|t| t.as_slice()).find(|t| t.first().is_some_and(|n| n == name)).and_then(|t| t.get(1).cloned())
        };
        let name = tag("title").or_else(|| tag("name")).unwrap_or_else(|| coord.identifier.clone());
        sets.push(EmojiSet { name, emoji });
    }
    sets
}

async fn fetch(client: &Client, relays: &[String], filter: Filter) -> Vec<Event> {
    let target: std::collections::HashMap<&str, Vec<Filter>> =
        relays.iter().map(|r| (r.as_str(), vec![filter.clone()])).collect();
    match client.fetch_events(target).timeout(Duration::from_secs(8)).await {
        Ok(events) => events.into_iter().collect(),
        Err(e) => {
            crate::console::warn("net", format!("fetch failed: {e}"));
            Vec::new()
        }
    }
}

fn newest(events: &[Event], kind: Kind) -> Option<&Event> {
    events.iter().filter(|e| e.kind == kind).max_by_key(|e| e.created_at)
}

/// Profiles (kind 0) for the given authors.
pub async fn fetch_profiles(authors: Vec<PublicKey>) -> Vec<(PublicKey, Metadata)> {
    let general = &net().general;
    let relays: Vec<String> = bootstrap();
    ensure(general, &relays).await;
    let filter = Filter::new().authors(authors).kind(Kind::Metadata);
    let mut events = fetch(general, &relays, filter).await;
    events.sort_by_key(|e| std::cmp::Reverse(e.created_at));
    let mut seen = HashSet::new();
    events
        .into_iter()
        .filter(|e| seen.insert(e.pubkey))
        .filter_map(|e| Metadata::from_json(&e.content).ok().map(|m| (e.pubkey, m)))
        .collect()
}

/* ------------------------------------------------------------------ */
/* Groups                                                              */
/* ------------------------------------------------------------------ */

async fn subscribe(relay: &str, filters: Vec<Filter>) -> Result<SubscriptionId, String> {
    let client = &net().groups;
    ensure(client, &[relay.to_string()]).await;
    let target: std::collections::HashMap<&str, Vec<Filter>> = [(relay, filters)].into_iter().collect();
    client.subscribe(target).await.map(|out| out.id().clone()).map_err(|e| e.to_string())
}

/// All groups a relay lists (kind 39000), live.
pub async fn watch_relay(relay: String) -> Result<SubscriptionId, String> {
    // Member lists too: the home page shows how many people each group has.
    // 500, not more: many relays (strfry's default) refuse the whole request
    // above that ("blocked: limit too high"), and the group list stays empty.
    subscribe(&relay, vec![Filter::new().kinds([Kind::Custom(groups::META), Kind::Custom(groups::MEMBERS)]).limit(500)]).await
}

/// A group's chat, reactions and member lists, live: the latest `limit`
/// messages first, then everything new.
pub async fn watch_group(group: GroupRef, limit: usize) -> Result<SubscriptionId, String> {
    let h = SingleLetterTag::from_char('h').expect("h is a single letter");
    let filters = vec![
        Filter::new().kind(Kind::Custom(groups::CHAT)).custom_tag(h, group.id.clone()).limit(limit),
        Filter::new().kind(Kind::Custom(groups::REACTION)).custom_tag(h, group.id.clone()).limit(limit * 4),
        // Deletions by admins, and join requests (for admins to let people in).
        Filter::new().kinds([Kind::Custom(groups::DELETE_EVENT), Kind::Custom(groups::JOIN)]).custom_tag(h, group.id.clone()).limit(200),
        // Who was let in, removed or left: lines in the chat.
        Filter::new()
            .kinds([Kind::Custom(groups::PUT_USER), Kind::Custom(groups::REMOVE_USER), Kind::Custom(groups::LEAVE)])
            .custom_tag(h, group.id.clone())
            .limit(100),
        // Threads (NIP-7D kind 11) and their comments (NIP-22 kind 1111).
        Filter::new().kind(Kind::Custom(groups::THREAD)).custom_tag(h, group.id.clone()).limit(100),
        Filter::new().kind(Kind::Custom(groups::COMMENT)).custom_tag(h, group.id.clone()).limit(500),
        Filter::new()
            .kinds([Kind::Custom(groups::META), Kind::Custom(groups::ADMINS), Kind::Custom(groups::MEMBERS), Kind::Custom(groups::ROLES)])
            .identifier(group.id.clone()),
    ];
    subscribe(&group.relay, filters).await
}

/// New chat in the saved groups of one relay, for unread counters: everything
/// since `since`, live.
pub async fn watch_saved(relay: String, ids: Vec<String>, since: Timestamp) -> Result<SubscriptionId, String> {
    let h = SingleLetterTag::from_char('h').expect("h is a single letter");
    // Reactions too: "X reacted to your message" in the notifications.
    subscribe(&relay, vec![Filter::new().kinds([Kind::Custom(groups::CHAT), Kind::Custom(groups::REACTION)]).custom_tags(h, ids).since(since).limit(500)]).await
}

pub async fn unwatch(id: SubscriptionId) {
    let _ = net().groups.unsubscribe(&id).await;
}

/// Signs and publishes to the group's relay only (group events belong to
/// their group). Returns the relay's reason when it refuses.
pub async fn publish(relay: String, builder: EventBuilder) -> Result<Event, String> {
    let n = net();
    let event = sign(builder).await?;
    ensure(&n.groups, std::slice::from_ref(&relay)).await;
    let out = n.groups.send_event(&event).to([relay.as_str()]).await.map_err(|e| e.to_string())?;
    if out.success.is_empty() {
        let reason = out.failed.into_values().next().unwrap_or_else(|| "no answer".into());
        return Err(reason);
    }
    Ok(event)
}

/// Creates a group: kind 9007 with a fresh id, then its name and settings
/// (9002). The relay makes the creator its admin.
pub async fn create_group(relay: String, meta: groups::MetaEdit, id: Option<String>) -> Result<GroupRef, String> {
    let group = GroupRef::new(relay.clone(), id.filter(|i| !i.trim().is_empty()).map(|i| i.trim().to_string()).unwrap_or_else(groups::new_group_id));
    publish(relay.clone(), groups::create_group_builder(&group)).await?;
    publish(relay, groups::edit_meta_builder(&group, &meta)).await.map_err(|e| format!("group created, settings refused: {e}"))?;
    Ok(group)
}

/// Saves the group list (kind 10009) to the account's relays. Tags other
/// than groups (and the content, which may be encrypted entries) stay as they were.
pub async fn save_group_list(base: Option<Event>, list: Vec<GroupRef>, private: Vec<GroupRef>) -> Result<Event, String> {
    let n = net();
    let (signer, me) = signer()?;
    let mut tags: Vec<Tag> = base
        .as_ref()
        .map(|e| e.tags.iter().filter(|t| t.as_slice().first().is_none_or(|k| k != "group")).cloned().collect())
        .unwrap_or_default();
    // Keep the names others wrote (["group", id, relay, name]).
    let values = |g: &GroupRef| {
        let old = base.as_ref().and_then(|e| {
            e.tags.iter().map(|t| t.as_slice()).find(|t| {
                t.len() >= 3 && t[0] == "group" && t[1] == g.id && groups::normalize_relay(&t[2]).as_deref() == Some(&g.relay)
            })
        });
        let mut values = vec![g.id.clone(), g.relay.clone()];
        if let Some(name) = old.and_then(|t| t.get(3)) {
            values.push(name.clone());
        }
        values
    };
    for g in list.iter().filter(|g| !private.contains(g)) {
        tags.push(Tag::custom("group", values(g)));
    }
    // The private ones: encrypted to myself, nobody else sees them.
    let content = if private.is_empty() {
        String::new()
    } else {
        let hidden: Vec<Vec<String>> = private
            .iter()
            .filter(|g| list.contains(g))
            .map(|g| {
                let mut t = vec!["group".to_string()];
                t.extend(values(g));
                t
            })
            .collect();
        let plain = serde_json::to_string(&hidden).map_err(|e| e.to_string())?;
        signer.nip44_encrypt_async(&me, &plain).await.map_err(|e| e.to_string())?
    };
    let event = sign(EventBuilder::new(Kind::Custom(groups::GROUP_LIST), content).tags(tags)).await?;
    let out = n.general.send_event(&event).await.map_err(|e| e.to_string())?;
    if out.success.is_empty() { Err("no relay accepted the list".into()) } else { Ok(event) }
}

/* ------------------------------------------------------------------ */
/* Relay information (NIP-11)                                          */
/* ------------------------------------------------------------------ */

#[derive(Debug, Clone, Default)]
pub struct RelayInfo {
    pub name: Option<String>,
    pub icon: Option<String>,
    /// The relay's own key (`self`): it signs group metadata (39000–39003).
    pub signer: Option<PublicKey>,
    /// NIP-11: only accepts events from a user's own outbox relays.
    pub outbox: bool,
    /// NIP-11: needs AUTH (NIP-42) for some subscriptions.
    pub auth: bool,
    /// NIP-11: the biggest `limit` a relay answers (missing: not stated).
    pub max_limit: Option<u32>,
    pub software: Option<String>,
}

/// The relay's information document, read leniently: relays fill it in many ways.
pub async fn relay_info(relay: String) -> Result<RelayInfo, String> {
    let url = relay.replacen("wss://", "https://", 1).replacen("ws://", "http://", 1);
    let response = crate::media::http()
        .get(url)
        .header("Accept", "application/nostr+json")
        .timeout(Duration::from_secs(10))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let body = response.bytes().await.map_err(|e| e.to_string())?;
    let doc: serde_json::Value = serde_json::from_slice(&body).map_err(|e| e.to_string())?;
    let field = |k: &str| doc.get(k).and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
    Ok(RelayInfo {
        name: field("name"),
        icon: field("icon").filter(|u| crate::media::usable(u)),
        signer: field("self").and_then(|k| PublicKey::from_hex(&k).ok()),
        outbox: doc.get("outbox_mode").and_then(|v| v.as_bool()).unwrap_or(false),
        auth: doc.get("auth").and_then(|v| v.as_bool()).unwrap_or(false),
        max_limit: doc.pointer("/limitations/max_limit").and_then(|v| v.as_u64()).map(|n| n as u32),
        software: field("software"),
    })
}

/// A NIP specification from the nips repository (for the console's `nip`).
pub async fn fetch_nip(num: u32) -> Result<String, String> {
    let url = format!("https://raw.githubusercontent.com/nostr-protocol/nips/master/{num:02}.md");
    let response = crate::media::http()
        .get(url)
        .timeout(Duration::from_secs(15))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let status = response.status();
    let body = response.bytes().await.map_err(|e| e.to_string())?;
    if status.as_u16() == 404 {
        return Err(format!("NIP-{num} not found"));
    }
    if !status.is_success() {
        return Err(format!("HTTP {status}"));
    }
    Ok(String::from_utf8_lossy(&body).into_owned())
}

/* ------------------------------------------------------------------ */
/* Account events: profile, follow and mute lists                      */
/* ------------------------------------------------------------------ */

/// Signs and sends to the ordinary relays (bootstrap and the account's own).
pub async fn publish_general(builder: EventBuilder) -> Result<Event, String> {
    send_general(sign(builder).await?).await
}

async fn send_general(event: Event) -> Result<Event, String> {
    let n = net();
    let out = n.general.send_event(&event).await.map_err(|e| e.to_string())?;
    if out.success.is_empty() {
        return Err(out.failed.into_values().next().unwrap_or_else(|| "no relay accepted it".into()));
    }
    Ok(event)
}

/// Signs an event without sending it (the console's `publish --dry-run`).
pub async fn sign_raw(builder: EventBuilder) -> Result<Event, String> {
    sign(builder).await
}

/// Signs and sends an event of any kind to the ordinary relays; returns it
/// with the relays that accepted it (the console's `publish`).
pub async fn publish_raw(builder: EventBuilder) -> Result<(Event, Vec<String>), String> {
    let n = net();
    let event = sign(builder).await?;
    let out = n.general.send_event(&event).await.map_err(|e| e.to_string())?;
    if out.success.is_empty() {
        return Err(out.failed.into_values().next().unwrap_or_else(|| "no relay accepted it".into()));
    }
    Ok((event, out.success.keys().map(|u| u.to_string()).collect()))
}

/* ------------------------------------------------------------------ */
/* Blossom upload (BUD-02)                                             */
/* ------------------------------------------------------------------ */

/// Where pictures go unless the user picks another server (as in the phone app).
pub const BLOSSOM: &str = "https://blossom.primal.net";
/// Fallbacks when the chosen server refuses an upload (as in the phone app).
pub const BLOSSOM_SERVERS: [&str; 4] = ["https://blossom.primal.net", "https://nostr.download", "https://blossom.band", "https://cdn.nostrcheck.me"];
const MAX_UPLOAD: u64 = 50 * 1024 * 1024;

/// Uploads a file and returns its URL. The server checks a signed kind 24242
/// event that names the file's SHA-256 and expires in five minutes.
#[derive(Debug, Clone)]
pub struct Uploaded {
    pub url: String,
    pub sha256: String,
    pub mime: String,
    pub size: u64,
}

impl Uploaded {
    /// NIP-92 media tag for a message that contains the link.
    pub fn imeta(&self) -> Tag {
        Tag::custom("imeta", [format!("url {}", self.url), format!("m {}", self.mime), format!("x {}", self.sha256), format!("size {}", self.size)])
    }
}

pub async fn upload(server: String, path: std::path::PathBuf) -> Result<String, String> {
    upload_file(server, path).await.map(|u| u.url)
}

pub async fn upload_file(server: String, path: std::path::PathBuf) -> Result<Uploaded, String> {
    use base64::Engine;
    use sha2::{Digest, Sha256};
    signer()?;
    let size = tokio::fs::metadata(&path).await.map_err(|e| e.to_string())?.len();
    if size > MAX_UPLOAD {
        return Err(format!("file too large ({} MB, at most 50)", size / 1024 / 1024));
    }
    let bytes = tokio::fs::read(&path).await.map_err(|e| e.to_string())?;
    let hash: String = Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect();
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file").to_string();
    let expires = Timestamp::now().as_secs() + 300;
    let auth = sign(EventBuilder::new(Kind::Custom(24242), format!("Upload {name}")).tags([
        Tag::custom("t", ["upload"]),
        Tag::custom("x", [hash.clone()]),
        Tag::custom("expiration", [expires.to_string()]),
    ]))
    .await?;
    let header = format!("Nostr {}", base64::engine::general_purpose::STANDARD.encode(auth.as_json()));
    let response = crate::media::http()
        .put(format!("{}/upload", server.trim_end_matches('/')))
        .header("Authorization", header)
        .header("Content-Type", mime_of(&name))
        .header("X-SHA-256", &hash)
        .timeout(Duration::from_secs(120))
        .body(bytes)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    let status = response.status();
    let body = response.bytes().await.map_err(|e| e.to_string())?;
    if !status.is_success() {
        let reason = String::from_utf8_lossy(&body).chars().take(200).collect::<String>();
        return Err(format!("HTTP {status}: {reason}"));
    }
    let doc: serde_json::Value = serde_json::from_slice(&body).map_err(|e| e.to_string())?;
    let url = doc.get("url").and_then(|u| u.as_str()).map(str::to_string).ok_or("server sent no URL")?;
    Ok(Uploaded { url, sha256: hash, mime: mime_of(&name).to_string(), size })
}

pub fn mime_of(name: &str) -> &'static str {
    let ext = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "mov" => "video/quicktime",
        "avif" => "image/avif",
        "mp3" => "audio/mpeg",
        "ogg" | "opus" => "audio/ogg",
        "m4a" => "audio/mp4",
        "wav" => "audio/wav",
        "pdf" => "application/pdf",
        "zip" => "application/zip",
        "txt" | "md" => "text/plain",
        "json" => "application/json",
        "doc" => "application/msword",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "odt" => "application/vnd.oasis.opendocument.text",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "ods" => "application/vnd.oasis.opendocument.spreadsheet",
        _ => "application/octet-stream",
    }
}

/* ------------------------------------------------------------------ */
/* Direct messages: NIP-17 (gift-wrapped), NIP-04 read only            */
/* ------------------------------------------------------------------ */

pub const DM_INBOX: u16 = 10050;
const GIFT_WRAP: u16 = 1059;
const LEGACY_DM: u16 = 4;
/// A typing indicator: ephemeral, gift-wrapped, not stored by relays.
/// Content: "typing" (someone is typing) or "idle" (they stopped).
const TYPING: u16 = 10003;

/// Where an own message stands. Others' messages are always `Sent`.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum DmState {
    #[default]
    Sent,
    Sending,
    Failed(String),
}

/// A decrypted direct message, or a reaction to one.
#[derive(Debug, Clone)]
pub struct Dm {
    /// The inner message's id (the rumor), so a copy for me and one for them count once.
    pub id: EventId,
    pub peer: PublicKey,
    pub from_me: bool,
    pub text: String,
    pub at: Timestamp,
    /// Old NIP-04 message: encrypted badly (metadata public), shown with a hint.
    pub legacy: bool,
    /// Custom emoji (NIP-30) of the message: (code, url).
    pub emoji: Vec<(String, String)>,
    /// The message this one answers (kind 14 `e` tag).
    pub reply_to: Option<EventId>,
    /// Set for a reaction (kind 7 in a gift wrap): the message it is about;
    /// `text` is then the emoji.
    pub react_to: Option<EventId>,
    /// A typing indicator (kind 10003), not a message: never goes into the list.
    pub typing: bool,
    pub state: DmState,
    /// The envelope it came in (gift wrap or kind 4): for its route.
    pub wrap: Option<EventId>,
    /// A file (kind 15): link, key and what it is; `text` then names it.
    pub file: Option<DmFile>,
}

/// The file of a kind-15 message (NIP-17): encrypted with AES-256-GCM, the
/// key and nonce travel inside the (itself encrypted) message.
#[derive(Debug, Clone, PartialEq)]
pub struct DmFile {
    pub url: String,
    pub mime: String,
    pub key: Option<String>,
    pub nonce: Option<String>,
    pub x: Option<String>,
    pub ox: Option<String>,
    pub size: Option<u64>,
    pub dim: Option<(u32, u32)>,
    pub name: Option<String>,
}

impl DmFile {
    pub fn from_tags(content: &str, tags: &Tags) -> Option<DmFile> {
        let url = content.trim();
        if !(url.starts_with("https://") || url.starts_with("http://")) || url.contains(char::is_whitespace) {
            return None;
        }
        let alg = first_tag(tags, "encryption-algorithm");
        let dim = first_tag(tags, "dim").and_then(|d| {
            let (w, h) = d.split_once('x')?;
            Some((w.parse().ok()?, h.parse().ok()?))
        });
        Some(DmFile {
            url: url.to_string(),
            mime: first_tag(tags, "file-type").unwrap_or_else(|| "application/octet-stream".into()),
            key: if alg.as_deref().is_some_and(|a| a != "aes-gcm") { None } else { first_tag(tags, "decryption-key") },
            nonce: first_tag(tags, "decryption-nonce"),
            x: first_tag(tags, "x"),
            ox: first_tag(tags, "ox"),
            size: first_tag(tags, "size").and_then(|s| s.parse().ok()),
            dim,
            name: first_tag(tags, "name").or_else(|| first_tag(tags, "alt")),
        })
    }

    pub fn is_image(&self) -> bool {
        self.mime.starts_with("image/")
    }

    /// One line for lists and notifications.
    pub fn label(&self) -> String {
        let icon = if self.mime == "image/gif" {
            "🎞️ GIF"
        } else if self.is_image() {
            "🖼️"
        } else if self.mime.starts_with("video/") {
            "🎬"
        } else if self.mime.starts_with("audio/") {
            "🎵"
        } else if self.mime == "application/pdf" {
            "📄 PDF"
        } else {
            "📎"
        };
        match &self.name {
            Some(n) => format!("{icon} {n}"),
            None => icon.to_string(),
        }
    }
}

pub fn is_dm_kind(kind: Kind) -> bool {
    kind == Kind::Custom(GIFT_WRAP) || kind == Kind::Custom(LEGACY_DM)
}

/// Gift wraps and old DMs for me, live. Gift wraps carry a random time up to
/// two days back, so there is no "since": the newest 500 instead (more and
/// many relays refuse the whole request: "blocked: limit too high").
pub async fn watch_dms(who: Who, relays: Vec<String>, me: PublicKey) -> Result<SubscriptionId, String> {
    let client = &dm_client(who)?;
    ensure(client, &relays).await;
    let remote = matches!(signer_for(who), Ok((Signer::Remote(_), _)));
    let mut filters = vec![
        // Through a signer app every message is two round trips to the phone.
        Filter::new().kind(Kind::Custom(GIFT_WRAP)).pubkey(me).limit(if remote { 150 } else { 500 }),
        Filter::new().kind(Kind::Custom(LEGACY_DM)).pubkey(me).limit(500),
        Filter::new().kind(Kind::Custom(LEGACY_DM)).author(me).limit(500),
    ];
    // Call signals (offers, answers, hang-ups) from now on: they are ephemeral.
    // Calls are the main account's.
    if who.is_none() {
        filters.push(Filter::new().kind(Kind::Custom(crate::calls::SIGNAL_KIND)).pubkey(me).since(Timestamp::now()));
    }
    let target: std::collections::HashMap<&str, Vec<Filter>> = relays.iter().map(|r| (r.as_str(), filters.clone())).collect();
    client.subscribe(target).await.map(|out| out.id().clone()).map_err(|e| e.to_string())
}

pub async fn unwatch_dms(who: Who, id: SubscriptionId) {
    if let Ok(client) = dm_client(who) {
        let _ = client.unsubscribe(&id).await;
    }
}

/// Opens a gift wrap or an old DM. The seal's signer must be the message's
/// author: otherwise anyone could put words in someone else's mouth.
pub async fn open_dm(who: Who, event: Event) -> Result<Dm, String> {
    let (signer, me) = signer_for(who)?;
    match signer {
        Signer::Local(keys) => tokio::task::spawn_blocking(move || {
            // Local keys: no waiting anywhere, so run the future right here.
            futures_lite_block(open_dm_with(&keys, me, &event))
        })
        .await
        .map_err(|e| e.to_string())?,
        Signer::Remote(_) => {
            // A signer app answers one request after the other: a few at a time.
            static GATE: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(3);
            let _turn = GATE.acquire().await.map_err(|e| e.to_string())?;
            open_dm_with(&signer, me, &event).await
        }
    }
}

/// Runs a future that never waits (local crypto) to its end.
fn futures_lite_block<F: Future>(f: F) -> F::Output {
    iced::futures::executor::block_on(f)
}

fn first_tag(tags: &Tags, name: &str) -> Option<String> {
    tags.iter().map(|t| t.as_slice()).find(|t| t.len() >= 2 && t[0] == name).map(|t| t[1].clone())
}

async fn open_dm_with<S: AsyncNip44 + AsyncNip04>(signer: &S, me: PublicKey, event: &Event) -> Result<Dm, String> {
    if event.kind == Kind::Custom(LEGACY_DM) {
        let from_me = event.pubkey == me;
        let peer = if from_me { groups::parse_people(event).into_iter().next().ok_or("no recipient")? } else { event.pubkey };
        let text = signer.nip04_decrypt_async(&peer, &event.content).await.map_err(|e| e.to_string())?;
        return Ok(Dm {
            id: event.id,
            peer,
            from_me,
            text,
            at: event.created_at,
            legacy: true,
            emoji: Vec::new(),
            reply_to: None,
            react_to: None,
            typing: false,
            state: DmState::Sent,
            wrap: Some(event.id),
            file: None,
        });
    }
    let gift = UnwrappedGift::from_gift_wrap_async(signer, event).await.map_err(|e| e.to_string())?;
    let rumor = gift.rumor;
    if gift.sender != rumor.pubkey {
        return Err("seal and message have different authors".into());
    }
    let kind = rumor.kind.as_u16();
    if kind == TYPING {
        // A typing indicator: the sender is the one typing (the p-tag only
        // names the recipient, i.e. the one who opens this wrap).
        let from = rumor.pubkey;
        return Ok(Dm {
            id: rumor.id.unwrap_or(event.id),
            peer: from,
            from_me: from == me,
            text: rumor.content.clone(),
            at: rumor.created_at,
            legacy: false,
            emoji: Vec::new(),
            reply_to: None,
            react_to: None,
            typing: true,
            state: DmState::Sent,
            wrap: Some(event.id),
            file: None,
        });
    }
    if !matches!(kind, 14 | 15 | 7) {
        return Err(format!("not a chat message (kind {kind})"));
    }
    let from_me = rumor.pubkey == me;
    let peer = if from_me {
        // The first recipient that is not me (group DMs are shown by their first member for now).
        rumor.tags.iter().map(|t| t.as_slice()).filter(|t| t.first().is_some_and(|n| n == "p"))
            .filter_map(|t| t.get(1).and_then(|p| PublicKey::from_hex(p).ok()))
            .find(|p| p != &me)
            .unwrap_or(me)
    } else {
        rumor.pubkey
    };
    let id = rumor.id.unwrap_or(event.id);
    let emoji = rumor
        .tags
        .iter()
        .map(|t| t.as_slice())
        .filter(|t| t.len() >= 3 && t[0] == "emoji" && crate::media::usable(&t[2]))
        .map(|t| (t[1].clone(), t[2].clone()))
        .collect();
    let e_tag = first_tag(&rumor.tags, "e").and_then(|h| EventId::from_hex(&h).ok());
    let mut text = rumor.content.clone();
    // A file (kind 15): the content is its link, the tags say how to open it.
    let file = if kind == 15 { DmFile::from_tags(&rumor.content, &rumor.tags) } else { None };
    if let Some(f) = &file {
        text = f.label();
    }
    if kind == 7 && text.is_empty() {
        text = "💜".into();
    }
    Ok(Dm {
        id,
        peer,
        from_me,
        text,
        at: rumor.created_at,
        legacy: false,
        emoji,
        reply_to: if kind == 7 { None } else { e_tag },
        react_to: if kind == 7 { Some(e_tag.ok_or("reaction without target")?) } else { None },
        typing: false,
        state: DmState::Sent,
        wrap: Some(event.id),
        file,
    })
}

/// Someone's DM inbox relays (kind 10050). Looked up on the bootstrap relays
/// and on the relays the person writes to (kind 10002). Without an inbox,
/// their read relays (NIP-65) are the next best place. Remembered 10 minutes.
async fn inbox_of(pubkey: PublicKey) -> Vec<String> {
    inbox_info(pubkey).await.0
}

/// Like `inbox_of`, and whether the relays are their real inbox (kind 10050)
/// rather than a fallback.
async fn inbox_info(pubkey: PublicKey) -> (Vec<String>, bool) {
    static CACHE: OnceLock<tokio::sync::Mutex<std::collections::HashMap<PublicKey, (Vec<String>, bool, std::time::Instant)>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    if let Some((relays, real, at)) = cache.lock().await.get(&pubkey)
        && at.elapsed() < Duration::from_secs(600)
    {
        return (relays.clone(), *real);
    }
    let general = &net().general;
    let relays: Vec<String> = bootstrap();
    ensure(general, &relays).await;
    let filter = Filter::new().author(pubkey).kinds([Kind::Custom(DM_INBOX), Kind::RelayList]);
    let mut found = fetch(general, &relays, filter.clone()).await;
    let mut inbox = newest(&found, Kind::Custom(DM_INBOX)).map(inbox_relays).unwrap_or_default();
    let mut real = !inbox.is_empty();
    if inbox.is_empty() {
        let writes: Vec<String> = newest(&found, Kind::RelayList)
            .map(|e| relay_list(e, "write"))
            .unwrap_or_default()
            .into_iter()
            .filter(|r| !relays.contains(r))
            .take(5)
            .collect();
        if !writes.is_empty() {
            ensure(general, &writes).await;
            found.extend(fetch(general, &writes, filter).await);
            inbox = newest(&found, Kind::Custom(DM_INBOX)).map(inbox_relays).unwrap_or_default();
            real = !inbox.is_empty();
        }
    }
    if inbox.is_empty() {
        inbox = newest(&found, Kind::RelayList).map(|e| relay_list(e, "read")).unwrap_or_default().into_iter().take(4).collect();
    }
    if !inbox.is_empty() {
        cache.lock().await.insert(pubkey, (inbox.clone(), real, std::time::Instant::now()));
    }
    (inbox, real)
}

/// A message ready to go: the inner message, and once sealed one gift wrap
/// for the recipient and one for me (so my other devices see what I wrote).
/// Kept until a relay took it, for retries with the very same wraps.
#[derive(Debug, Clone)]
pub struct Outgoing {
    peer: PublicKey,
    rumor: UnsignedEvent,
    wraps: Option<(Event, Event)>,
}

impl Outgoing {
    /// The gift wraps' ids once sealed (they come back from my inbox: no need to open them).
    pub fn wrap_ids(&self) -> Vec<EventId> {
        self.wraps.iter().flat_map(|(a, b)| [a.id, b.id]).collect()
    }
}

/// What to send in a DM conversation.
pub enum DmDraft {
    Text { text: String, emoji: Vec<(String, String)>, reply_to: Option<EventId> },
    Reaction { target: EventId, glyph: String, emoji_url: Option<String> },
    /// A prepared file (see `prepare_dm_file`): kind 15.
    File { content: String, tags: Vec<Tag>, file: DmFile },
}

/// Builds a message (kind 14) or reaction (kind 7, NIP-25 inside NIP-17).
/// Nothing is signed or sent yet: the UI shows the message at once.
pub fn build_dm(who: Who, peer: PublicKey, draft: DmDraft) -> Result<(Dm, Outgoing), String> {
    let (_, me) = signer_for(who)?;
    let p = Tag::custom("p", [peer.to_hex()]);
    let (builder, mut dm) = match draft {
        DmDraft::Text { text, emoji, reply_to } => {
            let mut b = EventBuilder::new(Kind::PrivateDirectMessage, text.clone()).tag(p);
            if let Some(target) = reply_to {
                b = b.tag(Tag::custom("e", [target.to_hex()]));
            }
            b = b.tags(emoji.iter().map(|(c, u)| Tag::custom("emoji", [c.clone(), u.clone()])));
            let dm = Dm { id: EventId::from_byte_array([0; 32]), peer, from_me: true, text, at: Timestamp::now(), legacy: false, emoji, reply_to, react_to: None, typing: false, state: DmState::Sending, wrap: None, file: None };
            (b, dm)
        }
        DmDraft::Reaction { target, glyph, emoji_url } => {
            let mut b = EventBuilder::new(Kind::Reaction, glyph.clone()).tag(Tag::custom("e", [target.to_hex()])).tag(p).tag(Tag::custom("k", ["14"]));
            let mut emoji = Vec::new();
            if let Some(url) = emoji_url {
                let code = glyph.trim_matches(':').to_string();
                b = b.tag(Tag::custom("emoji", [code.clone(), url.clone()]));
                emoji.push((code, url));
            }
            let dm = Dm { id: EventId::from_byte_array([0; 32]), peer, from_me: true, text: glyph, at: Timestamp::now(), legacy: false, emoji, reply_to: None, react_to: Some(target), typing: false, state: DmState::Sending, wrap: None, file: None };
            (b, dm)
        }
        DmDraft::File { content, tags, file } => {
            let b = EventBuilder::new(Kind::Custom(15), content).tag(p).tags(tags);
            let dm = Dm { id: EventId::from_byte_array([0; 32]), peer, from_me: true, text: file.label(), at: Timestamp::now(), legacy: false, emoji: Vec::new(), reply_to: None, react_to: None, typing: false, state: DmState::Sending, wrap: None, file: Some(file) };
            (b, dm)
        }
    };
    let mut rumor = builder.finalize_unsigned(me);
    rumor.ensure_id();
    dm.id = rumor.id.expect("ensured");
    dm.at = rumor.created_at;
    Ok((dm, Outgoing { peer, rumor, wraps: None }))
}

/// One relay's answer to an upload: accepted or the reason it refused, and
/// how long it took.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Hop {
    pub relay: String,
    /// None while no answer came.
    pub ok: Option<bool>,
    pub error: Option<String>,
    pub ms: Option<u64>,
    /// A later check: the envelope is (not) on this relay; None = could not tell.
    pub present: Option<bool>,
}

/// How a sent message went out: their inbox (or the fallback relays), the
/// answer of each relay for their envelope and for my own copy.
#[derive(Debug, Clone, Default)]
pub struct DeliveryReport {
    pub peer_inbox: Vec<String>,
    pub from_10050: bool,
    pub to_peer: Vec<Hop>,
    pub to_me: Vec<Hop>,
    pub wrap_id: Option<EventId>,
    pub own_wrap_id: Option<EventId>,
}

/// Sends a built message: to the recipient's inbox (or, without one, their
/// read relays, or the usual big relays), and my copy to my inbox. Success
/// means at least one of their relays took it. Sending again is harmless:
/// the wraps are the same events. Every relay is asked on its own, so the
/// report has each one's answer and time.
pub async fn deliver_dm(who: Who, mut out: Outgoing, my_relays: Vec<String>) -> (Outgoing, DeliveryReport, Result<(), String>) {
    let mut report = DeliveryReport::default();
    let res = deliver_inner(who, &mut out, my_relays, &mut report).await;
    (out, report, res)
}

async fn send_each(client: &Client, relays: &[String], event: &Event) -> Vec<Hop> {
    ensure(client, relays).await;
    let jobs = relays.iter().map(|r| async move {
        let started = std::time::Instant::now();
        let res = client.send_event(event).to([r.as_str()]).await;
        let ms = Some(started.elapsed().as_millis() as u64);
        let relay = groups::normalize_relay(r).unwrap_or_else(|| r.clone());
        match res {
            Ok(out) if !out.success.is_empty() => Hop { relay, ok: Some(true), error: None, ms, present: None },
            Ok(out) => Hop { relay, ok: Some(false), error: Some(out.failed.into_values().next().unwrap_or_else(|| "refused".into())), ms, present: None },
            Err(e) => Hop { relay, ok: Some(false), error: Some(e.to_string()), ms, present: None },
        }
    });
    futures::future::join_all(jobs).await
}

async fn deliver_inner(who: Who, out: &mut Outgoing, my_relays: Vec<String>, report: &mut DeliveryReport) -> Result<(), String> {
    let client = dm_client(who)?;
    if out.wraps.is_none() {
        let (signer, me) = signer_for(who)?;
        if me != out.rumor.pubkey {
            return Err("this message was written by another account".into());
        }
        let for_peer = GiftWrapBuilder::new(out.peer, out.rumor.clone()).finalize_async(&signer).await.map_err(|e| e.to_string())?;
        let for_me = GiftWrapBuilder::new(me, out.rumor.clone()).finalize_async(&signer).await.map_err(|e| e.to_string())?;
        out.wraps = Some((for_peer, for_me));
    }
    let (for_peer, for_me) = out.wraps.clone().expect("just made");
    report.wrap_id = Some(for_peer.id);
    report.own_wrap_id = Some(for_me.id);
    let (mut theirs, from_10050) = inbox_info(out.peer).await;
    if theirs.is_empty() {
        theirs = bootstrap();
    }
    report.from_10050 = from_10050;
    report.peer_inbox = theirs.iter().map(|r| groups::normalize_relay(r).unwrap_or_else(|| r.clone())).collect();
    // A relay that says "rate-limited" (they count per IP) is asked again after a pause.
    let mut targets = theirs.clone();
    for wait in [0u64, 2500, 7000] {
        if wait > 0 {
            tokio::time::sleep(Duration::from_millis(wait)).await;
        }
        let hops = send_each(&client, &targets, &for_peer).await;
        for h in hops {
            report.to_peer.retain(|o| o.relay != h.relay);
            report.to_peer.push(h);
        }
        targets = report.to_peer.iter().filter(|h| h.ok == Some(false) && h.error.as_deref().is_some_and(|e| e.contains("rate-limited"))).map(|h| h.relay.clone()).collect();
        if targets.is_empty() || report.to_peer.iter().any(|h| h.ok == Some(true)) {
            break;
        }
    }
    report.to_peer.sort_by(|a, b| a.relay.cmp(&b.relay));
    if !report.to_peer.iter().any(|h| h.ok == Some(true)) {
        let why = report.to_peer.iter().find_map(|h| h.error.clone()).unwrap_or_else(|| "no relay took the message".into());
        return Err(why);
    }
    report.to_me = send_each(&client, &my_relays, &for_me).await;
    report.to_me.sort_by(|a, b| a.relay.cmp(&b.relay));
    Ok(())
}

/// Looks on each relay whether the envelope `wrap` is there. Inbox relays
/// often show envelopes only to their recipient (NIP-42): then "could not tell".
pub async fn check_delivery(wrap: EventId, relays: Vec<String>) -> Vec<Hop> {
    let n = net();
    ensure(&n.general, &relays).await;
    let jobs = relays.into_iter().map(|r| async move {
        let target: std::collections::HashMap<&str, Vec<Filter>> = [(r.as_str(), vec![Filter::new().id(wrap).limit(1)])].into_iter().collect();
        let res = n.general.fetch_events(target).timeout(Duration::from_secs(6)).await;
        let relay = groups::normalize_relay(&r).unwrap_or_else(|| r.clone());
        match res {
            Ok(events) if events.iter().any(|e| e.id == wrap) => Hop { relay, present: Some(true), ..Default::default() },
            Ok(_) => Hop { relay, present: Some(false), ..Default::default() },
            Err(e) => Hop { relay, present: None, error: Some(e.to_string()), ..Default::default() },
        }
    });
    futures::future::join_all(jobs).await
}

/// Files larger than this are not sent in a private message.
pub const MAX_DM_FILE: u64 = 50 * 1024 * 1024;

/// Uploads bytes to a Blossom server, signed by a throwaway key: the server
/// cannot tell whose file it is. Tries the chosen server, then the others.
async fn upload_anonymous(server: &str, bytes: Vec<u8>, mime: &str) -> Result<String, String> {
    use base64::Engine;
    use sha2::{Digest, Sha256};
    let hash: String = Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect();
    let mut servers = vec![server.to_string()];
    servers.extend(BLOSSOM_SERVERS.iter().map(|s| s.to_string()).filter(|s| s != server));
    let mut last = String::from("upload failed");
    for s in servers.into_iter().take(4) {
        let keys = Keys::generate();
        let expires = Timestamp::now().as_secs() + 300;
        let auth = match EventBuilder::new(Kind::Custom(24242), "Upload")
            .tags([Tag::custom("t", ["upload"]), Tag::custom("x", [hash.clone()]), Tag::custom("expiration", [expires.to_string()])])
            .finalize(&keys)
        {
            Ok(a) => a,
            Err(e) => return Err(e.to_string()),
        };
        let header = format!("Nostr {}", base64::engine::general_purpose::STANDARD.encode(auth.as_json()));
        let res = crate::media::http()
            .put(format!("{}/upload", s.trim_end_matches('/')))
            .header("Authorization", header)
            .header("Content-Type", mime)
            .header("X-SHA-256", &hash)
            .timeout(Duration::from_secs(180))
            .body(bytes.clone())
            .send()
            .await;
        let response = match res {
            Ok(r) => r,
            Err(e) => {
                last = e.to_string();
                continue;
            }
        };
        let status = response.status();
        let body = response.bytes().await.unwrap_or_default();
        if !status.is_success() {
            last = format!("HTTP {status}: {}", String::from_utf8_lossy(&body).chars().take(120).collect::<String>());
            continue;
        }
        let doc: serde_json::Value = serde_json::from_slice(&body).unwrap_or_default();
        match doc.get("url").and_then(|u| u.as_str()) {
            Some(url) => return Ok(url.to_string()),
            None => last = "server sent no URL".into(),
        }
    }
    Err(last)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect()
}

/// Reads a picture's size (for the dim tag), if the image crate knows the format.
fn image_dim(bytes: &[u8]) -> Option<(u32, u32)> {
    image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok()?.into_dimensions().ok()
}

/// A file for a private message, like other messengers do it: encrypted on
/// this computer (AES-256-GCM, a fresh key per file), uploaded anonymously,
/// and only the message carries the link, key and nonce.
pub async fn prepare_dm_file(server: String, path: std::path::PathBuf) -> Result<(String, Vec<Tag>, DmFile), String> {
    use aes_gcm::aead::{Aead, KeyInit};
    use sha2::{Digest, Sha256};
    let size = tokio::fs::metadata(&path).await.map_err(|e| e.to_string())?.len();
    if size > MAX_DM_FILE {
        return Err(format!("file too large ({} MB, at most 50)", size / 1024 / 1024));
    }
    let plain = tokio::fs::read(&path).await.map_err(|e| e.to_string())?;
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("file").to_string();
    let mime = mime_of(&name).to_string();
    let dim = if mime.starts_with("image/") { image_dim(&plain) } else { None };
    let (cipher_bytes, key, nonce, ox) = tokio::task::spawn_blocking(move || {
        let key: [u8; 32] = rand_bytes();
        let nonce: [u8; 12] = rand_bytes();
        let cipher = aes_gcm::Aes256Gcm::new_from_slice(&key).map_err(|e| e.to_string())?;
        let out = cipher.encrypt(aes_gcm::Nonce::from_slice(&nonce), plain.as_slice()).map_err(|e| e.to_string())?;
        let ox = hex(&Sha256::digest(&plain));
        Ok::<_, String>((out, key, nonce, ox))
    })
    .await
    .map_err(|e| e.to_string())??;
    let x = hex(&Sha256::digest(&cipher_bytes));
    let url = upload_anonymous(&server, cipher_bytes, "application/octet-stream").await?;
    let file = DmFile {
        url: url.clone(),
        mime: mime.clone(),
        key: Some(hex(&key)),
        nonce: Some(hex(&nonce)),
        x: Some(x.clone()),
        ox: Some(ox.clone()),
        size: Some(size),
        dim,
        name: Some(name.chars().take(120).collect()),
    };
    let mut tags = vec![
        Tag::custom("file-type", [mime]),
        Tag::custom("encryption-algorithm", ["aes-gcm"]),
        Tag::custom("decryption-key", [hex(&key)]),
        Tag::custom("decryption-nonce", [hex(&nonce)]),
        Tag::custom("x", [x]),
        Tag::custom("ox", [ox]),
        Tag::custom("size", [size.to_string()]),
        Tag::custom("name", [file.name.clone().unwrap_or_default()]),
    ];
    if let Some((w, h)) = dim {
        tags.push(Tag::custom("dim", [format!("{w}x{h}")]));
    }
    Ok((url, tags, file))
}

fn rand_bytes<const N: usize>() -> [u8; N] {
    let mut out = [0u8; N];
    // Keys::generate draws from the OS RNG; its secret bytes are random.
    let mut filled = 0;
    while filled < N {
        let k = Keys::generate();
        let b = k.secret_key().to_secret_bytes();
        let take = (N - filled).min(b.len());
        out[filled..filled + take].copy_from_slice(&b[..take]);
        filled += take;
    }
    out
}

/// The file of a message on this computer: downloaded and decrypted once into
/// the cache folder. Returns its path.
pub async fn open_dm_file(file: DmFile) -> Result<std::path::PathBuf, String> {
    use aes_gcm::aead::{Aead, KeyInit};
    use sha2::{Digest, Sha256};
    let dirs = directories::ProjectDirs::from("com", "raijin", "fujin-air").ok_or("no cache folder")?;
    let dir = dirs.cache_dir().join("dm-files");
    tokio::fs::create_dir_all(&dir).await.map_err(|e| e.to_string())?;
    let id = file.ox.clone().or(file.x.clone()).unwrap_or_else(|| hex(&Sha256::digest(file.url.as_bytes())));
    let ext = file
        .name
        .as_deref()
        .and_then(|n| n.rsplit_once('.').map(|(_, e)| e.to_lowercase()))
        .filter(|e| e.len() <= 6 && e.chars().all(|c| c.is_ascii_alphanumeric()))
        .unwrap_or_else(|| ext_of(&file.mime).to_string());
    let path = dir.join(format!("{}.{ext}", &id[..id.len().min(32)]));
    if tokio::fs::metadata(&path).await.is_ok_and(|m| m.len() > 0) {
        return Ok(path);
    }
    let response = crate::media::http().get(&file.url).timeout(Duration::from_secs(180)).send().await.map_err(|e| e.to_string())?;
    if !response.status().is_success() {
        return Err(format!("HTTP {}", response.status()));
    }
    let blob = response.bytes().await.map_err(|e| e.to_string())?.to_vec();
    if let Some(x) = &file.x
        && hex(&Sha256::digest(&blob)) != x.to_lowercase()
    {
        return Err("the file was changed on the server".into());
    }
    let plain = match (file.key.as_deref().and_then(unhex), file.nonce.as_deref().and_then(unhex)) {
        (Some(key), Some(nonce)) if key.len() == 32 && nonce.len() == 12 => tokio::task::spawn_blocking(move || {
            let cipher = aes_gcm::Aes256Gcm::new_from_slice(&key).map_err(|e| e.to_string())?;
            cipher.decrypt(aes_gcm::Nonce::from_slice(&nonce), blob.as_slice()).map_err(|_| "could not decrypt the file".to_string())
        })
        .await
        .map_err(|e| e.to_string())??,
        _ => blob,
    };
    if let Some(ox) = &file.ox
        && hex(&Sha256::digest(&plain)) != ox.to_lowercase()
    {
        return Err("the file does not match its checksum".into());
    }
    tokio::fs::write(&path, &plain).await.map_err(|e| e.to_string())?;
    Ok(path)
}

fn ext_of(mime: &str) -> &'static str {
    match mime {
        "image/jpeg" => "jpg",
        "image/png" => "png",
        "image/gif" => "gif",
        "image/webp" => "webp",
        "video/mp4" => "mp4",
        "video/webm" => "webm",
        "audio/mpeg" => "mp3",
        "audio/ogg" => "ogg",
        "application/pdf" => "pdf",
        "application/zip" => "zip",
        "text/plain" => "txt",
        _ => "bin",
    }
}

/// Uploads a GIF file of my own (not encrypted: it is meant to be sent and
/// kept), signed by a throwaway key. Returns the link, size and hash.
pub async fn upload_gif(server: String, path: std::path::PathBuf) -> Result<(String, Option<(u32, u32)>, String), String> {
    use sha2::{Digest, Sha256};
    let bytes = tokio::fs::read(&path).await.map_err(|e| e.to_string())?;
    if !bytes.starts_with(b"GIF8") {
        return Err(crate::tr("not a GIF file", "keine GIF-Datei").into());
    }
    if bytes.len() > 15 * 1024 * 1024 {
        return Err(crate::tr("GIF too large (at most 15 MB)", "GIF zu groß (höchstens 15 MB)").into());
    }
    let dim = (bytes.len() >= 10).then(|| (u32::from(bytes[6]) | u32::from(bytes[7]) << 8, u32::from(bytes[8]) | u32::from(bytes[9]) << 8));
    let x = hex(&Sha256::digest(&bytes));
    let url = upload_anonymous(&server, bytes, "image/gif").await?;
    Ok((url, dim, x))
}

/// Shares a GIF publicly: a GIF file event (kind 1063, NIP-94), so others
/// find it in their GIF search.
pub async fn share_gif(url: String, dim: Option<(u32, u32)>, x: Option<String>, words: String) -> Result<(), String> {
    let mut tags = vec![Tag::custom("url", [url]), Tag::custom("m", ["image/gif"])];
    if let Some(x) = x {
        tags.push(Tag::custom("x", [x]));
    }
    if let Some((w, h)) = dim {
        tags.push(Tag::custom("dim", [format!("{w}x{h}")]));
    }
    let words = words.trim().to_string();
    if !words.is_empty() {
        tags.push(Tag::custom("alt", [words.clone()]));
        for w in words.to_lowercase().split(|c: char| c.is_whitespace() || c == ',').filter(|w| !w.is_empty()).take(10) {
            tags.push(Tag::custom("t", [w.to_string()]));
        }
    }
    publish_general(EventBuilder::new(Kind::Custom(1063), words).tags(tags)).await.map(|_| ())
}

/// Sends a typing indicator for `peer`: an ephemeral kind 10003, gift-wrapped
/// for them and for me (like a message), so no relay stores it. `on` = typing,
/// `false` = stopped (the text was cleared or a message went out).
/// Returns the wraps' ids (my copy comes back from my inbox and is skipped by
/// their ids, like ordinary messages).
pub async fn send_typing(who: Who, peer: PublicKey, on: bool, my_relays: Vec<String>) -> Result<Vec<EventId>, String> {
    let (signer, me) = signer_for(who)?;
    let mut rumor = UnsignedEvent::new(
        me,
        Timestamp::now(),
        Kind::Custom(TYPING),
        vec![Tag::custom("p", [peer.to_hex()])],
        if on { "typing" } else { "idle" },
    );
    rumor.ensure_id();
    let for_peer = GiftWrapBuilder::new(peer, rumor.clone()).finalize_async(&signer).await.map_err(|e| e.to_string())?;
    let for_me = GiftWrapBuilder::new(me, rumor).finalize_async(&signer).await.map_err(|e| e.to_string())?;
    let mut theirs = inbox_of(peer).await;
    if theirs.is_empty() {
        theirs = bootstrap();
    }
    let client = dm_client(who)?;
    ensure(&client, &theirs).await;
    let _ = client.send_event(&for_peer).to(theirs.iter().map(String::as_str)).await;
    ensure(&client, &my_relays).await;
    let _ = client.send_event(&for_me).to(my_relays.iter().map(String::as_str)).await;
    Ok(vec![for_peer.id, for_me.id])
}

/// Publishes the account's DM inbox list (kind 10050).
pub async fn setup_inbox(who: Who, relays: Vec<String>) -> Result<Event, String> {
    let tags: Vec<Tag> = relays.iter().map(|r| Tag::custom("relay", [r.clone()])).collect();
    let (signer, _) = signer_for(who)?;
    let event = EventBuilder::new(Kind::Custom(DM_INBOX), "").tags(tags).finalize_async(&signer).await.map_err(|e| e.to_string())?;
    send_general(event).await
}

/* ------------------------------------------------------------------ */
/* Feeds and threads (ordinary relays, no login)                       */
/* ------------------------------------------------------------------ */

/// A live subscription on the ordinary relays.
/// Like `watch_general`, with an id chosen beforehand: the caller knows it
/// before the first stored event comes in (fast relays answer at once).
pub async fn watch_general_as(id: SubscriptionId, filters: Vec<Filter>, relays: Vec<String>) -> Result<SubscriptionId, String> {
    let client = &net().general;
    ensure(client, &relays).await;
    let target: std::collections::HashMap<&str, Vec<Filter>> = relays.iter().map(|r| (r.as_str(), filters.clone())).collect();
    client.subscribe(target).with_id(id).await.map(|out| out.id().clone()).map_err(|e| e.to_string())
}

pub async fn unwatch_general(id: SubscriptionId) {
    let _ = net().general.unsubscribe(&id).await;
}

/// Stored events once (e.g. older notes for "load more").
pub async fn fetch_general(filters: Vec<Filter>, relays: Vec<String>) -> Vec<Event> {
    let client = &net().general;
    ensure(client, &relays).await;
    let target: std::collections::HashMap<&str, Vec<Filter>> = relays.iter().map(|r| (r.as_str(), filters.clone())).collect();
    match client.fetch_events(target).timeout(Duration::from_secs(10)).await {
        Ok(events) => events.into_iter().collect(),
        Err(e) => {
            crate::console::warn("net", format!("fetch failed: {e}"));
            Vec::new()
        }
    }
}

/* ------------------------------------------------------------------ */
/* GIF search: file events (kind 1063, NIP-94) on search relays        */
/* ------------------------------------------------------------------ */

/// GIF file events (kind 1063, NIP-94): relay.ditto.pub answers NIP-50
/// searches for them (nostr.wine, nos.today and nostr.band gave nothing when
/// checked 2026-12-18); the newest GIF events come from a few big relays.
pub const GIF_SEARCH_RELAYS: [&str; 1] = ["wss://relay.ditto.pub"];
const GIF_POOL_RELAYS: [&str; 3] = ["wss://relay.primal.net", "wss://nos.lol", "wss://relay.ditto.pub"];

#[derive(Debug, Clone)]
pub struct GifHit {
    pub url: String,
    /// A smaller preview, if the event names one.
    pub thumb: Option<String>,
}

fn is_gif_event(e: &Event) -> bool {
    e.tags.iter().map(|t| t.as_slice()).any(|t| {
        (t.first().is_some_and(|n| n == "m") && t.get(1).is_some_and(|v| v == "image/gif"))
            || (t.first().is_some_and(|n| n == "url") && t.get(1).is_some_and(|v| v.split('?').next().unwrap_or("").to_lowercase().ends_with(".gif")))
    })
}

fn gif_words(e: &Event) -> String {
    let mut w = e.content.to_lowercase();
    for t in e.tags.iter().map(|t| t.as_slice()) {
        if t.first().is_some_and(|n| ["alt", "summary", "t", "title"].contains(&n.as_str())) {
            if let Some(v) = t.get(1) {
                w.push(' ');
                w.push_str(&v.to_lowercase());
            }
        }
    }
    w
}

fn gif_hits(events: impl IntoIterator<Item = Event>, out: &mut Vec<GifHit>) {
    for e in events {
        let tag = |name: &str| e.tags.iter().map(|t| t.as_slice()).find(|t| t.first().is_some_and(|n| n == name)).and_then(|t| t.get(1).cloned());
        let Some(url) = tag("url").filter(|u| crate::media::usable(u)) else { continue };
        if out.iter().any(|h| h.url == url) {
            continue;
        }
        out.push(GifHit { url, thumb: tag("thumb").filter(|u| crate::media::usable(u)) });
    }
}

/// GIFs for a search word (empty: the newest). No API key, no GIF company:
/// only relay.ditto.pub sees the words. At most 30.
pub async fn search_gifs(query: String) -> Result<Vec<GifHit>, String> {
    let general = &net().general;
    let q = query.trim().to_lowercase();
    let pool: Vec<String> = GIF_POOL_RELAYS.iter().map(|s| s.to_string()).collect();
    ensure(general, &pool).await;
    let m = SingleLetterTag::from_char('m').expect("m is a single letter");
    let recent = async {
        let mut list: Vec<Event> = fetch(general, &pool, Filter::new().kind(Kind::Custom(1063)).custom_tag(m, "image/gif").limit(300)).await.into_iter().filter(is_gif_event).collect();
        list.sort_by_key(|e| std::cmp::Reverse(e.created_at));
        list
    };
    let mut out: Vec<GifHit> = Vec::new();
    if q.is_empty() {
        gif_hits(recent.await, &mut out);
    } else {
        let search: Vec<String> = GIF_SEARCH_RELAYS.iter().map(|s| s.to_string()).collect();
        let found = async { fetch(general, &search, Filter::new().kind(Kind::Custom(1063)).search(q.clone()).limit(60)).await };
        let (found, recent) = futures::join!(found, recent);
        gif_hits(found.into_iter().filter(is_gif_event), &mut out);
        let words: Vec<&str> = q.split_whitespace().collect();
        gif_hits(recent.into_iter().filter(|e| {
            let w = gif_words(e);
            words.iter().all(|x| w.contains(x))
        }), &mut out);
    }
    out.truncate(30);
    Ok(out)
}

/* ------------------------------------------------------------------ */
/* People search                                                       */
/* ------------------------------------------------------------------ */

/// Relays that answer NIP-50 searches for profiles (kind 0), fastest first.
pub const PEOPLE_SEARCH_RELAYS: [&str; 3] = ["wss://relay.ditto.pub", "wss://nostr.wine", "wss://search.nos.today"];

/// One person found: key, profile and whether the NIP-05 address was checked.
#[derive(Debug, Clone)]
pub struct PersonHit {
    pub pubkey: PublicKey,
    pub metadata: Metadata,
    pub nip05_ok: bool,
}

/// Finds people: an npub / nprofile / hex key or a NIP-05 address (name@domain)
/// is looked up directly, anything else is a NIP-50 search for names.
pub async fn search_people(query: String) -> Result<Vec<PersonHit>, String> {
    let q = query.trim().trim_start_matches("nostr:").trim_start_matches('@').to_string();
    if q.is_empty() {
        return Ok(Vec::new());
    }
    let direct = PublicKey::parse(&q).ok().or_else(|| Nip19Profile::from_bech32(&q).ok().map(|p| p.public_key));
    let looks_nip05 = !q.contains(char::is_whitespace) && q.contains('.') && (q.contains('@') || !q.contains('/'));
    let direct = match direct {
        Some(pk) => Some((pk, false)),
        None if looks_nip05 => nip05_lookup(&q).await.map(|pk| (pk, true)),
        None => None,
    };
    if let Some((pubkey, checked)) = direct {
        let found = fetch_profiles(vec![pubkey]).await;
        let metadata = found.into_iter().next().map(|(_, m)| m).unwrap_or_default();
        return Ok(vec![PersonHit { pubkey, metadata, nip05_ok: checked }]);
    }
    let general = &net().general;
    let relays: Vec<String> = PEOPLE_SEARCH_RELAYS.iter().map(|s| s.to_string()).collect();
    ensure(general, &relays).await;
    let filter = Filter::new().kind(Kind::Metadata).search(&q).limit(40);
    let target: std::collections::HashMap<&str, Vec<Filter>> = relays.iter().map(|r| (r.as_str(), vec![filter.clone()])).collect();
    // The slow relay may take seconds: whatever came in after 5 s is enough.
    let mut events: Vec<Event> = match general.fetch_events(target).timeout(Duration::from_secs(5)).await {
        Ok(events) => events.into_iter().collect(),
        Err(e) => return Err(e.to_string()),
    };
    events.sort_by_key(|e| std::cmp::Reverse(e.created_at));
    let mut seen = HashSet::new();
    Ok(events
        .into_iter()
        .filter(|e| seen.insert(e.pubkey))
        .filter_map(|e| Metadata::from_json(&e.content).ok().map(|metadata| PersonHit { pubkey: e.pubkey, metadata, nip05_ok: false }))
        .collect())
}

/// Public notes and articles: words go to the search relays (NIP-50), a
/// hashtag is an ordinary filter that every relay answers.
pub async fn search_notes(query: String, tag: Option<String>, mine: Vec<String>) -> Vec<Event> {
    let kinds = [Kind::TextNote, Kind::LongFormTextNote];
    let mut relays: Vec<String> = PEOPLE_SEARCH_RELAYS.iter().map(|s| s.to_string()).collect();
    let filter = match tag {
        Some(t) => {
            relays.extend(mine);
            Filter::new().kinds(kinds).hashtag(t).limit(80)
        }
        None => {
            // Tests run with one relay of their own.
            if std::env::var("FUJIN_BOOTSTRAP").is_ok() {
                relays = mine;
            }
            Filter::new().kinds(kinds).search(&query).limit(50)
        }
    };
    let general = &net().general;
    ensure(general, &relays).await;
    let target: std::collections::HashMap<&str, Vec<Filter>> = relays.iter().map(|r| (r.as_str(), vec![filter.clone()])).collect();
    match general.fetch_events(target).timeout(Duration::from_secs(7)).await {
        Ok(events) => events.into_iter().collect(),
        Err(e) => {
            crate::console::warn("net", format!("note search failed: {e}"));
            Vec::new()
        }
    }
}

/// `name@domain` (or just `domain` for `_@domain`) → public key, via
/// https://domain/.well-known/nostr.json.
pub async fn nip05_lookup(address: &str) -> Option<PublicKey> {
    let (name, domain) = address.split_once('@').unwrap_or(("_", address));
    let name = if name.is_empty() { "_" } else { name };
    if domain.is_empty() || !domain.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == ':') {
        return None;
    }
    let url = format!("https://{domain}/.well-known/nostr.json?name={name}");
    let resp = crate::media::http().get(&url).timeout(Duration::from_secs(6)).send().await.ok()?;
    let doc: serde_json::Value = serde_json::from_slice(&resp.bytes().await.ok()?).ok()?;
    let names = doc.get("names")?.as_object()?;
    let hex = names.get(name).or_else(|| names.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v))?.as_str()?;
    PublicKey::from_hex(hex).ok()
}

/// Checks that `address` (NIP-05) really points at `pubkey`.
pub async fn nip05_check(pubkey: PublicKey, address: String) -> (PublicKey, bool) {
    let ok = nip05_lookup(&address).await == Some(pubkey);
    (pubkey, ok)
}

#[cfg(test)]
mod dm_tests {
    use super::*;

    #[test]
    fn pairing_link_is_encoded_and_parses() {
        let login = new_pairing();
        assert!(!login.uri.contains(' ') && !login.uri.contains('"') && !login.uri.contains('{'), "{}", login.uri);
        assert!(login.uri.contains("name=Fujin%20Air%20Desktop"));
        match NostrConnectUri::parse(&login.uri).unwrap() {
            NostrConnectUri::Client { relays, secret, .. } => {
                assert!(!relays.is_empty());
                assert_eq!(secret.len(), 16);
            }
            _ => panic!("not a client link"),
        }
    }

    fn open_with(keys: &Keys, event: &Event) -> Result<Dm, String> {
        futures_lite_block(open_dm_with(keys, keys.public_key(), event))
    }

    #[test]
    fn gift_wrap_round_trip() {
        let alice = Keys::generate();
        let bob = Keys::generate();
        let rumor = EventBuilder::new(Kind::PrivateDirectMessage, "hi bob")
            .tag(Tag::custom("p", [bob.public_key().to_hex()]))
            .finalize_unsigned(alice.public_key());
        let for_bob = GiftWrapBuilder::new(bob.public_key(), rumor.clone()).finalize(&alice).unwrap();
        let for_alice = GiftWrapBuilder::new(alice.public_key(), rumor).finalize(&alice).unwrap();

        let at_bob = open_with(&bob, &for_bob).unwrap();
        assert_eq!(at_bob.peer, alice.public_key());
        assert!(!at_bob.from_me);
        assert_eq!(at_bob.text, "hi bob");

        let at_alice = open_with(&alice, &for_alice).unwrap();
        assert_eq!(at_alice.peer, bob.public_key());
        assert!(at_alice.from_me);
        assert_eq!(at_alice.id, at_bob.id, "both copies are the same message");

        // Someone else cannot open it.
        assert!(open_with(&Keys::generate(), &for_bob).is_err());
    }

    #[test]
    fn reply_and_reaction_round_trip() {
        let alice = Keys::generate();
        let bob = Keys::generate();
        let target = EventId::from_byte_array([0; 32]);
        let rumor = EventBuilder::new(Kind::PrivateDirectMessage, "answer")
            .tag(Tag::custom("p", [bob.public_key().to_hex()]))
            .tag(Tag::custom("e", [target.to_hex()]))
            .finalize_unsigned(alice.public_key());
        let wrap = GiftWrapBuilder::new(bob.public_key(), rumor).finalize(&alice).unwrap();
        let dm = open_with(&bob, &wrap).unwrap();
        assert_eq!(dm.reply_to, Some(target));
        assert!(dm.react_to.is_none());

        let rumor = EventBuilder::new(Kind::Reaction, "🔥")
            .tag(Tag::custom("e", [target.to_hex()]))
            .tag(Tag::custom("p", [bob.public_key().to_hex()]))
            .tag(Tag::custom("k", ["14"]))
            .finalize_unsigned(alice.public_key());
        let wrap = GiftWrapBuilder::new(bob.public_key(), rumor).finalize(&alice).unwrap();
        let dm = open_with(&bob, &wrap).unwrap();
        assert_eq!(dm.react_to, Some(target));
        assert_eq!(dm.text, "🔥");
    }

    #[test]
    fn typing_indicator_round_trip() {
        let alice = Keys::generate();
        let bob = Keys::generate();
        let rumor = EventBuilder::new(Kind::Custom(TYPING), "typing")
            .tag(Tag::custom("p", [bob.public_key().to_hex()]))
            .finalize_unsigned(alice.public_key());
        let wrap = GiftWrapBuilder::new(bob.public_key(), rumor).finalize(&alice).unwrap();

        let dm = open_with(&bob, &wrap).unwrap();
        assert!(dm.typing);
        assert!(!dm.from_me);
        assert_eq!(dm.peer, alice.public_key());
        assert_eq!(dm.text, "typing");
    }

    #[test]
    fn typing_idle_is_a_stop() {
        let alice = Keys::generate();
        let bob = Keys::generate();
        let rumor = EventBuilder::new(Kind::Custom(TYPING), "idle")
            .tag(Tag::custom("p", [bob.public_key().to_hex()]))
            .finalize_unsigned(alice.public_key());
        let wrap = GiftWrapBuilder::new(bob.public_key(), rumor).finalize(&alice).unwrap();

        let dm = open_with(&bob, &wrap).unwrap();
        assert!(dm.typing);
        assert_eq!(dm.text, "idle");
    }

    #[test]
    fn legacy_dm() {
        let alice = Keys::generate();
        let bob = Keys::generate();
        let secret = nip04::encrypt(alice.secret_key(), &bob.public_key(), "old style").unwrap();
        let event = EventBuilder::new(Kind::Custom(LEGACY_DM), secret)
            .tag(Tag::custom("p", [bob.public_key().to_hex()]))
            .finalize(&alice)
            .unwrap();
        let at_bob = open_with(&bob, &event).unwrap();
        assert_eq!(at_bob.text, "old style");
        assert!(at_bob.legacy);
        let at_alice = open_with(&alice, &event).unwrap();
        assert!(at_alice.from_me);
        assert_eq!(at_alice.peer, bob.public_key());
    }
}


/* ------------------------------------------------------------------ */
/* Calls: room tickets (pyramid's LiveKit) and direct-call signals     */
/* ------------------------------------------------------------------ */

/// A LiveKit ticket for a group's voice room: the relay hands it out at
/// /.well-known/nip29/livekit/<group> to a request signed with NIP-98.
pub async fn voice_ticket(group: GroupRef) -> Result<(String, String), String> {
    use base64::Engine as _;
    let base = group.relay.replacen("wss://", "https://", 1).replacen("ws://", "http://", 1);
    let url = format!("{}/.well-known/nip29/livekit/{}", base.trim_end_matches('/'), group.id);
    let auth = sign(
        EventBuilder::new(Kind::HttpAuth, "")
            .tag(Tag::custom("u", [url.clone()]))
            .tag(Tag::custom("method", ["GET"])),
    )
    .await?;
    let header = format!("Nostr {}", base64::engine::general_purpose::STANDARD.encode(auth.as_json()));
    let response = crate::media::http().get(&url).header("Authorization", header).timeout(Duration::from_secs(15)).send().await.map_err(|e| e.to_string())?;
    let status = response.status();
    let body = response.text().await.map_err(|e| e.to_string())?;
    if status.as_u16() == 404 {
        return Err(crate::tr("This group has no voice room (the relay does not offer one).", "Diese Gruppe hat keinen Sprachraum (das Relay bietet keinen an).").into());
    }
    if !status.is_success() {
        return Err(format!("{status}: {}", body.chars().take(200).collect::<String>()));
    }
    let v: serde_json::Value = serde_json::from_str(&body).map_err(|e| e.to_string())?;
    let server = v.get("server_url").or_else(|| v.get("url")).and_then(|s| s.as_str()).ok_or("no server_url")?;
    let token = v.get("participant_token").or_else(|| v.get("token")).and_then(|s| s.as_str()).ok_or("no participant_token")?;
    Ok((server.to_string(), token.to_string()))
}

/// Sends a call signal to someone: NIP-44 encrypted, ephemeral (kind 25050),
/// to their DM inbox and my relays. Expires after a minute.
pub async fn send_call_signal(peer: PublicKey, json: String, my_relays: Vec<String>) -> Result<(), String> {
    let (signer, _) = signer()?;
    let content = signer.nip44_encrypt_async(&peer, &json).await.map_err(|e| e.to_string())?;
    let expires = Timestamp::from(Timestamp::now().as_secs() + 60);
    let event = sign(
        EventBuilder::new(Kind::Custom(crate::calls::SIGNAL_KIND), content)
            .tag(Tag::public_key(peer))
            .tag(Tag::expiration(expires)),
    )
    .await?;
    let mut relays = inbox_of(peer).await;
    for r in my_relays {
        if !relays.contains(&r) {
            relays.push(r);
        }
    }
    let client = &net().dm;
    ensure(client, &relays).await;
    let out = client.send_event(&event).to(relays.iter().map(String::as_str)).await.map_err(|e| e.to_string())?;
    if out.success.is_empty() { Err("no relay took the call signal".into()) } else { Ok(()) }
}

/// The JSON inside a call signal, and who sent it.
pub async fn open_call_signal(event: Event) -> Result<(PublicKey, String), String> {
    let (signer, _) = signer()?;
    let plain = signer.nip44_decrypt_async(&event.pubkey, &event.content).await.map_err(|e| e.to_string())?;
    Ok((event.pubkey, plain))
}

/// For the console: every relay of the three clients with its state.
/// One set of connections, for the resource tile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lane {
    General,
    Groups,
    Messages,
    Mail(PublicKey),
}

/// What went over a set of connections since the start (bytes).
#[derive(Debug, Clone)]
pub struct Traffic {
    pub whose: Lane,
    pub relays: usize,
    pub connected: usize,
    pub down: u64,
    pub up: u64,
}

pub async fn traffic() -> Vec<Traffic> {
    let n = net();
    let mut clients = vec![(Lane::General, n.general.clone()), (Lane::Groups, n.groups.clone()), (Lane::Messages, n.dm.clone())];
    clients.extend(n.mail.read().unwrap().iter().map(|(p, m)| (Lane::Mail(*p), m.client.clone())));
    let mut out = Vec::new();
    for (whose, client) in clients {
        let mut t = Traffic { whose, relays: 0, connected: 0, down: 0, up: 0 };
        for relay in client.relays().all().await.into_values() {
            t.relays += 1;
            t.connected += usize::from(relay.status() == RelayStatus::Connected);
            t.down += relay.stats().bytes_received() as u64;
            t.up += relay.stats().bytes_sent() as u64;
        }
        out.push(t);
    }
    out
}

pub async fn relay_report() -> Vec<String> {
    let n = net();
    let mut lines = vec![format!("  {:<34} {:<12} {:>7} {:>9} {:>9}  {}", "relay", "state", "ping", "down", "up", "ok/tries")];
    let mut unique: Vec<String> = Vec::new();
    let mut clients = vec![("general".to_string(), n.general.clone()), ("groups".into(), n.groups.clone()), ("dm".into(), n.dm.clone())];
    clients.extend(n.mail.read().unwrap().iter().map(|(p, m)| (format!("dm {}", short(p)), m.client.clone())));
    for (name, client) in clients {
        let relays = client.relays().all().await;
        lines.push(format!("[{name}] {} relays", relays.len()));
        let mut list: Vec<_> = relays.into_iter().collect();
        list.sort_by(|a, b| a.0.as_str().cmp(b.0.as_str()));
        for (url, relay) in list {
            unique.push(url.to_string());
            let s = relay.stats();
            let ping = s.latency().map(|d| format!("{} ms", d.as_millis())).unwrap_or_else(|| "–".into());
            lines.push(format!(
                "  {:<34} {:<12} {:>7} ↓{:>8} ↑{:>8}  {}/{}",
                url.as_str(),
                relay.status().to_string(),
                ping,
                human_bytes(s.bytes_received()),
                human_bytes(s.bytes_sent()),
                s.success(),
                s.attempts()
            ));
        }
    }
    // What the relays say about themselves (NIP-11), e.g. a low max_limit
    // that refuses whole requests ("blocked: limit too high").
    unique.sort();
    unique.dedup();
    if !unique.is_empty() {
        lines.push(crate::tr("NIP-11 (what the relays say):", "NIP-11 (was die Relays sagen):").to_string());
        let fetched = stream::iter(unique)
            .map(|url| async move {
                match relay_info(url.clone()).await {
                    Ok(info) => (url, Some(info)),
                    Err(_) => (url, None),
                }
            })
            .buffer_unordered(8)
            .collect::<Vec<_>>()
            .await;
        for (url, info) in fetched {
            let Some(i) = info else { continue };
            if !i.outbox && !i.auth && i.max_limit.is_none() && i.software.is_none() {
                continue;
            }
            let mut flags = String::new();
            if i.outbox {
                flags.push_str("outbox ");
            }
            if i.auth {
                flags.push_str("auth ");
            }
            flags.push_str(&i.max_limit.map_or_else(|| "limit –".into(), |n| format!("limit {n}")));
            if let Some(software) = i.software {
                flags.push_str(&format!("  {software}"));
            }
            lines.push(format!("  {:<34}  {flags}", url));
        }
    }
    lines
}

/// For the console: connect every relay again.
pub async fn reconnect_all() -> Vec<String> {
    let n = net();
    let extra: Vec<Client> = n.mail.read().unwrap().values().map(|m| m.client.clone()).collect();
    for client in [&n.general, &n.groups, &n.dm].into_iter().chain(&extra) {
        client.connect().await;
    }
    crate::console::info("net", "reconnect asked from the console");
    vec!["ok".into()]
}

fn human_bytes(b: usize) -> String {
    match b {
        0..1024 => format!("{b} B"),
        1024..1_048_576 => format!("{:.1} kB", b as f64 / 1024.0),
        _ => format!("{:.1} MB", b as f64 / 1_048_576.0),
    }
}
