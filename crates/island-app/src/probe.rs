//! A plain white window from a *separate process* that sits under the
//! drop-down panel and records every click it receives. Used to prove that
//! clicks outside the panel's shape reach the app below.

use std::cell::RefCell;
use std::fs::File;
use std::io::Write;
use std::path::Path;

use windows::core::{Error, Result};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::{GetStockObject, HBRUSH, WHITE_BRUSH};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::util::{pcwstr, wide};

pub const CLASS_NAME: &str = "CrestProbeWindow";

thread_local! {
    static LOG: RefCell<Option<File>> = const { RefCell::new(None) };
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            // The click's own coordinates (client) converted to screen.
            let r = crate::util::window_rect(hwnd);
            let p = windows::Win32::Foundation::POINT {
                x: (l.0 & 0xFFFF) as i16 as i32 + r.left,
                y: ((l.0 >> 16) & 0xFFFF) as i16 as i32 + r.top,
            };
            LOG.with(|log| {
                if let Some(f) = log.borrow_mut().as_mut() {
                    let _ = writeln!(f, "{},{}", p.x, p.y);
                    let _ = f.flush();
                }
            });
            return LRESULT(0);
        }
        WM_DESTROY => {
            // SAFETY: plain post to our own thread.
            unsafe { PostQuitMessage(0) };
            return LRESULT(0);
        }
        _ => {}
    }
    // SAFETY: forwarding the unmodified message.
    unsafe { DefWindowProcW(hwnd, msg, w, l) }
}

pub fn run(rect: &str, log: &Path) -> Result<i32> {
    let parts: Vec<i32> = rect
        .split(',')
        .filter_map(|s| s.trim().parse().ok())
        .collect();
    let [x, y, w, h] = parts[..] else {
        return Err(Error::new(
            windows::Win32::Foundation::E_INVALIDARG,
            "--probe X,Y,W,H",
        ));
    };
    let file = File::create(log)
        .map_err(|e| Error::new(windows::Win32::Foundation::E_FAIL, e.to_string()))?;
    LOG.with(|l| *l.borrow_mut() = Some(file));
    let class = wide(CLASS_NAME);
    let title = wide("Crest Island click probe");
    // SAFETY: standard class registration, window creation and message loop.
    unsafe {
        let hinstance = GetModuleHandleW(None)?;
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: hinstance.into(),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            hbrBackground: HBRUSH(GetStockObject(WHITE_BRUSH).0),
            lpszClassName: pcwstr(&class),
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            pcwstr(&class),
            pcwstr(&title),
            WS_POPUP,
            x,
            y,
            w,
            h,
            None,
            None,
            Some(hinstance.into()),
            None,
        )?;
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            DispatchMessageW(&msg);
        }
    }
    Ok(0)
}
