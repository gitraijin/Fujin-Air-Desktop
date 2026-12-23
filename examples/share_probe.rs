//! Screen sharing, tried out: takes the screen, sends it as video over a real
//! WebRTC connection (both ends in this program) and counts what arrives.
//!
//!     cargo rustc --example share_probe --features share-probe -- \
//!         -C link-args="-lgio-2.0 -lgobject-2.0 -lglib-2.0"
//!     ./target/debug/examples/share_probe [seconds]
//!
//! libwebrtc's screen capture calls GLib on Linux (the choice of the screen
//! under Wayland), which nothing else here links.
use std::sync::{Arc, Mutex, atomic::{AtomicU32, Ordering}};
use std::time::{Duration, Instant};

use futures::StreamExt;
use livekit::webrtc::desktop_capturer::*;
use livekit::webrtc::native::yuv_helper;
use livekit::webrtc::peer_connection_factory::{PeerConnectionFactory, RtcConfiguration};
use livekit::webrtc::peer_connection_factory::native::PeerConnectionFactoryExt;
use livekit::webrtc::prelude::*;
use livekit::webrtc::video_source::{VideoResolution, native::NativeVideoSource};
use livekit::webrtc::video_stream::native::NativeVideoStream;

#[tokio::main]
async fn main() {
    let secs: u64 = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(8);
    let mut options = DesktopCapturerOptions::new(DesktopCaptureSourceType::Screen);
    options.set_include_cursor(true);
    let mut capturer = DesktopCapturer::new(options).expect("no screen capturer");
    let sources = capturer.get_source_list();
    println!("screens: {}", sources.len());
    let windows = DesktopCapturer::new(DesktopCapturerOptions::new(DesktopCaptureSourceType::Window)).map(|c| c.get_source_list()).unwrap_or_default();
    println!("windows: {:?}", windows.iter().map(|w| w.title()).collect::<Vec<_>>());

    let factory = PeerConnectionFactory::default();
    let config = RtcConfiguration::default();
    let a = factory.create_peer_connection(config.clone()).unwrap();
    let b = factory.create_peer_connection(config).unwrap();
    let (a2, b2) = (a.clone(), b.clone());
    let rt = tokio::runtime::Handle::current();
    let r1 = rt.clone();
    a.on_ice_candidate(Some(Box::new(move |c| { let b = b2.clone(); r1.spawn(async move { let _ = b.add_ice_candidate(c).await; }); })));
    let r2 = rt.clone();
    b.on_ice_candidate(Some(Box::new(move |c| { let a = a2.clone(); r2.spawn(async move { let _ = a.add_ice_candidate(c).await; }); })));

    let got = Arc::new(AtomicU32::new(0));
    let size = Arc::new(Mutex::new((0, 0)));
    let (g, z) = (got.clone(), size.clone());
    b.on_track(Some(Box::new(move |e| {
        if let MediaStreamTrack::Video(track) = e.track {
            let (g, z) = (g.clone(), z.clone());
            rt.spawn(async move {
                let mut stream = NativeVideoStream::new(track);
                while let Some(f) = stream.next().await {
                    g.fetch_add(1, Ordering::Relaxed);
                    *z.lock().unwrap() = (f.buffer.width(), f.buffer.height());
                }
            });
        }
    })));

    let source = NativeVideoSource::new(VideoResolution { width: 1440, height: 900 }, true);
    let track = factory.create_video_track("screen", source.clone());
    a.add_track(MediaStreamTrack::Video(track), &["share"]).unwrap();
    let offer = a.create_offer(OfferOptions::default()).await.unwrap();
    a.set_local_description(offer.clone()).await.unwrap();
    b.set_remote_description(offer).await.unwrap();
    let answer = b.create_answer(AnswerOptions::default()).await.unwrap();
    b.set_local_description(answer.clone()).await.unwrap();
    a.set_remote_description(answer).await.unwrap();

    let sent = Arc::new(AtomicU32::new(0));
    let (s2, start) = (sent.clone(), Instant::now());
    capturer.start_capture(sources.into_iter().next(), move |frame| {
        let Ok(f) = frame else { return };
        let (w, h) = (f.width(), f.height());
        let mut buf = I420Buffer::new(w as u32, h as u32);
        let (sy, su, sv) = buf.strides();
        let (y, u, v) = buf.data_mut();
        yuv_helper::argb_to_i420(f.data(), f.stride(), y, sy, u, su, v, sv, w, h);
        source.capture_frame(&VideoFrame { rotation: VideoRotation::VideoRotation0, timestamp_us: start.elapsed().as_micros() as i64, frame_metadata: None, buffer: buf });
        s2.fetch_add(1, Ordering::Relaxed);
    });
    let mut tick = tokio::time::interval(Duration::from_millis(66));
    while start.elapsed() < Duration::from_secs(secs) {
        tick.tick().await;
        capturer.capture_frame();
    }
    println!("taken {} pictures, {} arrived at {:?}, state {:?}", sent.load(Ordering::Relaxed), got.load(Ordering::Relaxed), size.lock().unwrap(), b.connection_state());
}
