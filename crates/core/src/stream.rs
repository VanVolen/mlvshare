//! One capture-and-encode thread feeds every connected viewer.
//!
//! Latency control: viewers acknowledge each frame once it is on their screen.
//! When too many frames are on the way, the host waits instead of queueing,
//! so the next frame is always the newest picture. The same measurements
//! drive the bitrate.
use crate::capture::{Capture, OpenError, Step};
use crate::encoder::Encoder;
use crate::now_us;
use crate::proto::{DisplayInfo, Quality, ToViewer};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use bytes::Bytes;
use parking_lot::{Condvar, Mutex};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use windows::Win32::Media::MediaFoundation::{MFStartup, MFSTARTUP_LITE, MF_VERSION};
use windows::Win32::Media::{timeBeginPeriod, timeEndPeriod};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
use windows::Win32::System::Power::{SetThreadExecutionState, ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED};
use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_HIGHEST};

pub enum Out {
    Frame { seq: u32, data: Bytes },
    Msg(ToViewer),
}

impl Quality {
    fn max_bps(self) -> f64 {
        match self {
            Quality::Smooth => 10e6,
            Quality::Balanced => 30e6,
            Quality::Sharp => 80e6,
        }
    }
    fn max_height(self) -> u32 {
        if self == Quality::Smooth { 1080 } else { 0 }
    }
}

struct Sent {
    seq: u32,
    at: u64,
    bytes: usize,
}

struct Flow {
    in_flight: VecDeque<Sent>,
    /// Lowest recent capture-to-screen time: what the network costs without queues.
    floor: f64,
    floor_at: u64,
    lat: f64,
    bps: f64,
    max_bps: f64,
    adjusted: u64,
    window_bytes: usize,
    /// Fell too far behind; gets nothing until it caught up and a key frame comes.
    skipping: bool,
    needs_key: bool,
}

pub struct Subscriber {
    tx: mpsc::UnboundedSender<Out>,
    flow: Mutex<Flow>,
}

const MIN_BPS: f64 = 800e3;

impl Subscriber {
    fn allowed(f: &Flow, frame_us: f64) -> usize {
        2 + (f.floor.min(1e6) / frame_us).ceil() as usize
    }

    pub fn ack(&self, seq: u32) {
        let now = now_us();
        let mut f = self.flow.lock();
        let mut hit = None;
        while f.in_flight.front().is_some_and(|s| seq.wrapping_sub(s.seq) < 1 << 31) {
            hit = f.in_flight.pop_front();
        }
        let Some(s) = hit.filter(|s| s.seq == seq) else { return };
        let lat = now.saturating_sub(s.at) as f64;
        if lat <= f.floor || now - f.floor_at > 10_000_000 {
            f.floor = lat;
            f.floor_at = now;
        }
        f.lat = if f.lat == 0.0 { lat } else { f.lat * 0.8 + lat * 0.2 };
        f.window_bytes += s.bytes;
        let dt = now - f.adjusted;
        if dt > 250_000 {
            let rate = f.window_bytes as f64 * 8e6 / dt as f64;
            let queue = f.lat - f.floor;
            if queue > 45_000.0 {
                // Aim below what actually got through.
                f.bps = (f.bps * 0.8).min(rate.max(f.bps * 0.5)).max(MIN_BPS);
            } else if queue < 20_000.0 && rate > f.bps * 0.5 {
                f.bps = (f.bps * 1.12).min(f.max_bps);
            }
            f.window_bytes = 0;
            f.adjusted = now;
        }
    }

    pub fn request_key(&self) {
        self.flow.lock().needs_key = true;
    }
    pub fn latency_ms(&self) -> f32 {
        (self.flow.lock().lat / 1000.0) as f32
    }
}

struct State {
    subs: Vec<Arc<Subscriber>>,
    display: u32,
    quality: Quality,
    fps: u32,
    changed: bool,
    running: bool,
}

pub struct Broadcast {
    state: Mutex<State>,
    wake: Condvar,
    stop: AtomicBool,
    frames: AtomicU64,
    /// What is captured right now, for placing mouse input.
    current: Mutex<Option<DisplayInfo>>,
    /// For viewers who join later.
    cursor: Mutex<Option<ToViewer>>,
}

impl Broadcast {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(State { subs: vec![], display: 0, quality: Quality::Balanced, fps: 60, changed: false, running: false }),
            wake: Condvar::new(),
            stop: AtomicBool::new(false),
            frames: AtomicU64::new(0),
            current: Mutex::new(None),
            cursor: Mutex::new(None),
        })
    }

    pub fn subscribe(self: &Arc<Self>, relayed: bool) -> (Arc<Subscriber>, mpsc::UnboundedReceiver<Out>) {
        let (tx, rx) = mpsc::unbounded_channel();
        let mut st = self.state.lock();
        let max_bps = st.quality.max_bps();
        let sub = Arc::new(Subscriber {
            tx,
            flow: Mutex::new(Flow {
                in_flight: VecDeque::new(),
                floor: if relayed { 80_000.0 } else { 20_000.0 },
                floor_at: 0,
                lat: 0.0,
                bps: if relayed { 4e6 } else { 20e6f64.min(max_bps) },
                max_bps,
                adjusted: now_us(),
                window_bytes: 0,
                skipping: false,
                needs_key: true,
            }),
        });
        if let Some(c) = self.cursor.lock().clone() {
            let _ = sub.tx.send(Out::Msg(c));
        }
        st.subs.push(sub.clone());
        if !st.running {
            st.running = true;
            let me = self.clone();
            std::thread::Builder::new().name("capture".into()).spawn(move || me.run()).expect("start capture thread");
        }
        self.wake.notify_all();
        (sub, rx)
    }

    pub fn unsubscribe(&self, sub: &Arc<Subscriber>) {
        self.state.lock().subs.retain(|s| !Arc::ptr_eq(s, sub));
        self.wake.notify_all();
    }

    pub fn acked(&self) {
        self.wake.notify_all();
    }

    pub fn set_display(&self, i: u32) {
        let mut st = self.state.lock();
        if st.display != i {
            st.display = i;
            st.changed = true;
        }
    }

    pub fn set_quality(&self, q: Quality, fps: u32) {
        let mut st = self.state.lock();
        let fps = fps.clamp(10, 144);
        for s in &st.subs {
            let mut f = s.flow.lock();
            f.max_bps = q.max_bps();
            f.bps = f.bps.min(f.max_bps);
        }
        if st.quality != q || st.fps != fps {
            st.quality = q;
            st.fps = fps;
            st.changed = true;
        }
    }

    pub fn display(&self) -> u32 {
        self.state.lock().display
    }
    pub fn current(&self) -> Option<DisplayInfo> {
        self.current.lock().clone()
    }
    pub fn shutdown(&self) {
        self.stop.store(true, Ordering::Relaxed);
        self.wake.notify_all();
    }

    fn tell(&self, msg: ToViewer) {
        for s in &self.state.lock().subs {
            let _ = s.tx.send(Out::Msg(msg.clone()));
        }
    }

    fn run(self: Arc<Self>) {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let _ = MFStartup(MF_VERSION, MFSTARTUP_LITE);
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
            timeBeginPeriod(1);
            SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED | ES_DISPLAY_REQUIRED);
        }
        let mut status = "";
        let mut failures = 0u32;
        loop {
            {
                let mut st = self.state.lock();
                if st.subs.is_empty() || self.stop.load(Ordering::Relaxed) {
                    st.running = false;
                    break;
                }
                st.changed = false;
            }
            let before = self.frames.load(Ordering::Relaxed);
            let err = match self.session(&mut status) {
                Ok(()) => continue,
                Err(e) => e,
            };
            if self.frames.load(Ordering::Relaxed) > before {
                failures = 0;
            }
            failures += 1;
            let s = match err.downcast_ref::<OpenError>() {
                Some(OpenError::Secure) => "secure",
                Some(OpenError::NoDisplay) => "nodisplay",
                None => {
                    tracing::info!("capture restarts: {err:#}");
                    if failures > 5 { "error" } else { status }
                }
            };
            if s != status && !s.is_empty() {
                status = s;
                self.tell(ToViewer::Status { s: s.into() });
            }
            std::thread::sleep(Duration::from_millis(if failures > 1 { 250 } else { 20 }));
        }
        *self.current.lock() = None;
        unsafe {
            SetThreadExecutionState(ES_CONTINUOUS);
            timeEndPeriod(1);
        }
    }

    /// Runs until something needs a fresh start: Ok for a settings change or
    /// the last viewer leaving, Err when Windows took the capture away.
    fn session(&self, status: &mut &'static str) -> anyhow::Result<()> {
        let (display, quality, fps) = {
            let st = self.state.lock();
            (st.display, st.quality, st.fps)
        };
        let mut cap = Capture::open(display, quality.max_height())?;
        let mut bps = self.target_bps().unwrap_or(10e6);
        let mut enc = Encoder::new(&cap.device, cap.luid, cap.w, cap.h, fps, bps as u32)?;
        tracing::info!("streaming {}x{} at up to {fps} fps with {}", cap.w, cap.h, enc.name);
        *self.current.lock() = Some(cap.info.clone());
        let frame = Duration::from_micros(1_000_000 / fps as u64);
        let frame_us = frame.as_micros() as f64;
        // New encoder: everyone needs a key frame.
        for s in &self.state.lock().subs {
            s.flow.lock().needs_key = true;
        }

        let mut seq = self.frames.load(Ordering::Relaxed) as u32;
        let mut have_image = false;
        let mut dirty = false;
        let mut last_change = Instant::now();
        let mut due = Instant::now();
        let (mut n, mut bytes, mut enc_us, mut stat_at) = (0u32, 0usize, 0u64, Instant::now());
        loop {
            // Wait until every viewer that keeps up has room for a new frame.
            let (key, any) = {
                let mut st = self.state.lock();
                loop {
                    if st.changed || st.subs.is_empty() || self.stop.load(Ordering::Relaxed) {
                        return Ok(());
                    }
                    let now = now_us();
                    let mut full = false;
                    for s in &st.subs {
                        let mut f = s.flow.lock();
                        let room = f.in_flight.len() < Subscriber::allowed(&f, frame_us);
                        if f.skipping {
                            if f.in_flight.is_empty() {
                                f.skipping = false;
                                f.needs_key = true;
                            }
                        } else if !room {
                            if f.in_flight.front().is_some_and(|s| now - s.at > 1_500_000) {
                                f.skipping = true;
                                f.bps = (f.bps * 0.5).max(MIN_BPS);
                            } else {
                                full = true;
                            }
                        }
                    }
                    if !full {
                        break;
                    }
                    self.wake.wait_for(&mut st, Duration::from_millis(50));
                }
                let mut key = false;
                let mut any = false;
                for s in &st.subs {
                    let f = s.flow.lock();
                    any |= !f.skipping;
                    key |= !f.skipping && f.needs_key;
                }
                (key, any)
            };

            let now = Instant::now();
            if due > now {
                std::thread::sleep(due - now);
            }
            // After movement stops, a few more passes sharpen the picture.
            let polishing = have_image && last_change.elapsed() < Duration::from_millis(350);
            let wait = if dirty || (key && have_image) { 0 } else if polishing { frame.as_millis() as u32 } else { 40 };
            if let Step::Image = cap.poll(wait)? {
                have_image = true;
                dirty = true;
                last_change = Instant::now();
            }
            self.pointer(&mut cap);

            if any && have_image && (dirty || key || polishing) {
                let start = now_us();
                let tex = cap.convert()?;
                if key {
                    enc.force_key();
                }
                if let Some(want) = self.target_bps() {
                    if (want / bps - 1.0).abs() > 0.08 {
                        bps = want;
                        enc.set_bitrate(bps as u32);
                    }
                }
                let out = enc.encode(&tex)?;
                enc_us += now_us() - start;
                due = Instant::now().max(due + frame).min(Instant::now() + frame);
                dirty = false;
                if *status != "ok" {
                    *status = "ok";
                    self.tell(ToViewer::Status { s: "ok".into() });
                }
                for e in out {
                    seq = seq.wrapping_add(1);
                    self.frames.fetch_add(1, Ordering::Relaxed);
                    n += 1;
                    bytes += e.data.len();
                    self.deliver(seq, start, cap.w as u16, cap.h as u16, e.key, &e.data);
                }
            }

            let el = stat_at.elapsed();
            if el >= Duration::from_secs(1) {
                let secs = el.as_secs_f64();
                for s in &self.state.lock().subs {
                    let _ = s.tx.send(Out::Msg(ToViewer::Stat {
                        fps: (n as f64 / secs).round() as u32,
                        kbps: (bytes as f64 * 8.0 / 1000.0 / secs) as u32,
                        encode_ms: if n > 0 { enc_us as f32 / 1000.0 / n as f32 } else { 0.0 },
                        latency_ms: s.latency_ms(),
                        encoder: enc.name.clone(),
                    }));
                }
                (n, bytes, enc_us, stat_at) = (0, 0, 0, Instant::now());
            }
        }
    }

    fn target_bps(&self) -> Option<f64> {
        self.state.lock().subs.iter().filter_map(|s| { let f = s.flow.lock(); (!f.skipping).then_some(f.bps) }).min_by(f64::total_cmp)
    }

    fn deliver(&self, seq: u32, at: u64, w: u16, h: u16, key: bool, h264: &[u8]) {
        let mut buf = Vec::with_capacity(crate::proto::FRAME_HEADER + h264.len());
        buf.push(key as u8);
        buf.extend_from_slice(&seq.to_le_bytes());
        buf.extend_from_slice(&at.to_le_bytes());
        buf.extend_from_slice(&w.to_le_bytes());
        buf.extend_from_slice(&h.to_le_bytes());
        buf.extend_from_slice(h264);
        let data = Bytes::from(buf);
        for s in &self.state.lock().subs {
            let mut f = s.flow.lock();
            if f.skipping || (f.needs_key && !key) {
                continue;
            }
            f.needs_key = false;
            f.in_flight.push_back(Sent { seq, at, bytes: data.len() });
            let _ = s.tx.send(Out::Frame { seq, data: data.clone() });
        }
    }

    fn pointer(&self, cap: &mut Capture) {
        if let Some(s) = cap.pointer.shape.take() {
            if let Ok(png) = s.png() {
                let msg = ToViewer::Cursor { w: s.w, h: s.h, hx: s.hx, hy: s.hy, png: B64.encode(png) };
                *self.cursor.lock() = Some(msg.clone());
                self.tell(msg);
            }
        }
        if std::mem::take(&mut cap.pointer.moved) {
            self.tell(ToViewer::Pos { x: cap.pointer.x, y: cap.pointer.y, v: cap.pointer.visible });
        }
    }
}
