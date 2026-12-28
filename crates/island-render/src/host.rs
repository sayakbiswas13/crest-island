//! One compositor for the process, attachable to any number of Win32 windows.

use windows::core::{Interface, Result};
use windows::System::DispatcherQueueController;
use windows::Win32::Foundation::HWND;
use windows::Win32::System::WinRT::Composition::ICompositorDesktopInterop;
use windows::Win32::System::WinRT::{
    CreateDispatcherQueueController, DispatcherQueueOptions, DQTAT_COM_STA, DQTYPE_THREAD_CURRENT,
};
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{Compositor, Visual};

/// Owns the compositor. Create on the UI thread; the thread must keep
/// pumping messages.
pub struct Composition {
    pub compositor: Compositor,
    // A Compositor needs a DispatcherQueue on its thread. Keep it alive.
    _queue: DispatcherQueueController,
}

impl Composition {
    pub fn new() -> Result<Self> {
        let options = DispatcherQueueOptions {
            dwSize: std::mem::size_of::<DispatcherQueueOptions>() as u32,
            threadType: DQTYPE_THREAD_CURRENT,
            apartmentType: DQTAT_COM_STA,
        };
        // SAFETY: plain FFI call with a fully initialised options struct.
        let queue = unsafe { CreateDispatcherQueueController(options)? };
        Ok(Self {
            compositor: Compositor::new()?,
            _queue: queue,
        })
    }

    /// Show `root` in `hwnd`. The returned target must be kept alive for as
    /// long as the window shows the tree.
    pub fn attach(&self, hwnd: HWND, root: &Visual) -> Result<DesktopWindowTarget> {
        if crate::glass::enabled() {
            crate::glass::window(hwnd);
        }
        let interop: ICompositorDesktopInterop = self.compositor.cast()?;
        // SAFETY: hwnd is a live window owned by this thread.
        let target = unsafe { interop.CreateDesktopWindowTarget(hwnd, true)? };
        target.SetRoot(root)?;
        Ok(target)
    }
}
