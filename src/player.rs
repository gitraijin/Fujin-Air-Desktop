//! One media player for the whole app (live streams, music, podcasts, videos
//! in notes), like the phone app's: it keeps playing while you move around,
//! with a mini player in the sidebar and a small floating video window.
//!
//! GStreamer's playbin does the work (HLS, mp3, aac, h264 …). Video frames
//! come out of an appsink, scaled down to at most 960 px wide, as RGBA; the
//! UI picks up the newest one on a timer.

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Track {
    pub url: String,
    pub title: String,
    pub artist: Option<String>,
    pub artwork: Option<String>,
    /// A live stream's address (kind:pubkey:d): the floating window leads back to it.
    pub live: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct State {
    pub playing: bool,
    pub buffering: bool,
    /// Seconds.
    pub position: f64,
    pub duration: Option<f64>,
    pub ended: bool,
    pub error: Option<String>,
    /// The stream has a picture.
    pub video: bool,
    /// Playback speed (1.0 = normal).
    pub rate: f64,
}

/// Debug builds only (screenshots, tests): FUJIN_DEMO_MEDIA=https://a=http://b
/// plays links starting with the first part from the second.
pub fn demo_url(url: &str) -> String {
    if cfg!(debug_assertions)
        && let Ok(map) = std::env::var("FUJIN_DEMO_MEDIA")
        && let Some((from, to)) = map.split_once('=')
        && let Some(rest) = url.strip_prefix(from)
    {
        return format!("{to}{rest}");
    }
    url.to_string()
}

/// Media playback works in this build.
pub const AVAILABLE: bool = cfg!(feature = "media");

/// The RGBA pixels of a sample, rows packed tightly. Reads the real row
/// stride from the video meta (decoders, above all on Windows, pad rows and
/// add lines at the bottom; guessing from the buffer size gave pictures of
/// the wrong size, which were not drawn at all). None if anything is off.
#[cfg(feature = "media")]
pub fn rgba_of(sample: &gstreamer::Sample) -> Option<(u32, u32, Vec<u8>)> {
    use gstreamer_video as gst_video;
    use gst_video::prelude::*;
    let caps = sample.caps()?;
    let info = gst_video::VideoInfo::from_caps(caps).ok()?;
    let buffer = sample.buffer()?;
    let frame = gst_video::VideoFrameRef::from_buffer_ref_readable(buffer, &info).ok()?;
    let (w, h) = (frame.width() as usize, frame.height() as usize);
    let stride = *frame.plane_stride().first()? as usize;
    let data = frame.plane_data(0).ok()?;
    let row = w * 4;
    if stride < row || data.len() < stride * (h - 1) + row {
        return None;
    }
    let mut rgba = Vec::with_capacity(row * h);
    for y in 0..h {
        rgba.extend_from_slice(&data[y * stride..y * stride + row]);
    }
    Some((w as u32, h as u32, rgba))
}


#[cfg(feature = "media")]
mod imp {
    use std::sync::{Arc, Mutex, OnceLock};

    use gstreamer as gst;
    use gstreamer::prelude::*;
    use gstreamer_app as gst_app;

    use super::State;

    pub struct Frame {
        pub width: u32,
        pub height: u32,
        pub rgba: Vec<u8>,
        pub seq: u64,
    }

    struct Inner {
        playbin: gst::Element,
        frame: Arc<Mutex<Option<Frame>>>,
        state: State,
    }

    static PLAYER: OnceLock<Mutex<Option<Inner>>> = OnceLock::new();

    fn slot() -> &'static Mutex<Option<Inner>> {
        PLAYER.get_or_init(|| Mutex::new(None))
    }

    fn trace(what: impl std::fmt::Display) {
        if std::env::var("FUJIN_DEBUG_MEDIA").is_ok() {
            eprintln!("MEDIA {what}");
            // Also into the console log (and FUJIN_LOG_FILE): Windows has no stderr.
            crate::console::info("player", what.to_string());
            return;
        }
        if crate::console::enabled(crate::console::Level::Debug) {
            crate::console::debug("player", what.to_string());
        }
    }

    /// A bare local path (the FUJIN_PLAY test hook) is not a URI: playbin
    /// needs file://…, a bare path gives "Invalid URI" and nothing plays.
    fn local_uri(url: &str) -> String {
        if !url.contains("://") && std::path::Path::new(url).is_file() {
            if let Ok(p) = std::fs::canonicalize(url) {
                let escaped: String = p
                    .to_string_lossy()
                    .chars()
                    .map(|c| match c {
                        ' ' => "%20".to_string(),
                        '#' => "%23".to_string(),
                        '?' => "%3F".to_string(),
                        _ => c.to_string(),
                    })
                    .collect();
                return format!("file://{escaped}");
            }
        }
        url.to_string()
    }

    pub fn play(url: &str) -> Result<(), String> {
        gst::init().map_err(|e| e.to_string())?;
        let url = local_uri(url);
        trace(format!("play {url}"));
        stop();
        let playbin = gst::ElementFactory::make("playbin3").property("uri", super::demo_url(&url)).build().map_err(|e| format!("playbin: {e}"))?;
        // Pictures: scaled down, RGBA, only the newest frame kept.
        let sink = gst::parse::bin_from_description(
            "videoconvert ! videoscale ! capsfilter caps=video/x-raw,format=RGBA,pixel-aspect-ratio=1/1,width=[16,960] ! appsink name=frames max-buffers=1 drop=true sync=true",
            true,
        )
        .map_err(|e| e.to_string())?;
        let appsink = sink.by_name("frames").and_then(|e| e.downcast::<gst_app::AppSink>().ok()).ok_or("no appsink")?;
        let frame: Arc<Mutex<Option<Frame>>> = Arc::new(Mutex::new(None));
        let out = frame.clone();
        let mut seq = 0u64;
        appsink.set_callbacks(
            gst_app::AppSinkCallbacks::builder()
                .new_sample(move |s| {
                    let sample = s.pull_sample().map_err(|_| gst::FlowError::Eos)?;
                    let Some((width, height, rgba)) = super::rgba_of(&sample) else {
                        trace("frame skipped: unreadable layout");
                        return Ok(gst::FlowSuccess::Ok);
                    };
                    seq += 1;
                    if seq == 1 || seq % 300 == 0 {
                        trace(format!("frame {seq}: {width}x{height}"));
                    }
                    *out.lock().unwrap() = Some(Frame { width, height, rgba, seq });
                    Ok(gst::FlowSuccess::Ok)
                })
                .build(),
        );
        playbin.set_property("video-sink", &sink);
        // Other speeds without a higher or lower voice.
        if let Ok(tempo) = gst::ElementFactory::make("scaletempo").build() {
            playbin.set_property("audio-filter", &tempo);
        }
        // First PAUSED: it prerolls and buffers; PLAYING follows once that is
        // done (as gst-launch does). Going to PLAYING at once leaves live HLS
        // waiting on the clock for the stream's own time (hours).
        playbin.set_state(gst::State::Paused).map_err(|e| format!("{e:?}"))?;
        *slot().lock().unwrap() = Some(Inner { playbin, frame, state: State { playing: true, buffering: false, rate: 1.0, ..State::default() } });
        Ok(())
    }

    pub fn toggle() {
        if let Some(p) = slot().lock().unwrap().as_mut() {
            let next = if p.state.playing { gst::State::Paused } else { gst::State::Playing };
            let _ = p.playbin.set_state(next);
            p.state.playing = !p.state.playing;
        }
    }

    pub fn stop() {
        if let Some(p) = slot().lock().unwrap().take() {
            let _ = p.playbin.set_state(gst::State::Null);
        }
    }

    pub fn seek_by(secs: f64) {
        if let Some(p) = slot().lock().unwrap().as_ref()
            && let Some(pos) = p.playbin.query_position::<gst::ClockTime>()
        {
            let target = (pos.seconds() as f64 + secs).max(0.0);
            let _ = p.playbin.seek(p.state.rate, gst::SeekFlags::FLUSH | gst::SeekFlags::KEY_UNIT, gst::SeekType::Set, gst::ClockTime::from_seconds(target as u64), gst::SeekType::None, gst::ClockTime::NONE);
        }
    }

    /// Jumps to a point (seconds), keeping the speed.
    pub fn seek_to(secs: f64) {
        if let Some(p) = slot().lock().unwrap().as_ref() {
            let target = gst::ClockTime::from_mseconds((secs.max(0.0) * 1000.0) as u64);
            let _ = p.playbin.seek(p.state.rate, gst::SeekFlags::FLUSH | gst::SeekFlags::ACCURATE, gst::SeekType::Set, target, gst::SeekType::None, gst::ClockTime::NONE);
        }
    }

    /// Playback speed, e.g. 0.75, 1.0, 1.5, 2.0.
    pub fn set_rate(rate: f64) {
        if let Some(p) = slot().lock().unwrap().as_mut() {
            let pos = p.playbin.query_position::<gst::ClockTime>().unwrap_or(gst::ClockTime::ZERO);
            if p.playbin
                .seek(rate, gst::SeekFlags::FLUSH | gst::SeekFlags::ACCURATE, gst::SeekType::Set, pos, gst::SeekType::None, gst::ClockTime::NONE)
                .is_ok()
            {
                p.state.rate = rate;
            }
        }
    }

    pub fn set_volume(v: f64) {
        if let Some(p) = slot().lock().unwrap().as_ref() {
            p.playbin.set_property("volume", v.clamp(0.0, 1.5));
        }
    }

    /// Reads the bus and the position: call it on a timer.
    pub fn state() -> Option<State> {
        let mut guard = slot().lock().unwrap();
        let p = guard.as_mut()?;
        if let Some(bus) = p.playbin.bus() {
            while let Some(msg) = bus.pop() {
                use gst::MessageView;
                if !matches!(msg.view(), MessageView::Tag(_) | MessageView::Qos(_) | MessageView::Element(_)) {
                    trace(format!("{:?} from {:?}", msg.type_(), msg.src().map(|s| s.name())));
                }
                match msg.view() {
                    MessageView::Eos(_) => {
                        p.state.ended = true;
                        p.state.playing = false;
                    }
                    MessageView::Error(e) => {
                        p.state.error = Some(e.error().to_string());
                        p.state.playing = false;
                    }
                    MessageView::Buffering(b) => {
                        let pct = b.percent();
                        trace(format!("buffering {pct}%"));
                        p.state.buffering = pct < 100;
                        if p.state.playing {
                            let _ = p.playbin.set_state(if pct < 100 { gst::State::Paused } else { gst::State::Playing });
                        }
                    }
                    // As gst-launch does: new latency, a lost clock.
                    MessageView::Latency(_) => {
                        if let Some(bin) = p.playbin.downcast_ref::<gst::Bin>() {
                            let _ = bin.recalculate_latency();
                        }
                    }
                    MessageView::ClockLost(_) if p.state.playing => {
                        let _ = p.playbin.set_state(gst::State::Paused);
                        let _ = p.playbin.set_state(gst::State::Playing);
                    }
                    MessageView::AsyncDone(_) if p.state.playing && !p.state.buffering => {
                        let _ = p.playbin.set_state(gst::State::Playing);
                    }
                    MessageView::StateChanged(s) if s.src().is_some_and(|src| src == &p.playbin) => {
                        if s.current() == gst::State::Playing {
                            p.state.buffering = false;
                        }
                    }
                    _ => {}
                }
            }
        }
        p.state.position = p.playbin.query_position::<gst::ClockTime>().map(|t| t.mseconds() as f64 / 1000.0).unwrap_or(0.0);
        p.state.duration = p.playbin.query_duration::<gst::ClockTime>().map(|t| t.mseconds() as f64 / 1000.0).filter(|d| *d > 0.0);
        p.state.video = p.frame.lock().unwrap().is_some();
        Some(p.state.clone())
    }

    /// The newest picture if it is newer than `seen`.
    pub fn frame(seen: u64) -> Option<(u32, u32, Vec<u8>, u64)> {
        let guard = slot().lock().unwrap();
        let p = guard.as_ref()?;
        let f = p.frame.lock().unwrap();
        let f = f.as_ref()?;
        (f.seq != seen).then(|| (f.width, f.height, f.rgba.clone(), f.seq))
    }
}

#[cfg(not(feature = "media"))]
mod imp {
    use super::State;
    pub fn play(_: &str) -> Result<(), String> {
        Err(crate::tr("Playback is not available in this build.", "Abspielen gibt es in dieser Version nicht.").into())
    }
    pub fn toggle() {}
    pub fn stop() {}
    pub fn seek_by(_: f64) {}
    pub fn set_volume(_: f64) {}
    pub fn seek_to(_: f64) {}
    pub fn set_rate(_: f64) {}
    pub fn state() -> Option<State> {
        None
    }
    pub fn frame(_: u64) -> Option<(u32, u32, Vec<u8>, u64)> {
        None
    }
}

pub use imp::{frame, play, seek_by, seek_to, set_rate, set_volume, state, stop, toggle};
