//! A plain strip put on the screen the moment the program starts.
//!
//! Creating the compositor takes about 100 ms before the bar can draw
//! anything (start-up trace, 2026-12-31). Until then each display gets an
//! ordinary window filled with the bar's colour where the bar is about to
//! be. The real bar opens on top of it and the strip is removed a few
//! frames later, once the bar's first picture is on the screen.
//! It carries no content and takes no input worth having: it is only
//! there so the top of the screen is not empty meanwhile.

use windows::core::{w, Result};
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateSolidBrush, GetMonitorInfoW, UpdateWindow, HMONITOR, MONITORINFO,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetForegroundWindow, GetWindowRect,
    RegisterClassExW, ShowWindow, SW_SHOWNOACTIVATE, WNDCLASSEXW, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

use crate::util::MonitorInfo;

/// The strips now on screen. Dropping it removes them.
pub struct Splash(Vec<isize>);

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    // The class brush paints it; nothing else to do.
    // SAFETY: forwarding the message unchanged.
    unsafe { DefWindowProcW(hwnd, msg, w, l) }
}

/// Where the strip goes on one display, or `None` when it must not show:
/// a window fills that whole display (a game, a video, a presentation).
/// `fore` is the foreground window's rectangle.
pub fn strip_rect(monitor: RECT, work_top: i32, height: i32, fore: Option<RECT>) -> Option<RECT> {
    let covered = fore.is_some_and(|f| {
        f.left <= monitor.left
            && f.top <= monitor.top
            && f.right >= monitor.right
            && f.bottom >= monitor.bottom
    });
    (!covered && height > 0).then_some(RECT {
        left: monitor.left,
        top: work_top,
        right: monitor.right,
        bottom: work_top + height,
    })
}

/// Show a strip of `rgb` (0xRRGGBB), `height_dip` tall, on every display.
/// Any failure just means no strip: the bar itself follows either way.
pub fn show(hinstance: HINSTANCE, monitors: &[MonitorInfo], rgb: u32, height_dip: f32) -> Splash {
    let mut made = Vec::new();
    let trace = std::env::var_os("CREST_TRACE").is_some();
    let t = std::time::Instant::now();
    let step = |what: &str| {
        if trace {
            eprintln!(
                "strip {:6.1} ms  {what}",
                t.elapsed().as_secs_f64() * 1000.0
            );
        }
    };
    // COLORREF is 0x00BBGGRR.
    let colour = COLORREF(((rgb & 0xFF) << 16) | (rgb & 0xFF00) | ((rgb >> 16) & 0xFF));
    // SAFETY: standard class registration and window creation on this
    // thread; every pointer outlives its call.
    unsafe {
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(proc),
            hInstance: hinstance,
            hbrBackground: CreateSolidBrush(colour),
            lpszClassName: w!("CrestIslandStrip"),
            ..Default::default()
        };
        if RegisterClassExW(&wc) == 0 {
            return Splash(made);
        }
        step("class registered");
        let fore = {
            let h = GetForegroundWindow();
            let mut r = RECT::default();
            (!h.is_invalid() && GetWindowRect(h, &mut r).is_ok()).then_some(r)
        };
        for m in monitors {
            let mon = HMONITOR(m.handle as *mut _);
            let mut info = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if !GetMonitorInfoW(mon, &mut info).as_bool() {
                continue;
            }
            let (mut dx, mut dy) = (96u32, 96u32);
            let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
            let height = (height_dip * dx as f32 / 96.0).round() as i32;
            let Some(r) = strip_rect(info.rcMonitor, info.rcWork.top, height, fore) else {
                continue;
            };
            let hwnd: Result<HWND> = CreateWindowExW(
                // Click-through: for its short life a click goes to what is
                // under it, as it would without the strip.
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
                w!("CrestIslandStrip"),
                w!(""),
                WS_POPUP,
                r.left,
                r.top,
                r.right - r.left,
                r.bottom - r.top,
                None,
                None,
                Some(hinstance),
                None,
            );
            step("window created");
            if let Ok(hwnd) = hwnd {
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                step("window shown");
                let _ = UpdateWindow(hwnd);
                step("window painted");
                made.push(hwnd.0 as isize);
            }
        }
    }
    Splash(made)
}

impl Drop for Splash {
    fn drop(&mut self) {
        for h in self.0.drain(..) {
            // SAFETY: our own windows, made on this thread.
            unsafe {
                let _ = DestroyWindow(HWND(h as *mut _));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MON: RECT = RECT {
        left: 1920,
        top: 0,
        right: 3840,
        bottom: 1080,
    };

    #[test]
    fn strip_sits_at_the_top_of_the_free_area() {
        // Another bar already holds the first 32 px: ours goes below it.
        let r = strip_rect(MON, 32, 40, None).unwrap();
        assert_eq!((r.left, r.top, r.right, r.bottom), (1920, 32, 3840, 72));
    }

    #[test]
    fn no_strip_over_a_window_that_fills_the_display() {
        assert!(strip_rect(MON, 0, 32, Some(MON)).is_none());
        // A borderless game is often a little larger than the display.
        let over = RECT {
            left: 1912,
            top: -8,
            right: 3848,
            bottom: 1088,
        };
        assert!(strip_rect(MON, 0, 32, Some(over)).is_none());
        // An ordinary window, or one on another display, does not stop it.
        let other = RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        };
        assert!(strip_rect(MON, 0, 32, Some(other)).is_some());
        let small = RECT {
            left: 2000,
            top: 100,
            right: 3000,
            bottom: 900,
        };
        assert!(strip_rect(MON, 0, 32, Some(small)).is_some());
    }
}
