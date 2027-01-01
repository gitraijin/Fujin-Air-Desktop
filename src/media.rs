//! Pictures from the web: profile pictures, group and relay icons, custom
//! emoji (NIP-30).
//!
//! Each picture is downloaded once, shrunk to the size the app shows it at,
//! and kept as a small PNG in ~/.cache/fujin-air/images for a week. Loading a
//! picture tells its host this computer's IP address, as in every Nostr client;
//! the planned Tor support will route these requests too.

use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, SystemTime};

use iced::widget::image::Handle;
use sha2::{Digest, Sha256};
use tokio::sync::Semaphore;

/// Larger downloads are refused.
const MAX_BYTES: usize = 12 * 1024 * 1024;
/// Cached pictures are fetched again after a week (the old one stays if that fails).
const FRESH: Duration = Duration::from_secs(7 * 24 * 3600);

/// How a picture is shrunk.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Fit {
    /// Cut to a square, 128 px: avatars, group and relay icons.
    Square,
    /// Aspect ratio kept, at most 96 px: custom emoji.
    Emoji,
    /// Cut to 3:1, 600 px wide: profile banners.
    Banner,
    /// Aspect ratio kept, at most 480 px, animated: pictures in messages.
    Inline,
    /// Aspect ratio kept, at most 160 px, animated: GIF grids.
    Thumb,
    /// Aspect ratio kept, at most 1600 px, animated: the big view.
    Full,
}

impl Fit {
    fn size(self) -> u32 {
        match self {
            Fit::Square => 128,
            Fit::Emoji => 96,
            Fit::Banner => 600,
            Fit::Inline => 480,
            Fit::Thumb => 160,
            Fit::Full => 1600,
        }
    }

    /// Animated GIF/WebP stay animated in these sizes (avatars and banners do not).
    fn animates(self) -> bool {
        matches!(self, Fit::Emoji | Fit::Inline | Fit::Thumb | Fit::Full)
    }

    fn tag(self) -> &'static str {
        match self {
            Fit::Square => "sq",
            // "e2": since emoji animate; older caches hold stills.
            Fit::Emoji => "e2",
            Fit::Banner => "bn",
            Fit::Inline => "in",
            Fit::Thumb => "th",
            Fit::Full => "fu",
        }
    }
}

pub fn http() -> &'static reqwest::Client {
    static HTTP: OnceLock<reqwest::Client> = OnceLock::new();
    HTTP.get_or_init(|| {
        let mut b = reqwest::Client::builder().user_agent("Fujin-Air-Desktop").connect_timeout(Duration::from_secs(8)).timeout(Duration::from_secs(25));
        // Tor for everything: pictures, uploads, NIP-05, updates (socks5h =
        // names are resolved by Tor too, also .onion).
        if let Some((addr, true)) = crate::net::tor_in_use()
            && let Ok(p) = reqwest::Proxy::all(format!("socks5h://{addr}"))
        {
            b = b.proxy(p).connect_timeout(Duration::from_secs(20)).timeout(Duration::from_secs(60));
        }
        b.build().expect("HTTP client")
    })
}

/// At most six downloads at a time: a member list can name hundreds of people.
fn gate() -> &'static Semaphore {
    static GATE: Semaphore = Semaphore::const_new(6);
    &GATE
}

fn cache_file(url: &str, fit: Fit) -> Option<PathBuf> {
    let dirs = directories::ProjectDirs::from("com", "raijin", "fujin-air")?;
    let hash: String = Sha256::digest(url.as_bytes()).iter().map(|b| format!("{b:02x}")).collect();
    Some(dirs.cache_dir().join("images").join(format!("{hash}-{}.png", fit.tag())))
}

fn is_fresh(path: &Path) -> bool {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| SystemTime::now().duration_since(t).ok())
        .is_some_and(|age| age < FRESH)
}

/// Is this something we may download? Only http(s) links.
pub fn usable(url: &str) -> bool {
    let url = url.trim();
    (url.starts_with("https://") || url.starts_with("http://")) && url.len() < 2048
}

/// A picture ready to draw: one image, or the frames of an animation.
#[derive(Debug, Clone)]
pub enum Picture {
    Still(Handle),
    Animated { frames: Vec<Handle>, delays_ms: Vec<u32> },
}

/// The picture behind `url`, ready to draw.
///
/// Stills are cached shrunk as PNG; animations as the original file (`.anim`),
/// decoded again on each start (frames would be much bigger on disk).
pub async fn load(url: String, fit: Fit) -> Result<Picture, String> {
    let cached = cache_file(&url, fit);
    let anim = cached.as_ref().map(|p| p.with_extension("anim"));
    if let Some(path) = anim.as_ref().filter(|p| is_fresh(p))
        && let Ok(bytes) = tokio::fs::read(path).await
    {
        return tokio::task::spawn_blocking(move || shrink(&bytes, fit, None)).await.map_err(|e| e.to_string())?;
    }
    if let Some(path) = cached.as_ref().filter(|p| is_fresh(p))
        && let Ok(bytes) = tokio::fs::read(path).await
    {
        return Ok(Picture::Still(Handle::from_bytes(bytes)));
    }
    let downloaded = {
        let _permit = gate().acquire().await.map_err(|e| e.to_string())?;
        download(&url).await
    };
    match downloaded {
        Ok(bytes) => {
            let path = cached.clone();
            tokio::task::spawn_blocking(move || shrink(&bytes, fit, path.as_deref()))
                .await
                .map_err(|e| e.to_string())?
        }
        // Offline or gone: an old copy is better than none.
        Err(e) => match cached {
            Some(path) if path.exists() => tokio::fs::read(&path).await.map(|b| Picture::Still(Handle::from_bytes(b))).map_err(|_| e),
            _ => Err(e),
        },
    }
}

/// At most this many frames and this much memory per animation; beyond, the first frame only.
const MAX_FRAMES: usize = 200;
const MAX_ANIMATION_BYTES: usize = 48 * 1024 * 1024;

/// The frames of an animated GIF or WebP, shrunk; None for a still picture.
fn animation(bytes: &[u8], fit: Fit) -> Option<Picture> {
    use image::AnimationDecoder;
    let format = image::guess_format(bytes).ok()?;
    let frames: Vec<image::Frame> = match format {
        image::ImageFormat::Gif => image::codecs::gif::GifDecoder::new(Cursor::new(bytes)).ok()?.into_frames().take(MAX_FRAMES + 1).collect::<Result<_, _>>().ok()?,
        image::ImageFormat::WebP => {
            let decoder = image::codecs::webp::WebPDecoder::new(Cursor::new(bytes)).ok()?;
            if !decoder.has_animation() {
                return None;
            }
            decoder.into_frames().take(MAX_FRAMES + 1).collect::<Result<_, _>>().ok()?
        }
        _ => return None,
    };
    if frames.len() < 2 || frames.len() > MAX_FRAMES {
        return None;
    }
    let size = fit.size();
    let (w, h) = frames[0].buffer().dimensions();
    let scale = (size as f32 / w.max(h) as f32).min(1.0);
    let (tw, th) = (((w as f32 * scale) as u32).max(1), ((h as f32 * scale) as u32).max(1));
    if frames.len() * (tw * th * 4) as usize > MAX_ANIMATION_BYTES {
        return None;
    }
    let mut handles = Vec::with_capacity(frames.len());
    let mut delays = Vec::with_capacity(frames.len());
    for frame in frames {
        let (num, den) = frame.delay().numer_denom_ms();
        // Browsers treat very short delays as 100 ms; so do we.
        let ms = num.checked_div(den).unwrap_or(100);
        delays.push(if ms < 20 { 100 } else { ms });
        let buffer = frame.into_buffer();
        let buffer = if scale < 1.0 { image::imageops::resize(&buffer, tw, th, image::imageops::FilterType::Triangle) } else { buffer };
        let (fw, fh) = buffer.dimensions();
        handles.push(Handle::from_rgba(fw, fh, buffer.into_raw()));
    }
    Some(Picture::Animated { frames: handles, delays_ms: delays })
}

async fn download(url: &str) -> Result<Vec<u8>, String> {
    if !usable(url) {
        return Err("not an http(s) link".into());
    }
    let mut response = http().get(url.trim()).send().await.map_err(|e| e.to_string())?;
    if !response.status().is_success() {
        return Err(format!("HTTP {}", response.status()));
    }
    if response.content_length().is_some_and(|n| n as usize > MAX_BYTES) {
        return Err("picture too large".into());
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|e| e.to_string())? {
        bytes.extend_from_slice(&chunk);
        if bytes.len() > MAX_BYTES {
            return Err("picture too large".into());
        }
    }
    crate::resources::note_download(bytes.len());
    Ok(bytes)
}

/// Decodes, shrinks, caches. Animations (where the size allows) keep all frames.
fn shrink(bytes: &[u8], fit: Fit, cache: Option<&Path>) -> Result<Picture, String> {
    if fit.animates()
        && let Some(picture) = animation(bytes, fit)
    {
        if let Some(path) = cache {
            write_cache(&path.with_extension("anim"), bytes);
        }
        return Ok(picture);
    }
    let mut reader = image::ImageReader::new(Cursor::new(bytes)).with_guessed_format().map_err(|e| e.to_string())?;
    // A small file can still claim to be a gigantic picture.
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(10_000);
    limits.max_image_height = Some(10_000);
    limits.max_alloc = Some(512 * 1024 * 1024);
    reader.limits(limits);
    let picture = reader.decode().map_err(|e| e.to_string())?;

    let size = fit.size();
    let filter = image::imageops::FilterType::Lanczos3;
    let picture = match fit {
        Fit::Square => picture.resize_to_fill(size, size, filter),
        Fit::Banner => picture.resize_to_fill(size, size / 3, filter),
        _ if picture.width() > size || picture.height() > size => picture.resize(size, size, filter),
        _ => picture,
    };
    let rgba = picture.to_rgba8();
    let (width, height) = rgba.dimensions();

    if let Some(path) = cache {
        let mut png = Vec::new();
        if picture.write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png).is_ok() {
            write_cache(path, &png);
        }
    }
    Ok(Picture::Still(Handle::from_rgba(width, height, rgba.into_raw())))
}

/// Writes beside the target, then renames: a half-written file is never read.
fn write_cache(path: &Path, bytes: &[u8]) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let tmp = path.with_extension("part");
    if std::fs::write(&tmp, bytes).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

/// Picture links in a text (by file ending) and the text without them.
pub fn split_pictures(text: &str) -> (String, Vec<String>) {
    let mut urls = Vec::new();
    let mut rest = Vec::new();
    for line in text.lines() {
        let mut kept = Vec::new();
        for word in line.split(' ') {
            let bare = word.trim_end_matches([',', ')', '.']);
            if is_picture_link(bare) {
                if !urls.iter().any(|u| u == bare) {
                    urls.push(bare.to_string());
                }
            } else {
                kept.push(word);
            }
        }
        rest.push(kept.join(" "));
    }
    (rest.join("\n").trim().to_string(), urls)
}

pub fn is_picture_link(word: &str) -> bool {
    if !usable(word) {
        return false;
    }
    let path = word.split(['?', '#']).next().unwrap_or("").to_ascii_lowercase();
    [".png", ".jpg", ".jpeg", ".gif", ".webp"].iter().any(|e| path.ends_with(e))
}

/* ------------------------------------------------------------------ */
/* Custom emoji (NIP-30)                                               */
/* ------------------------------------------------------------------ */

/// A piece of message text: plain words or a custom emoji.
#[derive(Debug, Clone, PartialEq)]
pub enum Piece<'a> {
    Text(&'a str),
    Emoji { code: &'a str, url: &'a str },
}

/// The `["emoji", shortcode, url]` tags of an event.
pub fn emoji_tags(event: &nostr_sdk::prelude::Event) -> Vec<(&str, &str)> {
    event
        .tags
        .iter()
        .map(|t| t.as_slice())
        .filter(|t| t.len() >= 3 && t[0] == "emoji" && valid_code(&t[1]) && usable(&t[2]))
        .map(|t| (t[1].as_str(), t[2].as_str()))
        .collect()
}

/// NIP-30: shortcodes are letters, digits, underscores (hyphens are common too).
fn valid_code(code: &str) -> bool {
    !code.is_empty() && code.chars().all(|c| c.is_alphanumeric() || c == '_' || c == '-')
}

/// Splits text at `:shortcode:` for the given emoji. Unknown codes stay text.
pub fn split<'a>(text: &'a str, emoji: &[(&'a str, &'a str)]) -> Vec<Piece<'a>> {
    let mut out = Vec::new();
    let mut rest = text;
    let mut plain_from = 0usize; // offset in `text` where the current plain run starts
    let mut pos = 0usize;
    while let Some(start) = rest.find(':') {
        let after = &rest[start + 1..];
        let Some(len) = after.find(':') else { break };
        let code = &after[..len];
        let at = pos + start;
        if let Some((code, url)) = emoji.iter().find(|(c, _)| *c == code).copied() {
            if at > plain_from {
                out.push(Piece::Text(&text[plain_from..at]));
            }
            out.push(Piece::Emoji { code, url });
            let consumed = start + 1 + len + 1;
            rest = &rest[consumed..];
            pos += consumed;
            plain_from = pos;
        } else {
            // Not an emoji: the second colon may open the next one.
            rest = &rest[start + 1..];
            pos += start + 1;
        }
    }
    if plain_from < text.len() {
        out.push(Piece::Text(&text[plain_from..]));
    }
    out
}

/* ------------------------------------------------------------------ */
/* Desktop notifications                                               */
/* ------------------------------------------------------------------ */

/// Shows a desktop notification (D-Bus on Linux, toast on Windows). Blocks
/// briefly, so it runs on its own thread.
pub async fn notify(title: String, body: String) {
    let _ = tokio::task::spawn_blocking(move || {
        let mut n = notify_rust::Notification::new();
        n.appname("Fujin Air").summary(&title).body(&body);
        if let Some(icon) = notification_icon() {
            n.icon(&icon);
        }
        #[cfg(target_os = "linux")]
        {
            // GNOME shows the app's icon and name; a click opens the window.
            n.hint(notify_rust::Hint::DesktopEntry("fujin-air".into()));
            n.action("default", crate::tr("Open", "Öffnen"));
        }
        match n.show() {
            Err(e) => crate::console::warn("notify", format!("notification: {e}")),
            #[cfg(target_os = "linux")]
            Ok(handle) => handle.wait_for_action(|action| {
                if action == "default" {
                    crate::tray::request_show();
                }
            }),
            #[cfg(not(target_os = "linux"))]
            Ok(_) => {}
        }
    })
    .await;
}

/// The app icon as a file (notification servers want a path), written once.
fn notification_icon() -> Option<String> {
    static ICON: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    ICON.get_or_init(|| {
        let dirs = directories::ProjectDirs::from("com", "raijin", "fujin-air")?;
        let path = dirs.cache_dir().join("icon.png");
        if !path.exists() {
            std::fs::create_dir_all(dirs.cache_dir()).ok()?;
            std::fs::write(&path, include_bytes!("../assets/images/icon.png")).ok()?;
        }
        Some(path.to_string_lossy().into_owned())
    })
    .clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picture_links() {
        let (text, urls) = split_pictures("look https://x.org/a.gif and https://x.org/page\nhttps://x.org/b.JPG?w=2");
        assert_eq!(urls, vec!["https://x.org/a.gif", "https://x.org/b.JPG?w=2"]);
        assert_eq!(text, "look and https://x.org/page");
        let (text, urls) = split_pictures("no pictures here");
        assert!(urls.is_empty());
        assert_eq!(text, "no pictures here");
    }

    #[test]
    fn splits_emoji() {
        let emoji = [("love", "https://x/love.png"), ("ok", "https://x/ok.png")];
        let pieces = split("hi :love: at 10:30 :ok::nope:", &emoji);
        assert_eq!(
            pieces,
            vec![
                Piece::Text("hi "),
                Piece::Emoji { code: "love", url: "https://x/love.png" },
                Piece::Text(" at 10:30 "),
                Piece::Emoji { code: "ok", url: "https://x/ok.png" },
                Piece::Text(":nope:"),
            ]
        );
        assert_eq!(split("plain", &emoji), vec![Piece::Text("plain")]);
        assert_eq!(split(":love:", &emoji), vec![Piece::Emoji { code: "love", url: "https://x/love.png" }]);
    }
}


/// Saves a picture or GIF (the original file, animation and all): asks
/// where, then downloads. Ok(None) = the dialog was cancelled.
pub async fn save_picture(url: String) -> Result<Option<String>, String> {
    let name = url.split(['?', '#']).next().unwrap_or("").rsplit('/').next().filter(|n| !n.is_empty()).unwrap_or("picture").to_string();
    let name = if name.contains('.') { name } else { format!("{name}.jpg") };
    let Some(file) = rfd::AsyncFileDialog::new().set_file_name(&name).save_file().await else { return Ok(None) };
    let bytes = http().get(&url).send().await.map_err(|e| e.to_string())?.bytes().await.map_err(|e| e.to_string())?;
    let path = file.path().to_path_buf();
    std::fs::write(&path, &bytes).map_err(|e| e.to_string())?;
    Ok(Some(path.display().to_string()))
}

/// A video being saved: how far it is, then how it ended.
#[derive(Debug, Clone)]
pub enum VideoSave {
    /// 0 to 1, None while the size is unknown.
    Progress(Option<f32>),
    /// Where it lies now; Ok(None) = the dialog was cancelled.
    Done(Result<Option<String>, String>),
}

/// Videos that are files. Playlists (live streams) and pages like YouTube are not.
pub fn can_save_video(url: &str) -> bool {
    let path = url.split(['?', '#']).next().unwrap_or("").to_ascii_lowercase();
    usable(url) && !path.ends_with(".m3u8") && !crate::feed::is_video_page(url)
}

/// The file name offered for a video.
fn video_name(url: &str) -> String {
    let name = url.split(['?', '#']).next().unwrap_or("").split("://").nth(1).and_then(|r| r.split_once('/')).map_or("", |(_, path)| path);
    let name = name.rsplit('/').next().filter(|n| !n.is_empty()).unwrap_or("video");
    if name.contains('.') { name.to_string() } else { format!("{name}.mp4") }
}

/// Asks where, then downloads a video (see `fetch_video`). Dropping the stream stops it.
pub fn save_video(url: String) -> impl futures::Stream<Item = VideoSave> {
    iced::stream::channel(8, async move |mut out: futures::channel::mpsc::Sender<VideoSave>| {
        use futures::SinkExt;
        let result = match rfd::AsyncFileDialog::new().set_file_name(video_name(&url)).save_file().await {
            Some(file) => {
                let path = file.path().to_path_buf();
                // A full queue only means the window is busy: that step is left out.
                let mut steps = out.clone();
                fetch_video(&url, &path, move |p| drop(steps.try_send(VideoSave::Progress(p)))).await.map(|()| Some(path.display().to_string()))
            }
            None => Ok(None),
        };
        let _ = out.send(VideoSave::Done(result)).await;
    })
}

/// The unfinished file; gone with it when the download fails or is stopped.
struct Part(PathBuf);

impl Drop for Part {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Streams a file of any size to disk. It lies beside the target as "….part"
/// until all of it is there, so a broken download never looks like a video
/// and an older file of that name stays until then.
async fn fetch_video(url: &str, path: &Path, mut progress: impl FnMut(Option<f32>)) -> Result<(), String> {
    use tokio::io::AsyncWriteExt;
    /// Only silence counts as an error, not the length of a film.
    const QUIET: Duration = Duration::from_secs(60);
    const A_DAY: Duration = Duration::from_secs(24 * 3600);
    let quiet = |_| "no answer from the server".to_string();

    let request = http().get(url.trim()).timeout(A_DAY).send();
    let mut response = tokio::time::timeout(QUIET, request).await.map_err(quiet)?.map_err(|e| e.to_string())?;
    if !response.status().is_success() {
        return Err(format!("HTTP {}", response.status()));
    }
    let kind = response.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("").to_ascii_lowercase();
    if kind.starts_with("text/") || kind.contains("json") {
        return Err(format!("not a video: {kind}"));
    }
    let total = response.content_length().filter(|n| *n > 0);

    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".part");
    let part = Part(path.with_file_name(name));
    let mut file = tokio::fs::File::create(&part.0).await.map_err(|e| e.to_string())?;
    let (mut got, mut told) = (0u64, std::time::Instant::now());
    while let Some(chunk) = tokio::time::timeout(QUIET, response.chunk()).await.map_err(quiet)?.map_err(|e| e.to_string())? {
        file.write_all(&chunk).await.map_err(|e| e.to_string())?;
        got += chunk.len() as u64;
        if told.elapsed() > Duration::from_millis(300) {
            told = std::time::Instant::now();
            progress(total.map(|t| (got as f64 / t as f64).min(1.0) as f32));
        }
    }
    file.flush().await.map_err(|e| e.to_string())?;
    drop(file);
    crate::resources::note_download(got as usize);
    tokio::fs::rename(&part.0, path).await.map_err(|e| e.to_string())
}

#[cfg(test)]
mod video_tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// A server for one request: the head, then the body in pieces with a pause between them.
    async fn serve(head: &'static str, pieces: Vec<Vec<u8>>, pause_ms: u64) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let _ = socket.read(&mut [0u8; 4096]).await;
            let _ = socket.write_all(head.as_bytes()).await;
            for p in pieces {
                let _ = socket.write_all(&p).await;
                tokio::time::sleep(Duration::from_millis(pause_ms)).await;
            }
        });
        format!("http://{addr}/clip.mp4")
    }

    fn folder(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("fujin-video-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn files(dir: &Path) -> Vec<String> {
        std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect()
    }

    #[tokio::test]
    async fn saves_a_video_and_tells_how_far_it_is() {
        let dir = folder("ok");
        let url = serve("HTTP/1.1 200 OK\r\ncontent-type: video/mp4\r\ncontent-length: 4000\r\n\r\n", vec![vec![1; 1000], vec![2; 1000], vec![3; 2000]], 350).await;
        let mut steps = Vec::new();
        fetch_video(&url, &dir.join("a.mp4"), |p| steps.push(p.unwrap())).await.unwrap();
        assert_eq!(std::fs::read(dir.join("a.mp4")).unwrap(), [vec![1; 1000], vec![2; 1000], vec![3; 2000]].concat());
        assert_eq!(files(&dir), ["a.mp4"]);
        assert!(!steps.is_empty() && steps.is_sorted());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn leaves_nothing_behind_when_it_fails_or_is_stopped() {
        let dir = folder("bad");
        std::fs::write(dir.join("a.mp4"), "older").unwrap();
        // Cut off half way, an error page, a missing file, stopped by the user.
        let url = serve("HTTP/1.1 200 OK\r\ncontent-type: video/mp4\r\ncontent-length: 4000\r\n\r\n", vec![vec![1; 1000]], 0).await;
        assert!(fetch_video(&url, &dir.join("a.mp4"), |_| {}).await.is_err());
        let url = serve("HTTP/1.1 200 OK\r\ncontent-type: text/html\r\ncontent-length: 2\r\n\r\n", vec![b"hi".to_vec()], 0).await;
        assert!(fetch_video(&url, &dir.join("a.mp4"), |_| {}).await.unwrap_err().contains("not a video"));
        let url = serve("HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\n\r\n", vec![], 0).await;
        assert!(fetch_video(&url, &dir.join("a.mp4"), |_| {}).await.unwrap_err().contains("404"));
        let url = serve("HTTP/1.1 200 OK\r\ncontent-type: video/mp4\r\ncontent-length: 4000\r\n\r\n", vec![vec![1; 1000], vec![]], 3000).await;
        let target = dir.join("a.mp4");
        assert!(tokio::time::timeout(Duration::from_millis(600), fetch_video(&url, &target, |_| {})).await.is_err());
        assert_eq!(files(&dir), ["a.mp4"]);
        assert_eq!(std::fs::read(dir.join("a.mp4")).unwrap(), b"older");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn names_and_kinds() {
        assert_eq!(video_name("https://x.org/a/b.webm?y=1"), "b.webm");
        assert_eq!(video_name("https://x.org/abc"), "abc.mp4");
        assert_eq!(video_name("https://x.org"), "video.mp4");
        assert!(can_save_video("https://x.org/a.mp4"));
        assert!(!can_save_video("https://x.org/live.m3u8?token=1"));
        assert!(!can_save_video("https://www.youtube.com/watch?v=abc"));
    }
}
