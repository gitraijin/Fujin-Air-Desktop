//! Screen sharing in a direct call: takes a screen or window with libwebrtc's
//! capturer and feeds it into the call's video line, which is agreed on when
//! the call starts and stays silent until somebody shares.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futures::StreamExt;
use livekit::webrtc::desktop_capturer::{CaptureError, DesktopCaptureSourceType, DesktopCapturer, DesktopCapturerOptions};
use livekit::webrtc::native::yuv_helper;
use livekit::webrtc::prelude::*;
use livekit::webrtc::video_source::VideoResolution;
use livekit::webrtc::video_source::native::NativeVideoSource;
use livekit::webrtc::video_stream::native::NativeVideoStream;

use super::{Picture, ShareSource};

/// Pictures a second: enough for scrolling and slides, light on the CPU.
pub const RATE: f64 = 15.0;
/// Bits a second at most.
pub const MAX_BITRATE: u64 = 4_000_000;
/// Larger screens are scaled down to fit (also what arrives: the other
/// side decides how big its pictures are).
const MAX_W: u32 = 1920;
const MAX_H: u32 = 1200;
/// My own small picture of what I share, once a second.
const PREVIEW: (u32, u32) = (320, 200);

/// Under Wayland the desktop asks which screen or window it may show.
fn desktop_asks() -> bool {
    cfg!(target_os = "linux") && std::env::var_os("WAYLAND_DISPLAY").is_some() && std::env::var("XDG_SESSION_TYPE").is_ok_and(|t| t == "wayland")
}

fn capturer(kind: Option<bool>) -> Option<DesktopCapturer> {
    let kind = match kind {
        Some(false) => DesktopCaptureSourceType::Screen,
        Some(true) => DesktopCaptureSourceType::Window,
        #[cfg(target_os = "linux")]
        None => DesktopCaptureSourceType::Generic,
        #[cfg(not(target_os = "linux"))]
        None => DesktopCaptureSourceType::Screen,
    };
    let mut options = DesktopCapturerOptions::new(kind);
    options.set_include_cursor(true);
    #[cfg(target_os = "macos")]
    options.set_sck_system_picker(false);
    DesktopCapturer::new(options)
}

/// What can be shared: the screens, then the windows. Takes a moment.
pub fn sources() -> Vec<ShareSource> {
    if desktop_asks() {
        return vec![ShareSource { window: None, id: 0, title: String::new() }];
    }
    let mut all = Vec::new();
    for window in [false, true] {
        let Some(c) = capturer(Some(window)) else { continue };
        for s in c.get_source_list() {
            let title = s.title().trim().to_string();
            if !window || !title.is_empty() {
                all.push(ShareSource { window: Some(window), id: s.id(), title });
            }
        }
    }
    all
}

/// The size that fits into `max`, even numbers, never larger than it was.
fn fit(w: u32, h: u32, max: (u32, u32)) -> (u32, u32) {
    let f = (max.0 as f64 / w as f64).min(max.1 as f64 / h as f64).min(1.0);
    let even = |x: u32| (((x as f64 * f).round() as u32) & !1).max(2);
    (even(w), even(h))
}

fn picture(buf: &I420Buffer) -> Picture {
    let (w, h) = (buf.width(), buf.height());
    let mut rgba = vec![0u8; (w * h * 4) as usize];
    let (sy, su, sv) = buf.strides();
    let (y, u, v) = buf.data();
    yuv_helper::i420_to_abgr(y, sy, u, su, v, sv, &mut rgba, w * 4, w as i32, h as i32);
    Picture { width: w, height: h, rgba, seq: 0 }
}

/// What the capture thread reports.
pub enum Report {
    /// The first picture is there.
    Started,
    /// It cannot go on (window closed, not allowed); empty: never started.
    Ended { started: bool },
}

/// A running capture; stops when dropped.
pub struct Capture {
    running: Arc<AtomicBool>,
}

impl Drop for Capture {
    fn drop(&mut self) {
        // Not waited for: under Wayland the thread may sit in the desktop's question.
        self.running.store(false, Ordering::Relaxed);
    }
}

/// Starts taking pictures into a new video source (needs a Tokio runtime).
pub fn start(what: ShareSource, report: impl Fn(Report) + Send + Sync + 'static) -> Result<(Capture, NativeVideoSource), String> {
    let source = NativeVideoSource::new(VideoResolution { width: 1280, height: 720 }, true);
    let running = Arc::new(AtomicBool::new(true));
    let (go, out) = (running.clone(), source.clone());
    std::thread::Builder::new().name("fujin-screen".into()).spawn(move || run(what, out, go, Arc::new(report))).map_err(|e| e.to_string())?;
    Ok((Capture { running }, source))
}

fn run(what: ShareSource, out: NativeVideoSource, running: Arc<AtomicBool>, report: Arc<dyn Fn(Report) + Send + Sync>) {
    let started = Arc::new(AtomicBool::new(false));
    let failed = Arc::new(AtomicBool::new(false));
    let end = || {
        if running.swap(false, Ordering::Relaxed) {
            report(Report::Ended { started: started.load(Ordering::Relaxed) });
        }
    };
    let Some(mut c) = capturer(what.window) else { return end() };
    let source = match what.window {
        None => None,
        Some(_) => match c.get_source_list().into_iter().find(|s| s.id() == what.id) {
            Some(s) => Some(s),
            None => return end(),
        },
    };
    // The desktop's question (portal) is answered through GLib's main loop.
    #[cfg(target_os = "linux")]
    let main_loop = what.window.is_none().then(|| {
        let l = glib::MainLoop::new(None, false);
        let l2 = l.clone();
        let _ = std::thread::Builder::new().name("fujin-portal".into()).spawn(move || l2.run());
        l
    });
    let (go, st, bad, rep) = (running.clone(), started.clone(), failed.clone(), report.clone());
    let mut previewed: Option<Instant> = None;
    #[cfg(target_os = "linux")]
    let pointer = what.window.and_then(|_| pointer::Pointer::new());
    c.start_capture(source, move |frame| {
        let f = match frame {
            Ok(f) => f,
            Err(CaptureError::Permanent) => return bad.store(true, Ordering::Relaxed),
            Err(CaptureError::Temporary) => return,
        };
        let (w, h) = (f.width(), f.height());
        // A minimised window can be 1 × 1.
        if w < 2 || h < 2 || !go.load(Ordering::Relaxed) {
            return;
        }
        let mut buf = I420Buffer::new(w as u32, h as u32);
        let (sy, su, sv) = buf.strides();
        let (y, u, v) = buf.data_mut();
        yuv_helper::argb_to_i420(f.data(), f.stride(), y, sy, u, su, v, sv, w, h);
        #[cfg(target_os = "linux")]
        if let Some(p) = &pointer {
            p.draw(&mut buf, f.left(), f.top());
        }
        let (tw, th) = fit(w as u32, h as u32, (MAX_W, MAX_H));
        if (tw, th) != (w as u32, h as u32) {
            buf = buf.scale(tw as i32, th as i32);
        }
        if previewed.is_none_or(|t| t.elapsed() >= Duration::from_secs(1)) {
            previewed = Some(Instant::now());
            let (pw, ph) = fit(tw, th, PREVIEW);
            super::MINE.put(picture(&buf.scale(pw as i32, ph as i32)));
        }
        out.capture_frame(&VideoFrame { rotation: VideoRotation::VideoRotation0, timestamp_us: 0, frame_metadata: None, buffer: buf });
        if !st.swap(true, Ordering::Relaxed) {
            rep(Report::Started);
        }
    });
    let step = Duration::from_secs_f64(1.0 / RATE);
    let mut next = Instant::now();
    while running.load(Ordering::Relaxed) && !failed.load(Ordering::Relaxed) {
        c.capture_frame();
        // A slow capture skips pictures instead of catching up.
        next = (next + step).max(Instant::now());
        std::thread::sleep(next.saturating_duration_since(Instant::now()));
    }
    drop(c);
    #[cfg(target_os = "linux")]
    if let Some(l) = main_loop {
        l.quit();
    }
    end();
}

/// The mouse pointer under X11: libwebrtc leaves it out there.
#[cfg(target_os = "linux")]
mod pointer {
    use livekit::webrtc::prelude::*;
    use x11rb::protocol::xfixes::ConnectionExt;
    use x11rb::rust_connection::RustConnection;

    pub struct Pointer(RustConnection);

    impl Pointer {
        pub fn new() -> Option<Self> {
            let (c, _) = x11rb::connect(None).ok()?;
            c.xfixes_query_version(4, 0).ok()?.reply().ok()?;
            Some(Self(c))
        }

        /// Draws it where it is; the picture starts at `left`, `top` of the desktop.
        pub fn draw(&self, buf: &mut I420Buffer, left: i32, top: i32) {
            let Some(c) = self.0.xfixes_get_cursor_image().ok().and_then(|c| c.reply().ok()) else { return };
            // Of a window: only while the pointer is on it.
            let (px, py) = (c.x as i32 - left, c.y as i32 - top);
            if px < 0 || py < 0 || px >= buf.width() as i32 || py >= buf.height() as i32 {
                return;
            }
            blend(buf, &c.cursor_image, c.width as usize, px - c.xhot as i32, py - c.yhot as i32);
        }
    }

    /// Puts a picture (ARGB, colours already multiplied by alpha) onto `buf`.
    pub fn blend(buf: &mut I420Buffer, image: &[u32], width: usize, x0: i32, y0: i32) {
        let (w, h) = (buf.width() as i32, buf.height() as i32);
        let (sy, su, sv) = buf.strides();
        let (ys, us, vs) = buf.data_mut();
        let mix = |old: &mut u8, new: i32, a: i32| *old = (new + *old as i32 * (255 - a) / 255).clamp(0, 255) as u8;
        for (i, p) in image.iter().enumerate() {
            let (x, y) = (x0 + (i % width) as i32, y0 + (i / width) as i32);
            let [a, r, g, b] = p.to_be_bytes().map(i32::from);
            if a == 0 || x < 0 || y < 0 || x >= w || y >= h {
                continue;
            }
            // BT.601, as in the conversion of the rest; the offsets count by alpha.
            mix(&mut ys[y as usize * sy as usize + x as usize], (66 * r + 129 * g + 25 * b) / 256 + 16 * a / 255, a);
            if x % 2 == 0 && y % 2 == 0 {
                mix(&mut us[y as usize / 2 * su as usize + x as usize / 2], (-38 * r - 74 * g + 112 * b) / 256 + 128 * a / 255, a);
                mix(&mut vs[y as usize / 2 * sv as usize + x as usize / 2], (112 * r - 94 * g - 18 * b) / 256 + 128 * a / 255, a);
            }
        }
    }
}

/// Shows what arrives on the video line while the other side says it shares.
pub async fn show(track: RtcVideoTrack, on: Arc<AtomicBool>) {
    let mut stream = NativeVideoStream::new(track);
    while let Some(f) = stream.next().await {
        if !on.load(Ordering::Relaxed) {
            continue;
        }
        let (w, h) = (f.buffer.width(), f.buffer.height());
        if w < 2 || h < 2 {
            continue;
        }
        let mut buf = f.buffer.to_i420();
        let (tw, th) = fit(w, h, (MAX_W, MAX_H));
        if (tw, th) != (w, h) {
            buf = buf.scale(tw as i32, th as i32);
        }
        let p = picture(&buf);
        // Stopped while this one was made: do not leave it behind.
        super::THEIRS.put_if(p, &on);
    }
}

/// Does this description offer (or take) a screen both ways? Older versions
/// of the app have no video line or only a one-way one.
pub fn both_ways(sdp: &str) -> bool {
    let Some(at) = sdp.find("m=video ") else { return false };
    let part = &sdp[at..];
    let part = &part[..part[2..].find("\nm=").map_or(part.len(), |i| i + 2)];
    !part.starts_with("m=video 0 ") && part.lines().any(|l| l.trim() == "a=sendrecv")
}

/// The latest picture, for the UI to fetch.
pub struct Slot(pub Mutex<(u64, Option<Picture>)>);

impl Slot {
    pub fn put(&self, p: Picture) {
        let mut s = self.0.lock().unwrap();
        s.0 += 1;
        s.1 = Some(Picture { seq: s.0, ..p });
    }

    /// Under the lock, so that `clear` after switching `on` off is final.
    pub fn put_if(&self, p: Picture, on: &AtomicBool) {
        let mut s = self.0.lock().unwrap();
        if on.load(Ordering::Relaxed) {
            s.0 += 1;
            s.1 = Some(Picture { seq: s.0, ..p });
        }
    }

    pub fn clear(&self) {
        self.0.lock().unwrap().1 = None;
    }

    /// The picture, if it is another one than `seen`. Taken out: it is large.
    pub fn take(&self, seen: u64) -> Option<Picture> {
        let mut s = self.0.lock().unwrap();
        if s.1.as_ref().is_some_and(|p| p.seq != seen) { s.1.take() } else { None }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(fit(1440, 900, (1920, 1200)), (1440, 900));
        assert_eq!(fit(3840, 2160, (1920, 1200)), (1920, 1080));
        assert_eq!(fit(1081, 1921, (1920, 1200)), (674, 1200));
        assert_eq!(fit(3, 9000, (1920, 1200)), (2, 1200));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn pointer_on_picture() {
        let mut buf = I420Buffer::new_black(8, 8);
        // 2 x 2 white, half off the right edge and half off the top.
        pointer::blend(&mut buf, &[0xFFFF_FFFF; 4], 2, 7, -1);
        pointer::blend(&mut buf, &[0xFFFF_0000, 0, 0, 0], 2, 2, 2);
        let p = picture(&buf);
        let at = |x: usize, y: usize| &p.rgba[(y * 8 + x) * 4..][..3];
        assert!(at(7, 0).iter().all(|c| *c > 240), "{:?}", at(7, 0));
        assert!(at(2, 2)[0] > 200 && at(2, 2)[1] < 60, "{:?}", at(2, 2));
        assert!(at(5, 5).iter().all(|c| *c < 20));
    }

    #[test]
    fn video_line() {
        let audio = "v=0\r\nm=audio 9 UDP/TLS/RTP/SAVPF 111\r\na=sendrecv\r\n";
        assert!(!both_ways(audio));
        assert!(both_ways(&format!("{audio}m=video 9 UDP/TLS/RTP/SAVPF 96\r\na=mid:1\r\na=sendrecv\r\n")));
        assert!(!both_ways(&format!("{audio}m=video 9 UDP/TLS/RTP/SAVPF 96\r\na=recvonly\r\n")));
        assert!(!both_ways(&format!("{audio}m=video 0 UDP/TLS/RTP/SAVPF 96\r\na=sendrecv\r\n")));
        assert!(!both_ways("v=0\r\nm=video 9 X 96\r\na=recvonly\r\nm=audio 9 X 111\r\na=sendrecv\r\n"));
    }
}
