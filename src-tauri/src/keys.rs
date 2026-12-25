//! Windows keeps some shortcuts (Win, Alt+Tab, Ctrl+Esc, ...) for itself.
//! While a session window has the focus, this hook sends them to the other PC.
use mlvshare_core::proto::ToHost;
use mlvshare_core::viewer::Session;
use parking_lot::Mutex;
use std::sync::{Arc, OnceLock};
use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

struct Grab {
    session: Arc<Session>,
    win: bool,
    /// Keys taken from Windows; their release belongs to us as well.
    held: Vec<u32>,
}

static GRAB: Mutex<Option<Grab>> = Mutex::new(None);

pub fn grab(session: Arc<Session>) {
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
    *GRAB.lock() = Some(Grab { session, win: false, held: vec![] });
}

/// Only if this session has the keys; another window may have them by now.
pub fn release(session: &Arc<Session>) {
    let mut slot = GRAB.lock();
    if slot.as_ref().is_some_and(|g| Arc::ptr_eq(&g.session, session)) {
        *slot = None;
        session.send(ToHost::ReleaseAll);
    }
}

unsafe extern "system" fn hook(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let k = &*(lp.0 as *const KBDLLHOOKSTRUCT);
        // Injected keys come from another remote session; passing them on
        // could bounce them between two PCs forever.
        if !k.flags.contains(LLKHF_INJECTED) && take(k, matches!(wp.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN)) {
            return LRESULT(1);
        }
    }
    CallNextHookEx(None, code, wp, lp)
}

fn take(k: &KBDLLHOOKSTRUCT, down: bool) -> bool {
    let mut slot = GRAB.lock();
    let Some(g) = slot.as_mut() else { return false };
    let vk = VIRTUAL_KEY(k.vkCode as u16);
    let alt = k.flags.contains(LLKHF_ALTDOWN);
    let ctrl = unsafe { GetAsyncKeyState(VK_CONTROL.0 as i32) } < 0;
    let is_win = vk == VK_LWIN || vk == VK_RWIN;
    let special = is_win || g.win || vk == VK_SNAPSHOT || (alt && [VK_TAB, VK_ESCAPE, VK_F4, VK_SPACE].contains(&vk)) || (ctrl && vk == VK_ESCAPE);
    if down {
        if !special {
            return false;
        }
        if !g.held.contains(&k.vkCode) {
            g.held.push(k.vkCode);
        }
    } else {
        let Some(i) = g.held.iter().position(|v| *v == k.vkCode) else { return false };
        g.held.remove(i);
    }
    if is_win {
        g.win = down;
    }
    g.session.send(ToHost::Key { s: k.scanCode as u16, e: k.flags.contains(LLKHF_EXTENDED), d: down });
    true
}
