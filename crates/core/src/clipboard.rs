//! Keeps text on both clipboards the same while a session is open.
use parking_lot::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use windows::core::w;
use windows::Win32::System::DataExchange::{GetClipboardSequenceNumber, IsClipboardFormatAvailable, RegisterClipboardFormatW};

pub struct ClipSync {
    stop: Arc<AtomicBool>,
    last: Arc<Mutex<String>>,
}

impl ClipSync {
    /// `copied` runs for every new text copied here after this call.
    pub fn start(copied: impl Fn(String) + Send + 'static) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let last = Arc::new(Mutex::new(String::new()));
        let (s, l) = (stop.clone(), last.clone());
        // What is already on the clipboard stays private.
        let mut seq = unsafe { GetClipboardSequenceNumber() };
        let _ = std::thread::Builder::new().name("clipboard".into()).spawn(move || {
            // Password managers mark their copies with this format.
            let private = unsafe { RegisterClipboardFormatW(w!("ExcludeClipboardContentFromMonitorProcessing")) };
            while !s.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(200));
                let now = unsafe { GetClipboardSequenceNumber() };
                if now == seq {
                    continue;
                }
                seq = now;
                if unsafe { IsClipboardFormatAvailable(private) }.is_ok() {
                    continue;
                }
                let Ok(text) = arboard::Clipboard::new().and_then(|mut c| c.get_text()) else { continue };
                if text.is_empty() || text.len() > crate::proto::MAX_CLIPBOARD {
                    continue;
                }
                {
                    let mut last = l.lock();
                    if *last == text {
                        continue;
                    }
                    *last = text.clone();
                }
                copied(text);
            }
        });
        Self { stop, last }
    }

    pub fn set(&self, text: String) {
        *self.last.lock() = text.clone();
        if let Err(e) = arboard::Clipboard::new().and_then(|mut c| c.set_text(text)) {
            tracing::debug!("clipboard: {e}");
        }
    }
}

impl Drop for ClipSync {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Files the user copied in Explorer.
pub fn copied_files() -> Vec<std::path::PathBuf> {
    arboard::Clipboard::new().and_then(|mut c| c.get().file_list()).unwrap_or_default()
}
