//! This PC being controlled: accepts connections, checks them, runs sessions.
use crate::auth::{self, Admitted, HostSide, Lockout, Secret};
use crate::clipboard::{copied_files, ClipSync};
use crate::config::Config;
use crate::input::Injector;
use crate::net::{exporter, path_info, Net};
use crate::proto::{self, ToHost, ToViewer, MAX_CLIPBOARD, MAX_CONTROL, STREAM_CLIPBOARD, STREAM_FILE, STREAM_VIDEO};
use crate::stream::{Broadcast, Out};
use crate::{capture, files, input};
use anyhow::{bail, Result};
use iroh::endpoint::{Connection, Incoming, RecvStream, SendStream};
use parking_lot::Mutex;
use serde::Serialize;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::io::AsyncReadExt;
use tokio::sync::{mpsc, oneshot, Semaphore};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionInfo {
    pub id: u64,
    pub name: String,
    pub since: u64,
    pub relayed: bool,
    pub control: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Approval {
    pub id: u64,
    pub name: String,
    pub code: String,
}

pub enum HostEvent {
    Sessions,
    Approval,
    PasswordChanged,
    /// Something worth telling the person at this PC.
    Notice(String),
}

struct Live {
    info: SessionInfo,
    conn: Connection,
}

pub struct Host {
    pub config: Arc<Mutex<Config>>,
    lockout: Lockout,
    broadcast: Arc<Broadcast>,
    one_time: Mutex<(String, Secret)>,
    sessions: Mutex<Vec<Live>>,
    pending: Mutex<Option<(Approval, oneshot::Sender<Option<bool>>)>>,
    next: AtomicU64,
    /// Unfinished logins, so strangers cannot pile up connections.
    entering: Arc<Semaphore>,
    events: Box<dyn Fn(HostEvent) + Send + Sync>,
}

impl Host {
    pub fn new(config: Arc<Mutex<Config>>, events: impl Fn(HostEvent) + Send + Sync + 'static) -> Result<Arc<Self>> {
        let salt = config.lock().salt();
        let pw = auth::generate_password();
        let hash = auth::hash_password(&pw, &salt)?;
        Ok(Arc::new(Self {
            config,
            lockout: Lockout::default(),
            broadcast: Broadcast::new(),
            one_time: Mutex::new((pw, hash)),
            sessions: Mutex::new(vec![]),
            pending: Mutex::new(None),
            next: AtomicU64::new(1),
            entering: Arc::new(Semaphore::new(16)),
            events: Box::new(events),
        }))
    }

    pub fn password(&self) -> String {
        self.one_time.lock().0.clone()
    }
    pub fn new_password(&self) -> Result<()> {
        let pw = auth::generate_password();
        let hash = auth::hash_password(&pw, &self.config.lock().salt())?;
        *self.one_time.lock() = (pw, hash);
        (self.events)(HostEvent::PasswordChanged);
        Ok(())
    }
    pub fn sessions(&self) -> Vec<SessionInfo> {
        self.sessions.lock().iter().map(|l| l.info.clone()).collect()
    }
    pub fn approval(&self) -> Option<Approval> {
        self.pending.lock().as_ref().map(|p| p.0.clone())
    }
    /// `answer`: None declines, Some(control) accepts.
    pub fn answer(&self, id: u64, answer: Option<bool>) {
        let mut p = self.pending.lock();
        if p.as_ref().is_some_and(|p| p.0.id == id) {
            let _ = p.take().unwrap().1.send(answer);
        }
    }
    pub fn kick(&self, id: Option<u64>) {
        for l in self.sessions.lock().iter().filter(|l| id.is_none_or(|i| i == l.info.id)) {
            l.conn.close(1u32.into(), b"The person at the other PC ended the session.");
        }
    }

    /// Accepts connections until the endpoint closes or the task is aborted.
    pub async fn serve(self: Arc<Self>, net: Arc<Net>) {
        while let Some(incoming) = net.endpoint.accept().await {
            if !self.config.lock().settings.hosting {
                incoming.refuse();
                continue;
            }
            let Ok(permit) = self.entering.clone().try_acquire_owned() else {
                incoming.refuse();
                continue;
            };
            let me = self.clone();
            tokio::spawn(async move {
                if let Err(e) = me.connection(incoming, permit).await {
                    tracing::info!("connection ended: {e:#}");
                }
            });
        }
    }

    async fn connection(self: Arc<Self>, incoming: Incoming, permit: tokio::sync::OwnedSemaphorePermit) -> Result<()> {
        let enter = async {
            let conn = incoming.await?;
            let (send, recv) = conn.accept_bi().await?;
            anyhow::Ok((conn, send, recv))
        };
        let (conn, mut send, mut recv) = tokio::time::timeout(Duration::from_secs(15), enter).await??;
        let key = conn.remote_id().to_string();
        let ex = exporter(&conn)?;
        let (salt, side_secrets, allow_ask, known) = {
            let c = self.config.lock();
            let mut s = vec![self.one_time.lock().1];
            s.extend(c.unattended());
            (c.salt(), s, c.settings.allow_ask, c.known_viewers.contains(&key))
        };
        let side = HostSide { salt: &salt, secrets: side_secrets, allow_ask, lockout: &self.lockout, who: known.then(|| key.clone()) };
        let me = &self;
        let c2 = conn.clone();
        let admitted = auth::host(&mut recv, &mut send, &ex, side, |name, code| async move {
            tokio::select! {
                a = me.approve(name, code) => a,
                _ = c2.closed() => None,
            }
        })
        .await;
        self.forget_approval_of_closed();
        let admitted = match admitted {
            Ok(a) => a,
            Err(e) => {
                // Let the reason arrive before the connection goes.
                let _ = send.finish();
                let _ = tokio::time::timeout(Duration::from_secs(2), conn.closed()).await;
                conn.close(0u32.into(), b"");
                return Err(e);
            }
        };
        drop(permit);
        if admitted.by_password && !known {
            let mut c = self.config.lock();
            c.known_viewers.push(key);
            let extra = c.known_viewers.len().saturating_sub(100);
            c.known_viewers.drain(..extra);
            let _ = c.save();
        }
        self.session(conn, send, recv, admitted).await
    }

    async fn approve(&self, name: String, code: String) -> Option<bool> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        {
            let mut p = self.pending.lock();
            // One question at a time; a stranger must not replace the one
            // the person is about to answer.
            if p.as_ref().is_some_and(|p| !p.1.is_closed()) {
                return None;
            }
            *p = Some((Approval { id, name, code }, tx));
        }
        (self.events)(HostEvent::Approval);
        let r = tokio::time::timeout(auth::APPROVAL_TIMEOUT, rx).await.ok().and_then(|r| r.ok()).flatten();
        let mut p = self.pending.lock();
        if p.as_ref().is_some_and(|p| p.0.id == id) {
            *p = None;
        }
        drop(p);
        (self.events)(HostEvent::Approval);
        r
    }

    fn forget_approval_of_closed(&self) {
        let mut p = self.pending.lock();
        if p.as_ref().is_some_and(|p| p.1.is_closed()) {
            *p = None;
            drop(p);
            (self.events)(HostEvent::Approval);
        }
    }

    async fn session(self: Arc<Self>, conn: Connection, control: SendStream, commands: RecvStream, who: Admitted) -> Result<()> {
        let perms = self.config.lock().settings.clone();
        let may_control = who.control && perms.allow_control;
        let clipboard = may_control && perms.allow_clipboard;
        let may_files = may_control && perms.allow_files;
        let (relayed, _) = path_info(&conn);
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let since = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis() as u64;
        self.sessions.lock().push(Live {
            info: SessionInfo { id, name: who.name.clone(), since, relayed, control: may_control },
            conn: conn.clone(),
        });
        (self.events)(HostEvent::Sessions);
        tracing::info!("{} connected", who.name);

        let (sub, out) = self.broadcast.subscribe(relayed);
        let (tx, msgs) = mpsc::unbounded_channel::<ToViewer>();
        let _ = tx.send(ToViewer::Info {
            name: perms.device_name.clone(),
            displays: capture::displays(),
            display: self.broadcast.display(),
            control: may_control,
            clipboard,
            files: may_files,
        });
        let clip = clipboard.then(|| {
            let conn = conn.clone();
            let rt = tokio::runtime::Handle::current();
            ClipSync::start(move |text| {
                let conn = conn.clone();
                rt.spawn(async move { send_clipboard(&conn, &text).await });
            })
        });

        let r = tokio::select! {
            r = write_out(&conn, control, out, msgs) => r,
            r = self.commands(&conn, commands, &sub, &tx, may_control, may_files) => r,
            r = self.streams(&conn, clip.as_ref(), may_files, &who.name) => r,
            e = conn.closed() => Err(e.into()),
        };
        self.broadcast.unsubscribe(&sub);
        conn.close(0u32.into(), b"");
        let last = {
            let mut s = self.sessions.lock();
            s.retain(|l| l.info.id != id);
            s.is_empty()
        };
        (self.events)(HostEvent::Sessions);
        // A one-time password is good for one visit.
        if who.by_password && last {
            let _ = self.new_password();
        }
        r
    }

    async fn commands(&self, conn: &Connection, mut r: RecvStream, sub: &Arc<crate::stream::Subscriber>, tx: &mpsc::UnboundedSender<ToViewer>, control: bool, may_files: bool) -> Result<()> {
        let mut inj = Injector::default();
        let mut told: Option<std::time::Instant> = None;
        let mut warn = |text: &str| {
            if told.is_none_or(|t| t.elapsed() > Duration::from_secs(8)) {
                told = Some(std::time::Instant::now());
                let _ = tx.send(ToViewer::Notice { text: text.into() });
            }
        };
        const ADMIN: &str = "This program runs as administrator, so Windows ignores your mouse and keyboard in it. To allow it, someone at that PC has to choose Restart as administrator in MLV Share, under This PC.";
        let place = |inj: &Injector, x, y| {
            if let Some(d) = self.broadcast.current() {
                inj.moved(&d, x, y);
            }
        };
        loop {
            let msg: ToHost = proto::recv(&mut r, MAX_CONTROL).await?;
            match msg {
                ToHost::Ack { s } => {
                    sub.ack(s);
                    self.broadcast.acked();
                }
                ToHost::NeedKey => sub.request_key(),
                ToHost::Display { i } => self.broadcast.set_display(i),
                ToHost::Quality { q, fps } => self.broadcast.set_quality(q, fps),
                ToHost::GetFiles if may_files => {
                    let list = copied_files();
                    if list.is_empty() {
                        let _ = tx.send(ToViewer::Notice { text: "Copy one or more files on the remote PC first (Ctrl+C in Explorer).".into() });
                    }
                    let (conn, tx) = (conn.clone(), tx.clone());
                    tokio::spawn(async move {
                        for p in list {
                            if let Err(e) = files::send(&conn, &p).await {
                                let _ = tx.send(ToViewer::Notice { text: format!("{e:#}") });
                            }
                        }
                    });
                }
                _ if !control => {}
                ToHost::Move { x, y } => place(&inj, x, y),
                ToHost::Button { b, d, x, y } => {
                    place(&inj, x, y);
                    inj.button(b, d);
                    if d && input::blocked(true) {
                        warn(ADMIN);
                    }
                }
                ToHost::Wheel { dx, dy } => inj.wheel(dx, dy),
                ToHost::Key { s, d: true, .. } if inj.would_lock(s) => warn("MLV Share did not lock that PC, because the lock screen cannot be shared and you could not get back in."),
                ToHost::Key { s, e, d, l } => {
                    if let (true, Some(l)) = (d, l) {
                        inj.match_locks(s, e, l);
                    }
                    inj.key(s, e, d);
                    if d && input::blocked(false) {
                        warn(ADMIN);
                    }
                }
                ToHost::ReleaseAll => inj.release_all(),
                ToHost::GetFiles => {}
            }
        }
    }

    async fn streams(&self, conn: &Connection, clip: Option<&ClipSync>, may_files: bool, who: &str) -> Result<()> {
        let (done, mut arrived) = mpsc::unbounded_channel::<Result<std::path::PathBuf>>();
        loop {
            tokio::select! {
                s = conn.accept_uni() => {
                    let mut s = s?;
                    match s.read_u8().await? {
                        STREAM_CLIPBOARD => if let Some(c) = clip {
                            if let Ok(t) = String::from_utf8(s.read_to_end(MAX_CLIPBOARD).await?) {
                                c.set(t);
                            }
                        },
                        STREAM_FILE if may_files => {
                            let done = done.clone();
                            tokio::spawn(async move { let _ = done.send(files::receive(s, &files::inbox()).await); });
                        }
                        STREAM_FILE => { let _ = s.stop(1u32.into()); }
                        k => bail!("unknown stream {k}"),
                    }
                }
                Some(r) = arrived.recv() => (self.events)(HostEvent::Notice(match r {
                    Ok(p) => format!("{who} sent {} (in Downloads\\MLV Share)", p.file_name().unwrap_or_default().to_string_lossy()),
                    Err(e) => format!("File from {who}: {e:#}"),
                })),
            }
        }
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        self.broadcast.shutdown();
    }
}

pub async fn send_clipboard(conn: &Connection, text: &str) -> Result<()> {
    let mut s = conn.open_uni().await?;
    s.write_all(&[STREAM_CLIPBOARD]).await?;
    s.write_all(text.as_bytes()).await?;
    s.finish()?;
    Ok(())
}

async fn write_out(conn: &Connection, mut control: SendStream, mut out: mpsc::UnboundedReceiver<Out>, mut msgs: mpsc::UnboundedReceiver<ToViewer>) -> Result<()> {
    let mut video = conn.open_uni().await?;
    let _ = video.set_priority(5);
    let _ = control.set_priority(10);
    video.write_all(&[STREAM_VIDEO]).await?;
    let frames = async {
        // Pointer and status messages travel separately from video, so a big
        // frame does not hold them up.
        let (mtx, mut mrx) = mpsc::unbounded_channel::<ToViewer>();
        let pump = async {
            while let Some(o) = out.recv().await {
                match o {
                    Out::Msg(m) => {
                        let _ = mtx.send(m);
                    }
                    Out::Frame { data, .. } => {
                        video.write_all(&(data.len() as u32).to_le_bytes()).await?;
                        video.write_all(&data).await?;
                    }
                }
            }
            anyhow::Ok(())
        };
        let talk = async {
            loop {
                let m = tokio::select! {
                    Some(m) = msgs.recv() => m,
                    Some(m) = mrx.recv() => m,
                    else => return anyhow::Ok(()),
                };
                proto::send(&mut control, &m).await?;
            }
        };
        tokio::try_join!(pump, talk).map(|_| ())
    };
    frames.await
}

