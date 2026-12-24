//! Waiting for a WinRT async operation with a deadline.

use std::thread::sleep;
use std::time::{Duration, Instant};

use windows::core::RuntimeType;
use windows_future::{AsyncStatus, IAsyncOperation};

/// Result of `op`, or `None` if it failed or did not finish within `timeout`
/// (it is then cancelled). Only for background threads.
pub(crate) fn wait<T: RuntimeType + 'static>(
    op: windows::core::Result<IAsyncOperation<T>>,
    timeout: Duration,
) -> Option<T> {
    let op = op.ok()?;
    let start = Instant::now();
    loop {
        match op.Status().ok()? {
            AsyncStatus::Started => {}
            AsyncStatus::Completed => return op.GetResults().ok(),
            _ => return None,
        }
        if start.elapsed() >= timeout {
            let _ = op.Cancel();
            return None;
        }
        sleep(Duration::from_millis(5));
    }
}

/// Join this thread to the multithreaded apartment for its lifetime.
pub(crate) fn init_com() {
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
    // SAFETY: called once at the top of a thread we own; never uninitialised
    // because the thread lives as long as the process.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
}
