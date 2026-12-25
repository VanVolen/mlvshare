//! Host and viewer in one process, streaming this PC's screen to itself.
//!   probe ip      connect by IP, no internet
//!   probe number  connect by address through the internet lookup
//!   probe ask     approval instead of password, then clipboard and file
//!   probe relay   like number, but everything goes through a relay started here
//! Shows a small flickering window so there is something to encode. Sends
//! no mouse clicks or keys.
use anyhow::Result;
use mlvshare_core::auth::Login;
use mlvshare_core::config::Config;
use mlvshare_core::host::{Host, HostEvent};
use mlvshare_core::net::path_info;
use mlvshare_core::node::Node;
use mlvshare_core::proto::{Quality, ToHost, ToViewer};
use mlvshare_core::viewer::{self, ViewEvent};
use parking_lot::Mutex;
use std::io::Write;
use std::sync::Arc;
use std::time::{Duration, Instant};

fn flicker(secs: u64) {
    use windows::core::w;
    use windows::Win32::Foundation::*;
    use windows::Win32::Graphics::Gdi::*;
    use windows::Win32::UI::WindowsAndMessaging::*;
    std::thread::spawn(move || unsafe {
        let Ok(h) = CreateWindowExW(WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE, w!("STATIC"), w!("probe"), WS_POPUP | WS_VISIBLE, 40, 40, 360, 200, None, None, None, None) else { return };
        let dc = GetDC(Some(h));
        let t = Instant::now();
        let mut i = 0u32;
        while t.elapsed() < Duration::from_secs(secs) {
            let mut m = MSG::default();
            while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
                DispatchMessageW(&m);
            }
            i += 1;
            for c in 0..12 {
                let b = CreateSolidBrush(COLORREF((i * 5 + c * 20) % 256 | ((c * 90 + i) % 256) << 8 | 0x600000));
                let x = c as i32 * 30;
                FillRect(dc, &RECT { left: x, top: 0, right: x + 30, bottom: 200 }, b);
                let _ = DeleteObject(b.into());
            }
            let _ = GdiFlush();
            std::thread::sleep(Duration::from_millis(8));
        }
        let _ = DestroyWindow(h);
    });
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt().with_env_filter(std::env::var("RUST_LOG").unwrap_or_else(|_| "mlvshare_core=info".into())).init();
    let mode = std::env::args().nth(1).unwrap_or_else(|| "ip".into());
    let secs: u64 = std::env::args().nth(2).and_then(|s| s.parse().ok()).unwrap_or(8);
    let dir = std::env::temp_dir().join(format!("mlvshare-probe-{}", rand::random::<u32>()));
    let mut relay_url = String::new();
    let _relay = if mode == "relay" {
        std::env::set_var("MLVSHARE_RELAY_ONLY", "1");
        let mut c = iroh_relay::server::ServerConfig::default();
        let mut r = iroh_relay::server::RelayConfig::new(([127, 0, 0, 1], 0));
        // LIMIT_KB: a slow line, in kilobytes per second.
        if let Some(kb) = std::env::var("LIMIT_KB").ok().and_then(|v| v.parse::<u32>().ok()) {
            r.limits.client_rx = std::num::NonZeroU32::new(kb * 1024).map(iroh_relay::server::ClientRateLimit::new);
        }
        c.relay = Some(r);
        let s = iroh_relay::server::Server::spawn(c).await?;
        relay_url = format!("http://{}", s.http_addr().unwrap());
        Some(s)
    } else {
        None
    };
    let by_number = mode == "number" || mode == "relay";
    let mk = |n: &str| -> Result<Arc<Mutex<Config>>> {
        let mut c = Config::load(&dir.join(n))?;
        c.settings.device_name = format!("probe {n}");
        c.settings.internet = mode != "ip" && mode != "ask";
        c.settings.discoverable = !by_number;
        c.settings.relay_url = relay_url.clone();
        Ok(Arc::new(Mutex::new(c)))
    };
    let (hc, vc) = (mk("host")?, mk("viewer")?);
    vc.lock().settings.hosting = false;
    let slot: Arc<Mutex<Option<Arc<Host>>>> = Default::default();
    let s2 = slot.clone();
    let host = Host::new(hc.clone(), move |e| match e {
        HostEvent::Approval => {
            let h = s2.lock().clone().unwrap();
            if let Some(a) = h.approval() {
                println!("host sees code {}", a.code);
                h.answer(a.id, Some(true));
            }
        }
        HostEvent::Notice(n) => println!("host notice: {n}"),
        _ => {}
    })?;
    *slot.lock() = Some(host.clone());
    let hn = Node::start(&host).await?;
    let vh = Host::new(vc, |_| {})?;
    let vn = Node::start(&vh).await?;
    if by_number {
        let t = Instant::now();
        while !hn.net.online() && t.elapsed() < Duration::from_secs(15) {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        println!("relay online: {} after {:?}", hn.net.online(), t.elapsed());
        tokio::time::sleep(Duration::from_secs(3)).await;
    }
    let addr = if by_number { hc.lock().address.clone() } else { "127.0.0.1".into() };
    let bad = viewer::connect(&vn.net, &addr, &Login::Password("nope".into()), "Probe", None, |_| {}).await;
    println!("wrong password: {}", bad.err().map_or("ACCEPTED (BUG)".into(), |e| e.to_string()));
    let login = if mode == "ask" { Login::Ask } else { Login::Password(host.password()) };
    let t = Instant::now();
    let s = viewer::connect(&vn.net, &addr, &login, "Probe", None, |c| println!("viewer shows code {c}")).await?;
    println!("connected in {:?}, path (relayed, rtt ms) {:?}", t.elapsed(), path_info(&s.conn));
    if mode == "ask" {
        let f = dir.join("probe file.txt");
        std::fs::write(&f, "hello")?;
        s.send_files(vec![f]);
    }
    if std::env::var_os("SHARP").is_some() {
        s.send(ToHost::Quality { q: Quality::Sharp, fps: 120 });
    }
    flicker(secs + 1);
    let mut ev = s.events().unwrap();
    let mut dump = std::fs::File::create(std::env::temp_dir().join("mlvshare-probe.h264"))?;
    let (mut n, mut first) = (0, None);
    let end = tokio::time::Instant::now() + Duration::from_secs(secs);
    while let Ok(Some(e)) = tokio::time::timeout_at(end, ev.recv()).await {
        match e {
            ViewEvent::Video(v) => {
                first.get_or_insert_with(|| { println!("first picture after {:?}, key {}", t.elapsed(), v[0]); });
                n += 1;
                s.send(ToHost::Ack { s: u32::from_le_bytes(v[1..5].try_into()?) });
                dump.write_all(&v[17..])?;
            }
            ViewEvent::Msg(m @ (ToViewer::Stat { .. } | ToViewer::Status { .. })) => println!("{m:?}"),
            ViewEvent::Msg(ToViewer::Cursor { w, h, .. }) => println!("cursor {w}x{h}"),
            ViewEvent::Msg(_) => {}
            ViewEvent::Notice(t) => println!("notice: {t}"),
        }
    }
    println!("{n} frames, path {:?}", path_info(&s.conn));
    let old = host.password();
    s.close();
    println!("ended: {}", s.ended().await);
    tokio::time::sleep(Duration::from_millis(500)).await;
    println!("one-time password replaced: {}, sessions left: {}", old != host.password() || mode == "ask", host.sessions().len());
    vn.stop().await;
    hn.stop().await;
    let _ = std::fs::remove_dir_all(dir);
    Ok(())
}
