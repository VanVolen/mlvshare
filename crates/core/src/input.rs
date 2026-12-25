//! Plays the viewer's mouse and keyboard on this PC. Everything still held
//! down is released when the session ends.
use crate::proto::DisplayInfo;
use std::collections::HashSet;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN};

#[derive(Default)]
pub struct Injector {
    keys: HashSet<(u16, bool)>,
    buttons: HashSet<u8>,
}

fn send(i: INPUT) {
    unsafe { SendInput(&[i], std::mem::size_of::<INPUT>() as i32) };
}

fn mouse(dx: i32, dy: i32, data: i32, flags: MOUSE_EVENT_FLAGS) {
    send(INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 { mi: MOUSEINPUT { dx, dy, mouseData: data as u32, dwFlags: flags, time: 0, dwExtraInfo: 0 } },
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
        if extended {
            flags |= KEYEVENTF_EXTENDEDKEY;
        }
        if !down {
            flags |= KEYEVENTF_KEYUP;
        }
        send(INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VIRTUAL_KEY(0), wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: 0 } } });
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
