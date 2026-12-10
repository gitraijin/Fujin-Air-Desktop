//! Plays a URL through the same pipeline as the app's player and counts frames:
//!     cargo run --example play_probe -- <url> [seconds]
use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app as gst_app;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let secs: u64 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(15);
    gst::init().unwrap();
    let playbin = gst::ElementFactory::make("playbin3").property("uri", &args[1]).build().unwrap();
    let sink = gst::parse::bin_from_description(
        &std::env::var("PIPE").unwrap_or("videoconvert ! videoscale ! capsfilter caps=video/x-raw,format=RGBA,pixel-aspect-ratio=1/1,width=[16,960] ! appsink name=frames max-buffers=1 drop=true sync=true".into()),
        true,
    )
    .unwrap();
    let appsink = sink.by_name("frames").unwrap().downcast::<gst_app::AppSink>().unwrap();
    let n = Arc::new(AtomicU64::new(0));
    let n2 = n.clone();
    appsink.set_callbacks(
        gst_app::AppSinkCallbacks::builder()
            .new_sample(move |s| {
                let sample = s.pull_sample().map_err(|_| gst::FlowError::Eos)?;
                let k = n2.fetch_add(1, Ordering::Relaxed);
                // SAVE=<file.ppm>: frame 30 as a picture, with its average brightness.
                if k == 30
                    && let Ok(path) = std::env::var("SAVE")
                    && let (Some(caps), Some(buf)) = (sample.caps(), sample.buffer())
                {
                    let st = caps.structure(0).unwrap();
                    let (w, h) = (st.get::<i32>("width").unwrap() as usize, st.get::<i32>("height").unwrap() as usize);
                    let map = buf.map_readable().unwrap();
                    let stride = map.len() / h;
                    let mut ppm = format!("P6\n{w} {h}\n255\n").into_bytes();
                    let mut sum = 0u64;
                    for y in 0..h {
                        for x in 0..w {
                            let p = &map[y * stride + x * 4..y * stride + x * 4 + 4];
                            ppm.extend_from_slice(&p[..3]);
                            sum += p[0] as u64 + p[1] as u64 + p[2] as u64;
                            if x == w / 2 && y == h / 2 { println!("center RGBA {:?}", p); }
                        }
                    }
                    std::fs::write(&path, ppm).unwrap();
                    println!("saved {w}x{h} stride {stride} len {} avg {:.1} caps {caps}", map.len(), sum as f64 / (w * h * 3) as f64);
                }
                Ok(gst::FlowSuccess::Ok)
            })
            .build(),
    );
    playbin.set_property("video-sink", &sink);
    playbin.set_state(gst::State::Paused).unwrap();
    let bus = playbin.bus().unwrap();
    let start = std::time::Instant::now();
    while start.elapsed().as_secs() < secs {
        if let Some(msg) = bus.timed_pop(gst::ClockTime::from_mseconds(100)) {
            use gst::MessageView;
            match msg.view() {
                MessageView::Buffering(_) if std::env::var("NOBUF").is_ok() => {}
                MessageView::Buffering(b) => {
                    let _ = playbin.set_state(if b.percent() < 100 { gst::State::Paused } else { gst::State::Playing });
                }
                MessageView::AsyncDone(_) => {
                    let _ = playbin.set_state(gst::State::Playing);
                }
                MessageView::Error(e) => println!("error {}", e.error()),
                _ => {}
            }
        }
    }
    println!("frames: {}", n.load(Ordering::Relaxed));
    let _ = playbin.set_state(gst::State::Null);
}
