//! While a session window is in front and controls the other PC, every key
//! goes there: Windows would otherwise act on Win+D, Alt+Tab and the like
//! here. The page's own key events are only the fallback without this hook.
use mlvshare_core::input::{locks, INJECTED};
use mlvshare_core::proto::ToHost;
use mlvshare_core::viewer::Session;
use parking_lot::Mutex;
use std::sync::{Arc, OnceLock};
use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

struct Grabs {
    /// Windows that take the keys while in front.
    windows: Vec<(isize, Arc<Session>)>,
    /// Keys taken from Windows, and the window they went to. Their release
    /// belongs there as well.
    held: Vec<u32>,
    to: isize,
}

static GRABS: Mutex<Grabs> = Mutex::new(Grabs { windows: vec![], held: vec![], to: 0 });

impl Grabs {
    fn session(&self, window: isize) -> Option<&Arc<Session>> {
        self.windows.iter().find(|w| w.0 == window).map(|w| &w.1)
    }
    fn let_go(&mut self) {
        if !self.held.is_empty() {
            self.held.clear();
            if let Some(s) = self.session(self.to) {
                s.send(ToHost::ReleaseAll);
            }
        }
    }
}

pub fn set(window: isize, session: &Arc<Session>, on: bool) {
    static THREAD: OnceLock<()> = OnceLock::new();
    THREAD.get_or_init(|| {
        std::thread::spawn(|| unsafe {
            if let Err(e) = SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook), None, 0) {
                tracing::warn!("system shortcuts stay local: {e}");
                return;
            }
            let mut m = MSG::default();
            while GetMessageW(&mut m, None, 0, 0).as_bool() {}
        });
    });
    let mut g = GRABS.lock();
    if g.to == window {
        g.let_go();
    }
    g.windows.retain(|w| w.0 != window);
    if on {
        g.windows.push((window, session.clone()));
    }
}

/// The window lost the focus.
pub fn blur(window: isize) {
    let mut g = GRABS.lock();
    if g.to == window {
        g.let_go();
    }
}

unsafe extern "system" fn hook(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let k = &*(lp.0 as *const KBDLLHOOKSTRUCT);
        // Keys played by MLV Share itself came from another PC; passing them
        // on could bounce them between two PCs forever.
        if k.dwExtraInfo != INJECTED && take(k, matches!(wp.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN)) {
            return LRESULT(1);
        }
    }
    CallNextHookEx(None, code, wp, lp)
}

fn take(k: &KBDLLHOOKSTRUCT, down: bool) -> bool {
    let mut g = GRABS.lock();
    if g.windows.is_empty() {
        return false;
    }
    let front = unsafe { GetForegroundWindow() }.0 as isize;
    if g.to != front {
        g.let_go();
        g.to = front;
    }
    let Some(session) = g.session(front).cloned() else { return false };
    // Windows adds a left Ctrl of its own to AltGr; the other PC will too.
    if k.scanCode == 0x21D {
        return true;
    }
    let extended = k.flags.contains(LLKHF_EXTENDED);
    let vk = VIRTUAL_KEY(k.vkCode as u16);
    let key = ToHost::Key { s: k.scanCode as u16 & 0xFF, e: extended, d: down, l: None };
    // Lock keys switch here too, so both PCs and the keyboard lights agree.
    if [VK_CAPITAL, VK_NUMLOCK, VK_SCROLL].contains(&vk) {
        session.send(key);
        return false;
    }
    let held = |vk: VIRTUAL_KEY| g.held.contains(&(vk.0 as u32));
    // Ctrl+Alt+Del always belongs to this PC, whose security screen also
    // swallows the releases.
    if down && vk == VK_DELETE && (held(VK_LCONTROL) || held(VK_RCONTROL)) && (held(VK_LMENU) || held(VK_RMENU)) {
        g.let_go();
        return false;
    }
    if down {
        if !g.held.contains(&k.vkCode) {
            g.held.push(k.vkCode);
        }
    } else {
        // Pressed before this window came to the front: not ours.
        let Some(i) = g.held.iter().position(|v| *v == k.vkCode) else { return false };
        g.held.remove(i);
    }
    let ToHost::Key { s, e, d, .. } = key else { return false };
    session.send(ToHost::Key { s, e, d, l: Some(locks()) });
    true
}
