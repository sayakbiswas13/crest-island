//! Small Win32 helpers shared by the bar, the lab and the self-tests.

use std::time::Instant;

use windows::core::BOOL;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT, SYSTEMTIME};
use windows::Win32::Globalization::{
    GetDateFormatEx, GetLocaleInfoEx, GetTimeFormatEx, ENUM_DATE_FORMATS_FLAGS,
    LOCALE_IFIRSTDAYOFWEEK, LOCALE_RETURN_NUMBER, TIME_NOSECONDS,
};
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, MonitorFromPoint, HDC, HMONITOR, MONITORINFO,
    MONITOR_DEFAULTTOPRIMARY,
};
use windows::Win32::System::SystemInformation::GetLocalTime;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, GetWindowRect};

/// Null-terminated UTF-16 for Win32 calls. Keep the Vec alive while in use.
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn pcwstr(v: &[u16]) -> PCWSTR {
    PCWSTR(v.as_ptr())
}

/// Seconds since the process started its clock. All island-core time is this.
#[derive(Clone, Copy)]
pub struct Clock(Instant);

impl Clock {
    pub fn start() -> Self {
        Self(Instant::now())
    }

    pub fn now(&self) -> f64 {
        self.0.elapsed().as_secs_f64()
    }
}

pub fn cursor_pos() -> POINT {
    let mut p = POINT::default();
    // SAFETY: p is a valid out pointer. On failure (e.g. secure desktop) the
    // zero point is returned, which is outside the island.
    unsafe {
        let _ = GetCursorPos(&mut p);
    }
    p
}

pub fn window_rect(hwnd: HWND) -> RECT {
    let mut r = RECT::default();
    // SAFETY: r is a valid out pointer.
    unsafe {
        let _ = GetWindowRect(hwnd, &mut r);
    }
    r
}

/// Primary monitor rectangle (physical pixels) and its scale (1.0 = 96 DPI).
pub fn primary_monitor() -> (RECT, f32) {
    // SAFETY: plain queries with valid out pointers.
    unsafe {
        let mon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let _ = GetMonitorInfoW(mon, &mut info);
        let (mut dx, mut dy) = (96u32, 96u32);
        let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        (info.rcMonitor, dx as f32 / 96.0)
    }
}

/// One attached display: its handle and rectangle in physical pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MonitorInfo {
    pub handle: isize,
    pub rect: RECT,
}

/// Every display currently attached, primary first.
/// <https://learn.microsoft.com/windows/win32/api/winuser/nf-winuser-enumdisplaymonitors>
pub fn monitors() -> Vec<MonitorInfo> {
    unsafe extern "system" fn each(mon: HMONITOR, _dc: HDC, rect: *mut RECT, data: LPARAM) -> BOOL {
        // SAFETY: data is the Vec passed below, alive for the whole
        // enumeration; rect is valid for the duration of the callback.
        unsafe {
            let list = &mut *(data.0 as *mut Vec<MonitorInfo>);
            list.push(MonitorInfo {
                handle: mon.0 as isize,
                rect: *rect,
            });
        }
        true.into()
    }
    let mut list: Vec<MonitorInfo> = Vec::new();
    // SAFETY: the callback only touches `list`, which outlives the call.
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(each), LPARAM(&mut list as *mut _ as isize));
    }
    list.sort_by_key(|m| (m.rect.left != 0 || m.rect.top != 0, m.rect.left, m.rect.top));
    list
}

pub fn contains(r: &RECT, p: POINT) -> bool {
    p.x >= r.left && p.x < r.right && p.y >= r.top && p.y < r.bottom
}

fn format_now(date: bool) -> String {
    let mut buf = [0u16; 64];
    // SAFETY: buf is a valid output buffer; null locale name and time mean
    // "the user's locale" and "now".
    // <https://learn.microsoft.com/windows/win32/api/datetimeapi/nf-datetimeapi-gettimeformatex>
    // <https://learn.microsoft.com/windows/win32/api/datetimeapi/nf-datetimeapi-getdateformatex>
    let n = unsafe {
        if date {
            GetDateFormatEx(
                PCWSTR::null(),
                ENUM_DATE_FORMATS_FLAGS(0),
                None,
                windows::core::w!("ddd d MMM"),
                Some(&mut buf),
                PCWSTR::null(),
            )
        } else {
            GetTimeFormatEx(
                PCWSTR::null(),
                TIME_NOSECONDS,
                None,
                PCWSTR::null(),
                Some(&mut buf),
            )
        }
    };
    String::from_utf16_lossy(&buf[..(n.max(1) - 1) as usize])
}

/// Today in local time, as (year, month, day).
pub fn local_today() -> (i32, u32, u32) {
    // SAFETY: no arguments; returns a plain struct.
    let t = unsafe { GetLocalTime() };
    (i32::from(t.wYear), u32::from(t.wMonth), u32::from(t.wDay))
}

/// The time now in the user's own format, e.g. "14:05".
pub fn time_text() -> String {
    format_now(false)
}

/// A date written with a picture such as "MMMM yyyy" in the user's language.
/// <https://learn.microsoft.com/windows/win32/api/datetimeapi/nf-datetimeapi-getdateformatex>
pub fn format_date((year, month, day): (i32, u32, u32), picture: &str) -> String {
    let date = SYSTEMTIME {
        wYear: year as u16,
        wMonth: month as u16,
        wDay: day as u16,
        ..Default::default()
    };
    let picture = wide(picture);
    let mut buf = [0u16; 64];
    // SAFETY: `picture` is null-terminated and outlives the call; buf is a
    // valid output buffer; a null locale name means the user's locale.
    let n = unsafe {
        GetDateFormatEx(
            PCWSTR::null(),
            ENUM_DATE_FORMATS_FLAGS(0),
            Some(&date),
            PCWSTR(picture.as_ptr()),
            Some(&mut buf),
            PCWSTR::null(),
        )
    };
    String::from_utf16_lossy(&buf[..(n.max(1) - 1) as usize])
}

/// The user's first day of the week, 0 = Monday .. 6 = Sunday.
/// <https://learn.microsoft.com/windows/win32/intl/locale-ifirstdayofweek>
pub fn first_day_of_week() -> u32 {
    let mut value = [0u16; 2];
    // SAFETY: with LOCALE_RETURN_NUMBER the buffer receives one 32-bit
    // number, which two u16 hold.
    let n = unsafe {
        GetLocaleInfoEx(
            PCWSTR::null(),
            LOCALE_IFIRSTDAYOFWEEK | LOCALE_RETURN_NUMBER,
            Some(&mut value),
        )
    };
    if n == 0 {
        return 0;
    }
    (u32::from(value[0]) | (u32::from(value[1]) << 16)).min(6)
}

/// The bar's clock text in the user's own formats, e.g. "Thu 24 Dec   14:05".
pub fn clock_text() -> String {
    format!("{}   {}", format_now(true), format_now(false))
}

/// Milliseconds until the minute next changes (plus a small margin).
pub fn ms_to_next_minute() -> u32 {
    // SAFETY: no arguments; returns a plain struct.
    let t = unsafe { GetLocalTime() };
    (60 - u32::from(t.wSecond).min(59)) * 1000 - u32::from(t.wMilliseconds).min(999) + 30
}

/// Tiny deterministic random source for stress runs (xorshift64).
pub struct Rng(pub u64);

impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    pub fn range(&mut self, lo: u64, hi: u64) -> u64 {
        lo + self.next() % (hi - lo).max(1)
    }
}

/// Whether Windows' "Transparency effects" setting is on (on when unreadable).
/// One registry read, made once at start before any window exists.
/// https://learn.microsoft.com/windows/win32/api/winreg/nf-winreg-reggetvaluew
pub fn transparency_on() -> bool {
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
    let key = wide(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize");
    let name = wide("EnableTransparency");
    let (mut value, mut size) = (1u32, 4u32);
    // SAFETY: both strings are NUL-terminated and outlive the call; the
    // buffer is four bytes, as `size` says.
    let read = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            pcwstr(&key),
            pcwstr(&name),
            RRF_RT_REG_DWORD,
            None,
            Some((&raw mut value).cast()),
            Some(&raw mut size),
        )
    };
    read.is_err() || value != 0
}

/// Windows has a sound file set for its alarm event (the user can set any
/// event to "None" under Sounds).
/// The value is an expandable string on this PC, so any type is taken.
pub fn alarm_sound_set() -> bool {
    use windows::core::w;
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_ANY};
    let mut size = 0u32;
    // SAFETY: only the size of the value is asked for; no buffer is given.
    let found = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("AppEvents\\Schemes\\Apps\\.Default\\Notification.Looping.Alarm\\.Current"),
            None,
            RRF_RT_ANY,
            None,
            None,
            Some(&mut size),
        )
    };
    // An empty string is one terminating character (two bytes).
    found.is_ok() && size > 2
}

#[cfg(test)]
mod alarm_tests {
    #[test]
    fn the_alarm_lookup_answers() {
        // What it answers depends on the PC's sound scheme; it must not fail.
        println!("alarm sound set: {}", super::alarm_sound_set());
    }
}
