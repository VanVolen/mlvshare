//! Wire format. Control messages are length-prefixed JSON; video is binary.
use anyhow::{bail, Result};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

pub const ALPN: &[u8] = b"mlvshare/1";
pub const VERSION: u32 = 1;

/// First byte of every one-way stream.
pub const STREAM_VIDEO: u8 = 1;
pub const STREAM_CLIPBOARD: u8 = 2;
pub const STREAM_FILE: u8 = 3;

pub const MAX_CONTROL: usize = 1 << 20;
pub const MAX_CLIPBOARD: usize = 4 << 20;
pub const MAX_FRAME: usize = 32 << 20;

/// Bytes in front of the H.264 data: flags(1) seq(4) timestamp(8) width(2) height(2).
pub const FRAME_HEADER: usize = 17;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DisplayInfo {
    pub index: u32,
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub w: u32,
    pub h: u32,
    pub primary: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Quality {
    Smooth,
    Balanced,
    Sharp,
}

/// Viewer to host.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "camelCase")]
pub enum ToHost {
    /// Pointer position, 0..1 across the shown display.
    Move { x: f64, y: f64 },
    Button { b: u8, d: bool, x: f64, y: f64 },
    Wheel { dx: i32, dy: i32 },
    /// Hardware scan code, so the host's own keyboard layout applies.
    /// `l`: the viewer's Caps Lock (1) and Num Lock (2), so both PCs agree.
    Key {
        s: u16,
        e: bool,
        d: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        l: Option<u8>,
    },
    ReleaseAll,
    Ack { s: u32 },
    NeedKey,
    Display { i: u32 },
    Quality { q: Quality, fps: u32 },
    GetFiles,
}

/// Host to viewer.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "camelCase")]
pub enum ToViewer {
    Info { name: String, displays: Vec<DisplayInfo>, display: u32, control: bool, clipboard: bool, files: bool },
    Cursor { w: u32, h: u32, hx: u32, hy: u32, png: String },
    Pos { x: f64, y: f64, v: bool },
    /// "ok", "secure" (Windows security prompt on screen) or "nodisplay".
    Status { s: String },
    #[serde(rename_all = "camelCase")]
    Stat { fps: u32, kbps: u32, encode_ms: f32, latency_ms: f32, encoder: String },
    Notice { text: String },
}

pub async fn send<W: AsyncWrite + Unpin, T: Serialize>(w: &mut W, msg: &T) -> Result<()> {
    let body = serde_json::to_vec(msg)?;
    let mut buf = Vec::with_capacity(body.len() + 4);
    buf.extend_from_slice(&(body.len() as u32).to_le_bytes());
    buf.extend_from_slice(&body);
    w.write_all(&buf).await?;
    Ok(())
}

pub async fn recv<R: AsyncRead + Unpin, T: DeserializeOwned>(r: &mut R, max: usize) -> Result<T> {
    let body = recv_bytes(r, max).await?;
    Ok(serde_json::from_slice(&body)?)
}

pub async fn recv_bytes<R: AsyncRead + Unpin>(r: &mut R, max: usize) -> Result<Vec<u8>> {
    let len = r.read_u32_le().await? as usize;
    if len > max {
        bail!("message too large ({len} bytes)");
    }
    let mut body = vec![0; len];
    r.read_exact(&mut body).await?;
    Ok(body)
}
