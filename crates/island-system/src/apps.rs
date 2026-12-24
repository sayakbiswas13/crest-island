//! Programs running in the background: those of this sign-in session that
//! own a window but show none (the kind that usually sits in the taskbar's
//! hidden-icons corner).
//!
//! Windows documents no way to read other programs' notification-area icons
//! (`Shell_NotifyIcon` only adds, changes and removes one's own), and the
//! taskbar's hidden-icons list exists for accessibility clients only while
//! its flyout is open. So this list is made from documented process and
//! window queries instead, and the actions are ours (start it again, which
//! brings a single-instance app forward; ask its windows to close; end it),
//! not the program's own tray menu.
//! <https://learn.microsoft.com/windows/win32/api/shellapi/nf-shellapi-shell_notifyiconw>
//! <https://learn.microsoft.com/windows/win32/api/tlhelp32/nf-tlhelp32-createtoolhelp32snapshot>
//! <https://learn.microsoft.com/windows/win32/api/winuser/nf-winuser-enumwindows>
//!
//! Which programs count: Windows keeps, per user, a record of every program
//! that has put an icon in the notification area (it is what Settings >
//! Taskbar > "Other system tray icons" lists), under
//! `HKCU\Control Panel\NotifyIconSettings`, one subkey per icon with an
//! `ExecutablePath` value. UNOFFICIAL: the key has no Microsoft page; it is
//! only read here, never written. A running program whose file name is in
//! that record is listed. Where the key is missing or empty the list falls
//! back to "owns a window but shows none".
//!
//! Read afresh on request (when the page opens and after an action): no
//! polling. Names and paths stay in memory; nothing here is logged.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::mpsc::{channel, Sender};
use std::time::Duration;

use windows::core::{BOOL, PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::Storage::FileSystem::{
    GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Registry::{
    RegCloseKey, RegEnumKeyExW, RegGetValueW, RegOpenKeyExW, HKEY, HKEY_CURRENT_USER, KEY_READ,
    RRF_RT_REG_SZ,
};
use windows::Win32::System::RemoteDesktop::ProcessIdToSessionId;
use windows::Win32::System::Threading::{
    GetCurrentProcessId, OpenProcess, QueryFullProcessImageNameW, TerminateProcess,
    PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindow, GetWindowLongPtrW, GetWindowTextLengthW, GetWindowThreadProcessId,
    IsWindowVisible, PostMessageW, GWL_EXSTYLE, GW_OWNER, WM_CLOSE, WS_EX_TOOLWINDOW,
};

use crate::notifications::{icon_at, Icon};
use crate::wait::init_com;
use crate::{Event, Out};

/// One program running without a window on screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackgroundApp {
    /// Its description from the file's version details, else its file name.
    pub name: String,
    /// Full path of the program.
    pub path: String,
    /// How many processes of it are running.
    pub processes: usize,
    pub icon: Option<Icon>,
}

pub(crate) enum Cmd {
    Refresh,
    /// Ask every window of the program at this path to close.
    Quit(String),
    /// End every process of the program at this path.
    End(String),
}

pub(crate) fn start(out: Out) -> Sender<Cmd> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        init_com();
        // Icons and names are kept between reads: they do not change.
        let mut known: HashMap<String, (String, Option<Icon>)> = HashMap::new();
        while let Ok(cmd) = rx.recv() {
            match cmd {
                Cmd::Refresh => {}
                Cmd::Quit(path) => {
                    close_windows(&path);
                    // Give it a moment to go before the list is read again.
                    std::thread::sleep(Duration::from_millis(600));
                }
                Cmd::End(path) => {
                    if !end(&path) {
                        out.send(Event::AppsFailed("Could not end it"));
                    }
                    std::thread::sleep(Duration::from_millis(300));
                }
            }
            out.send(Event::Apps(read(&mut known)));
        }
    });
    tx
}

/// File names (lower case) of the programs in Windows' record of
/// notification-area icons. Empty when the record cannot be read.
fn tray_programs() -> HashSet<String> {
    let mut names = HashSet::new();
    let key_name: Vec<u16> = "Control Panel\\NotifyIconSettings\0"
        .encode_utf16()
        .collect();
    let value: Vec<u16> = "ExecutablePath\0".encode_utf16().collect();
    // SAFETY: strings are null-terminated; buffers carry their sizes; the
    // key is closed below.
    // <https://learn.microsoft.com/windows/win32/api/winreg/nf-winreg-regenumkeyexw>
    // <https://learn.microsoft.com/windows/win32/api/winreg/nf-winreg-reggetvaluew>
    unsafe {
        let mut key = HKEY::default();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(key_name.as_ptr()),
            None,
            KEY_READ,
            &mut key,
        )
        .is_err()
        {
            return names;
        }
        for index in 0..4096u32 {
            let mut sub = [0u16; 256];
            let mut len = sub.len() as u32;
            if RegEnumKeyExW(
                key,
                index,
                Some(PWSTR(sub.as_mut_ptr())),
                &mut len,
                None,
                None,
                None,
                None,
            )
            .is_err()
            {
                break;
            }
            let mut path = [0u16; 1024];
            let mut bytes = (path.len() * 2) as u32;
            if RegGetValueW(
                key,
                PCWSTR(sub.as_ptr()),
                PCWSTR(value.as_ptr()),
                RRF_RT_REG_SZ,
                None,
                Some(path.as_mut_ptr().cast()),
                Some(&mut bytes),
            )
            .is_ok()
            {
                let chars = (bytes as usize / 2).min(path.len());
                let text = String::from_utf16_lossy(&path[..chars]);
                let text = text.trim_end_matches('\0');
                // Paths may start with a known-folder id in braces; the
                // file name is enough to match on.
                if let Some(file) = text.rsplit(['\\', '/']).next() {
                    if !file.is_empty() {
                        names.insert(file.to_lowercase());
                    }
                }
            }
        }
        let _ = RegCloseKey(key);
    }
    names
}

/// Every process of this session, by program path: with `everywhere`, also
/// those in the Windows folder (never Explorer, never this bar).
fn processes(everywhere: bool) -> BTreeMap<String, Vec<u32>> {
    let mut by_path: BTreeMap<String, Vec<u32>> = BTreeMap::new();
    let windows_dir = std::env::var("WINDIR")
        .unwrap_or_else(|_| "C:\\Windows".into())
        .to_lowercase();
    // SAFETY: the snapshot handle is closed below; `entry` has its size set
    // as the API requires; process handles are closed after use.
    unsafe {
        let me = GetCurrentProcessId();
        let mut session = 0u32;
        if ProcessIdToSessionId(me, &mut session).is_err() {
            return by_path;
        }
        let own = image_path(me).unwrap_or_default().to_lowercase();
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return by_path;
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut more = Process32FirstW(snapshot, &mut entry).is_ok();
        while more {
            let pid = entry.th32ProcessID;
            let mut its = 0u32;
            if pid != 0 && ProcessIdToSessionId(pid, &mut its).is_ok() && its == session {
                if let Some(path) = image_path(pid) {
                    let lower = path.to_lowercase();
                    // Not Windows' own programs, and not this bar (any
                    // copy of it: the installed one, its supervisor).
                    let file = |p: &str| p.rsplit('\\').next().unwrap_or(p).to_owned();
                    let system = lower.starts_with(&windows_dir);
                    if (everywhere || !system)
                        && file(&lower) != file(&own)
                        && file(&lower) != "explorer.exe"
                    {
                        by_path.entry(path).or_default().push(pid);
                    }
                }
            }
            more = Process32NextW(snapshot, &mut entry).is_ok();
        }
        let _ = CloseHandle(snapshot);
    }
    by_path
}

/// <https://learn.microsoft.com/windows/win32/api/winbase/nf-winbase-queryfullprocessimagenamew>
unsafe fn image_path(pid: u32) -> Option<String> {
    // SAFETY: see the caller; arguments are valid for these calls.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buffer = [0u16; 1024];
        let mut len = buffer.len() as u32;
        let got = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buffer.as_mut_ptr()),
            &mut len,
        );
        let _ = CloseHandle(handle);
        got.ok()?;
        Some(String::from_utf16_lossy(&buffer[..len as usize]))
    }
}

#[derive(Default)]
struct Windows {
    /// Top-level windows of each process.
    all: HashMap<u32, Vec<isize>>,
    /// Processes with a window the user can see and switch to.
    shown: HashSet<u32>,
}

unsafe extern "system" fn each_window(hwnd: HWND, l: LPARAM) -> BOOL {
    // SAFETY: see the caller; arguments are valid for these calls.
    unsafe {
        let found = &mut *(l.0 as *mut Windows);
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        found.all.entry(pid).or_default().push(hwnd.0 as isize);
        // Cloaked: on another virtual desktop, or a suspended store app's frame.
        // <https://learn.microsoft.com/windows/win32/api/dwmapi/ne-dwmapi-dwmwindowattribute>
        let mut cloaked = 0u32;
        let _ = DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            (&raw mut cloaked).cast(),
            std::mem::size_of::<u32>() as u32,
        );
        let tool = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 != 0;
        let owned = GetWindow(hwnd, GW_OWNER).is_ok_and(|o| !o.is_invalid());
        if IsWindowVisible(hwnd).as_bool()
            && cloaked == 0
            && !tool
            && !owned
            && GetWindowTextLengthW(hwnd) > 0
        {
            found.shown.insert(pid);
        }
        true.into()
    }
}

fn windows() -> Windows {
    let mut found = Windows::default();
    // SAFETY: the callback only runs during this call and `found` outlives it.
    unsafe {
        let _ = EnumWindows(Some(each_window), LPARAM(&raw mut found as isize));
    }
    found
}

fn read(known: &mut HashMap<String, (String, Option<Icon>)>) -> Vec<BackgroundApp> {
    let windows = windows();
    let tray = tray_programs();
    let mut apps = Vec::new();
    for (path, pids) in processes(!tray.is_empty()) {
        let listed = if tray.is_empty() {
            // No record to go by: programs with a window but none shown.
            pids.iter().any(|p| windows.all.contains_key(p))
                && !pids.iter().any(|p| windows.shown.contains(p))
        } else {
            let file = path.rsplit('\\').next().unwrap_or(&path).to_lowercase();
            tray.contains(&file)
        };
        if !listed {
            continue;
        }
        let (name, icon) = known
            .entry(path.clone())
            .or_insert_with(|| (display_name(&path), icon_at(&path)))
            .clone();
        apps.push(BackgroundApp {
            name,
            path,
            processes: pids.len(),
            icon,
        });
    }
    apps.sort_by_key(|a| a.name.to_lowercase());
    apps
}

fn close_windows(path: &str) {
    let windows = windows();
    let Some(pids) = processes(true).remove(path) else {
        return;
    };
    for hwnd in pids.iter().filter_map(|p| windows.all.get(p)).flatten() {
        // SAFETY: posting to a window that may be gone simply fails.
        unsafe {
            let _ = PostMessageW(Some(HWND(*hwnd as *mut _)), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
}

/// End every process of the program. Works for the user's own processes
/// without admin rights; an elevated one refuses.
/// <https://learn.microsoft.com/windows/win32/api/processthreadsapi/nf-processthreadsapi-terminateprocess>
fn end(path: &str) -> bool {
    let Some(pids) = processes(true).remove(path) else {
        return true;
    };
    let mut all = true;
    for pid in pids {
        // SAFETY: the handle is closed after the call.
        unsafe {
            match OpenProcess(PROCESS_TERMINATE, false, pid) {
                Ok(handle) => {
                    all &= TerminateProcess(handle, 1).is_ok();
                    let _ = CloseHandle(handle);
                }
                Err(_) => all = false,
            }
        }
    }
    all
}

/// The program's description from its version details, else its file name
/// without ".exe".
/// <https://learn.microsoft.com/windows/win32/api/winver/nf-winver-verqueryvaluew>
fn display_name(path: &str) -> String {
    description(path)
        .map(|d| d.trim().to_owned())
        .filter(|d| !d.is_empty())
        .unwrap_or_else(|| file_stem(path))
}

fn file_stem(path: &str) -> String {
    let file = path.rsplit(['\\', '/']).next().unwrap_or(path);
    match file.rsplit_once('.') {
        Some((stem, ext)) if ext.eq_ignore_ascii_case("exe") && !stem.is_empty() => stem.to_owned(),
        _ => file.to_owned(),
    }
}

fn description(path: &str) -> Option<String> {
    let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
    // SAFETY: `wide` is null-terminated; the buffer is as large as the API
    // asked for; pointers returned by VerQueryValueW point into `data`,
    // which is alive while they are read.
    unsafe {
        let size = GetFileVersionInfoSizeW(PCWSTR(wide.as_ptr()), None);
        if size == 0 {
            return None;
        }
        let mut data = vec![0u8; size as usize];
        GetFileVersionInfoW(PCWSTR(wide.as_ptr()), None, size, data.as_mut_ptr().cast()).ok()?;
        let query = |sub: &str| -> Option<(*const u16, u32)> {
            let sub: Vec<u16> = sub.encode_utf16().chain(std::iter::once(0)).collect();
            let mut at = std::ptr::null_mut();
            let mut len = 0u32;
            VerQueryValueW(
                data.as_ptr().cast(),
                PCWSTR(sub.as_ptr()),
                &mut at,
                &mut len,
            )
            .as_bool()
            .then_some((at as *const u16, len))
        };
        // The first language and code page the file carries.
        let (table, len) = query("\\VarFileInfo\\Translation")?;
        if len < 4 {
            return None;
        }
        let (lang, page) = (*table, *table.add(1));
        let (text, chars) = query(&format!(
            "\\StringFileInfo\\{lang:04x}{page:04x}\\FileDescription"
        ))?;
        if text.is_null() || chars == 0 {
            return None;
        }
        let slice = std::slice::from_raw_parts(text, chars as usize);
        let end = slice.iter().position(|c| *c == 0).unwrap_or(slice.len());
        Some(String::from_utf16_lossy(&slice[..end]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_names_lose_their_extension() {
        assert_eq!(file_stem("C:\\Apps\\Thing\\thing.exe"), "thing");
        assert_eq!(file_stem("C:\\Apps\\Thing\\THING.EXE"), "THING");
        assert_eq!(file_stem("C:\\Apps\\odd.name.bin"), "odd.name.bin");
        assert_eq!(file_stem("plain"), "plain");
    }
}
