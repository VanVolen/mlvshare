//! MLV Share core: everything except the window itself.
//!
//! host side:   capture -> encoder -> stream -> QUIC
//! viewer side: QUIC -> bridge (loopback WebSocket) -> WebCodecs in the window
pub mod auth;
pub mod capture;
pub mod clipboard;
pub mod config;
pub mod cursor;
pub mod discovery;
pub mod encoder;
pub mod files;
pub mod host;
pub mod input;
pub mod net;
pub mod node;
pub mod proto;
pub mod stream;
pub mod viewer;

use std::sync::OnceLock;
use std::time::Instant;

/// Microseconds since this process started. Only ever compared with itself.
pub fn now_us() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_micros() as u64
}
