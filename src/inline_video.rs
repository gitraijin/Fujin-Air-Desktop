//! Videos in a thread (and in the reading view) play by themselves: muted,
//! small and in a loop, like on the phone. A click opens the big player with
//! sound. At most three run at a time; they stop when they leave the screen.
//!
//! Each one is its own GStreamer playbin3 with `mute`, pictures scaled to at
//! most 480 px wide through an appsink (as in `player.rs`).

/// Videos playing at once, at most.
pub const MAX: usize = 3;

#[cfg(feature = "media")]
mod imp {
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex, OnceLock};

    use gstreamer as gst;
    use gstreamer::prelude::*;
    use gstreamer_app as gst_app;

    struct Frame {
        width: u32,
        height: u32,
        rgba: Vec<u8>,
        seq: u64,
    }

    struct Clip {
        playbin: gst::Element,
        frame: Arc<Mutex<Option<Frame>>>,
        failed: bool,
    }

    static CLIPS: OnceLock<Mutex<HashMap<String, Clip>>> = OnceLock::new();

    fn clips() -> &'static Mutex<HashMap<String, Clip>> {
        CLIPS.get_or_init(|| Mutex::new(HashMap::new()))
    }

    fn start(url: &str) -> Result<Clip, String> {
        gst::init().map_err(|e| e.to_string())?;
        let playbin = gst::ElementFactory::make("playbin3").property("uri", crate::player::demo_url(url)).property("mute", true).build().map_err(|e| format!("playbin: {e}"))?;
        let sink = gst::parse::bin_from_description(
            "videoconvert ! videoscale ! capsfilter caps=video/x-raw,format=RGBA,pixel-aspect-ratio=1/1,width=[16,480] ! appsink name=frames max-buffers=1 drop=true sync=true",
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
                    let caps = sample.caps().ok_or(gst::FlowError::Error)?;
                    let st = caps.structure(0).ok_or(gst::FlowError::Error)?;
                    let width = st.get::<i32>("width").map_err(|_| gst::FlowError::Error)? as u32;
                    let height = st.get::<i32>("height").map_err(|_| gst::FlowError::Error)? as u32;
                    let buffer = sample.buffer().ok_or(gst::FlowError::Error)?;
                    let map = buffer.map_readable().map_err(|_| gst::FlowError::Error)?;
                    let stride = map.len() / height.max(1) as usize;
                    let row = width as usize * 4;
                    let rgba = if stride == row {
                        map.as_slice().to_vec()
                    } else {
                        map.as_slice().chunks(stride).flat_map(|r| r[..row.min(r.len())].to_vec()).collect()
                    };
                    seq += 1;
                    *out.lock().unwrap() = Some(Frame { width, height, rgba, seq });
                    Ok(gst::FlowSuccess::Ok)
                })
                .build(),
        );
        playbin.set_property("video-sink", &sink);
        // No sound at all: a fake audio sink, so no speaker is even opened.
        if let Ok(fake) = gst::ElementFactory::make("fakesink").property("sync", true).build() {
            playbin.set_property("audio-sink", &fake);
        }
        playbin.set_state(gst::State::Playing).map_err(|e| format!("{e:?}"))?;
        crate::console::debug("video", format!("inline start {url}"));
        Ok(Clip { playbin, frame, failed: false })
    }

    fn stop(url: &str, clip: Clip) {
        let _ = clip.playbin.set_state(gst::State::Null);
        crate::console::debug("video", format!("inline stop {url}"));
    }

    /// Exactly these videos should run (the first MAX of them).
    pub fn sync(wanted: &[String]) {
        let wanted: Vec<&String> = wanted.iter().take(super::MAX).collect();
        let mut map = clips().lock().unwrap();
        let gone: Vec<String> = map.keys().filter(|k| !wanted.contains(k)).cloned().collect();
        for url in gone {
            if let Some(c) = map.remove(&url) {
                stop(&url, c);
            }
        }
        for url in wanted {
            if map.contains_key(url) {
                continue;
            }
            match start(url) {
                Ok(c) => {
                    map.insert(url.clone(), c);
                }
                Err(e) => crate::console::warn("video", format!("{url}: {e}")),
            }
        }
        // At the end: from the start again. A broken video stays a card.
        for (url, clip) in map.iter_mut() {
            let Some(bus) = clip.playbin.bus() else { continue };
            while let Some(msg) = bus.pop_filtered(&[gst::MessageType::Eos, gst::MessageType::Error]) {
                match msg.view() {
                    gst::MessageView::Eos(_) => {
                        let _ = clip.playbin.seek_simple(gst::SeekFlags::FLUSH | gst::SeekFlags::KEY_UNIT, gst::ClockTime::ZERO);
                    }
                    gst::MessageView::Error(e) => {
                        if !clip.failed {
                            crate::console::warn("video", format!("{url}: {}", e.error()));
                        }
                        clip.failed = true;
                    }
                    _ => {}
                }
            }
        }
    }

    /// How many are running.
    pub fn count() -> usize {
        clips().lock().unwrap().len()
    }

    /// The newest picture of a video if it is newer than `seen`.
    pub fn frame(url: &str, seen: u64) -> Option<(u32, u32, Vec<u8>, u64)> {
        let map = clips().lock().unwrap();
        let clip = map.get(url).filter(|c| !c.failed)?;
        let f = clip.frame.lock().unwrap();
        let f = f.as_ref()?;
        (f.seq != seen).then(|| (f.width, f.height, f.rgba.clone(), f.seq))
    }
}

#[cfg(not(feature = "media"))]
mod imp {
    pub fn sync(_: &[String]) {}
    pub fn count() -> usize {
        0
    }
    pub fn frame(_: &str, _: u64) -> Option<(u32, u32, Vec<u8>, u64)> {
        None
    }
}

pub use imp::{count, frame, sync};
