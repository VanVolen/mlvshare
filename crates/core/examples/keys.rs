//! Checks keyboard and button injection against a window of its own.
//! Stops without pressing anything if that window is not in front.
use mlvshare_core::input::Injector;
use std::time::{Duration, Instant};
use windows::core::w;
use windows::Win32::Foundation::POINT;
use windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext;
use windows::Win32::UI::WindowsAndMessaging::*;

fn main() -> windows::core::Result<()> {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let h = CreateWindowExW(WS_EX_TOPMOST, w!("EDIT"), w!(""), WS_POPUP | WS_VISIBLE | WS_BORDER, 100, 100, 260, 60, None, None, None, None)?;
        let mut got = String::new();
        let mut inj = Injector::default();
        let pump = |ms: u64, got: &mut String| {
            let t = Instant::now();
            while t.elapsed() < Duration::from_millis(ms) {
                let mut m = MSG::default();
                while PeekMessageW(&mut m, None, 0, 0, PM_REMOVE).as_bool() {
                    if matches!(m.message, WM_KEYDOWN | WM_KEYUP) {
                        got.push_str(&format!("{}{:x}/{:x} ", if m.message == WM_KEYDOWN { "+" } else { "-" }, m.wParam.0, (m.lParam.0 >> 16) & 0x1ff));
                    }
                    let _ = TranslateMessage(&m);
                    DispatchMessageW(&m);
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        pump(300, &mut got);
        // Click into the window to bring it to the front, if it really is
        // what lies under that point.
        let spot = POINT { x: 200, y: 130 };
        let mut old = POINT::default();
        let _ = GetCursorPos(&mut old);
        if WindowFromPoint(spot) == h {
            let d = mlvshare_core::capture::displays().remove(0);
            let (x, y) = ((spot.x - d.x) as f64 / d.w as f64, (spot.y - d.y) as f64 / d.h as f64);
            inj.moved(&d, x, y);
            pump(30, &mut got);
            let mut now = POINT::default();
            let _ = GetCursorPos(&mut now);
            println!("pointer at {},{}, wanted {},{}", now.x, now.y, spot.x, spot.y);
            if now == spot {
                inj.button(0, true);
                inj.button(0, false);
            }
            pump(200, &mut got);
            let _ = SetCursorPos(old.x, old.y);
        }
        if GetForegroundWindow() != h {
            println!("window not in front, nothing pressed");
            return Ok(());
        }
        inj.key(0x1e, false, true); // A
        inj.key(0x1e, false, false);
        inj.key(0x4b, true, true); // left arrow
        inj.key(0x4b, true, false);
        inj.key(0x2a, false, true); // Shift, left down on purpose
        pump(150, &mut got);
        drop(inj); // must release Shift
        pump(150, &mut got);
        println!("{got}");
        let _ = DestroyWindow(h);
    }
    Ok(())
}
