//! Microphone and speakers (cpal), the processing chain and the mixer.
//!
//! Threads: cpal's capture callback fills `Shared::mic` (48 kHz mono); the
//! processing thread takes 10 ms frames from it, runs the chain and hands
//! them to the call (and to the speakers for the mic test). cpal's output
//! callback mixes all sources; what it plays also goes back to the echo
//! canceller as its reference.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use livekit::webrtc::native::apm::AudioProcessingModule;

use crate::store::{NoiseMode, VoiceSettings};

pub const RATE: u32 = 48_000;
/// 10 ms at 48 kHz.
pub const FRAME: usize = 480;
/// Never queue more than this per source (0.5 s): late audio is dropped, not delayed.
const MAX_QUEUE: usize = 24_000;

pub fn devices() -> (Vec<String>, Vec<String>) {
    let host = cpal::default_host();
    let inputs = host.input_devices().map(|it| it.map(|d| d.to_string()).collect()).unwrap_or_default();
    let outputs = host.output_devices().map(|it| it.map(|d| d.to_string()).collect()).unwrap_or_default();
    (inputs, outputs)
}

/// State shared between the audio callbacks, the processing thread and the engine.
pub struct Shared {
    /// Captured samples, 48 kHz mono, waiting for processing.
    pub mic: Mutex<VecDeque<f32>>,
    /// What the speakers played (48 kHz mono i16), for the echo canceller.
    pub render: Mutex<VecDeque<i16>>,
    /// Sources to play: id → (samples 48 kHz mono, volume).
    pub mix: Mutex<HashMap<String, (VecDeque<f32>, f32)>>,
    pub settings: RwLock<VoiceSettings>,
    pub settings_changed: AtomicBool,
    pub muted: AtomicBool,
    pub deafened: AtomicBool,
    pub ptt_down: AtomicBool,
    pub loopback: AtomicBool,
    /// Processed microphone frames go here while in a call.
    pub sink: Mutex<Option<tokio::sync::mpsc::Sender<Vec<i16>>>>,
    /// Per participant: loudness of the last frames (f32 bits), for "speaking".
    pub loudness: Mutex<HashMap<String, f32>>,
    pub running: AtomicBool,
}

impl Shared {
    pub fn new(settings: VoiceSettings) -> Arc<Self> {
        Arc::new(Self {
            mic: Mutex::new(VecDeque::new()),
            render: Mutex::new(VecDeque::new()),
            mix: Mutex::new(HashMap::new()),
            settings: RwLock::new(settings),
            settings_changed: AtomicBool::new(true),
            muted: AtomicBool::new(false),
            deafened: AtomicBool::new(false),
            ptt_down: AtomicBool::new(false),
            loopback: AtomicBool::new(false),
            sink: Mutex::new(None),
            loudness: Mutex::new(HashMap::new()),
            running: AtomicBool::new(true),
        })
    }

    /// Adds samples of one source to the speaker mix.
    pub fn play(&self, id: &str, samples: &[i16], channels: usize) {
        // Test hook: FUJIN_DEBUG_CALL=1 reports incoming audio now and then.
        if id != "__self" && std::env::var("FUJIN_DEBUG_CALL").is_ok() {
            static FRAMES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let n = FRAMES.fetch_add(1, Ordering::Relaxed);
            if n % 500 == 0 {
                eprintln!("CALL audio from {}…: {} frames, {} samples/frame, {channels} ch", &id[..id.len().min(8)], n + 1, samples.len());
            }
        }
        if self.deafened.load(Ordering::Relaxed) {
            return;
        }
        let mut sum = 0.0f32;
        let mut mix = self.mix.lock().unwrap();
        let entry = mix.entry(id.to_string()).or_insert_with(|| (VecDeque::new(), 1.0));
        for frame in samples.chunks(channels.max(1)) {
            let v = frame.iter().map(|s| *s as f32 / 32768.0).sum::<f32>() / frame.len() as f32;
            sum += v * v;
            entry.0.push_back(v);
        }
        while entry.0.len() > MAX_QUEUE {
            entry.0.pop_front();
        }
        drop(mix);
        let rms = (sum / (samples.len() / channels.max(1)).max(1) as f32).sqrt();
        let mut loud = self.loudness.lock().unwrap();
        let old = loud.get(id).copied().unwrap_or(0.0);
        loud.insert(id.to_string(), old * 0.7 + rms * 0.3);
    }

    pub fn forget(&self, id: &str) {
        self.mix.lock().unwrap().remove(id);
        self.loudness.lock().unwrap().remove(id);
    }

    pub fn set_volume(&self, id: &str, volume: f32) {
        self.mix.lock().unwrap().entry(id.to_string()).or_insert_with(|| (VecDeque::new(), 1.0)).1 = volume;
    }
}

/// Opens the devices and runs until `shared.running` turns false. The cpal
/// streams are not `Send`: this whole function runs on its own thread.
pub fn run(shared: Arc<Shared>) {
    let host = cpal::default_host();
    let settings = shared.settings.read().unwrap().clone();
    let pick = |want: &Option<String>, list: Result<Vec<cpal::Device>, cpal::Error>, default: Option<cpal::Device>| -> Option<cpal::Device> {
        if let (Some(name), Ok(list)) = (want, list) {
            if let Some(d) = list.into_iter().find(|d| &d.to_string() == name) {
                return Some(d);
            }
        }
        default
    };
    let input = pick(&settings.input, host.input_devices().map(|d| d.collect()), host.default_input_device());
    let output = pick(&settings.output, host.output_devices().map(|d| d.collect()), host.default_output_device());

    let in_stream = input.and_then(|d| match open_input(&d, shared.clone()) {
        Ok(s) => Some(s),
        Err(e) => {
            super::emit(super::CallEvent::Error(format!("{}: {e}", crate::tr("Microphone", "Mikrofon"))));
            None
        }
    });
    let out_stream = output.and_then(|d| match open_output(&d, shared.clone()) {
        Ok(s) => Some(s),
        Err(e) => {
            super::emit(super::CallEvent::Error(format!("{}: {e}", crate::tr("Speakers", "Lautsprecher"))));
            None
        }
    });
    if in_stream.is_none() {
        super::emit(super::CallEvent::Error(crate::tr("No microphone found.", "Kein Mikrofon gefunden.").into()));
    }

    // Processing in this thread too: the APM lives here (it is not Send).
    let mut chain = Chain::new(&settings);
    let mut frame = [0f32; FRAME];
    let mut meter_tick = 0u32;
    while shared.running.load(Ordering::Relaxed) {
        if shared.settings_changed.swap(false, Ordering::Relaxed) {
            chain.configure(&shared.settings.read().unwrap());
        }
        // The echo canceller first hears what was played.
        let reverse: Vec<i16> = {
            let mut r = shared.render.lock().unwrap();
            let n = (r.len() / FRAME) * FRAME;
            r.drain(..n).collect()
        };
        if !reverse.is_empty() {
            chain.reverse(reverse);
        }
        let ready = {
            let mut mic = shared.mic.lock().unwrap();
            if mic.len() >= FRAME {
                for (i, s) in mic.drain(..FRAME).enumerate() {
                    frame[i] = s;
                }
                // Too far behind (the machine was busy): drop the backlog.
                if mic.len() > FRAME * 20 {
                    let excess = mic.len() - FRAME * 4;
                    mic.drain(..excess);
                }
                true
            } else {
                false
            }
        };
        if !ready {
            std::thread::sleep(Duration::from_millis(3));
            continue;
        }
        let open_mic = !shared.muted.load(Ordering::Relaxed) && {
            let s = shared.settings.read().unwrap();
            !s.push_to_talk || shared.ptt_down.load(Ordering::Relaxed)
        };
        let out = chain.process(&mut frame, open_mic);
        meter_tick += 1;
        if meter_tick % 8 == 0 {
            super::emit(super::CallEvent::Level { level: chain.meter, gate_open: chain.gate_open && open_mic, voice: chain.voice });
        }
        if shared.loopback.load(Ordering::Relaxed) {
            shared.play("__self", &out, 1);
        }
        if let Some(tx) = shared.sink.lock().unwrap().as_ref() {
            if meter_tick % 500 == 1 {
                super::engine::trace(format!("mic frames {meter_tick}, sink ok, capacity {}", tx.capacity()));
            }
            let _ = tx.try_send(out);
        }
    }
    drop(in_stream);
    drop(out_stream);
}

fn open_input(device: &cpal::Device, shared: Arc<Shared>) -> Result<cpal::Stream, String> {
    let config = device.default_input_config().map_err(|e| e.to_string())?;
    let channels = config.channels() as usize;
    let rate = config.sample_rate();
    let format = config.sample_format();
    let stream_config: cpal::StreamConfig = config.into();
    let mut resampler = Resampler::new(rate, RATE);
    let err = |e: cpal::Error| crate::console::error("audio", format!("microphone: {e}"));
    let push = move |mono: &[f32], resampler: &mut Resampler, shared: &Shared| {
        let out = resampler.run(mono);
        let mut mic = shared.mic.lock().unwrap();
        mic.extend(out);
    };
    let stream = match format {
        cpal::SampleFormat::F32 => {
            let shared = shared.clone();
            device
                .build_input_stream::<f32, _, _>(
                    stream_config,
                    move |data: &[f32], _| {
                        let mono: Vec<f32> = data.chunks(channels).map(|f| f.iter().sum::<f32>() / f.len() as f32).collect();
                        push(&mono, &mut resampler, &shared);
                    },
                    err,
                    None,
                )
                .map_err(|e| e.to_string())?
        }
        cpal::SampleFormat::I16 => {
            let shared = shared.clone();
            device
                .build_input_stream::<i16, _, _>(
                    stream_config,
                    move |data: &[i16], _| {
                        let mono: Vec<f32> = data.chunks(channels).map(|f| f.iter().map(|s| *s as f32 / 32768.0).sum::<f32>() / f.len() as f32).collect();
                        push(&mono, &mut resampler, &shared);
                    },
                    err,
                    None,
                )
                .map_err(|e| e.to_string())?
        }
        other => return Err(format!("sample format {other:?} not supported")),
    };
    stream.play().map_err(|e| e.to_string())?;
    Ok(stream)
}

fn open_output(device: &cpal::Device, shared: Arc<Shared>) -> Result<cpal::Stream, String> {
    let config = device.default_output_config().map_err(|e| e.to_string())?;
    let channels = config.channels() as usize;
    let rate = config.sample_rate();
    let format = config.sample_format();
    let stream_config: cpal::StreamConfig = config.into();
    let err = |e: cpal::Error| crate::console::error("audio", format!("speakers: {e}"));
    // Mixing happens at 48 kHz; a resampler takes it to the device rate.
    let mut resampler = Resampler::new(RATE, rate);
    let mut pending: VecDeque<f32> = VecDeque::new();
    let mut fill = move |out_frames: usize, shared: &Shared| -> Vec<f32> {
        while pending.len() < out_frames {
            // 10 ms at 48 kHz at a time.
            let mixed = mix_frame(shared);
            {
                let mut r = shared.render.lock().unwrap();
                r.extend(mixed.iter().map(|v| (v.clamp(-1.0, 1.0) * 32767.0) as i16));
                while r.len() > FRAME * 50 {
                    r.pop_front();
                }
            }
            pending.extend(resampler.run(&mixed));
        }
        pending.drain(..out_frames).collect()
    };
    let stream = match format {
        cpal::SampleFormat::F32 => {
            let shared = shared.clone();
            device
                .build_output_stream::<f32, _, _>(
                    stream_config,
                    move |data: &mut [f32], _| {
                        let frames = data.len() / channels;
                        let mono = fill(frames, &shared);
                        for (f, v) in data.chunks_mut(channels).zip(mono) {
                            f.fill(v);
                        }
                    },
                    err,
                    None,
                )
                .map_err(|e| e.to_string())?
        }
        cpal::SampleFormat::I16 => {
            let shared = shared.clone();
            device
                .build_output_stream::<i16, _, _>(
                    stream_config,
                    move |data: &mut [i16], _| {
                        let frames = data.len() / channels;
                        let mono = fill(frames, &shared);
                        for (f, v) in data.chunks_mut(channels).zip(mono) {
                            f.fill((v.clamp(-1.0, 1.0) * 32767.0) as i16);
                        }
                    },
                    err,
                    None,
                )
                .map_err(|e| e.to_string())?
        }
        other => return Err(format!("sample format {other:?} not supported")),
    };
    stream.play().map_err(|e| e.to_string())?;
    Ok(stream)
}

/// One 10 ms frame of everything that plays, at the master volume.
fn mix_frame(shared: &Shared) -> Vec<f32> {
    let master = shared.settings.read().unwrap().output_volume;
    let mut out = vec![0f32; FRAME];
    let mut mix = shared.mix.lock().unwrap();
    for (queue, volume) in mix.values_mut() {
        // Keep a little in reserve against jitter: start a source only at 40 ms.
        if queue.len() < FRAME {
            continue;
        }
        for o in out.iter_mut() {
            *o += queue.pop_front().unwrap_or(0.0) * *volume;
        }
    }
    for o in out.iter_mut() {
        // Soft clip instead of hard distortion when several talk at once.
        *o = (*o * master).tanh();
    }
    out
}

/// Linear resampler, enough for speech.
struct Resampler {
    step: f64,
    pos: f64,
    last: f32,
}

impl Resampler {
    fn new(from: u32, to: u32) -> Self {
        Self { step: from as f64 / to as f64, pos: 0.0, last: 0.0 }
    }

    fn run(&mut self, input: &[f32]) -> Vec<f32> {
        if (self.step - 1.0).abs() < 1e-9 || input.is_empty() {
            return input.to_vec();
        }
        let len = input.len() as isize;
        let sample = |k: isize| if k < 0 { self.last } else { input[k as usize] };
        let mut out = Vec::with_capacity((input.len() as f64 / self.step) as usize + 2);
        // pos is relative to this block; -1 is the last sample of the previous one.
        while (self.pos.floor() as isize) + 1 < len {
            let i = self.pos.floor() as isize;
            let frac = (self.pos - i as f64) as f32;
            let (a, b) = (sample(i), sample(i + 1));
            out.push(a + (b - a) * frac);
            self.pos += self.step;
        }
        self.pos -= input.len() as f64;
        self.last = input[input.len() - 1];
        out
    }
}

/* ------------------------------------------------------------------ */
/* The processing chain                                                */
/* ------------------------------------------------------------------ */

pub struct Chain {
    apm: Option<AudioProcessingModule>,
    rnn: Box<nnnoiseless::DenoiseState<'static>>,
    mode: NoiseMode,
    strength: f32,
    gain: f32,
    gate: bool,
    gate_db: f32,
    /// Smoothed gate gain (no clicks) and how long it stays open after speech.
    gate_gain: f32,
    hold: u32,
    pub gate_open: bool,
    pub meter: f32,
    pub voice: f32,
    rnn_in: [f32; FRAME],
    rnn_out: [f32; FRAME],
}

impl Chain {
    pub fn new(s: &VoiceSettings) -> Self {
        let mut c = Self {
            apm: None,
            rnn: nnnoiseless::DenoiseState::new(),
            mode: s.noise,
            strength: s.noise_strength,
            gain: 1.0,
            gate: s.gate,
            gate_db: s.gate_db,
            gate_gain: 1.0,
            hold: 0,
            gate_open: true,
            meter: 0.0,
            voice: 0.0,
            rnn_in: [0.0; FRAME],
            rnn_out: [0.0; FRAME],
        };
        c.configure(s);
        c
    }

    pub fn configure(&mut self, s: &VoiceSettings) {
        self.mode = s.noise;
        self.strength = s.noise_strength.clamp(0.0, 1.0);
        self.gain = 10f32.powf(s.input_gain_db.clamp(-20.0, 20.0) / 20.0);
        self.gate = s.gate;
        self.gate_db = s.gate_db.clamp(-80.0, -10.0);
        let webrtc_ns = s.noise == NoiseMode::Webrtc;
        self.apm = (s.echo_cancel || s.auto_gain || webrtc_ns).then(|| AudioProcessingModule::new(s.echo_cancel, s.auto_gain, true, webrtc_ns));
    }

    /// The speakers' output (reference for the echo canceller).
    pub fn reverse(&mut self, mut data: Vec<i16>) {
        if let Some(apm) = self.apm.as_mut() {
            let _ = apm.process_reverse_stream(&mut data, RATE as i32, 1);
        }
    }

    /// Processes one 10 ms frame (values -1..1); returns it as i16, silent
    /// when the microphone is closed (mute, push to talk, gate).
    pub fn process(&mut self, frame: &mut [f32; FRAME], open: bool) -> Vec<i16> {
        // 1. Gain.
        for s in frame.iter_mut() {
            *s *= self.gain;
        }
        // 2. Echo cancellation, auto gain, high-pass, WebRTC noise suppression.
        let mut pcm: Vec<i16> = frame.iter().map(|s| (s.clamp(-1.0, 1.0) * 32767.0) as i16).collect();
        if let Some(apm) = self.apm.as_mut() {
            let _ = apm.set_stream_delay_ms(40);
            let _ = apm.process_stream(&mut pcm, RATE as i32, 1);
        }
        // 3. RNNoise, blended with the input by the chosen strength.
        let mut voice = 1.0;
        if self.mode == NoiseMode::Rnnoise && self.strength > 0.0 {
            for (i, s) in pcm.iter().enumerate() {
                self.rnn_in[i] = *s as f32;
            }
            voice = self.rnn.process_frame(&mut self.rnn_out, &self.rnn_in);
            let wet = self.strength;
            for (i, s) in pcm.iter_mut().enumerate() {
                let mixed = self.rnn_in[i] * (1.0 - wet) + self.rnn_out[i] * wet;
                *s = mixed.clamp(-32768.0, 32767.0) as i16;
            }
            // Above 80 %: what RNNoise calls "no voice" is pulled down further,
            // the less voice, the more.
            if wet > 0.8 && voice < 0.5 {
                let duck = 1.0 - (wet - 0.8) * 4.0 * (1.0 - voice / 0.5);
                for s in pcm.iter_mut() {
                    *s = (*s as f32 * duck.max(0.15)) as i16;
                }
            }
        }
        self.voice = self.voice * 0.6 + voice * 0.4;
        // 4. Level and noise gate (opens fast, closes after 250 ms of quiet).
        let rms = (pcm.iter().map(|s| (*s as f32 / 32768.0).powi(2)).sum::<f32>() / FRAME as f32).sqrt();
        let db = 20.0 * rms.max(1e-6).log10();
        self.meter = ((db + 60.0) / 60.0).clamp(0.0, 1.0);
        let loud = db > self.gate_db || (self.mode == NoiseMode::Rnnoise && voice > 0.85 && db > self.gate_db - 12.0);
        if !self.gate || loud {
            self.hold = 25;
        } else if self.hold > 0 {
            self.hold -= 1;
        }
        self.gate_open = self.hold > 0;
        let target = if self.gate_open && open { 1.0 } else { 0.0 };
        // Attack ~5 ms, release ~60 ms, per sample.
        let (up, down) = (0.02f32, 0.0008f32);
        for s in pcm.iter_mut() {
            self.gate_gain += if target > self.gate_gain { (target - self.gate_gain).min(up) } else { -(self.gate_gain - target).min(down) };
            *s = (*s as f32 * self.gate_gain) as i16;
        }
        pcm
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resampler_lengths() {
        let mut r = Resampler::new(44_100, 48_000);
        let total: usize = (0..100).map(|_| r.run(&vec![0.1; 441]).len()).sum();
        assert!((total as i64 - 48_000).abs() < 20, "{total}");
    }

    #[test]
    fn gate_closes_on_silence_and_opens_on_speech() {
        let s = VoiceSettings { noise: NoiseMode::Off, echo_cancel: false, auto_gain: false, ..VoiceSettings::default() };
        let mut c = Chain::new(&s);
        for _ in 0..60 {
            let mut f = [0.0005f32; FRAME];
            c.process(&mut f, true);
        }
        assert!(!c.gate_open);
        let mut f = [0f32; FRAME];
        for (i, v) in f.iter_mut().enumerate() {
            *v = (i as f32 * 0.05).sin() * 0.3;
        }
        c.process(&mut f, true);
        assert!(c.gate_open);
    }

    #[test]
    fn rnnoise_quiets_noise() {
        let s = VoiceSettings { noise: NoiseMode::Rnnoise, noise_strength: 1.0, gate: false, echo_cancel: false, auto_gain: false, ..VoiceSettings::default() };
        let mut c = Chain::new(&s);
        const AMP: f32 = 0.02;
        let mut seed = 1u32;
        let mut energy_in = 0.0;
        let mut energy_out = 0.0;
        for round in 0..200 {
            let mut f = [0f32; FRAME];
            for v in f.iter_mut() {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                *v = ((seed >> 16) as f32 / 32768.0 - 1.0) * AMP;
            }
            let e: f32 = f.iter().map(|v| v * v).sum();
            let out = c.process(&mut f, true);
            if round > 50 {
                energy_in += e;
                energy_out += out.iter().map(|v| (*v as f32 / 32768.0).powi(2)).sum::<f32>();
            }
        }
        assert!(energy_out < energy_in * 0.3, "in {energy_in} out {energy_out}");
    }
}
