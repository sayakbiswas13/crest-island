//! The user's notifications, through Windows' own listener.
//! <https://learn.microsoft.com/windows/apps/develop/notifications/app-notifications/notification-listener>
//!
//! Nothing read here is logged, written to disk or sent anywhere; it lives
//! in memory only for as long as it is displayed.
//!
//! Found on this machine (build 26300, unpackaged app): `GetAccessStatus`
//! answers `Allowed` without a prompt and the list can be read, but
//! subscribing to `NotificationChanged` fails with "element not found"
//! (0x80070490). So changes are noticed another way, still without polling:
//! an out-of-context WinEvent hook on the shell process that shows toasts
//! and the notification center. A window appearing or going away there is
//! the cue to read the list again. No code runs in that process: "The
//! callback function is not mapped into the address space of the process
//! that generates the event."
//! <https://learn.microsoft.com/windows/win32/api/winuser/nf-winuser-setwineventhook>

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use windows::core::PCWSTR;
use windows::Foundation::{Size, TypedEventHandler};
use windows::Storage::Streams::DataReader;
use windows::Win32::Foundation::{CloseHandle, HWND, SIZE};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, DeleteDC, DeleteObject, GetDIBits, GetObjectW, BITMAP, BITMAPINFO,
    BITMAPINFOHEADER, DIB_RGB_COLORS,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::UI::Accessibility::{SetWinEventHook, HWINEVENTHOOK};
use windows::Win32::UI::Shell::{
    IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_ICONONLY,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetMessageW, EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE, MSG, OBJID_WINDOW,
    WINEVENT_OUTOFCONTEXT,
};
use windows::UI::Notifications::Management::{
    UserNotificationListener, UserNotificationListenerAccessStatus,
};
use windows::UI::Notifications::{KnownNotificationBindings, NotificationKinds, UserNotification};

use crate::wait::{init_com, wait};
use crate::{Event, Out};

/// One notification.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    pub id: u32,
    /// The app's AppUserModelId, by which the shell can start it.
    pub app_id: String,
    pub app: String,
    pub title: String,
    pub body: String,
    /// When it was created, seconds since 1970 (UTC).
    pub created: i64,
    /// The app's own logo as Windows hands it out (an encoded image), if any.
    pub icon: Option<Icon>,
}

/// An app's icon.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Icon {
    /// An encoded image (PNG and the like), as a packaged app publishes it.
    Encoded(Arc<Vec<u8>>),
    /// Width, height and top-down BGRA pixels with premultiplied alpha.
    Pixels(u32, u32, Arc<Vec<u8>>),
}

/// The icon Windows shows for the app in Start, for apps that publish no
/// logo of their own (desktop programs). Slow the first time, so it runs
/// here on the worker thread: "Icon extraction can be time consuming. This
/// method generally should not be called from a UI thread".
/// <https://learn.microsoft.com/windows/win32/api/shobjidl_core/nf-shobjidl_core-ishellitemimagefactory-getimage>
fn shell_icon(app_id: &str) -> Option<Icon> {
    icon_at(&format!("shell:AppsFolder\\{app_id}"))
}

/// The shell's icon for anything it can name: an app in Start
/// (`shell:AppsFolder\\...`) or a file path. Slow: worker threads only.
pub(crate) fn icon_at(name: &str) -> Option<Icon> {
    const SIDE: i32 = 64;
    let path: Vec<u16> = name.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: `path` is null-terminated and outlives the call; the bitmap
    // and the DC are released below ("free this retrieved resource through
    // DeleteObject").
    unsafe {
        let factory: IShellItemImageFactory =
            SHCreateItemFromParsingName(PCWSTR(path.as_ptr()), None).ok()?;
        let bitmap = factory
            .GetImage(SIZE { cx: SIDE, cy: SIDE }, SIIGBF_ICONONLY)
            .ok()?;
        let mut info = BITMAP::default();
        let got = GetObjectW(
            bitmap.into(),
            std::mem::size_of::<BITMAP>() as i32,
            Some((&raw mut info).cast()),
        );
        let (w, h) = (info.bmWidth, info.bmHeight.abs());
        let mut pixels = vec![0u8; (w.max(0) * h.max(0) * 4) as usize];
        let mut ok = got != 0 && w > 0 && h > 0 && w <= 256 && h <= 256;
        if ok {
            let mut header = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    // Negative: rows from the top.
                    biHeight: -h,
                    biPlanes: 1,
                    biBitCount: 32,
                    ..Default::default()
                },
                ..Default::default()
            };
            let dc = CreateCompatibleDC(None);
            ok = GetDIBits(
                dc,
                bitmap,
                0,
                h as u32,
                Some(pixels.as_mut_ptr().cast()),
                &mut header,
                DIB_RGB_COLORS,
            ) == h;
            let _ = DeleteDC(dc);
        }
        let _ = DeleteObject(bitmap.into());
        if !ok {
            return None;
        }
        // An icon without an alpha channel reads back fully transparent.
        if pixels.iter().skip(3).step_by(4).all(|a| *a == 0) {
            pixels.iter_mut().skip(3).step_by(4).for_each(|a| *a = 255);
        }
        Some(Icon::Pixels(w as u32, h as u32, Arc::new(pixels)))
    }
}

/// Logos already read, by app. An app that has none is remembered too.
type Logos = HashMap<String, Option<Icon>>;

/// The app's logo, read once per app.
/// <https://learn.microsoft.com/uwp/api/windows.applicationmodel.appdisplayinfo.getlogo>
fn logo(n: &UserNotification, logos: &mut Logos) -> Option<Icon> {
    let info = n.AppInfo().ok()?;
    let key = info
        .AppUserModelId()
        .map(|s| s.to_string_lossy())
        .unwrap_or_default();
    if key.is_empty() {
        return None;
    }
    if let Some(known) = logos.get(&key) {
        return known.clone();
    }
    let read = || -> Option<Vec<u8>> {
        let reference = info
            .DisplayInfo()
            .ok()?
            .GetLogo(Size {
                Width: 64.0,
                Height: 64.0,
            })
            .ok()?;
        let stream = wait(reference.OpenReadAsync(), Duration::from_secs(2))?;
        let size = stream.Size().ok()?;
        if size == 0 || size > 1 << 20 {
            return None;
        }
        let reader = DataReader::CreateDataReader(&stream.GetInputStreamAt(0).ok()?).ok()?;
        wait(reader.LoadAsync(size as u32), Duration::from_secs(2))?;
        let mut bytes = vec![0u8; size as usize];
        reader.ReadBytes(&mut bytes).ok()?;
        Some(bytes)
    };
    let found = read()
        .map(|bytes| Icon::Encoded(Arc::new(bytes)))
        .or_else(|| shell_icon(&key));
    logos.insert(key, found.clone());
    found
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Notices {
    /// Newest first.
    List(Vec<Notice>),
    /// The user has not allowed notification access (Windows Settings).
    NoAccess,
    /// The listener does not exist or did not answer.
    Unavailable,
}

pub(crate) enum Cmd {
    /// Read the list again now.
    Refresh,
    /// Something changed on screen: read again once it has settled.
    Hint,
    Dismiss(u32),
    ClearAll,
}

fn notice(n: &UserNotification, logos: &mut Logos) -> Option<Notice> {
    let id = n.Id().ok()?;
    // "surround all your code for processing a single notification in a
    // try/catch": every part may fail on its own.
    let app = n
        .AppInfo()
        .and_then(|a| a.DisplayInfo())
        .and_then(|d| d.DisplayName())
        .map(|s| s.to_string_lossy())
        .unwrap_or_default();
    let mut texts: Vec<String> = Vec::new();
    if let Ok(binding) = n
        .Notification()
        .and_then(|c| c.Visual())
        .and_then(|v| v.GetBinding(&KnownNotificationBindings::ToastGeneric()?))
    {
        if let Ok(elements) = binding.GetTextElements() {
            for e in &elements {
                if let Ok(text) = e.Text() {
                    let text = text.to_string_lossy();
                    if !text.trim().is_empty() {
                        texts.push(text);
                    }
                }
            }
        }
    }
    let mut texts = texts.into_iter();
    let title = texts.next().unwrap_or_default();
    let body = texts.collect::<Vec<_>>().join(" ");
    // 100 ns ticks since 1601 -> seconds since 1970.
    let created = n
        .CreationTime()
        .map(|t| t.universal_time / 10_000_000 - 11_644_473_600)
        .unwrap_or(0);
    let app_id = n
        .AppInfo()
        .and_then(|a| a.AppUserModelId())
        .map(|s| s.to_string_lossy())
        .unwrap_or_default();
    Some(Notice {
        id,
        app_id,
        app,
        title,
        body,
        created,
        icon: logo(n, logos),
    })
}

fn read(listener: &UserNotificationListener, logos: &mut Logos) -> Notices {
    // "always check the access status ... If the user revokes access, the
    // APIs will silently fail rather than throwing an exception".
    match listener.GetAccessStatus() {
        Ok(UserNotificationListenerAccessStatus::Allowed) => {}
        Ok(_) => return Notices::NoAccess,
        Err(_) => return Notices::Unavailable,
    }
    let Some(list) = wait(
        listener.GetNotificationsAsync(NotificationKinds::Toast),
        Duration::from_secs(5),
    ) else {
        return Notices::Unavailable;
    };
    let mut all: Vec<Notice> = (&list)
        .into_iter()
        .filter_map(|n| notice(&n, logos))
        .collect();
    all.sort_by_key(|n| std::cmp::Reverse((n.created, n.id)));
    Notices::List(all)
}

/// Windows accepted the documented change event (needs package identity).
static OFFICIAL: AtomicBool = AtomicBool::new(false);

/// Whether changes arrive through the documented `NotificationChanged`
/// event (true) or the window-event fallback (false). For diagnostics.
pub fn official_change_event() -> bool {
    OFFICIAL.load(Ordering::Relaxed)
}

/// The process the hook is on (0: none).
static HOOKED: AtomicU32 = AtomicU32::new(0);

/// Where the hook callback sends.
static HINT: Mutex<Option<Sender<Cmd>>> = Mutex::new(None);

/// Runs on the hook thread, out of context: only queue and return.
unsafe extern "system" fn on_win_event(
    _: HWINEVENTHOOK,
    _: u32,
    _: HWND,
    object: i32,
    child: i32,
    _: u32,
    _: u32,
) {
    // Whole windows only (OBJID_WINDOW, CHILDID_SELF), not their contents.
    if object != OBJID_WINDOW.0 || child != 0 {
        return;
    }
    if let Ok(guard) = HINT.lock() {
        if let Some(tx) = guard.as_ref() {
            let _ = tx.send(Cmd::Hint);
        }
    }
}

/// Process id of the shell host that shows toasts and the notification center.
fn shell_host() -> Option<u32> {
    // SAFETY: the snapshot handle is closed below; the entry is sized.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut found = None;
        let mut more = Process32FirstW(snapshot, &mut entry).is_ok();
        while more {
            let end = entry.szExeFile.iter().position(|c| *c == 0).unwrap_or(0);
            let name = String::from_utf16_lossy(&entry.szExeFile[..end]);
            if name.eq_ignore_ascii_case("ShellExperienceHost.exe") {
                found = Some(entry.th32ProcessID);
                break;
            }
            more = Process32NextW(snapshot, &mut entry).is_ok();
        }
        let _ = CloseHandle(snapshot);
        found
    }
}

/// Watch the shell host's windows come and go. Needs its own thread: "The
/// client thread that calls SetWinEventHook must have a message loop".
///
/// The shell host starts on demand and is restarted by Windows now and
/// then, so this is called again whenever the list is asked for: a new
/// process gets a new hook (the old thread's hook died with its process).
fn watch_shell() {
    let Some(pid) = shell_host() else {
        return;
    };
    if HOOKED.swap(pid, Ordering::Relaxed) == pid {
        return;
    }
    std::thread::spawn(move || {
        // SAFETY: the callback is a plain function; the hook ends with this
        // thread ("If the client's thread ends, the system automatically
        // calls" UnhookWinEvent).
        unsafe {
            // DESTROY, SHOW, HIDE are consecutive (0x8001..=0x8003).
            let hook = SetWinEventHook(
                EVENT_OBJECT_DESTROY,
                EVENT_OBJECT_HIDE,
                None,
                Some(on_win_event),
                pid,
                0,
                WINEVENT_OUTOFCONTEXT,
            );
            if hook.is_invalid() {
                HOOKED.store(0, Ordering::Relaxed);
                return;
            }
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                DispatchMessageW(&msg);
            }
        }
    });
}

pub(crate) fn start(out: Out) -> Sender<Cmd> {
    let (tx, rx) = channel();
    let own = tx.clone();
    std::thread::spawn(move || {
        init_com();
        let Ok(listener) = UserNotificationListener::Current() else {
            out.send(Event::Notices(Notices::Unavailable));
            return;
        };
        // The documented event, where Windows allows it; otherwise the hook.
        let event_tx = own.clone();
        let subscribed = listener
            .NotificationChanged(&TypedEventHandler::new(move |_, _| {
                let _ = event_tx.send(Cmd::Hint);
                Ok(())
            }))
            .is_ok();
        OFFICIAL.store(subscribed, Ordering::Relaxed);
        if !subscribed {
            if let Ok(mut slot) = HINT.lock() {
                *slot = Some(own.clone());
            }
            watch_shell();
        }
        let mut logos = Logos::new();
        let mut last = read(&listener, &mut logos);
        out.send(Event::Notices(last.clone()));
        // A hint arrived; read once things have been quiet for a moment.
        let mut settle: Option<Instant> = None;
        loop {
            let cmd = match settle {
                Some(at) => match rx.recv_timeout(at.saturating_duration_since(Instant::now())) {
                    Ok(cmd) => cmd,
                    Err(RecvTimeoutError::Timeout) => Cmd::Refresh,
                    Err(RecvTimeoutError::Disconnected) => return,
                },
                None => match rx.recv() {
                    Ok(cmd) => cmd,
                    Err(_) => return,
                },
            };
            match cmd {
                Cmd::Hint => {
                    // A burst of window events is one change; never wait
                    // more than a second in total.
                    let quiet = Instant::now() + Duration::from_millis(350);
                    settle = Some(
                        settle.map_or(quiet, |first| quiet.min(first + Duration::from_millis(650))),
                    );
                    continue;
                }
                Cmd::Dismiss(id) => {
                    let _ = listener.RemoveNotification(id);
                }
                Cmd::ClearAll => {
                    let _ = listener.ClearNotifications();
                }
                Cmd::Refresh => {}
            }
            if !subscribed {
                watch_shell();
            }
            settle = None;
            let now = read(&listener, &mut logos);
            if now != last {
                last = now;
                out.send(Event::Notices(last.clone()));
            }
        }
    });
    tx
}
