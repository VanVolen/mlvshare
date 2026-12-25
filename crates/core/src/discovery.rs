//! Finds PCs on the local network: ask by UDP broadcast, hosts answer.
//! The same question sent to a single IP makes "connect by IP" work.
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use socket2::{Domain, Protocol, Socket, Type};
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::Duration;
use tokio::net::UdpSocket;

pub const PORT: u16 = 47777;
const ASK: &[u8] = b"MLVSHARE?1";
/// Questions are padded so an answer is never larger than its question.
const ASK_LEN: usize = 400;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Beacon {
    pub mlvshare: u32,
    pub key: String,
    pub name: String,
    pub address: String,
    pub port: u16,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Found {
    #[serde(flatten)]
    pub beacon: Beacon,
    pub ip: IpAddr,
}

fn socket(port: u16) -> Result<UdpSocket> {
    let s = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    s.set_broadcast(true)?;
    s.set_nonblocking(true)?;
    s.bind(&SocketAddr::from((Ipv4Addr::UNSPECIFIED, port)).into())?;
    Ok(UdpSocket::from_std(s.into())?)
}

/// Answers questions until dropped. `beacon` returns None while hidden from
/// the list; a question to this PC's own IP is a broadcast too on the wire,
/// so hiding also turns off connecting by IP.
pub async fn answer(beacon: impl Fn() -> Option<Beacon>) -> Result<()> {
    // Another port lets a test copy run next to an installed one.
    let port = std::env::var("MLVSHARE_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(PORT);
    let s = socket(port).context("discovery port is in use")?;
    let mut buf = [0; 1500];
    loop {
        // Windows reports earlier unreachable receivers as errors here.
        let Ok((n, from)) = s.recv_from(&mut buf).await else { continue };
        if n < ASK_LEN || !buf.starts_with(ASK) {
            continue;
        }
        if let Some(b) = beacon() {
            let body = serde_json::to_vec(&b)?;
            if body.len() <= n {
                let _ = s.send_to(&body, from).await;
            }
        }
    }
}

fn question() -> Vec<u8> {
    let mut q = ASK.to_vec();
    q.resize(ASK_LEN, 0);
    q
}

fn parse(d: &[u8], from: SocketAddr) -> Option<Found> {
    let mut b: Beacon = serde_json::from_slice(d).ok()?;
    b.name = b.name.chars().filter(|c| !c.is_control()).take(48).collect();
    (b.mlvshare == 1).then_some(Found { beacon: b, ip: from.ip() })
}

/// Asks the whole local network and collects answers for `wait`, or until
/// `want` is among them.
pub async fn scan(wait: Duration, want: Option<&str>) -> Result<Vec<Found>> {
    let q = question();
    let mut targets = vec![Ipv4Addr::BROADCAST];
    let mut socks = vec![];
    for i in if_addrs::get_if_addrs().unwrap_or_default() {
        if let if_addrs::IfAddr::V4(v) = i.addr {
            if v.ip.is_loopback() {
                continue;
            }
            targets.extend(v.broadcast);
        }
    }
    socks.push(socket(0)?);
    let s = &socks[0];
    let mut found: HashMap<String, Found> = HashMap::new();
    let end = tokio::time::Instant::now() + wait;
    let mut buf = [0; 1500];
    let mut resend = tokio::time::interval(Duration::from_millis(250));
    loop {
        tokio::select! {
            _ = tokio::time::sleep_until(end) => break,
            _ = resend.tick() => for t in &targets {
                let _ = s.send_to(&q, (*t, PORT)).await;
            },
            r = s.recv_from(&mut buf) => if let Ok((n, from)) = r {
                if let Some(f) = parse(&buf[..n], from) {
                    let hit = want == Some(f.beacon.address.as_str());
                    found.entry(f.beacon.key.clone()).or_insert(f);
                    if hit { break }
                }
            }
        }
    }
    Ok(found.into_values().collect())
}

/// Asks one PC by IP or host name.
pub async fn ask(host: &str) -> Result<Found> {
    let (name, port) = match host.rsplit_once(':') {
        Some((h, p)) if !h.contains(':') => (h, p.parse().context("bad port number")?),
        _ => (host, PORT),
    };
    let to = tokio::net::lookup_host((name, port))
        .await
        .ok()
        .and_then(|mut a| a.find(|a| a.is_ipv4()))
        .with_context(|| format!("There is no PC called \"{name}\" on this network."))?;
    let s = socket(0)?;
    let q = question();
    let mut buf = [0; 1500];
    for _ in 0..6 {
        s.send_to(&q, to).await?;
        let end = tokio::time::Instant::now() + Duration::from_millis(400);
        while let Ok(r) = tokio::time::timeout_at(end, s.recv_from(&mut buf)).await {
            if let Ok((n, from)) = r {
                if from == to {
                    if let Some(f) = parse(&buf[..n], from) {
                        return Ok(f);
                    }
                }
            }
        }
    }
    bail!("No answer from {host}. Check that MLV Share is open there and that its firewall allows it.")
}
