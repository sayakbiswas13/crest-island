//! Debug motion lab: a plain Win32 control panel for replaying transitions,
//! slowing them 10x, tuning the springs live and watching frame pacing.
//!
//! The lab never holds app state. Its controls call into the app through
//! `with_app`, and the app tells it to refresh by posting messages, so
//! neither can re-enter the other.

use std::cell::RefCell;

use island_core::{ExpandTrigger, Mode, Tuning};
use windows::core::{Error, Result};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreateSolidBrush, DeleteObject, DrawTextW, EndPaint, FillRect,
    GetSysColor, InvalidateRect, SelectObject, SetBkMode, SetTextColor, CLEARTYPE_QUALITY,
    COLOR_BTNFACE, DEFAULT_CHARSET, DT_LEFT, DT_NOPREFIX, DT_WORDBREAK, HBRUSH, HFONT,
    OUT_DEFAULT_PRECIS, PAINTSTRUCT, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{
    InitCommonControlsEx, ICC_BAR_CLASSES, INITCOMMONCONTROLSEX, TBM_SETPOS, TBM_SETRANGE,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::bar::{mode_index, with_app, App, CMD_QUIT, WM_ISLAND_CMD};
use crate::frames::FrameMonitor;
use crate::util::{pcwstr, primary_monitor, wide};

/// Trackbar "get position" (commctrl.h: `TBM_GETPOS` is `WM_USER`).
const TBM_GETPOS: u32 = WM_USER;

const CLASS_NAME: &str = "CrestIslandLab";
const WM_LAB_SYNC: u32 = WM_APP + 10;
const TIMER_GRAPH: usize = 1;

const ID_STATE: i32 = 100; // ..=104
const ID_REPLAY: i32 = 110;
const ID_STRESS: i32 = 111;
const ID_DEVICE: i32 = 112;
const ID_SLOW: i32 = 120;
const ID_REDUCED: i32 = 121;
const ID_CLICK: i32 = 122;
const ID_SLIDER: i32 = 130; // ..=134
const ID_RESET: i32 = 140;

/// (label, min, max, unit divisor, suffix)
const SLIDERS: [(&str, i32, i32, f32, &str); 5] = [
    ("Expand damping", 40, 120, 100.0, ""),
    ("Expand period", 150, 700, 1.0, " ms"),
    ("Collapse damping", 40, 150, 100.0, ""),
    ("Collapse period", 150, 700, 1.0, " ms"),
    ("Content delay", 0, 150, 1.0, " ms"),
];

struct Ui {
    scale: f32,
    font: HFONT,
    sliders: Vec<HWND>,
    values: Vec<HWND>,
    status: HWND,
    slow: HWND,
    reduced: HWND,
    click: HWND,
    stress: HWND,
    graph: RECT,
    stats: RECT,
}

thread_local! {
    static UI: RefCell<Option<Ui>> = const { RefCell::new(None) };
}

/// Handle the app keeps to talk to the lab.
pub struct Lab {
    pub hwnd: HWND,
}

impl Lab {
    pub fn create(app: &App) -> Result<Self> {
        let hwnd = create_window(app)?;
        Ok(Self { hwnd })
    }

    pub fn sync_state(&self, mode: Mode) {
        // SAFETY: posting to our own window.
        unsafe {
            let _ = PostMessageW(
                Some(self.hwnd),
                WM_LAB_SYNC,
                WPARAM(mode_index(mode) as usize),
                LPARAM(0),
            );
        }
    }

    pub fn refresh_stats(&self, _frames: &FrameMonitor) {
        // SAFETY: invalidating our own window.
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }
}

fn slider_positions(t: &Tuning) -> [i32; 5] {
    [
        (t.expand.damping_ratio * 100.0).round() as i32,
        (t.expand.period * 1000.0).round() as i32,
        (t.collapse.damping_ratio * 100.0).round() as i32,
        (t.collapse.period * 1000.0).round() as i32,
        (t.content_delay * 1000.0).round() as i32,
    ]
}

fn apply_slider_positions(t: &mut Tuning, p: [i32; 5]) {
    t.expand.damping_ratio = p[0] as f32 / 100.0;
    t.expand.period = p[1] as f32 / 1000.0;
    t.collapse.damping_ratio = p[2] as f32 / 100.0;
    t.collapse.period = p[3] as f32 / 1000.0;
    t.content_delay = p[4] as f32 / 1000.0;
}

fn set_text(hwnd: HWND, text: &str) {
    let w = wide(text);
    // SAFETY: valid window and null-terminated string.
    unsafe {
        let _ = SetWindowTextW(hwnd, pcwstr(&w));
    }
}

fn show_slider_values(ui: &Ui, positions: [i32; 5]) {
    for (i, pos) in positions.into_iter().enumerate() {
        let (_, _, _, div, suffix) = SLIDERS[i];
        let text = if div == 1.0 {
            format!("{pos}{suffix}")
        } else {
            format!("{:.2}", pos as f32 / div)
        };
        set_text(ui.values[i], &text);
    }
}

fn set_sliders(ui: &Ui, positions: [i32; 5]) {
    for (slider, pos) in ui.sliders.iter().zip(positions) {
        // SAFETY: trackbar message to our own child control.
        unsafe {
            SendMessageW(
                *slider,
                TBM_SETPOS,
                Some(WPARAM(1)),
                Some(LPARAM(pos as isize)),
            );
        }
    }
    show_slider_values(ui, positions);
}

fn checked(hwnd: HWND) -> bool {
    // SAFETY: button message to our own child control.
    unsafe { SendMessageW(hwnd, BM_GETCHECK, None, None).0 == 1 }
}

fn set_checked(hwnd: HWND, on: bool) {
    // SAFETY: button message to our own child control.
    unsafe {
        SendMessageW(hwnd, BM_SETCHECK, Some(WPARAM(usize::from(on))), None);
    }
}

fn status_text(mode: Mode, app: &App) -> String {
    format!(
        "Showing: {}   |   bars: {}   |   outline: {}   |   Direct2D: {:?}",
        mode.name(),
        app.monitor_count(),
        if app.is_liquid() {
            "liquid"
        } else {
            "plain (fallback)"
        },
        app.device_kind()
    )
}

fn create_window(app: &App) -> Result<HWND> {
    let class = wide(CLASS_NAME);
    let title = wide("Crest Island \u{2014} Motion Lab (debug)");
    // SAFETY: standard class registration and window/control creation; all
    // strings outlive the calls that use them.
    unsafe {
        let icc = INITCOMMONCONTROLSEX {
            dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_BAR_CLASSES,
        };
        let _ = InitCommonControlsEx(&icc);
        let hinstance = GetModuleHandleW(None)?;
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: hinstance.into(),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            hbrBackground: HBRUSH((COLOR_BTNFACE.0 + 1) as usize as *mut _),
            lpszClassName: pcwstr(&class),
            ..Default::default()
        };
        if RegisterClassExW(&wc) == 0 {
            return Err(Error::from_thread());
        }
        let (mon, mon_scale) = primary_monitor();
        let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
        let mut frame = RECT {
            left: 0,
            top: 0,
            right: (440.0 * mon_scale) as i32,
            bottom: (528.0 * mon_scale) as i32,
        };
        let _ = AdjustWindowRectEx(&mut frame, style, false, WINDOW_EX_STYLE(0));
        let (w, h) = (frame.right - frame.left, frame.bottom - frame.top);
        // Topmost: it opens without taking focus, so it must not be left
        // hidden behind whatever window is active.
        let hwnd = CreateWindowExW(
            WS_EX_TOPMOST,
            pcwstr(&class),
            pcwstr(&title),
            style,
            mon.right - w - (40.0 * mon_scale) as i32,
            mon.top + (320.0 * mon_scale) as i32,
            w,
            h,
            None,
            None,
            Some(hinstance.into()),
            None,
        )?;
        let s = GetDpiForWindow(hwnd) as f32 / 96.0;
        let face = wide("Segoe UI");
        let font = CreateFontW(
            -(9.0 * s * 96.0 / 72.0).round() as i32,
            0,
            0,
            0,
            400,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            Default::default(),
            CLEARTYPE_QUALITY,
            0,
            pcwstr(&face),
        );
        let px = |v: f32| (v * s).round() as i32;
        let child = |class: &str,
                     text: &str,
                     style: u32,
                     x: f32,
                     y: f32,
                     w: f32,
                     h: f32,
                     id: i32|
         -> Result<HWND> {
            let (c, t) = (wide(class), wide(text));
            let ctl = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                pcwstr(&c),
                pcwstr(&t),
                WS_CHILD | WS_VISIBLE | WINDOW_STYLE(style),
                px(x),
                px(y),
                px(w),
                px(h),
                Some(hwnd),
                Some(HMENU(id as usize as *mut _)),
                Some(hinstance.into()),
                None,
            )?;
            SendMessageW(
                ctl,
                WM_SETFONT,
                Some(WPARAM(font.0 as usize)),
                Some(LPARAM(1)),
            );
            Ok(ctl)
        };
        let tab = WS_TABSTOP.0;
        let push = tab | BS_PUSHBUTTON as u32;
        let check = tab | BS_AUTOCHECKBOX as u32;

        for (i, mode) in Mode::ALL.iter().enumerate() {
            child(
                "BUTTON",
                mode.name(),
                push,
                12.0 + i as f32 * 70.0,
                12.0,
                66.0,
                30.0,
                ID_STATE + i as i32,
            )?;
        }
        child(
            "BUTTON",
            "Replay last",
            push,
            12.0,
            50.0,
            120.0,
            30.0,
            ID_REPLAY,
        )?;
        let stress = child(
            "BUTTON",
            "Stress (random)",
            check | BS_PUSHLIKE as u32,
            138.0,
            50.0,
            130.0,
            30.0,
            ID_STRESS,
        )?;
        child(
            "BUTTON",
            "Simulate device loss",
            push,
            274.0,
            50.0,
            154.0,
            30.0,
            ID_DEVICE,
        )?;
        let slow = child(
            "BUTTON",
            "Slow 10\u{00D7}",
            check,
            12.0,
            90.0,
            110.0,
            24.0,
            ID_SLOW,
        )?;
        let reduced = child(
            "BUTTON",
            "Reduced motion",
            check,
            128.0,
            90.0,
            140.0,
            24.0,
            ID_REDUCED,
        )?;
        let click = child(
            "BUTTON",
            "Click to open panel",
            check,
            274.0,
            90.0,
            150.0,
            24.0,
            ID_CLICK,
        )?;

        let mut sliders = Vec::new();
        let mut values = Vec::new();
        for (i, (label, min, max, _, _)) in SLIDERS.iter().enumerate() {
            let y = 126.0 + i as f32 * 30.0;
            child("STATIC", label, 0, 12.0, y + 4.0, 150.0, 20.0, -1)?;
            let slider = child(
                "msctls_trackbar32",
                "",
                tab,
                160.0,
                y,
                206.0,
                26.0,
                ID_SLIDER + i as i32,
            )?;
            let range = ((*max as isize) << 16) | (*min as isize & 0xFFFF);
            SendMessageW(slider, TBM_SETRANGE, Some(WPARAM(1)), Some(LPARAM(range)));
            sliders.push(slider);
            values.push(child("STATIC", "", 0, 372.0, y + 4.0, 60.0, 20.0, -1)?);
        }
        child(
            "BUTTON",
            "Reset tuning",
            push,
            12.0,
            282.0,
            120.0,
            28.0,
            ID_RESET,
        )?;
        let status = child("STATIC", "", 0, 12.0, 320.0, 416.0, 20.0, -1)?;

        let ui = Ui {
            scale: s,
            font,
            sliders,
            values,
            status,
            slow,
            reduced,
            click,
            stress,
            graph: RECT {
                left: px(12.0),
                top: px(346.0),
                right: px(428.0),
                bottom: px(446.0),
            },
            stats: RECT {
                left: px(12.0),
                top: px(450.0),
                right: px(428.0),
                bottom: px(522.0),
            },
        };
        set_sliders(&ui, slider_positions(&app.tuning));
        set_checked(ui.click, app.trigger == ExpandTrigger::Click);
        set_text(ui.status, &status_text(app.shown_mode, app));
        UI.with(|u| *u.borrow_mut() = Some(ui));
        SetTimer(Some(hwnd), TIMER_GRAPH, 150, None);
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        Ok(hwnd)
    }
}

fn on_command(id: i32) {
    UI.with(|u| {
        let ui = u.borrow();
        let Some(ui) = ui.as_ref() else { return };
        match id {
            ID_REPLAY => {
                with_app(|a| a.replay());
            }
            ID_STRESS => {
                let on = checked(ui.stress);
                with_app(|a| a.set_stress(on));
            }
            ID_DEVICE => {
                with_app(|a| {
                    if let Err(e) = a.recover_device() {
                        eprintln!("crest-island: device recovery failed: {e}");
                    }
                });
            }
            ID_SLOW => {
                let on = checked(ui.slow);
                with_app(|a| a.tuning.time_scale = if on { 10.0 } else { 1.0 });
            }
            ID_REDUCED => {
                let on = checked(ui.reduced);
                with_app(|a| a.tuning.reduced_motion = on);
            }
            ID_CLICK => {
                let on = checked(ui.click);
                with_app(|a| {
                    a.set_trigger(if on {
                        ExpandTrigger::Click
                    } else {
                        ExpandTrigger::Hover
                    })
                });
            }
            ID_RESET => {
                let defaults = Tuning::default();
                with_app(|a| {
                    let (ts, rm) = (a.tuning.time_scale, a.tuning.reduced_motion);
                    a.tuning = Tuning {
                        time_scale: ts,
                        reduced_motion: rm,
                        ..defaults
                    };
                });
                set_sliders(ui, slider_positions(&defaults));
            }
            id if (ID_STATE..ID_STATE + Mode::ALL.len() as i32).contains(&id) => {
                let mode = Mode::ALL[(id - ID_STATE) as usize];
                with_app(|a| a.goto(mode));
            }
            _ => {}
        }
    });
}

fn on_slider() {
    UI.with(|u| {
        let ui = u.borrow();
        let Some(ui) = ui.as_ref() else { return };
        let mut positions = [0i32; 5];
        for (p, slider) in positions.iter_mut().zip(&ui.sliders) {
            // SAFETY: trackbar message to our own child control.
            *p = unsafe { SendMessageW(*slider, TBM_GETPOS, None, None).0 as i32 };
        }
        show_slider_values(ui, positions);
        with_app(|a| apply_slider_positions(&mut a.tuning, positions));
    });
}

fn paint(hwnd: HWND) {
    let stats = with_app(|a| (a.frames.snapshot(), a.frames.is_active(), a.transitions));
    UI.with(|u| {
        let ui = u.borrow();
        let Some(ui) = ui.as_ref() else { return };
        // SAFETY: standard BeginPaint/EndPaint pair with GDI objects created
        // and deleted here.
        unsafe {
            let mut ps = PAINTSTRUCT::default();
            let dc = BeginPaint(hwnd, &mut ps);
            let back = CreateSolidBrush(COLORREF(0x0020_1C1A));
            FillRect(dc, &ui.graph, back);
            let _ = DeleteObject(back.into());
            if let Some((st, active, transitions)) = &stats {
                let (gw, gh) = (ui.graph.right - ui.graph.left, ui.graph.bottom - ui.graph.top);
                let full = st.refresh_ms * 3.0;
                let y_of = |ms: f32| ui.graph.bottom - ((ms / full).min(1.0) * gh as f32) as i32;
                // One bar per interval, newest on the right.
                let bar_w = (2.0 * ui.scale).max(1.0) as i32;
                let fit = (gw / bar_w) as usize;
                let ok = CreateSolidBrush(COLORREF(0x00BE_E663));
                let late = CreateSolidBrush(COLORREF(0x0050_50F0));
                let skip = st.recent.len().saturating_sub(fit);
                for (i, ms) in st.recent.iter().skip(skip).enumerate() {
                    let x = ui.graph.left + i as i32 * bar_w;
                    let r = RECT { left: x, top: y_of(*ms), right: x + bar_w - 1, bottom: ui.graph.bottom };
                    FillRect(dc, &r, if *ms > st.refresh_ms * 1.5 { late } else { ok });
                }
                let _ = DeleteObject(ok.into());
                let _ = DeleteObject(late.into());
                // Reference line at one refresh period.
                let line = CreateSolidBrush(COLORREF(0x0080_8080));
                let y = y_of(st.refresh_ms);
                FillRect(dc, &RECT { left: ui.graph.left, top: y, right: ui.graph.right, bottom: y + 1 }, line);
                let _ = DeleteObject(line.into());

                let old = SelectObject(dc, ui.font.into());
                SetBkMode(dc, TRANSPARENT);
                SetTextColor(dc, COLORREF(0x0000_0000));
                let face = CreateSolidBrush(COLORREF(GetSysColor(COLOR_BTNFACE)));
                FillRect(dc, &ui.stats, face);
                let _ = DeleteObject(face.into());
                let text = format!(
                    "Desktop compositor interval{}: avg {:.2} ms, max {:.2} ms, late {} of {} (refresh {:.2} ms = {:.0} Hz). Transitions: {}.\nMeasured from outside with DwmFlush; it covers the whole desktop, not only the bar.",
                    if *active { " (recording)" } else { "" },
                    st.average_ms(),
                    st.max_ms,
                    st.late,
                    st.count,
                    st.refresh_ms,
                    1000.0 / st.refresh_ms,
                    transitions,
                );
                let mut w: Vec<u16> = text.encode_utf16().collect();
                let mut r = ui.stats;
                DrawTextW(dc, &mut w, &mut r, DT_LEFT | DT_WORDBREAK | DT_NOPREFIX);
                SelectObject(dc, old);
            }
            let _ = EndPaint(hwnd, &ps);
        }
    });
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match msg {
        WM_COMMAND => {
            // Low word is the control id; high word 0 is BN_CLICKED.
            if (w.0 >> 16) & 0xFFFF == 0 {
                on_command((w.0 & 0xFFFF) as i32);
            }
            return LRESULT(0);
        }
        WM_HSCROLL => {
            on_slider();
            return LRESULT(0);
        }
        WM_LAB_SYNC => {
            let mode = Mode::ALL[w.0.min(Mode::ALL.len() - 1)];
            let text = with_app(|a| status_text(mode, a));
            UI.with(|u| {
                if let (Some(ui), Some(text)) = (u.borrow().as_ref(), text) {
                    set_text(ui.status, &text);
                }
            });
            return LRESULT(0);
        }
        WM_TIMER => {
            let active = with_app(|a| a.frames.is_active()).unwrap_or(false);
            if active {
                UI.with(|u| {
                    if let Some(ui) = u.borrow().as_ref() {
                        // SAFETY: invalidating part of our own window.
                        unsafe {
                            let _ = InvalidateRect(Some(hwnd), Some(&ui.graph), false);
                            let _ = InvalidateRect(Some(hwnd), Some(&ui.stats), false);
                        }
                    }
                });
            }
            return LRESULT(0);
        }
        WM_PAINT => {
            paint(hwnd);
            return LRESULT(0);
        }
        WM_CLOSE => {
            // Closing the lab ends the debug session.
            if let Some(island) = with_app(|a| a.hwnd) {
                // SAFETY: posting to our own control window.
                unsafe {
                    let _ = PostMessageW(Some(island), WM_ISLAND_CMD, WPARAM(CMD_QUIT), LPARAM(0));
                }
            }
            return LRESULT(0);
        }
        WM_DESTROY => {
            UI.with(|u| {
                if let Some(ui) = u.borrow_mut().take() {
                    // SAFETY: font created in create_window, no longer used.
                    unsafe {
                        let _ = DeleteObject(ui.font.into());
                    }
                }
            });
            return LRESULT(0);
        }
        _ => {}
    }
    // SAFETY: forwarding the unmodified message.
    unsafe { DefWindowProcW(hwnd, msg, w, l) }
}
