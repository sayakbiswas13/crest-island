//! Start with Windows: one value under the current user's Run key, which
//! Windows runs at every sign-in. No admin rights, and nothing else on the PC
//! is touched. `--autostart on | off | status`.
//! <https://learn.microsoft.com/windows/win32/setupapi/run-and-runonce-registry-keys>

use windows::core::w;
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Registry::{
    RegDeleteKeyValueW, RegGetValueW, RegSetKeyValueW, HKEY_CURRENT_USER, REG_SZ, RRF_RT_REG_SZ,
};

use crate::util::wide;

const KEY: windows::core::PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const NAME: windows::core::PCWSTR = w!("CrestIsland");

/// The command Windows is set to run at sign-in, if any.
pub fn current() -> Option<String> {
    let mut buf = [0u16; 600];
    let mut bytes = std::mem::size_of_val(&buf) as u32;
    // SAFETY: buf and its size in bytes are passed together.
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            KEY,
            NAME,
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
    };
    if status != ERROR_SUCCESS {
        return None;
    }
    let len = buf.iter().position(|c| *c == 0).unwrap_or(0);
    Some(String::from_utf16_lossy(&buf[..len]))
}

/// Run this exe (from where it is now) at every sign-in, or stop doing so.
pub fn set(on: bool) -> Result<(), String> {
    if !on {
        // SAFETY: constant, null-terminated names.
        let _ = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, KEY, NAME) };
        return Ok(());
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let command = format!("\"{}\"", exe.display());
    // "The command line for a run key must not exceed 260 characters."
    if command.encode_utf16().count() > 260 {
        return Err("the path to the app is too long for a start-up entry".into());
    }
    let data = wide(&command);
    // SAFETY: data is null-terminated; the size is in bytes and includes the
    // terminator.
    let status = unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            KEY,
            NAME,
            REG_SZ.0,
            Some(data.as_ptr().cast()),
            (data.len() * 2) as u32,
        )
    };
    if status == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(format!("could not write the start-up entry ({status:?})"))
    }
}
