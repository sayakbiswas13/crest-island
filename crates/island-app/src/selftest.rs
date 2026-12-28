//! Automated checks that drive a real, separate bar process.
//!
//! - `dock`: space reservation and its release on quit and on a forced kill,
//!   window styles, focus, single instance. Does not touch the mouse.
//! - `motion`: reads chip A's width back from screen pixels during
//!   transitions and compares it with the spring the CPU mirror predicts.
//!   Does not touch the mouse.
//! - `clickthrough`: takes over the mouse briefly. A second process sits
//!   under the open panel; the driver clicks a grid of points and each side
//!   records what it received. Then clicks the chip to open and close the panel.
//! - `launch`: time from process start to the bar being on screen.
//!
//! Every check starts its own test instance, which docks a bar on every
//! monitor for the duration. Close the real bar first.

use std::collections::HashSet;
use std::fmt::Write as _;
use std::path::Path;
use std::process::{Child, Command};
use std::thread::sleep;
use std::time::{Duration, Instant};

use island_core::layout::{bar as BAR, panel as PANEL};
use island_core::{
    hit_test_panel, panel_origin, target, target_for, Hit, Mode, MorphMirror, Tuning,
};
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_LEFTDOWN,
    MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MOVE, MOUSEINPUT, MOUSE_EVENT_FLAGS,
};
use windows::Win32::UI::WindowsAndMessaging::{
    FindWindowExW, FindWindowW, GetForegroundWindow, GetSystemMetrics, GetWindowLongPtrW,
    GetWindowThreadProcessId, IsWindowVisible, PostMessageW, SetCursorPos, SystemParametersInfoW,
    GWL_EXSTYLE, SM_CXSCREEN, SM_CYSCREEN, SPI_GETWORKAREA, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    WM_CLOSE, WS_EX_APPWINDOW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
};

use crate::bar::{
    mode_index, BAR_CLASS, CMD_GOTO, CMD_QUIT, CMD_SLOW, CONTROL_CLASS, PANEL_CLASS, WM_ISLAND_CMD,
};
use crate::capture::Capture;
use crate::util::{cursor_pos, pcwstr, wide, window_rect};

pub fn run(name: &str, out: &Path, args: &[String]) -> Result<i32, String> {
    let report = match name {
        "dock" => dock()?,
        "motion" => motion(out)?,
        "clickthrough" => {
            let delay = args
                .iter()
                .position(|a| a == "--click-delay-ms")
                .and_then(|i| args.get(i + 1));
            clickthrough(out, delay.and_then(|s| s.parse().ok()).unwrap_or(8))?
        }
        "launch" => launch()?,
        other => return Err(format!("unknown selftest {other}")),
    };
    let path = out.join(format!("{name}.txt"));
    std::fs::write(&path, &report).map_err(|e| e.to_string())?;
    println!("{report}");
    Ok(if report.contains("RESULT: FAIL") {
        2
    } else {
        0
    })
}

fn spawn(args: &[&str]) -> Result<Child, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    Command::new(exe)
        .args(args)
        .spawn()
        .map_err(|e| e.to_string())
}

/// The next top-level window of `class` owned by process `pid`, after `after`.
fn next_window(class: &str, after: Option<HWND>, pid: u32) -> Option<HWND> {
    let c = wide(class);
    let mut after = after;
    loop {
        // SAFETY: valid null-terminated class name.
        let h = unsafe { FindWindowExW(None, after, pcwstr(&c), None) }.ok()?;
        if h.is_invalid() {
            return None;
        }
        let mut owner = 0u32;
        // SAFETY: valid out pointer.
        unsafe { GetWindowThreadProcessId(h, Some(&mut owner)) };
        if owner == pid {
            return Some(h);
        }
        after = Some(h);
    }
}

fn find(class: &str, pid: u32, timeout: Duration) -> Option<HWND> {
    let start = Instant::now();
    loop {
        if let Some(h) = next_window(class, None, pid) {
            return Some(h);
        }
        if start.elapsed() >= timeout {
            return None;
        }
        sleep(Duration::from_millis(2));
    }
}

fn visible(h: HWND) -> bool {
    // SAFETY: plain query.
    unsafe { IsWindowVisible(h) }.as_bool()
}

/// Class name of a window, for saying who took the foreground.
fn class_of(h: HWND) -> String {
    let mut buf = [0u16; 128];
    // SAFETY: valid buffer.
    let n = unsafe { windows::Win32::UI::WindowsAndMessaging::GetClassNameW(h, &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

fn foreground() -> HWND {
    // SAFETY: plain query.
    unsafe { GetForegroundWindow() }
}

fn post(hwnd: HWND, cmd: usize, value: isize) {
    // SAFETY: posting a private message to a window found by class and owner.
    unsafe {
        let _ = PostMessageW(Some(hwnd), WM_ISLAND_CMD, WPARAM(cmd), LPARAM(value));
    }
}

fn mouse(flags: MOUSE_EVENT_FLAGS, dx: i32, dy: i32) {
    let input = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                mouseData: 0,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    // SAFETY: one fully initialised INPUT of the stated size.
    unsafe {
        SendInput(&[input], std::mem::size_of::<INPUT>() as i32);
    }
}

/// Move the pointer through the input stack (so raw input sees it), in
/// physical pixels on the primary monitor.
fn move_to(x: i32, y: i32) {
    // SAFETY: plain metric queries.
    let (sw, sh) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
    let nx = ((f64::from(x) + 0.5) * 65536.0 / f64::from(sw)) as i32;
    let ny = ((f64::from(y) + 0.5) * 65536.0 / f64::from(sh)) as i32;
    mouse(MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE, nx, ny);
}

fn click_at(x: i32, y: i32, settle_ms: u64) {
    move_to(x, y);
    sleep(Duration::from_millis(settle_ms));
    mouse(MOUSEEVENTF_LEFTDOWN, 0, 0);
    sleep(Duration::from_millis(1));
    mouse(MOUSEEVENTF_LEFTUP, 0, 0);
    sleep(Duration::from_millis(3));
}

/// The primary monitor's work area (the screen minus reserved strips).
fn work_area() -> RECT {
    let mut r = RECT::default();
    // SAFETY: r is a valid RECT out pointer for SPI_GETWORKAREA.
    unsafe {
        let _ = SystemParametersInfoW(
            SPI_GETWORKAREA,
            0,
            Some((&mut r as *mut RECT).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        );
    }
    r
}

/// Milliseconds until the work area's top equals `top`, or `None` on timeout.
fn wait_work_top(top: i32, timeout: Duration) -> Option<f64> {
    let start = Instant::now();
    loop {
        if work_area().top == top {
            return Some(start.elapsed().as_secs_f64() * 1000.0);
        }
        if start.elapsed() > timeout {
            return None;
        }
        sleep(Duration::from_millis(5));
    }
}

fn wait_exit(child: &mut Child, timeout: Duration) -> bool {
    let start = Instant::now();
    while child.try_wait().ok().flatten().is_none() {
        if start.elapsed() > timeout {
            let _ = child.kill();
            return false;
        }
        sleep(Duration::from_millis(10));
    }
    true
}

fn line(report: &mut String, failed: &mut bool, ok: bool, text: String) {
    *failed |= !ok;
    let _ = writeln!(report, "  [{}] {text}", if ok { "ok" } else { "FAIL" });
}

/// A running test instance and its bar on the primary monitor.
struct Rig {
    app: Child,
    control: HWND,
    bar: HWND,
    bar_rect: RECT,
    scale: f32,
}

impl Rig {
    fn start(extra: &[&str]) -> Result<Self, String> {
        // Solid: the tests read the bar's pixels, which glass would tint
        // with whatever is behind it.
        let mut args = vec!["--test-instance", "--solid"];
        args.extend_from_slice(extra);
        // Another bar (the installed one) may already hold the top strip:
        // this one docks at the top of what is left.
        let top = work_area().top;
        let mut app = spawn(&args)?;
        let pid = app.id();
        let wait = Duration::from_secs(5);
        let start = Instant::now();
        let found = loop {
            // The primary monitor's bar is the one at its left edge.
            let mut after = None;
            let mut hit = None;
            while let Some(h) = next_window(BAR_CLASS, after, pid) {
                let r = window_rect(h);
                if r.left == 0 && r.top == top && visible(h) {
                    hit = Some((h, r));
                    break;
                }
                after = Some(h);
            }
            if let (Some((bar, rect)), Some(control)) = (hit, next_window(CONTROL_CLASS, None, pid))
            {
                break Some((control, bar, rect));
            }
            if start.elapsed() > wait {
                break None;
            }
            sleep(Duration::from_millis(2));
        };
        let Some((control, bar, bar_rect)) = found else {
            let _ = app.kill();
            return Err("the bar did not appear on the primary monitor".into());
        };
        // SAFETY: plain query on a live window.
        let scale = unsafe { GetDpiForWindow(bar) } as f32 / 96.0;
        Ok(Self {
            app,
            control,
            bar,
            bar_rect,
            scale,
        })
    }

    fn goto(&self, mode: Mode) {
        post(self.control, CMD_GOTO, mode_index(mode));
    }

    /// The visible panel window, if any.
    fn panel(&self) -> Option<HWND> {
        let mut after = None;
        while let Some(h) = next_window(PANEL_CLASS, after, self.app.id()) {
            if visible(h) {
                return Some(h);
            }
            after = Some(h);
        }
        None
    }

    fn stop(mut self) -> bool {
        post(self.control, CMD_QUIT, 0);
        wait_exit(&mut self.app, Duration::from_secs(3))
    }
}

fn read_points(path: &Path) -> HashSet<(i32, i32)> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            let (a, b) = l.split_once(',')?;
            Some((a.trim().parse().ok()?, b.trim().parse().ok()?))
        })
        .collect()
}

// ---------------------------------------------------------------- dock

fn dock() -> Result<String, String> {
    let mut report =
        String::from("dock: space reservation and release (primary monitor work area)\n");
    let mut failed = false;
    let before = work_area();
    let fg_before = foreground();

    let rig = Rig::start(&["--base", "compact"])?;
    let height = (BAR::HEIGHT * rig.scale).round() as i32;
    let reserved = wait_work_top(before.top + height, Duration::from_secs(3));
    line(
        &mut report,
        &mut failed,
        reserved.is_some(),
        format!(
            "work area top {} -> {} while running (bar is {height} px)",
            before.top,
            work_area().top
        ),
    );
    let r = rig.bar_rect;
    line(
        &mut report,
        &mut failed,
        r.top == before.top && r.bottom - r.top == height && r.left == 0 && r.right == before.right,
        format!(
            "bar window fills the top strip: {},{} {}x{}",
            r.left,
            r.top,
            r.right - r.left,
            r.bottom - r.top
        ),
    );
    sleep(Duration::from_millis(1500));
    line(
        &mut report,
        &mut failed,
        window_rect(rig.bar) == r && work_area().top == before.top + height,
        "bar and work area stay put after 1.5 s".into(),
    );
    // SAFETY: plain query.
    let ex = unsafe { GetWindowLongPtrW(rig.bar, GWL_EXSTYLE) } as u32;
    let style_ok = ex & WS_EX_TOOLWINDOW.0 != 0
        && ex & WS_EX_NOACTIVATE.0 != 0
        && ex & WS_EX_TOPMOST.0 != 0
        && ex & WS_EX_APPWINDOW.0 == 0;
    line(
        &mut report,
        &mut failed,
        style_ok,
        "tool window, no-activate, topmost, not an app window (kept out of Alt+Tab and the taskbar)".into(),
    );
    let fg_after = foreground();
    line(
        &mut report,
        &mut failed,
        fg_before == fg_after && fg_after != rig.bar,
        "starting the bar did not change the foreground window".into(),
    );

    // Single instance: a second test instance must exit and add nothing.
    let mut second = spawn(&["--test-instance"])?;
    let exited = wait_exit(&mut second, Duration::from_secs(3));
    sleep(Duration::from_millis(300));
    line(
        &mut report,
        &mut failed,
        exited && work_area().top == before.top + height,
        "a second instance exits at once and reserves nothing more".into(),
    );

    // Normal quit.
    let t0 = Instant::now();
    let clean = rig.stop();
    let released = wait_work_top(before.top, Duration::from_secs(5));
    line(
        &mut report,
        &mut failed,
        clean && released.is_some(),
        format!(
            "quit: work area restored {:.0} ms after the quit command",
            t0.elapsed().as_secs_f64() * 1000.0
        ),
    );

    // Forced kill: no code of ours runs, so this is Windows' own behaviour.
    sleep(Duration::from_millis(500));
    let mut rig = Rig::start(&["--base", "compact"])?;
    let up = wait_work_top(before.top + height, Duration::from_secs(3)).is_some();
    let _ = rig.app.kill();
    let released = wait_work_top(before.top, Duration::from_secs(10));
    line(
        &mut report,
        &mut failed,
        up && released.is_some(),
        match released {
            Some(ms) => format!("forced kill: Windows restored the work area {ms:.0} ms after the process was terminated"),
            None => "forced kill: work area NOT restored within 10 s".into(),
        },
    );
    let _ = rig.app.wait();
    line(
        &mut report,
        &mut failed,
        work_area() == before,
        format!(
            "work area is back to {},{},{},{}",
            before.left, before.top, before.right, before.bottom
        ),
    );
    let _ = writeln!(report, "RESULT: {}", if failed { "FAIL" } else { "PASS" });
    Ok(report)
}

// ---------------------------------------------------------------- motion

/// Luma of the bar and chip bodies, for telling chip from bar in a capture.
const BAR_LUMA: u8 = 11;
const CHIP_LUMA: u8 = 29;
/// The measured row sits this far below the chip's top edge: above all chip
/// content, so only the chip body is lit there.
const ROW_INSET: f32 = 2.5;

/// Width of the lit span on the measured row for a chip of width `aw`: the
/// chip's rounded ends cut the row short.
fn span_for(aw: f32) -> f32 {
    let aw = aw.max(0.0);
    let (rx, ry) = (BAR::CHIP_RADIUS.min(aw * 0.5), BAR::CHIP_RADIUS);
    let dy = (ry - ROW_INSET) / ry;
    (aw - 2.0 * rx * (1.0 - (1.0 - dy * dy).sqrt())).max(0.0)
}

struct Sample {
    t: f64,
    w: f32,
}

/// Reads the chip row back from the screen.
struct Meter {
    cap: Capture,
    row: i32,
    x0: i32,
    scale: f32,
}

impl Meter {
    fn new(left: i32, top: i32, scale: f32) -> Self {
        // The left end of the bar, full bar height.
        let cap = Capture::new(
            left,
            top,
            (480.0 * scale) as i32,
            (BAR::HEIGHT * scale) as i32,
        );
        Self {
            cap,
            row: ((BAR::CHIP_TOP + ROW_INSET) * scale) as i32,
            x0: ((BAR::CHIP_LEFT - 8.0) * scale) as i32,
            scale,
        }
    }

    /// Lit span on the measured row in DIPs; 0 when there is no chip.
    fn span(&mut self) -> Option<f32> {
        if !self.cap.grab() {
            return None;
        }
        let w = self.cap.w;
        Some(
            self.cap
                .lit_span(self.row, self.x0, w, BAR_LUMA, CHIP_LUMA)
                .map_or(0.0, |(l, r)| (r - l) / self.scale),
        )
    }

    /// Whether the bar's own background is at the far left of the row.
    fn bar_present(&self) -> bool {
        self.cap.luma(2, self.row) <= BAR_LUMA + 6
    }

    fn record(&mut self, t0: Instant, seconds: f64, out: &mut Vec<Sample>) {
        while t0.elapsed().as_secs_f64() < seconds {
            let before = t0.elapsed().as_secs_f64();
            if let Some(w) = self.span() {
                out.push(Sample {
                    t: (before + t0.elapsed().as_secs_f64()) * 0.5,
                    w,
                });
            }
        }
    }
}

/// Compare samples with a predicted curve, allowing one unknown delay
/// between "command posted" and "motion starts on screen".
/// Returns (best delay s, rms error DIP, max error DIP).
fn fit(samples: &[Sample], predict: &dyn Fn(f64) -> f32) -> (f64, f32, f32) {
    let mut best = (0.0, f32::MAX, f32::MAX);
    let mut delay = 0.0;
    while delay <= 0.25 {
        let (mut sum, mut max) = (0.0f64, 0.0f32);
        for s in samples {
            let e = (s.w - predict(s.t - delay)).abs();
            sum += f64::from(e * e);
            max = max.max(e);
        }
        let rms = (sum / samples.len().max(1) as f64).sqrt() as f32;
        if rms < best.1 {
            best = (delay, rms, max);
        }
        delay += 0.001;
    }
    best
}

fn motion(out: &Path) -> Result<String, String> {
    let rig = Rig::start(&["--inert", "--base", "idle"])?;
    let mut meter = Meter::new(rig.bar_rect.left, rig.bar_rect.top, rig.scale);
    sleep(Duration::from_millis(800));
    let mut report = String::from(
        "motion: chip A measured from screen pixels (GDI capture of the bar's left end, one row read)\n",
    );
    let mut failed = false;

    // Resting sizes: does the drawn outline match the layout numbers?
    let split = target_for(Mode::Split);
    let split_span = split.bo + split.bw
        - (split.aw - span_for(split.aw)) * 0.5
        - (split.bw - span_for(split.bw)) * 0.5;
    for (mode, want) in [
        (Mode::Idle, 0.0),
        (Mode::Compact, span_for(target_for(Mode::Compact).aw)),
        (Mode::Peek, span_for(target_for(Mode::Peek).aw)),
        (Mode::Split, split_span),
    ] {
        rig.goto(mode);
        sleep(Duration::from_millis(900));
        let got = meter.span().unwrap_or(-1.0);
        line(
            &mut report,
            &mut failed,
            (got - want).abs() <= 1.5,
            format!(
                "rest {:<8} expected span {want:.1} DIP, measured {got:.2}",
                mode.name()
            ),
        );
    }

    for (label, time_scale) in [("slow 10x", 10.0f32), ("real time", 1.0)] {
        post(rig.control, CMD_SLOW, isize::from(time_scale > 1.0));
        let tuning = Tuning {
            time_scale,
            ..Tuning::default()
        };
        let ts = f64::from(time_scale);
        let slow = time_scale > 1.0;
        let tag = if slow { "slow" } else { "realtime" };
        let dump = |name: &str, samples: &[Sample], predict: &dyn Fn(f64) -> f32, delay: f64| {
            let mut csv = String::from("t_s,measured_span_dip,predicted_span_dip\n");
            for s in samples {
                let _ = writeln!(csv, "{:.4},{:.2},{:.2}", s.t, s.w, predict(s.t - delay));
            }
            let _ = std::fs::write(out.join(format!("motion-{name}-{tag}.csv")), csv);
        };

        // A. One uninterrupted spring: the chip appears (idle -> compact).
        rig.goto(Mode::Idle);
        sleep(Duration::from_millis((900.0 * ts) as u64));
        // `CREST_REST_FIRST=1`: wait until the bar has handed its idle
        // memory back (10 s after its last motion), so that the motion
        // measured next is the first one after a rest.
        if !slow && std::env::var_os("CREST_REST_FIRST").is_some() {
            sleep(Duration::from_secs(12));
        }
        let mut mirror = MorphMirror::at_rest(target_for(Mode::Idle));
        mirror.retarget(target_for(Mode::Compact), &tuning, 0.0);
        let predict = |t: f64| span_for(mirror.shape(t.max(0.0)).aw);
        let mut samples = Vec::new();
        let t0 = Instant::now();
        rig.goto(Mode::Compact);
        meter.record(t0, 0.9 * ts, &mut samples);
        let (delay, rms, max) = fit(&samples, &predict);
        dump("appear", &samples, &predict, delay);
        let peak = samples.iter().map(|s| s.w).fold(0.0f32, f32::max);
        let predicted_peak = (0..2000)
            .map(|i| predict(f64::from(i) * 0.0005 * ts))
            .fold(0.0f32, f32::max);
        line(
            &mut report,
            &mut failed,
            !slow || (rms <= 3.0 && max <= 10.0),
            format!(
                "[{label}] appear vs CPU mirror: rms {rms:.2} DIP, max {max:.2} DIP over {} samples ({:.0}/s), start delay {:.0} ms; peak {peak:.1} vs predicted {predicted_peak:.1}",
                samples.len(),
                samples.len() as f64 / (0.9 * ts),
                delay * 1000.0
            ),
        );

        // B. Interrupted mid-flight: compact -> peek, then -> idle while it
        // is still moving fast. The width must continue without a jump.
        rig.goto(Mode::Compact);
        sleep(Duration::from_millis((900.0 * ts) as u64));
        let cut = 0.11 * ts;
        let mut mirror = MorphMirror::at_rest(target_for(Mode::Compact));
        mirror.retarget(target_for(Mode::Peek), &tuning, 0.0);
        let before = mirror.clone();
        mirror.retarget(target_for(Mode::Idle), &tuning, cut);
        let predict = |t: f64| {
            span_for(if t < cut {
                before.shape(t.max(0.0)).aw
            } else {
                mirror.shape(t).aw
            })
        };
        let mut samples = Vec::new();
        let t0 = Instant::now();
        rig.goto(Mode::Peek);
        meter.record(t0, cut, &mut samples);
        rig.goto(Mode::Idle);
        meter.record(t0, cut + 0.8 * ts, &mut samples);
        let (delay, rms, max) = fit(&samples, &predict);
        dump("interrupt", &samples, &predict, delay);
        // Largest change between consecutive samples, against the largest
        // the spring itself could produce in that time.
        let top_speed = (0..4000)
            .map(|i| {
                let t = f64::from(i) * 0.00025 * ts;
                ((predict(t + 0.0005) - predict(t)) / 0.0005).abs()
            })
            .fold(0.0f32, f32::max);
        let mut worst_excess = f32::MIN;
        for pair in samples.windows(2) {
            let dt = (pair[1].t - pair[0].t) as f32;
            worst_excess = worst_excess.max((pair[1].w - pair[0].w).abs() - (top_speed * dt + 1.5));
        }
        line(
            &mut report,
            &mut failed,
            !slow || (rms <= 3.0 && worst_excess <= 2.0),
            format!(
                "[{label}] interrupted at {:.0} ms: rms {rms:.2} DIP, max {max:.2} DIP over {} samples; largest unexplained step {worst_excess:.2} DIP (<= 0 means none)",
                cut * 1000.0,
                samples.len()
            ),
        );
    }

    // C. Command to first visible change, real time.
    post(rig.control, CMD_SLOW, 0);
    let (mut latencies, mut grab_ms) = (Vec::new(), Vec::new());
    for i in 0..20 {
        let (from, to) = if i % 2 == 0 {
            (Mode::Compact, Mode::Idle)
        } else {
            (Mode::Idle, Mode::Compact)
        };
        rig.goto(from);
        sleep(Duration::from_millis(900));
        let Some(start) = meter.span() else { continue };
        let t0 = Instant::now();
        rig.goto(to);
        loop {
            let g0 = Instant::now();
            let now_span = meter.span();
            grab_ms.push(g0.elapsed().as_secs_f64() * 1000.0);
            let now = t0.elapsed().as_secs_f64() * 1000.0;
            if now_span.is_some_and(|w| (w - start).abs() > 1.0) || now > 500.0 {
                latencies.push(now);
                break;
            }
        }
    }
    latencies.sort_by(|a, b| a.total_cmp(b));
    grab_ms.sort_by(|a, b| a.total_cmp(b));
    if let (Some(min), Some(max)) = (latencies.first(), latencies.last()) {
        let _ = writeln!(
            report,
            "  command posted -> first changed pixel read back: min {min:.1} ms, median {:.1} ms, max {max:.1} ms over {} runs (each screen read takes ~{:.1} ms, which is included)",
            latencies[latencies.len() / 2],
            latencies.len(),
            grab_ms[grab_ms.len() / 2]
        );
    }
    let _ = writeln!(
        report,
        "  build: {}",
        if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        }
    );
    rig.stop();
    let _ = writeln!(report, "RESULT: {}", if failed { "FAIL" } else { "PASS" });
    Ok(report)
}

// ---------------------------------------------------------------- click-through

fn clickthrough(out: &Path, delay_ms: u64) -> Result<String, String> {
    let saved = cursor_pos();
    let result = clickthrough_inner(out, delay_ms);
    // SAFETY: restoring the pointer to where the user left it.
    unsafe {
        let _ = SetCursorPos(saved.x, saved.y);
    }
    result
}

fn clickthrough_inner(out: &Path, delay_ms: u64) -> Result<String, String> {
    let mut report =
        format!("clickthrough: drop-down panel, cross-process (pointer jump to click delay {delay_ms} ms)\n");
    let mut failed = false;
    let app_log = out.join("clicks-app.log");
    let probe_log = out.join("clicks-probe.log");

    // Part 1, inert: the panel is held open and the pointer changes nothing,
    // so every click's destination depends only on the window mechanism.
    let rig = Rig::start(&[
        "--inert",
        "--base",
        "compact",
        "--click-log",
        &app_log.to_string_lossy(),
    ])?;
    let s = rig.scale;
    let (ox, _) = panel_origin((rig.bar_rect.right - rig.bar_rect.left) as f32 / s);
    let origin = (
        rig.bar_rect.left + (ox * s).round() as i32,
        rig.bar_rect.bottom,
    );
    let size = (
        (PANEL::WINDOW_WIDTH * s).ceil() as i32,
        (PANEL::WINDOW_HEIGHT * s).ceil() as i32,
    );
    let rect = format!("{},{},{},{}", origin.0, origin.1, size.0, size.1);
    let mut probe = spawn(&["--probe", &rect, "--log", &probe_log.to_string_lossy()])?;
    let probe_hwnd = find(crate::probe::CLASS_NAME, probe.id(), Duration::from_secs(5));
    sleep(Duration::from_millis(400));
    let fg_before = foreground();

    // Sample points with whether the open panel's shape contains them;
    // points within two pixels of the outline are skipped (antialiasing).
    let open = target(Mode::Expanded, Mode::Compact);
    let mut points: Vec<((i32, i32), bool)> = Vec::new();
    let mut y = 3;
    while y < size.1 - 2 {
        let mut x = 3;
        while x < size.0 - 2 {
            let at = |dx: f32, dy: f32| {
                hit_test_panel(&open, (x as f32 + 0.5 + dx) / s, (y as f32 + 0.5 + dy) / s)
                    == Hit::Panel
            };
            let centre = at(0.0, 0.0);
            let near = [
                (-2.0, 0.0),
                (2.0, 0.0),
                (0.0, -2.0),
                (0.0, 2.0),
                (-2.0, -2.0),
                (2.0, 2.0),
            ];
            if near.iter().all(|(dx, dy)| at(*dx, *dy) == centre) {
                points.push(((origin.0 + x, origin.1 + y), centre));
            }
            x += (14.0 * s) as i32;
        }
        y += (12.0 * s) as i32;
    }

    rig.goto(Mode::Expanded);
    sleep(Duration::from_millis(1000));
    let panel_shown = rig.panel().is_some();
    for (p, _) in &points {
        click_at(p.0, p.1, delay_ms);
    }
    sleep(Duration::from_millis(200));
    let (open_app, open_probe) = (read_points(&app_log), read_points(&probe_log));
    rig.goto(Mode::Compact);
    sleep(Duration::from_millis(1200));
    let panel_hidden = rig.panel().is_none();
    // With the panel closed, every point belongs to the app below. Offset by
    // one pixel so these clicks are distinct in the logs.
    let closed: Vec<(i32, i32)> = points
        .iter()
        .step_by(3)
        .map(|(p, _)| (p.0 + 1, p.1 + 1))
        .collect();
    for p in &closed {
        click_at(p.0, p.1, 8);
    }
    // The bar itself is solid: clicks on it belong to the bar.
    let bar_points: Vec<(i32, i32)> = (0..12)
        .map(|i| {
            (
                rig.bar_rect.left + (20.0 * s) as i32 + i * (60.0 * s) as i32,
                rig.bar_rect.top + (10.0 * s) as i32,
            )
        })
        .collect();
    for p in &bar_points {
        click_at(p.0, p.1, 8);
    }
    sleep(Duration::from_millis(300));
    let fg_after = foreground();
    let bar_hwnd = rig.bar;
    rig.stop();
    if let Some(h) = probe_hwnd {
        // SAFETY: asking the probe window to close.
        unsafe {
            let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
    wait_exit(&mut probe, Duration::from_secs(2));
    let (all_app, all_probe) = (read_points(&app_log), read_points(&probe_log));

    let (mut in_ok, mut in_n, mut out_ok, mut out_n) = (0, 0, 0, 0);
    let mut examples = Vec::new();
    for (p, inside) in &points {
        let (a, pr) = (open_app.contains(p), open_probe.contains(p));
        let ok = if *inside { a && !pr } else { pr && !a };
        if *inside {
            in_n += 1;
            in_ok += usize::from(ok);
        } else {
            out_n += 1;
            out_ok += usize::from(ok);
        }
        if !ok && examples.len() < 4 {
            examples.push(format!(
                "({},{}) inside={inside} panel={a} below={pr}",
                p.0, p.1
            ));
        }
    }
    line(
        &mut report,
        &mut failed,
        in_ok == in_n && out_ok == out_n && in_n > 0 && out_n > 0,
        format!(
            "panel open: inside shape -> panel {in_ok}/{in_n}, outside shape -> app below {out_ok}/{out_n}{}",
            if examples.is_empty() { String::new() } else { format!("   e.g. {}", examples.join("; ")) }
        ),
    );
    let closed_ok = closed
        .iter()
        .filter(|p| all_probe.contains(p) && !all_app.contains(p))
        .count();
    line(
        &mut report,
        &mut failed,
        closed_ok == closed.len(),
        format!(
            "panel closed: every click -> app below {closed_ok}/{}{}",
            closed.len(),
            closed
                .iter()
                .find(|p| !(all_probe.contains(p) && !all_app.contains(p)))
                .map_or(String::new(), |p| format!(
                    "   e.g. ({},{}) panel={} below={}",
                    p.0,
                    p.1,
                    all_app.contains(p),
                    all_probe.contains(p)
                ))
        ),
    );
    let bar_ok = bar_points.iter().filter(|p| all_app.contains(p)).count();
    line(
        &mut report,
        &mut failed,
        bar_ok == bar_points.len(),
        format!(
            "clicks on the bar reach the bar: {bar_ok}/{}",
            bar_points.len()
        ),
    );
    line(
        &mut report,
        &mut failed,
        panel_shown && panel_hidden,
        format!(
            "panel window shown while open ({panel_shown}) and hidden once closed ({panel_hidden})"
        ),
    );
    line(
        &mut report,
        &mut failed,
        fg_before == fg_after && fg_after != bar_hwnd,
        format!(
            "foreground window unchanged by {} clicks (before: {}, after: {})",
            points.len() + closed.len() + bar_points.len(),
            class_of(fg_before),
            class_of(fg_after)
        ),
    );

    // Part 2, live: the real pointer rules.
    let rig = Rig::start(&["--base", "compact"])?;
    sleep(Duration::from_millis(600));
    let chip = (
        rig.bar_rect.left + ((BAR::CHIP_LEFT + 60.0) * s) as i32,
        rig.bar_rect.top + (16.0 * s) as i32,
    );
    let far = (
        rig.bar_rect.left + (900.0 * s) as i32,
        rig.bar_rect.top + (500.0 * s) as i32,
    );
    move_to(far.0, far.1);
    sleep(Duration::from_millis(200));
    click_at(chip.0, chip.1, 60);
    sleep(Duration::from_millis(900));
    let opened = rig.panel().is_some();
    click_at(chip.0, chip.1, 60);
    sleep(Duration::from_millis(1200));
    let closed_again = rig.panel().is_none();
    click_at(chip.0, chip.1, 60);
    sleep(Duration::from_millis(700));
    let reopened = rig.panel().is_some();
    // Into the panel and rest there: it must stay open.
    let inside = (
        origin.0 + ((PANEL::MARGIN + 190.0) * s) as i32,
        origin.1 + ((PANEL::TOP + 60.0) * s) as i32,
    );
    move_to(inside.0, inside.1);
    sleep(Duration::from_millis(1500));
    let stays = rig.panel().is_some();
    move_to(far.0, far.1);
    sleep(Duration::from_millis(2200));
    let left = rig.panel().is_none();
    let at_end = cursor_pos();
    let fg_live = foreground();
    rig.stop();
    line(
        &mut report,
        &mut failed,
        opened,
        "clicking the activity opens its panel".into(),
    );
    line(
        &mut report,
        &mut failed,
        closed_again,
        "clicking it again closes the panel".into(),
    );
    line(
        &mut report,
        &mut failed,
        reopened && stays,
        format!(
            "panel reopens ({reopened}) and stays open while the pointer rests in it ({stays})"
        ),
    );
    line(
        &mut report,
        &mut failed,
        left,
        format!(
            "moving the pointer away closes the panel (pointer sent to {},{}; found at {},{})",
            far.0, far.1, at_end.x, at_end.y
        ),
    );
    line(
        &mut report,
        &mut failed,
        fg_live == fg_before,
        format!(
            "foreground window unchanged by opening and closing the panel (now: {})",
            class_of(fg_live)
        ),
    );
    let _ = writeln!(report, "RESULT: {}", if failed { "FAIL" } else { "PASS" });
    Ok(report)
}

// ---------------------------------------------------------------- launch

fn launch() -> Result<String, String> {
    let mut report = String::from(
        "launch: process start -> bar and its activity read back from screen pixels\n",
    );
    // Scale of the primary monitor, taken from the taskbar's window.
    let tray = wide("Shell_TrayWnd");
    // SAFETY: valid class name; plain queries.
    let scale = unsafe { FindWindowW(pcwstr(&tray), None) }
        .ok()
        .map_or(1.0, |h| unsafe { GetDpiForWindow(h) } as f32 / 96.0)
        .max(1.0);
    // Below any bar that is already docked (the installed one), so the
    // pixels read are this test's own bar and not that one's.
    let top = work_area().top;
    let mut meter = Meter::new(0, top, scale);
    let want = span_for(target_for(Mode::Compact).aw);
    let (mut times, mut window_times, mut strip_times) = (Vec::new(), Vec::new(), Vec::new());
    for _ in 0..7 {
        let t0 = Instant::now();
        let mut app = spawn(&["--test-instance", "--solid", "--inert", "--base", "compact"])?;
        let pid = app.id();
        let mut window_at = None;
        let mut strip_at = None;
        let seen = loop {
            if window_at.is_none() && next_window(BAR_CLASS, None, pid).is_some() {
                window_at = Some(t0.elapsed().as_secs_f64() * 1000.0);
            }
            let chip = meter.span().unwrap_or(0.0);
            let now = t0.elapsed().as_secs_f64() * 1000.0;
            if strip_at.is_none() && meter.bar_present() {
                strip_at = Some(now);
            }
            // Visible means the bar's background is there and the whole
            // activity is drawn, not a sliver.
            if meter.bar_present() && (chip - want).abs() < 3.0 {
                break Some(now);
            }
            if now > 5000.0 {
                break None;
            }
        };
        times.extend(seen);
        window_times.extend(window_at);
        strip_times.extend(strip_at);
        if let Some(control) = find(CONTROL_CLASS, pid, Duration::from_secs(2)) {
            post(control, CMD_QUIT, 0);
        }
        wait_exit(&mut app, Duration::from_secs(3));
        // The strip must be free again before the next run is timed.
        let _ = wait_work_top(top, Duration::from_secs(3));
        sleep(Duration::from_millis(600));
    }
    times.sort_by(|a, b| a.total_cmp(b));
    window_times.sort_by(|a, b| a.total_cmp(b));
    strip_times.sort_by(|a, b| a.total_cmp(b));
    if !strip_times.is_empty() {
        let _ = writeln!(
            report,
            "  bar strip on screen (before its activity is drawn): median {:.0} ms",
            strip_times[strip_times.len() / 2]
        );
    }
    if times.is_empty() {
        report.push_str("  the bar never appeared\nRESULT: FAIL\n");
        return Ok(report);
    }
    let _ = writeln!(
        report,
        "  runs: {}   min {:.0} ms   median {:.0} ms   max {:.0} ms",
        times.len(),
        times[0],
        times[times.len() / 2],
        times[times.len() - 1]
    );
    if !window_times.is_empty() {
        let _ = writeln!(
            report,
            "  bar window exists after: median {:.0} ms",
            window_times[window_times.len() / 2]
        );
    }
    let _ = writeln!(
        report,
        "  build: {}",
        if cfg!(debug_assertions) {
            "debug"
        } else {
            "release"
        }
    );
    let _ = writeln!(report, "RESULT: PASS");
    Ok(report)
}
