//! File transfer, one QUIC stream per file.
use crate::proto::{self, STREAM_FILE};
use anyhow::{bail, Context, Result};
use iroh::endpoint::{Connection, RecvStream};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[derive(Serialize, Deserialize)]
struct Head {
    name: String,
    size: u64,
}

pub fn inbox() -> PathBuf {
    let home = std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_default();
    home.join("Downloads").join("MLV Share")
}

/// Only the last path part, without anything Windows would treat specially.
pub fn safe_name(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or("");
    let s: String = base.chars().map(|c| if c.is_control() || "<>:\"|?*".contains(c) { '_' } else { c }).take(180).collect();
    let s = s.trim_matches(|c| c == '.' || c == ' ').to_string();
    let stem = s.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
    let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
        || (stem.chars().count() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT")) && !stem.ends_with(|c: char| c.is_ascii_alphabetic()));
    if s.is_empty() || device { format!("_{s}") } else { s }
}

fn free_path(dir: &Path, name: &str) -> PathBuf {
    let p = Path::new(name);
    let stem = p.file_stem().unwrap_or_default().to_string_lossy().to_string();
    let ext = p.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    (0..).map(|i| dir.join(if i == 0 { name.to_string() } else { format!("{stem} ({i}){ext}") })).find(|p| !p.exists()).unwrap()
}

/// Returns the sent file's name.
pub async fn send(conn: &Connection, path: &Path) -> Result<String> {
    let name = path.file_name().context("no file name")?.to_string_lossy().to_string();
    let mut f = tokio::fs::File::open(path).await.with_context(|| format!("open {name}"))?;
    let meta = f.metadata().await?;
    if !meta.is_file() {
        bail!("{name} is a folder. Zip it first.");
    }
    let mut s = conn.open_uni().await?;
    let _ = s.set_priority(-5); // never slow the picture down
    s.write_all(&[STREAM_FILE]).await?;
    proto::send(&mut s, &Head { name: name.clone(), size: meta.len() }).await?;
    let mut buf = vec![0; 128 << 10];
    loop {
        let n = f.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        s.write_all(&buf[..n]).await?;
    }
    s.finish()?;
    // Wait until the other side has everything.
    if s.stopped().await?.is_some() {
        bail!("The other PC did not accept {name}.");
    }
    Ok(name)
}

/// The stream's type byte has been read already.
pub async fn receive(mut s: RecvStream, dir: &Path) -> Result<PathBuf> {
    let head: Head = proto::recv(&mut s, 4096).await?;
    tokio::fs::create_dir_all(dir).await?;
    let name = safe_name(&head.name);
    let part = dir.join(format!("{name}.{:08x}.part", rand::random::<u32>()));
    let r = async {
        let mut f = tokio::fs::File::create_new(&part).await?;
        let n = tokio::io::copy(&mut (&mut s).take(head.size), &mut f).await?;
        f.flush().await?;
        if n != head.size {
            bail!("transfer of {name} was cut off");
        }
        Ok(())
    }
    .await;
    if let Err(e) = r {
        let _ = tokio::fs::remove_file(&part).await;
        return Err(e);
    }
    let to = free_path(dir, &name);
    tokio::fs::rename(&part, &to).await?;
    // Read the end marker so the sender knows it arrived.
    let _ = s.read(&mut [0; 1]).await;
    Ok(to)
}

#[cfg(test)]
mod tests {
    use super::safe_name;
    #[test]
    fn names_cannot_escape() {
        assert_eq!(safe_name("..\\..\\Windows\\evil.exe"), "evil.exe");
        assert_eq!(safe_name("C:/x/../"), "_");
        assert_eq!(safe_name("a:b.txt"), "a_b.txt");
        assert_eq!(safe_name("con.txt"), "_con.txt");
        assert_eq!(safe_name("COM1"), "_COM1");
        assert_eq!(safe_name("Command.txt"), "Command.txt");
        assert_eq!(safe_name("ponuda šator.pdf"), "ponuda šator.pdf");
    }
}
