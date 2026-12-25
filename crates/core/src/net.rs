//! Network identity and finding other PCs.
//!
//! Connections are QUIC (TLS 1.3) between the two PCs' public keys. On the
//! same network they are always direct. Over the internet iroh tries to open
//! a direct path through both routers and falls back to a relay, which only
//! ever sees encrypted packets.
use crate::config::{parse_number, Config};
use crate::discovery::{self, Found};
use crate::proto::ALPN;
use anyhow::{bail, Context, Result};
use futures_util::StreamExt;
use iroh::address_lookup::{AddrFilter, AddressLookup, EndpointData, PkarrPublisher, PkarrResolver, UserData};
use iroh::endpoint::{presets, Connection, PortmapperConfig, QuicTransportConfig, VarInt};
use iroh::{Endpoint, EndpointAddr, EndpointId, RelayMode, RelayUrl, SecretKey, TransportAddr, Watcher};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

/// Fixed so firewalls and routers can be configured; any free port otherwise.
pub const QUIC_PORT: u16 = 47778;

pub struct Net {
    pub endpoint: Endpoint,
    pub internet: bool,
    _publish: Option<tokio::task::JoinHandle<()>>,
}

/// The nine-digit address is a phone-book entry: it names a key pair everyone
/// can derive, under which the PC publishes its real key. A forged entry leads
/// nowhere, because the password check covers the encrypted channel itself.
fn number_key(number: &str) -> Result<SecretKey> {
    let mut out = [0; 32];
    let params = argon2::Params::new(64 * 1024, 3, 1, Some(32)).map_err(|e| anyhow::anyhow!("{e}"))?;
    argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params)
        .hash_password_into(number.as_bytes(), b"mlvshare/address/v1", &mut out)
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    Ok(SecretKey::from_bytes(&out))
}

fn transport() -> QuicTransportConfig {
    QuicTransportConfig::builder()
        .max_idle_timeout(Some(Duration::from_secs(12).try_into().expect("valid")))
        .keep_alive_interval(Duration::from_secs(2))
        .stream_receive_window(VarInt::from_u32(16 << 20))
        .receive_window(VarInt::from_u32(48 << 20))
        .send_window(16 << 20)
        .max_concurrent_uni_streams(VarInt::from_u32(64))
        .max_concurrent_bidi_streams(VarInt::from_u32(2))
        .build()
}

impl Net {
    pub async fn start(cfg: &Config) -> Result<Self> {
        let s = &cfg.settings;
        let relay = match s.relay_url.trim() {
            "" => None,
            u => Some(u.parse::<RelayUrl>().context("The relay address in the settings is not valid.")?),
        };
        let build = |fixed: bool| -> Result<iroh::endpoint::Builder> {
            let mut b = if s.internet { Endpoint::builder(presets::N0) } else { Endpoint::builder(presets::Minimal) };
            b = b.secret_key(SecretKey::from_bytes(&cfg.secret_key()?)).alpns(vec![ALPN.to_vec()]).transport_config(transport());
            b = match (&relay, s.internet) {
                (_, false) => b.relay_mode(RelayMode::Disabled),
                (Some(r), true) => b.relay_mode(RelayMode::custom([r.clone()])),
                (None, true) => b,
            };
            if !(s.internet && s.open_router_port) {
                b = b.portmapper_config(PortmapperConfig::Disabled);
            }
            // For testing the relay on a network where direct paths work.
            if std::env::var_os("MLVSHARE_RELAY_ONLY").is_some() {
                return Ok(b.clear_ip_transports());
            }
            if fixed {
                b = b
                    .clear_ip_transports()
                    .bind_addr(SocketAddr::from((Ipv4Addr::UNSPECIFIED, QUIC_PORT)))?
                    .bind_addr_with_opts(SocketAddr::from((Ipv6Addr::UNSPECIFIED, QUIC_PORT)), iroh::endpoint::BindOpts::default().set_is_required(false))?;
            }
            Ok(b)
        };
        let endpoint = match build(true)?.bind().await {
            Ok(e) => e,
            Err(e) => {
                tracing::info!("port {QUIC_PORT} not available, using another: {e:#}");
                build(false)?.bind().await?
            }
        };
        let publish = if s.internet && s.hosting {
            let ep = endpoint.clone();
            let number = cfg.address.clone();
            let with_ip = s.open_router_port;
            Some(tokio::spawn(async move {
                if let Err(e) = publish_number(ep, number, with_ip).await {
                    tracing::warn!("address not published: {e:#}");
                }
            }))
        } else {
            None
        };
        Ok(Self { endpoint, internet: s.internet, _publish: publish })
    }

    pub fn port(&self) -> u16 {
        self.endpoint.bound_sockets().iter().find(|s| s.is_ipv4()).map_or(QUIC_PORT, |s| s.port())
    }

    /// Connected to a relay, so reachable from other networks.
    pub fn online(&self) -> bool {
        self.internet && self.endpoint.home_relay_status().get().iter().any(|s| s.is_connected())
    }

    pub async fn connect(&self, address: &str) -> Result<Connection> {
        let addr = self.find(address).await?;
        if addr.id == self.endpoint.id() {
            bail!("That is this PC's own address.");
        }
        let c = tokio::time::timeout(Duration::from_secs(15), self.endpoint.connect(addr, ALPN)).await;
        c.ok().and_then(|r| r.map_err(|e| tracing::info!("connect: {e:#}")).ok())
            .context("That PC is not reachable. Check that it is on, awake and has MLV Share open.")
    }

    async fn find(&self, address: &str) -> Result<EndpointAddr> {
        let address = address.trim();
        let direct = |f: &Found| -> Result<EndpointAddr> {
            Ok(EndpointAddr::new(f.beacon.key.parse::<EndpointId>()?).with_ip_addr(SocketAddr::new(f.ip, f.beacon.port)))
        };
        let Some(number) = parse_number(address) else {
            if address.is_empty() || address.contains(char::is_whitespace) {
                bail!("Enter a 9-digit address, an IP address or a PC name.");
            }
            return direct(&discovery::ask(address).await?);
        };
        // The local network answers within milliseconds; the lookup runs alongside.
        let lan = async {
            let found = discovery::scan(Duration::from_millis(900), Some(&number)).await.unwrap_or_default();
            found.iter().find(|f| f.beacon.address == number).and_then(|f| direct(f).ok())
        };
        let wan = async {
            if !self.internet {
                return None;
            }
            match tokio::time::timeout(Duration::from_secs(8), self.look_up(&number)).await {
                Ok(Ok(a)) => Some(a),
                Ok(Err(e)) => {
                    tracing::info!("lookup of address failed: {e:#}");
                    None
                }
                Err(_) => None,
            }
        };
        tokio::pin!(lan, wan);
        let hit = tokio::select! {
            l = &mut lan => match l { Some(a) => Some(a), None => wan.await },
            w = &mut wan => match lan.await { Some(a) => Some(a), None => w },
        };
        hit.context(if self.internet {
            "No PC with this address was found. Check the number and that MLV Share is open there."
        } else {
            "No PC with this address was found on this network. Internet access is turned off in Settings."
        })
    }

    async fn look_up(&self, number: &str) -> Result<EndpointAddr> {
        let n = number.to_string();
        let key = tokio::task::spawn_blocking(move || number_key(&n)).await??.public();
        let r = PkarrResolver::n0_dns().dns_resolver(self.endpoint.dns_resolver()?.clone()).build(self.endpoint.tls_config().clone());
        let item = r.resolve(key).context("no resolver")?.next().await.context("no entry")??;
        let id: EndpointId = item.user_data().context("entry without key")?.to_string().parse()?;
        Ok(EndpointAddr::from_parts(id, item.addrs().cloned()))
    }
}

/// Keeps the phone-book entry current. It holds this PC's public key and its
/// relay, never a name. The public IP is added only when the user chose to
/// open a port in the router, which makes the address work without a relay.
async fn publish_number(ep: Endpoint, number: String, with_ip: bool) -> Result<()> {
    let key = tokio::task::spawn_blocking(move || number_key(&number)).await??;
    let p = PkarrPublisher::n0_dns()
        .addr_filter(AddrFilter::unfiltered())
        .dns_resolver(ep.dns_resolver()?.clone())
        .build(key, ep.tls_config().clone());
    let me: UserData = ep.id().to_string().parse()?;
    let mut addrs = ep.watch_addr().stream();
    let mut last = None;
    while let Some(a) = addrs.next().await {
        let places: Vec<TransportAddr> = a
            .addrs
            .iter()
            .filter(|a| match a {
                TransportAddr::Relay(_) => true,
                TransportAddr::Ip(ip) => with_ip && is_public(ip.ip()),
                _ => false,
            })
            .cloned()
            .collect();
        if !places.is_empty() && last.as_ref() != Some(&places) {
            p.update_endpoint_data(&EndpointData::new(places.clone()).with_user_data(me.clone()));
            last = Some(places);
        }
    }
    Ok(())
}

fn is_public(ip: std::net::IpAddr) -> bool {
    match ip {
        std::net::IpAddr::V4(v) => {
            let shared = v.octets()[0] == 100 && (64..128).contains(&v.octets()[1]);
            !(v.is_private() || v.is_loopback() || v.is_link_local() || v.is_unspecified() || shared)
        }
        std::net::IpAddr::V6(v) => v.segments()[0] & 0xe000 == 0x2000,
    }
}

impl Drop for Net {
    fn drop(&mut self) {
        if let Some(t) = &self._publish {
            t.abort();
        }
    }
}

/// (goes through a relay, round trip in ms) of the path in use.
pub fn path_info(c: &Connection) -> (bool, f32) {
    let paths = c.paths();
    let p = paths.iter().find(|p| p.is_selected());
    match p {
        Some(p) => (p.is_relay(), p.rtt().as_secs_f32() * 1000.0),
        None => (false, 0.0),
    }
}

/// Both ends of one connection get the same value, nobody else can.
pub fn exporter(c: &Connection) -> Result<[u8; 32]> {
    let mut out = [0; 32];
    c.export_keying_material(&mut out, b"EXPORTER-mlvshare-auth", b"").map_err(|e| anyhow::anyhow!("{e:?}"))?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    #[test]
    fn number_key_is_stable() {
        let a = super::number_key("482193775").unwrap().public();
        assert_eq!(a, super::number_key("482193775").unwrap().public());
        assert!(super::is_public("49.13.207.244".parse().unwrap()));
        assert!(!super::is_public("100.64.3.1".parse().unwrap()) && !super::is_public("fe80::1".parse().unwrap()));
        assert_ne!(a, super::number_key("482193776").unwrap().public());
    }
}
