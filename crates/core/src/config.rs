//! Settings and identity, one JSON file in the user's profile.
use crate::auth::{self, Secret};
use anyhow::Result;
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use rand::Rng;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub device_name: String,
    /// Let other PCs connect to this one at all.
    pub hosting: bool,
    pub allow_ask: bool,
    pub allow_control: bool,
    pub allow_clipboard: bool,
    pub allow_files: bool,
    /// Reachable by address from other networks (uses relay servers).
    pub internet: bool,
    /// Show up in the list of PCs on the same network.
    pub discoverable: bool,
    /// Ask the router to open a port (UPnP / NAT-PMP).
    pub open_router_port: bool,
    /// Own relay server; empty means the public ones.
    pub relay_url: String,
    pub theme: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            device_name: std::env::var("COMPUTERNAME").unwrap_or_else(|_| "My PC".into()),
            hosting: true,
            allow_ask: true,
            allow_control: true,
            allow_clipboard: true,
            allow_files: true,
            internet: true,
            discoverable: true,
            open_router_port: false,
            relay_url: String::new(),
            theme: "system".into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Recent {
    pub address: String,
    pub name: String,
    /// The PC's key the first time we connected.
    pub key: String,
    pub last: u64,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Config {
    /// Private key of this PC's network identity.
    secret_key: String,
    /// Nine digits.
    pub address: String,
    salt: String,
    /// Argon2id hash of the permanent password, if one is set.
    unattended: Option<String>,
    #[serde(default)]
    pub known_viewers: Vec<String>,
    #[serde(default)]
    pub recents: Vec<Recent>,
    #[serde(default)]
    pub settings: Settings,
    #[serde(skip)]
    path: PathBuf,
}

impl Config {
    pub fn load(dir: &Path) -> Result<Self> {
        std::fs::create_dir_all(dir)?;
        let path = dir.join("config.json");
        if let Ok(text) = std::fs::read(&path) {
            match serde_json::from_slice::<Config>(&text) {
                Ok(mut c) => {
                    c.path = path;
                    return Ok(c);
                }
                Err(e) => {
                    tracing::warn!("config.json unreadable, starting fresh: {e}");
                    let _ = std::fs::rename(&path, dir.join("config.broken.json"));
                }
            }
        }
        let mut rng = rand::rngs::OsRng;
        let c = Config {
            secret_key: B64.encode(rng.gen::<[u8; 32]>()),
            address: rng.gen_range(100_000_000u32..1_000_000_000).to_string(),
            salt: B64.encode(rng.gen::<[u8; 16]>()),
            unattended: None,
            known_viewers: vec![],
            recents: vec![],
            settings: Settings::default(),
            path,
        };
        c.save()?;
        Ok(c)
    }

    pub fn save(&self) -> Result<()> {
        let tmp = self.path.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(&tmp, &self.path)?;
        Ok(())
    }

    pub fn secret_key(&self) -> Result<[u8; 32]> {
        Ok(B64.decode(&self.secret_key)?.try_into().map_err(|_| anyhow::anyhow!("bad key in config.json"))?)
    }
    pub fn salt(&self) -> Vec<u8> {
        B64.decode(&self.salt).unwrap_or_default()
    }
    pub fn unattended(&self) -> Option<Secret> {
        B64.decode(self.unattended.as_ref()?).ok()?.try_into().ok()
    }
    pub fn has_unattended(&self) -> bool {
        self.unattended.is_some()
    }
    pub fn set_unattended(&mut self, password: Option<&str>) -> Result<()> {
        self.unattended = match password {
            Some(p) => Some(B64.encode(auth::hash_password(p, &self.salt())?)),
            None => None,
        };
        self.save()
    }

    pub fn remember(&mut self, address: &str, name: &str, key: &str) -> Result<()> {
        let last = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_millis() as u64;
        self.recents.retain(|r| r.address != address);
        self.recents.insert(0, Recent { address: address.into(), name: name.into(), key: key.into(), last });
        self.recents.truncate(24);
        self.save()
    }
}

/// "482 193 775", "482193775" and "482-193-775" are the same address.
pub fn parse_number(s: &str) -> Option<String> {
    if s.contains('.') || s.contains(':') {
        return None;
    }
    let d: String = s.chars().filter(|c| !c.is_whitespace() && *c != '-').collect();
    (d.len() == 9 && d.bytes().all(|b| b.is_ascii_digit())).then_some(d)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn numbers() {
        assert_eq!(parse_number(" 482 193-775 ").as_deref(), Some("482193775"));
        assert_eq!(parse_number("192.168.1.20"), None);
        assert_eq!(parse_number("office-pc"), None);
    }
    #[test]
    fn survives_reload() {
        let dir = std::env::temp_dir().join(format!("mlvshare-test-{}", rand::random::<u32>()));
        let mut c = Config::load(&dir).unwrap();
        c.set_unattended(Some("correct horse")).unwrap();
        let d = Config::load(&dir).unwrap();
        assert_eq!(c.address, d.address);
        assert_eq!(d.unattended().unwrap(), auth::hash_password("correct horse", &d.salt()).unwrap());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
