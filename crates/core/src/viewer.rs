//! Controlling another PC. Rust keeps the connection; the session window
//! talks to it over a WebSocket on this machine only, guarded by a random
//! token, so frames reach the decoder with as few stops as possible.
use crate::auth::{self, Login};
use crate::clipboard::ClipSync;
use crate::files;
use crate::host::send_clipboard;
use crate::net::{exporter, path_info, Net};
use crate::proto::{self, ToHost, ToViewer, FRAME_HEADER, MAX_CLIPBOARD, MAX_CONTROL, MAX_FRAME, STREAM_CLIPBOARD, STREAM_FILE, STREAM_VIDEO};
use anyhow::{bail, Context, Result};
use futures_util::{SinkExt, StreamExt};
use iroh::endpoint::{Connection, ConnectionError, RecvStream, SendStream};
use parking_lot::Mutex;
use serde_json::json;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio::net::TcpListener;
use tokio::sync::{mpsc, watch};
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::Message;

pub enum ViewEvent {
    Video(Vec<u8>),
    Msg(ToViewer),
    /// Shown as a short message in the session window.
    Notice(String),
}

pub struct Session {
    pub conn: Connection,
    pub key: String,
    /// First message from the host: its name, displays and what is allowed.
    pub info: ToViewer,
    commands: mpsc::UnboundedSender<ToHost>,
    events: Mutex<Option<mpsc::UnboundedReceiver<ViewEvent>>>,
    notices: mpsc::UnboundedSender<ViewEvent>,
    closed: watch::Receiver<Option<String>>,
}

/// `known_key`: the key this address had last time, if any.
pub async fn connect(net: &Net, address: &str, login: &Login, my_name: &str, known_key: Option<&str>, show_code: impl FnOnce(String)) -> Result<Arc<Session>> {
    let conn = net.connect(address).await?;
    let key = conn.remote_id().to_string();
    // A password proves who is there. A click on Accept does not.
    if matches!(login, Login::Ask) && known_key.is_some_and(|k| k != key) {
        conn.close(0u32.into(), b"");
        bail!("This address now belongs to a different PC than last time. If MLV Share was reinstalled there, remove it from your recent PCs and try again, or connect with the password.");
    }
    let r = async {
        let (mut send, mut recv) = conn.open_bi().await?;
        auth::viewer(&mut recv, &mut send, &exporter(&conn)?, login, my_name, show_code).await?;
        let info: ToViewer = tokio::time::timeout(Duration::from_secs(10), proto::recv(&mut recv, MAX_CONTROL)).await??;
        anyhow::Ok((send, recv, info))
    }
    .await;
    let (send, recv, info) = match r {
        Ok(v) => v,
        Err(e) => {
            conn.close(0u32.into(), b"");
            return Err(e);
        }
    };
    let ToViewer::Info { clipboard, .. } = &info else { bail!("unexpected first message") };
    let (ctx, crx) = mpsc::unbounded_channel();
    let (etx, erx) = mpsc::unbounded_channel();
    let (closed_tx, closed) = watch::channel(None);
    let s = Arc::new(Session { conn: conn.clone(), key, info: info.clone(), commands: ctx, events: Mutex::new(Some(erx)), notices: etx.clone(), closed });
    let clip = clipboard.then(|| {
        let conn = conn.clone();
        let rt = tokio::runtime::Handle::current();
        ClipSync::start(move |text| {
            let conn = conn.clone();
            rt.spawn(async move { send_clipboard(&conn, &text).await });
        })
    });
    tokio::spawn(async move {
        let r = tokio::select! {
            r = write_commands(send, crx) => r,
            r = read_control(recv, etx.clone()) => r,
            r = read_streams(&conn, etx, clip.as_ref()) => r,
        };
        let why = match conn.close_reason() {
            Some(ConnectionError::ApplicationClosed(c)) if !c.reason.is_empty() => String::from_utf8_lossy(&c.reason).to_string(),
            Some(ConnectionError::ApplicationClosed(_) | ConnectionError::LocallyClosed) => "The session ended.".into(),
            Some(_) => "The connection was lost.".into(),
            None => {
                tracing::info!("session: {r:?}");
                "The session ended.".into()
            }
        };
        conn.close(0u32.into(), b"");
        let _ = closed_tx.send(Some(why));
    });
    Ok(s)
}

async fn write_commands(mut w: SendStream, mut rx: mpsc::UnboundedReceiver<ToHost>) -> Result<()> {
    let _ = w.set_priority(10);
    while let Some(m) = rx.recv().await {
        let mut next = Some(m);
        // Only the latest pointer position matters if several piled up.
        while let Some(m) = next.take() {
            let mut cur = m;
            while let Ok(n) = rx.try_recv() {
                if matches!((&cur, &n), (ToHost::Move { .. }, ToHost::Move { .. })) {
                    cur = n;
                } else {
                    next = Some(n);
                    break;
                }
            }
            proto::send(&mut w, &cur).await?;
        }
    }
    Ok(())
}

async fn read_control(mut r: RecvStream, tx: mpsc::UnboundedSender<ViewEvent>) -> Result<()> {
    loop {
        let m: ToViewer = proto::recv(&mut r, MAX_CONTROL).await?;
        tx.send(ViewEvent::Msg(m))?;
    }
}

async fn read_streams(conn: &Connection, tx: mpsc::UnboundedSender<ViewEvent>, clip: Option<&ClipSync>) -> Result<()> {
    loop {
        let mut s = conn.accept_uni().await?;
        match s.read_u8().await? {
            STREAM_VIDEO => {
                let tx = tx.clone();
                tokio::spawn(async move {
                    while let Ok(f) = proto::recv_bytes(&mut s, MAX_FRAME).await {
                        if f.len() <= FRAME_HEADER || tx.send(ViewEvent::Video(f)).is_err() {
                            break;
                        }
                    }
                });
            }
            STREAM_CLIPBOARD => {
                if let (Some(c), Ok(t)) = (clip, String::from_utf8(s.read_to_end(MAX_CLIPBOARD).await?)) {
                    c.set(t);
                }
            }
            STREAM_FILE => {
                let tx = tx.clone();
                tokio::spawn(async move {
                    let _ = tx.send(ViewEvent::Notice(match files::receive(s, &files::inbox()).await {
                        Ok(p) => format!("Saved {} in Downloads\\MLV Share", p.file_name().unwrap_or_default().to_string_lossy()),
                        Err(e) => format!("File transfer failed: {e:#}"),
                    }));
                });
            }
            k => bail!("unknown stream {k}"),
        }
    }
}

impl Session {
    pub fn send(&self, m: ToHost) {
        let _ = self.commands.send(m);
    }
    pub fn close(&self) {
        self.conn.close(0u32.into(), b"");
    }
    pub fn events(&self) -> Option<mpsc::UnboundedReceiver<ViewEvent>> {
        self.events.lock().take()
    }
    pub fn send_files(&self, paths: Vec<PathBuf>) {
        let (conn, tx) = (self.conn.clone(), self.notices.clone());
        tokio::spawn(async move {
            for p in paths {
                let _ = tx.send(ViewEvent::Notice(match files::send(&conn, &p).await {
                    Ok(n) => format!("Sent {n}"),
                    Err(e) => format!("{e:#}"),
                }));
            }
        });
    }
    pub async fn ended(&self) -> String {
        let mut c = self.closed.clone();
        let r = c.wait_for(|v| v.is_some()).await;
        r.ok().and_then(|v| v.clone()).unwrap_or_else(|| "The session ended.".into())
    }

    /// Opens the WebSocket for the session window. Returns its URL, which
    /// works once.
    pub async fn bridge(self: &Arc<Self>) -> Result<String> {
        let l = TcpListener::bind("127.0.0.1:0").await?;
        let token: String = rand::random::<[u8; 24]>().iter().map(|b| format!("{b:02x}")).collect();
        let url = format!("ws://127.0.0.1:{}/{token}", l.local_addr()?.port());
        let me = self.clone();
        let mut events = self.events().context("the session already has a window")?;
        tokio::spawn(async move {
            let path = format!("/{token}");
            let ws = loop {
                let accepted = tokio::select! {
                    a = l.accept() => a,
                    _ = me.ended() => return,
                };
                let Ok((tcp, _)) = accepted else { continue };
                let _ = tcp.set_nodelay(true);
                #[allow(clippy::result_large_err)]
                let check = |r: &Request, resp: Response| if r.uri().path() == path { Ok(resp) } else { Err(ErrorResponse::new(None)) };
                match tokio::time::timeout(Duration::from_secs(3), tokio_tungstenite::accept_hdr_async(tcp, check)).await {
                    Ok(Ok(ws)) => break ws,
                    _ => continue,
                }
            };
            drop(l);
            let (mut tx, mut rx) = ws.split();
            let _ = tx.send(Message::Text(serde_json::to_string(&me.info).unwrap_or_default())).await;
            let mut tick = tokio::time::interval(Duration::from_secs(1));
            loop {
                let out = tokio::select! {
                    biased;
                    m = rx.next() => match m {
                        Some(Ok(Message::Text(t))) => {
                            match serde_json::from_str::<ToHost>(&t) {
                                Ok(m) => me.send(m),
                                Err(e) => tracing::debug!("window sent {t}: {e}"),
                            }
                            continue;
                        }
                        Some(Ok(_)) => continue,
                        _ => break,
                    },
                    e = events.recv() => match e {
                        Some(ViewEvent::Video(v)) => Message::Binary(v),
                        Some(ViewEvent::Msg(m)) => Message::Text(serde_json::to_string(&m).unwrap_or_default()),
                        Some(ViewEvent::Notice(t)) => Message::Text(json!({"t": "notice", "text": t}).to_string()),
                        None => break,
                    },
                    _ = tick.tick() => {
                        let (relayed, rtt) = path_info(&me.conn);
                        Message::Text(json!({"t": "net", "relayed": relayed, "rtt": rtt}).to_string())
                    }
                    why = me.ended() => {
                        let _ = tx.send(Message::Text(json!({"t": "ended", "why": why}).to_string())).await;
                        break;
                    }
                };
                if tx.send(out).await.is_err() {
                    break;
                }
            }
            let _ = tx.close().await;
            me.close();
        });
        Ok(url)
    }
}
