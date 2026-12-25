//! Who may connect.
//!
//! Password: SPAKE2 over an Argon2id hash, confirmed with MACs that cover the
//! TLS session's exported key. An eavesdropper or a machine in the middle
//! learns nothing it could use to guess the password offline, and each online
//! guess costs a failed attempt that counts towards the lockout.
//!
//! Approval: the person at the host clicks Accept. Both screens show the same
//! six digits, built with commit-then-reveal so a machine in the middle cannot
//! steer the two sides to matching codes.
use crate::proto::{self, VERSION};
use anyhow::{anyhow, bail, Result};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use hmac::{Hmac, Mac};
use parking_lot::Mutex;
use rand::{Rng, SeedableRng};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use spake2::{Ed25519Group, Identity, Password, Spake2};
use std::future::Future;
use std::time::{Duration, Instant};
use subtle::ConstantTimeEq;
use tokio::io::{AsyncRead, AsyncWrite};

const MAX_AUTH: usize = 8 << 10;
const STEP: Duration = Duration::from_secs(20);
pub const APPROVAL_TIMEOUT: Duration = Duration::from_secs(60);

pub type Secret = [u8; 32];

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "camelCase")]
enum Msg {
    Hello { version: u32 },
    Welcome { salt: String, password: bool, ask: bool },
    Pake { msg: String },
    PakeReply { msgs: Vec<String> },
    Confirm { macs: Vec<String>, name: String },
    Ask { name: String, commit: String },
    Nonce { n: String },
    Reveal { n: String },
    Accepted { mac: String },
    Denied { reason: String, wait: u64 },
}

pub fn hash_password(password: &str, salt: &[u8]) -> Result<Secret> {
    let mut out = [0; 32];
    let params = argon2::Params::new(19 * 1024, 2, 1, Some(32)).map_err(|e| anyhow!("{e}"))?;
    argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params)
        .hash_password_into(password.trim().as_bytes(), salt, &mut out)
        .map_err(|e| anyhow!("{e}"))?;
    Ok(out)
}

/// Easy to read aloud: no 0/o, 1/l/i. About 40 bits.
pub fn generate_password() -> String {
    const SET: &[u8] = b"abcdefghjkmnpqrstuvwxyz23456789";
    let mut rng = rand::rngs::OsRng;
    (0..8).map(|_| SET[rng.gen_range(0..SET.len())] as char).collect()
}

fn mac(key: &[u8], label: &str, exporter: &Secret) -> Vec<u8> {
    let mut m = Hmac::<Sha256>::new_from_slice(key).expect("any key length");
    m.update(label.as_bytes());
    m.update(exporter);
    m.finalize().into_bytes().to_vec()
}

fn code(exporter: &Secret, viewer: &[u8], host: &[u8]) -> String {
    let d = Sha256::new().chain_update(b"mlvshare code").chain_update(exporter).chain_update(viewer).chain_update(host).finalize();
    let n = u32::from_be_bytes([d[0], d[1], d[2], d[3]]) % 1_000_000;
    format!("{:03} {:03}", n / 1000, n % 1000)
}

fn ids() -> (Identity, Identity) {
    (Identity::new(b"mlvshare viewer"), Identity::new(b"mlvshare host"))
}

async fn step<R: AsyncRead + Unpin>(r: &mut R) -> Result<Msg> {
    tokio::time::timeout(STEP, proto::recv(r, MAX_AUTH)).await.map_err(|_| anyhow!("the other side stopped responding"))?
}

/// Names come from the other side and end up on screen.
fn clean_name(s: &str) -> String {
    let s: String = s.chars().filter(|c| !c.is_control()).take(48).collect();
    if s.trim().is_empty() { "Unknown".into() } else { s.trim().to_string() }
}

/// Slows down password guessing. PCs that got in before have their own count,
/// so somebody else's guesses do not lock them out.
#[derive(Default)]
pub struct Lockout {
    slots: Mutex<std::collections::HashMap<Option<String>, (u32, Option<Instant>)>>,
}

impl Lockout {
    pub fn remaining(&self, who: &Option<String>) -> Option<Duration> {
        let slots = self.slots.lock();
        let until = slots.get(who)?.1?;
        until.checked_duration_since(Instant::now()).filter(|d| !d.is_zero())
    }
    pub fn fail(&self, who: &Option<String>) {
        let mut slots = self.slots.lock();
        let s = slots.entry(who.clone()).or_default();
        s.0 += 1;
        if s.0 >= 5 {
            let secs = 30u64 << (s.0 - 5).min(7);
            s.1 = Some(Instant::now() + Duration::from_secs(secs.min(3600)));
        }
    }
    pub fn ok(&self, who: &Option<String>) {
        self.slots.lock().remove(who);
    }
}

pub struct HostSide<'a> {
    pub salt: &'a [u8],
    /// Hashes of the passwords that are valid right now.
    pub secrets: Vec<Secret>,
    pub allow_ask: bool,
    pub lockout: &'a Lockout,
    pub who: Option<String>,
}

pub struct Admitted {
    pub name: String,
    pub by_password: bool,
    pub control: bool,
}

/// `approve(name, code)` asks the person at this PC; None means no.
pub async fn host<R, W, F, Fut>(r: &mut R, w: &mut W, exporter: &Secret, side: HostSide<'_>, approve: F) -> Result<Admitted>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
    F: FnOnce(String, String) -> Fut,
    Fut: Future<Output = Option<bool>>,
{
    async fn deny<W: AsyncWrite + Unpin>(w: &mut W, reason: &str, wait: u64) -> Result<Admitted> {
        proto::send(w, &Msg::Denied { reason: reason.into(), wait }).await?;
        bail!("denied: {reason}")
    }

    let Msg::Hello { version } = step(r).await? else { bail!("expected hello") };
    if version != VERSION {
        return deny(w, "version", 0).await;
    }
    proto::send(w, &Msg::Welcome { salt: B64.encode(side.salt), password: !side.secrets.is_empty(), ask: side.allow_ask }).await?;

    match step(r).await? {
        Msg::Pake { msg } => {
            if let Some(d) = side.lockout.remaining(&side.who) {
                return deny(w, "locked", d.as_secs() + 1).await;
            }
            if side.secrets.is_empty() {
                return deny(w, "nopassword", 0).await;
            }
            let theirs = B64.decode(msg)?;
            let (a, b) = ids();
            let mut keys = vec![];
            let mut msgs = vec![];
            for s in &side.secrets {
                let (state, out) = Spake2::<Ed25519Group>::start_b(&Password::new(s), &a, &b);
                keys.push(state.finish(&theirs).map_err(|e| anyhow!("bad key exchange: {e:?}"))?);
                msgs.push(B64.encode(out));
            }
            proto::send(w, &Msg::PakeReply { msgs }).await?;
            let Msg::Confirm { macs, name } = step(r).await? else { bail!("expected confirmation") };
            // Check again: guesses may be running side by side.
            if let Some(d) = side.lockout.remaining(&side.who) {
                return deny(w, "locked", d.as_secs() + 1).await;
            }
            let hit = keys.iter().zip(&macs).find(|(k, m)| {
                B64.decode(m).is_ok_and(|m| bool::from(m.ct_eq(&mac(k, "viewer", exporter))))
            });
            match hit {
                Some((k, _)) => {
                    side.lockout.ok(&side.who);
                    proto::send(w, &Msg::Accepted { mac: B64.encode(mac(k, "host", exporter)) }).await?;
                    Ok(Admitted { name: clean_name(&name), by_password: true, control: true })
                }
                None => {
                    side.lockout.fail(&side.who);
                    let wait = side.lockout.remaining(&side.who).map_or(0, |d| d.as_secs() + 1);
                    deny(w, "password", wait).await
                }
            }
        }
        Msg::Ask { name, commit } => {
            if !side.allow_ask {
                return deny(w, "noask", 0).await;
            }
            let mine: Secret = rand::random();
            proto::send(w, &Msg::Nonce { n: B64.encode(mine) }).await?;
            let Msg::Reveal { n } = step(r).await? else { bail!("expected reveal") };
            let theirs = B64.decode(n)?;
            if B64.encode(Sha256::digest(&theirs)) != commit {
                bail!("commitment does not match");
            }
            match approve(clean_name(&name), code(exporter, &theirs, &mine)).await {
                Some(control) => {
                    proto::send(w, &Msg::Accepted { mac: String::new() }).await?;
                    Ok(Admitted { name: clean_name(&name), by_password: false, control })
                }
                None => deny(w, "declined", 0).await,
            }
        }
        _ => bail!("unexpected message"),
    }
}

pub enum Login {
    Password(String),
    Ask,
}

/// `show_code` is called with the six digits while the host decides.
pub async fn viewer<R, W>(r: &mut R, w: &mut W, exporter: &Secret, login: &Login, name: &str, show_code: impl FnOnce(String)) -> Result<()>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    proto::send(w, &Msg::Hello { version: VERSION }).await?;
    let (salt, password, ask) = match step(r).await? {
        Msg::Welcome { salt, password, ask } => (B64.decode(salt)?, password, ask),
        m => return Err(refused(m)),
    };
    match login {
        Login::Password(pw) => {
            if !password {
                bail!("That PC does not accept passwords right now. Ask for approval instead.");
            }
            let pw = pw.clone();
            let secret = tokio::task::spawn_blocking(move || hash_password(&pw, &salt)).await??;
            let (a, b) = ids();
            // The host answers once per valid password, so the same first
            // message has to be finished more than once: replay its randomness.
            let seed: [u8; 32] = rand::rngs::OsRng.gen();
            let start = || Spake2::<Ed25519Group>::start_a_with_rng(&Password::new(secret), &a, &b, rand::rngs::StdRng::from_seed(seed));
            let (_, out) = start();
            proto::send(w, &Msg::Pake { msg: B64.encode(out) }).await?;
            let msgs = match step(r).await? {
                Msg::PakeReply { msgs } if (1..=2).contains(&msgs.len()) => msgs,
                m => return Err(refused(m)),
            };
            let mut keys = vec![];
            for m in &msgs {
                keys.push(start().0.finish(&B64.decode(m)?).map_err(|e| anyhow!("bad key exchange: {e:?}"))?);
            }
            let macs = keys.iter().map(|k| B64.encode(mac(k, "viewer", exporter))).collect();
            proto::send(w, &Msg::Confirm { macs, name: name.into() }).await?;
            match step(r).await? {
                Msg::Accepted { mac: m } => {
                    let m = B64.decode(m)?;
                    if !keys.iter().any(|k| bool::from(m.ct_eq(&mac(k, "host", exporter)))) {
                        bail!("The other PC could not prove it knows the password. Do not continue.");
                    }
                    Ok(())
                }
                m => Err(refused(m)),
            }
        }
        Login::Ask => {
            if !ask {
                bail!("That PC does not accept approval requests. Use its password.");
            }
            let mine: Secret = rand::random();
            proto::send(w, &Msg::Ask { name: name.into(), commit: B64.encode(Sha256::digest(mine)) }).await?;
            let theirs = match step(r).await? {
                Msg::Nonce { n } => B64.decode(n)?,
                m => return Err(refused(m)),
            };
            proto::send(w, &Msg::Reveal { n: B64.encode(mine) }).await?;
            show_code(code(exporter, &mine, &theirs));
            let answer = tokio::time::timeout(APPROVAL_TIMEOUT + Duration::from_secs(10), proto::recv(r, MAX_AUTH));
            match answer.await.map_err(|_| anyhow!("Nobody answered the request."))?? {
                Msg::Accepted { .. } => Ok(()),
                m => Err(refused(m)),
            }
        }
    }
}

fn refused(m: Msg) -> anyhow::Error {
    let Msg::Denied { reason, wait } = m else { return anyhow!("unexpected reply from the other PC") };
    match reason.as_str() {
        "password" if wait > 0 => anyhow!("Wrong password. Too many attempts, try again in {wait} seconds."),
        "password" => anyhow!("Wrong password."),
        "locked" => anyhow!("Too many wrong passwords. Try again in {wait} seconds."),
        "declined" => anyhow!("The request was declined or not answered."),
        "version" => anyhow!("The other PC runs a different version of MLV Share. Update both."),
        "noask" => anyhow!("That PC does not accept approval requests. Use its password."),
        "nopassword" => anyhow!("That PC does not accept passwords right now."),
        other => anyhow!("The other PC refused the connection ({other})."),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn run(host_pw: &[&str], login: Login, same_channel: bool, answer: Option<bool>, lock: &Lockout) -> (Result<Admitted>, Result<()>, String, String) {
        let (a, b) = tokio::io::duplex(1 << 16);
        let (mut ar, mut aw) = tokio::io::split(a);
        let (mut br, mut bw) = tokio::io::split(b);
        let salt = [7u8; 16];
        let ex_h = [1u8; 32];
        let ex_v = if same_channel { ex_h } else { [2u8; 32] };
        let secrets = host_pw.iter().map(|p| hash_password(p, &salt).unwrap()).collect();
        let host_code = Mutex::new(String::new());
        let viewer_code = Mutex::new(String::new());
        let (h, v) = tokio::join!(
            async {
                let side = HostSide { salt: &salt, secrets, allow_ask: true, lockout: lock, who: None };
                let r = host(&mut ar, &mut aw, &ex_h, side, |_, c| { *host_code.lock() = c; async move { answer } }).await;
                drop((ar, aw));
                r
            },
            async { viewer(&mut br, &mut bw, &ex_v, &login, "Ana", |c| *viewer_code.lock() = c).await }
        );
        let codes = (host_code.lock().clone(), viewer_code.lock().clone());
        (h, v, codes.0, codes.1)
    }

    #[tokio::test]
    async fn either_password_works() {
        for pw in ["one-time", "unattended"] {
            let (h, v, ..) = run(&["one-time", "unattended"], Login::Password(pw.into()), true, None, &Lockout::default()).await;
            assert_eq!(h.unwrap().name, "Ana");
            v.unwrap();
        }
    }

    #[tokio::test]
    async fn wrong_password_locks_after_five() {
        let lock = Lockout::default();
        for _ in 0..5 {
            let (h, v, ..) = run(&["right"], Login::Password("wrong".into()), true, None, &lock).await;
            assert!(h.is_err() && v.unwrap_err().to_string().starts_with("Wrong password"));
        }
        let (h, v, ..) = run(&["right"], Login::Password("right".into()), true, None, &lock).await;
        assert!(h.is_err() && v.unwrap_err().to_string().contains("Too many"));
        assert!(lock.remaining(&Some("known pc".into())).is_none());
    }

    #[tokio::test]
    async fn right_password_through_a_middleman_fails() {
        let (h, v, ..) = run(&["right"], Login::Password("right".into()), false, None, &Lockout::default()).await;
        assert!(h.is_err() && v.is_err());
    }

    #[tokio::test]
    async fn approval_shows_same_code_and_respects_answer() {
        let (h, v, a, b) = run(&[], Login::Ask, true, Some(false), &Lockout::default()).await;
        assert!(!h.unwrap().control);
        v.unwrap();
        assert!(!a.is_empty() && a == b);
        let (h, v, a, b) = run(&[], Login::Ask, false, None, &Lockout::default()).await;
        assert!(h.is_err() && v.is_err());
        assert_ne!(a, b);
    }
}
