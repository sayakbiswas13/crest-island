//! Frame pacing monitor for the motion lab and stress runs.
//!
//! The island's motion is played by the system compositor (DWM), so this
//! process never sees individual frames. What can be observed from outside,
//! without admin rights, is when DWM finishes each composition pass:
//! `DwmFlush` blocks until the next one. The interval between returns is the
//! compositor's frame interval; an interval well over one refresh period means
//! DWM missed a refresh. This measures the whole desktop's compositor, not
//! only the island, and it is labelled that way wherever it is shown.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, Thread};
use std::time::Instant;

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Dwm::{DwmFlush, DwmGetCompositionTimingInfo, DWM_TIMING_INFO};

#[derive(Clone, Debug, Default)]
pub struct FrameStats {
    /// Most recent intervals, milliseconds (for the graph).
    pub recent: VecDeque<f32>,
    pub count: u64,
    pub sum_ms: f64,
    pub max_ms: f32,
    /// Intervals longer than 1.5 refresh periods.
    pub late: u64,
    pub refresh_ms: f32,
}

impl FrameStats {
    pub fn average_ms(&self) -> f32 {
        if self.count == 0 {
            0.0
        } else {
            (self.sum_ms / self.count as f64) as f32
        }
    }
}

/// Refresh period reported by DWM, milliseconds.
pub fn refresh_period_ms() -> f32 {
    let mut info = DWM_TIMING_INFO {
        cbSize: std::mem::size_of::<DWM_TIMING_INFO>() as u32,
        ..Default::default()
    };
    // SAFETY: info is a correctly sized out struct; a null HWND asks for the
    // desktop-wide timing, the only form supported since Windows 8.1.
    let ok = unsafe { DwmGetCompositionTimingInfo(HWND::default(), &mut info) }.is_ok();
    let rate = info.rateRefresh;
    if ok && rate.uiNumerator > 0 && rate.uiDenominator > 0 {
        1000.0 * rate.uiDenominator as f32 / rate.uiNumerator as f32
    } else {
        1000.0 / 60.0
    }
}

pub struct FrameMonitor {
    active: Arc<AtomicBool>,
    stats: Arc<Mutex<FrameStats>>,
    worker: Thread,
}

impl FrameMonitor {
    pub fn start() -> Self {
        let active = Arc::new(AtomicBool::new(false));
        let stats = Arc::new(Mutex::new(FrameStats {
            refresh_ms: refresh_period_ms(),
            ..Default::default()
        }));
        let (a, s) = (active.clone(), stats.clone());
        let handle = thread::Builder::new()
            .name("frame-monitor".into())
            .spawn(move || loop {
                // Asleep (zero CPU) unless something is animating.
                while !a.load(Ordering::Acquire) {
                    thread::park();
                }
                let mut last: Option<Instant> = None;
                while a.load(Ordering::Acquire) {
                    // SAFETY: no arguments; blocks until DWM's next pass.
                    if unsafe { DwmFlush() }.is_err() {
                        thread::sleep(std::time::Duration::from_millis(50));
                        last = None;
                        continue;
                    }
                    let now = Instant::now();
                    if let Some(prev) = last {
                        let ms = now.duration_since(prev).as_secs_f32() * 1000.0;
                        if let Ok(mut st) = s.lock() {
                            st.count += 1;
                            st.sum_ms += f64::from(ms);
                            st.max_ms = st.max_ms.max(ms);
                            if ms > st.refresh_ms * 1.5 {
                                st.late += 1;
                            }
                            st.recent.push_back(ms);
                            while st.recent.len() > 480 {
                                st.recent.pop_front();
                            }
                        }
                    }
                    last = Some(now);
                }
            })
            .expect("spawn frame monitor");
        Self {
            active,
            stats,
            worker: handle.thread().clone(),
        }
    }

    pub fn set_active(&self, on: bool) {
        if self.active.swap(on, Ordering::AcqRel) != on && on {
            self.worker.unpark();
        }
    }

    pub fn is_active(&self) -> bool {
        self.active.load(Ordering::Acquire)
    }

    pub fn snapshot(&self) -> FrameStats {
        self.stats.lock().map(|s| s.clone()).unwrap_or_default()
    }

    pub fn reset(&self) {
        if let Ok(mut s) = self.stats.lock() {
            let refresh = refresh_period_ms();
            *s = FrameStats {
                refresh_ms: refresh,
                ..Default::default()
            };
        }
    }
}
