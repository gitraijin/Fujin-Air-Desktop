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
    // Windows: windows come with the pointer, screens mostly without (it
    // depends on the graphics driver), so there it is always drawn here.
    options.set_include_cursor(!(cfg!(windows) && kind == DesktopCaptureSourceType::Screen));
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
    #[cfg(any(target_os = "linux", windows))]
    let mut pointer = pointer::Pointer::new(&what);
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
        #[cfg(any(target_os = "linux", windows))]
        if let Some(p) = &mut pointer {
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

    use super::blend;
    use x11rb::protocol::xfixes::ConnectionExt;
    use x11rb::rust_connection::RustConnection;

    pub struct Pointer(RustConnection);

    impl Pointer {
        pub fn new(what: &super::ShareSource) -> Option<Self> {
            // Wayland's own question comes with the pointer.
            what.window?;
            let (c, _) = x11rb::connect(None).ok()?;
            c.xfixes_query_version(4, 0).ok()?.reply().ok()?;
            Some(Self(c))
        }

        /// Draws it where it is; the picture starts at `left`, `top` of the desktop.
        pub fn draw(&mut self, buf: &mut I420Buffer, left: i32, top: i32) {
            let Some(c) = self.0.xfixes_get_cursor_image().ok().and_then(|c| c.reply().ok()) else { return };
            // Of a window: only while the pointer is on it.
            let (px, py) = (c.x as i32 - left, c.y as i32 - top);
            if px < 0 || py < 0 || px >= buf.width() as i32 || py >= buf.height() as i32 {
                return;
            }
            blend(buf, &c.cursor_image, c.width as usize, px - c.xhot as i32, py - c.yhot as i32);
        }
    }
}

/// The mouse pointer on a shared screen under Windows.
#[cfg(windows)]
mod pointer {
    use std::mem::{size_of, zeroed};
    use std::ptr::{null, null_mut};

    use livekit::webrtc::prelude::*;
    use windows_sys::Win32::Graphics::Gdi::{
        BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DISPLAY_DEVICEW, DEVMODEW, DeleteObject, ENUM_CURRENT_SETTINGS, EnumDisplayDevicesW, EnumDisplaySettingsExW, GetDC, GetDIBits, GetObjectW, HBITMAP, ReleaseDC,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{CURSOR_SHOWING, CURSORINFO, GetCursorInfo, GetIconInfo, HCURSOR, ICONINFO};

    use super::blend;

    pub struct Pointer {
        /// Where the shared screen starts on the desktop.
        origin: (i32, i32),
        /// The last shape: its handle, the picture, the width, the hot spot.
        shape: Option<(usize, Vec<u32>, usize, (i32, i32))>,
    }

    impl Pointer {
        pub fn new(what: &super::ShareSource) -> Option<Self> {
            if what.window != Some(false) {
                return None;
            }
            // libwebrtc's number of a screen is that of the display device.
            let origin = unsafe {
                let mut device: DISPLAY_DEVICEW = zeroed();
                device.cb = size_of::<DISPLAY_DEVICEW>() as u32;
                let mut mode: DEVMODEW = zeroed();
                mode.dmSize = size_of::<DEVMODEW>() as u16;
                if EnumDisplayDevicesW(null(), what.id as u32, &mut device, 0) == 0 || EnumDisplaySettingsExW(device.DeviceName.as_ptr(), ENUM_CURRENT_SETTINGS, &mut mode, 0) == 0 {
                    return None;
                }
                let at = mode.Anonymous1.Anonymous2.dmPosition;
                (at.x, at.y)
            };
            Some(Self { origin, shape: None })
        }

        pub fn draw(&mut self, buf: &mut I420Buffer, _left: i32, _top: i32) {
            let mut info: CURSORINFO = unsafe { zeroed() };
            info.cbSize = size_of::<CURSORINFO>() as u32;
            if unsafe { GetCursorInfo(&mut info) } == 0 || info.flags & CURSOR_SHOWING == 0 {
                return;
            }
            let handle = info.hCursor as usize;
            if self.shape.as_ref().is_none_or(|s| s.0 != handle) {
                let Some((image, width, hot)) = shape(info.hCursor) else { return };
                self.shape = Some((handle, image, width, hot));
            }
            let Some((_, image, width, hot)) = &self.shape else { return };
            blend(buf, image, *width, info.ptScreenPos.x - self.origin.0 - hot.0, info.ptScreenPos.y - self.origin.1 - hot.1);
        }
    }

    type Shape = (Vec<u32>, usize, (i32, i32));

    fn shape(cursor: HCURSOR) -> Option<Shape> {
        unsafe {
            let mut icon: ICONINFO = zeroed();
            if GetIconInfo(cursor, &mut icon) == 0 {
                return None;
            }
            // Two copies that belong to us.
            let mask = pixels(icon.hbmMask);
            let color = pixels(icon.hbmColor);
            for b in [icon.hbmMask, icon.hbmColor] {
                if !b.is_null() {
                    DeleteObject(b);
                }
            }
            let (mask, width) = mask?;
            Some((argb(&mask, color.map(|c| c.0), width), width, (icon.xHotspot as i32, icon.yHotspot as i32)))
        }
    }

    /// A bitmap as rows of 0xAARRGGBB from the top, and its width.
    unsafe fn pixels(bitmap: HBITMAP) -> Option<(Vec<u32>, usize)> {
        if bitmap.is_null() {
            return None;
        }
        unsafe {
            let mut size: BITMAP = zeroed();
            if GetObjectW(bitmap, size_of::<BITMAP>() as i32, (&raw mut size).cast()) == 0 {
                return None;
            }
            let (w, h) = (size.bmWidth, size.bmHeight);
            // Pointers are small; anything else is not one.
            if !(1..=1024).contains(&w) || !(1..=2048).contains(&h) {
                return None;
            }
            let mut info: BITMAPINFO = zeroed();
            info.bmiHeader = BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB, ..zeroed() };
            let mut out = vec![0u32; (w * h) as usize];
            let dc = GetDC(null_mut());
            let lines = GetDIBits(dc, bitmap, 0, h as u32, out.as_mut_ptr().cast(), &mut info, DIB_RGB_COLORS);
            ReleaseDC(null_mut(), dc);
            (lines == h).then_some((out, w as usize))
        }
    }

    /// One picture with premultiplied alpha out of a pointer's two bitmaps.
    fn argb(mask: &[u32], color: Option<Vec<u32>>, width: usize) -> Vec<u32> {
        let clear = |p: u32| p & 0xFF_FFFF != 0;
        match color {
            Some(color) if color.iter().any(|p| p >> 24 != 0) => color
                .into_iter()
                .map(|p| {
                    let [a, r, g, b] = p.to_be_bytes();
                    let by = |c: u8| (c as u32 * a as u32 / 255) as u8;
                    u32::from_be_bytes([a, by(r), by(g), by(b)])
                })
                .collect(),
            // No alpha: the mask says what is clear.
            Some(color) => color.into_iter().zip(mask).map(|(p, m)| if clear(*m) { 0 } else { p | 0xFF00_0000 }).collect(),
            // Black and white: the clear part above, white below; both set
            // means "invert", drawn in black (text cursor).
            None => {
                let half = mask.len() / 2 / width * width;
                (0..half)
                    .map(|i| match (clear(mask[i]), clear(mask[half + i])) {
                        (true, false) => 0,
                        (false, true) => 0xFFFF_FFFF,
                        _ => 0xFF00_0000,
                    })
                    .collect()
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::argb;

        #[test]
        fn pointer_pictures() {
            const W: u32 = 0xFF_FFFF;
            assert_eq!(argb(&[W, 0, 0, W, 0, 0, W, W], None, 4), [0, 0xFF00_0000, 0xFFFF_FFFF, 0xFF00_0000]);
            assert_eq!(argb(&[W, 0], Some(vec![5, 0x10_2030]), 2), [0, 0xFF10_2030]);
            assert_eq!(argb(&[0], Some(vec![0x80FF_0000]), 1), [0x8080_0000]);
        }
    }
}

/// Puts a picture (ARGB, colours already multiplied by alpha) onto `buf`.
#[cfg(any(target_os = "linux", windows))]
fn blend(buf: &mut I420Buffer, image: &[u32], width: usize, x0: i32, y0: i32) {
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

    #[cfg(any(target_os = "linux", windows))]
    #[test]
    fn pointer_on_picture() {
        let mut buf = I420Buffer::new_black(8, 8);
        // 2 x 2 white, half off the right edge and half off the top.
        blend(&mut buf, &[0xFFFF_FFFF; 4], 2, 7, -1);
        blend(&mut buf, &[0xFFFF_0000, 0, 0, 0], 2, 2, 2);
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
