//! Plays the viewer's mouse and keyboard on this PC. Everything still held
//! down is released when the session ends.
use crate::proto::DisplayInfo;
use std::collections::HashSet;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::Foundation::{CloseHandle, HWND, POINT};
use windows::Win32::Security::{GetTokenInformation, TokenElevation, TOKEN_ELEVATION, TOKEN_QUERY};
use windows::Win32::System::Threading::{OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION};
use windows::Win32::UI::Shell::IsUserAnAdmin;
use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, GetForegroundWindow, GetSystemMetrics, GetWindowThreadProcessId, WindowFromPoint, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN};

/// Marks what this program plays, to tell it from real input.
pub const INJECTED: usize = 0x4D4C_5653;

/// Caps Lock (1) and Num Lock (2) on this PC.
pub fn locks() -> u8 {
    let on = |k: VIRTUAL_KEY| unsafe { GetKeyState(k.0 as i32) } as u8 & 1;
    on(VK_CAPITAL) | on(VK_NUMLOCK) << 1
}

/// Windows drops input for a program running as administrator unless this one
/// does too. `mouse`: the window under the pointer, otherwise the active one.
pub fn blocked(mouse: bool) -> bool {
    unsafe {
        if IsUserAnAdmin().as_bool() {
            return false;
        }
        let w = if mouse {
            let mut p = POINT::default();
            let _ = GetCursorPos(&mut p);
            WindowFromPoint(p)
        } else {
            GetForegroundWindow()
        };
        w != HWND::default() && elevated(w)
    }
}

unsafe fn elevated(w: HWND) -> bool {
    let mut pid = 0;
    GetWindowThreadProcessId(w, Some(&mut pid));
    let Ok(p) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return false };
    let mut token = Default::default();
    let opened = OpenProcessToken(p, TOKEN_QUERY, &mut token);
    let _ = CloseHandle(p);
    // Asking an administrator's program is itself refused.
    if opened.is_err() {
        return true;
    }
    let mut e = TOKEN_ELEVATION::default();
    let mut n = 0;
    let r = GetTokenInformation(token, TokenElevation, Some((&raw mut e).cast()), size_of::<TOKEN_ELEVATION>() as u32, &mut n);
    let _ = CloseHandle(token);
    r.is_ok() && e.TokenIsElevated != 0
}

#[derive(Default)]
pub struct Injector {
    keys: HashSet<(u16, bool)>,
    buttons: HashSet<u8>,
}

/// For tests: write down the input instead of playing it.
fn dry() -> bool {
    static DRY: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *DRY.get_or_init(|| std::env::var_os("MLVSHARE_DRY").is_some())
}

fn send(i: INPUT) {
    if dry() {
        if i.r#type == INPUT_KEYBOARD {
            let k = unsafe { i.Anonymous.ki };
            tracing::info!("dry key {:x} {}{}", k.wScan, if k.dwFlags.contains(KEYEVENTF_EXTENDEDKEY) { "ext " } else { "" }, if k.dwFlags.contains(KEYEVENTF_KEYUP) { "up" } else { "down" });
        }
        return;
    }
    unsafe { SendInput(&[i], std::mem::size_of::<INPUT>() as i32) };
}

fn mouse(dx: i32, dy: i32, data: i32, flags: MOUSE_EVENT_FLAGS) {
    send(INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 { mi: MOUSEINPUT { dx, dy, mouseData: data as u32, dwFlags: flags, time: 0, dwExtraInfo: INJECTED } },
    });
}

/// Position on one display to SendInput's 0..65535 across all displays.
fn absolute(d: &DisplayInfo, x: f64, y: f64, virt: (i32, i32, i32, i32)) -> (i32, i32) {
    let clamp = |v: f64| if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
    let px = d.x as f64 + (clamp(x) * d.w as f64).min(d.w as f64 - 1.0).floor();
    let py = d.y as f64 + (clamp(y) * d.h as f64).min(d.h as f64 - 1.0).floor();
    let (vx, vy, vw, vh) = virt;
    let to = |p: f64, o: i32, s: i32| (((p - o as f64 + 0.5) * 65536.0 / s.max(1) as f64) as i32).clamp(0, 65535);
    (to(px, vx, vw), to(py, vy, vh))
}

impl Injector {
    pub fn moved(&self, d: &DisplayInfo, x: f64, y: f64) {
        let virt = unsafe {
            (GetSystemMetrics(SM_XVIRTUALSCREEN), GetSystemMetrics(SM_YVIRTUALSCREEN), GetSystemMetrics(SM_CXVIRTUALSCREEN), GetSystemMetrics(SM_CYVIRTUALSCREEN))
        };
        let (ax, ay) = absolute(d, x, y, virt);
        mouse(ax, ay, 0, MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK);
    }

    /// 0 left, 1 middle, 2 right, 3 back, 4 forward (as in the browser).
    pub fn button(&mut self, b: u8, down: bool) {
        // The host may have swapped buttons; SendInput wants physical ones.
        let swapped = unsafe { GetSystemMetrics(windows::Win32::UI::WindowsAndMessaging::SM_SWAPBUTTON) } != 0;
        let phys = match (b, swapped) {
            (0, true) => 2,
            (2, true) => 0,
            (b, _) => b,
        };
        let (flags, data) = match (phys, down) {
            (0, true) => (MOUSEEVENTF_LEFTDOWN, 0),
            (0, false) => (MOUSEEVENTF_LEFTUP, 0),
            (1, true) => (MOUSEEVENTF_MIDDLEDOWN, 0),
            (1, false) => (MOUSEEVENTF_MIDDLEUP, 0),
            (2, true) => (MOUSEEVENTF_RIGHTDOWN, 0),
            (2, false) => (MOUSEEVENTF_RIGHTUP, 0),
            (3 | 4, true) => (MOUSEEVENTF_XDOWN, phys as i32 - 2),
            (3 | 4, false) => (MOUSEEVENTF_XUP, phys as i32 - 2),
            _ => return,
        };
        if down {
            self.buttons.insert(b);
        } else if !self.buttons.remove(&b) {
            return;
        }
        mouse(0, 0, data, flags);
    }

    pub fn wheel(&self, dx: i32, dy: i32) {
        let c = |v: i32| v.clamp(-2400, 2400);
        if dy != 0 {
            mouse(0, 0, c(dy), MOUSEEVENTF_WHEEL);
        }
        if dx != 0 {
            mouse(0, 0, c(dx), MOUSEEVENTF_HWHEEL);
        }
    }

    /// Switches Caps Lock or Num Lock if the viewer's differs and this key
    /// depends on it.
    pub fn match_locks(&mut self, scan: u16, extended: bool, want: u8) {
        let (bit, lock) = match scan {
            0x47..=0x53 if !extended => (2, (0x45, true)),
            _ => (1, (0x3A, false)),
        };
        if (locks() ^ want) & bit != 0 {
            self.key(lock.0, lock.1, true);
            self.key(lock.0, lock.1, false);
        }
    }

    /// Win+L: the lock screen cannot be shared, so nobody could get back in.
    pub fn would_lock(&self, scan: u16) -> bool {
        scan == 0x26 && (self.keys.contains(&(0x5B, true)) || self.keys.contains(&(0x5C, true)))
    }

    pub fn key(&mut self, scan: u16, extended: bool, down: bool) {
        if scan == 0 || scan > 0xFF {
            return;
        }
        if down {
            self.keys.insert((scan, extended));
        } else if !self.keys.remove(&(scan, extended)) {
            return;
        }
        let mut flags = KEYEVENTF_SCANCODE;
        // Num Lock arrives as extended 0x45 and Pause as plain; SendInput has
        // them the other way round.
        if extended != (scan == 0x45) {
            flags |= KEYEVENTF_EXTENDEDKEY;
        }
        if !down {
            flags |= KEYEVENTF_KEYUP;
        }
        send(INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VIRTUAL_KEY(0), wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: INJECTED } } });
    }

    pub fn release_all(&mut self) {
        for (s, e) in self.keys.clone() {
            self.key(s, e, false);
        }
        for b in self.buttons.clone() {
            self.button(b, false);
        }
    }
}

impl Drop for Injector {
    fn drop(&mut self) {
        self.release_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lands_on_the_right_pixel() {
        // Second display left of the primary one.
        let d = DisplayInfo { index: 1, name: String::new(), x: -1920, y: 0, w: 1920, h: 1080, primary: false };
        let virt = (-1920, 0, 3840, 1080);
        for (x, want) in [(0.0, 0), (0.5, 960), (1.0, 1919)] {
            let (ax, _) = absolute(&d, x, 0.0, virt);
            assert_eq!(ax as i64 * 3840 / 65536, want);
        }
        assert_eq!(absolute(&d, f64::NAN, 5.0, virt).0, absolute(&d, 0.0, 1.0, virt).0);
    }
}
