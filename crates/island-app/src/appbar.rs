//! Docking a window to a screen edge as a Windows application desktop
//! toolbar ("appbar"). This is what reserves the bar's strip of screen so
//! maximised windows start below it.
//!
//! <https://learn.microsoft.com/windows/win32/shell/application-desktop-toolbars>
//! <https://learn.microsoft.com/windows/win32/api/shellapi/nf-shellapi-shappbarmessage>
//!
//! The documentation requires `ABM_REMOVE` before the window is destroyed and
//! does not say what happens if the process dies without sending it; that is
//! settled by `crest-island --selftest dock`, which kills the process.

use std::sync::Mutex;

use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::UI::Shell::{
    SHAppBarMessage, ABE_TOP, ABM_ACTIVATE, ABM_NEW, ABM_QUERYPOS, ABM_REMOVE, ABM_SETPOS,
    ABM_WINDOWPOSCHANGED, APPBARDATA,
};

/// Every window currently registered, so a panic can unregister them all.
static REGISTERED: Mutex<Vec<isize>> = Mutex::new(Vec::new());

fn data(hwnd: HWND) -> APPBARDATA {
    APPBARDATA {
        cbSize: std::mem::size_of::<APPBARDATA>() as u32,
        hWnd: hwnd,
        ..Default::default()
    }
}

fn send(message: u32, abd: &mut APPBARDATA) -> usize {
    // SAFETY: abd is a fully initialised, correctly sized structure.
    unsafe { SHAppBarMessage(message, abd) }
}

/// Register `hwnd` as an appbar. Notifications arrive as `callback_message`
/// with the notification code in wParam. Returns false if the system
/// refused; "already registered" is reported the same way by the system, so
/// call this once per window (or again after Explorer restarts).
pub fn register(hwnd: HWND, callback_message: u32) -> bool {
    let mut abd = data(hwnd);
    abd.uCallbackMessage = callback_message;
    let ok = send(ABM_NEW, &mut abd) != 0;
    if ok {
        if let Ok(mut list) = REGISTERED.lock() {
            list.push(hwnd.0 as isize);
        }
    }
    ok
}

fn top_strip(hwnd: HWND, monitor: &RECT, height: i32) -> APPBARDATA {
    let mut abd = data(hwnd);
    abd.uEdge = ABE_TOP;
    abd.rc = RECT {
        left: monitor.left,
        top: monitor.top,
        right: monitor.right,
        bottom: monitor.top + height,
    };
    abd
}

/// Where the system would put a `height`-pixel strip at the top of `monitor`
/// (below any appbar already on that edge). Reserves nothing.
pub fn query_top(hwnd: HWND, monitor: &RECT, height: i32) -> RECT {
    let mut abd = top_strip(hwnd, monitor, height);
    send(ABM_QUERYPOS, &mut abd);
    // The system adjusts by subtraction and does not preserve the size.
    abd.rc.bottom = abd.rc.top + height;
    abd.rc
}

/// Reserve a `height`-pixel strip at the top of `monitor`. Returns the
/// rectangle the system approved; the caller moves the window there.
pub fn dock_top(hwnd: HWND, monitor: &RECT, height: i32) -> RECT {
    let mut abd = top_strip(hwnd, monitor, height);
    abd.rc = query_top(hwnd, monitor, height);
    send(ABM_SETPOS, &mut abd);
    abd.rc
}

/// Unregister, releasing the reserved strip. Safe to call for a window that
/// was never registered.
pub fn remove(hwnd: HWND) {
    let was = match REGISTERED.lock() {
        Ok(mut list) => {
            let before = list.len();
            list.retain(|h| *h != hwnd.0 as isize);
            list.len() != before
        }
        Err(_) => true,
    };
    if was {
        send(ABM_REMOVE, &mut data(hwnd));
    }
}

/// Forget every registration without telling the system. Used after an
/// Explorer restart, when the shell has already lost them.
pub fn forget_all() {
    if let Ok(mut list) = REGISTERED.lock() {
        list.clear();
    }
}

/// Unregister everything. Called from the panic hook and at exit.
pub fn remove_all() {
    let handles: Vec<isize> = match REGISTERED.lock() {
        Ok(mut list) => std::mem::take(&mut *list),
        Err(poisoned) => std::mem::take(&mut *poisoned.into_inner()),
    };
    for h in handles {
        send(ABM_REMOVE, &mut data(HWND(h as *mut _)));
    }
}

/// Must be sent when the appbar window receives `WM_ACTIVATE`.
pub fn on_activate(hwnd: HWND, active: bool) {
    let mut abd = data(hwnd);
    abd.lParam = LPARAM(isize::from(active));
    send(ABM_ACTIVATE, &mut abd);
}

/// Must be sent when the appbar window receives `WM_WINDOWPOSCHANGED`.
pub fn on_window_pos_changed(hwnd: HWND) {
    send(ABM_WINDOWPOSCHANGED, &mut data(hwnd));
}
